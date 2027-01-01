//! 基于 `ironcalc` 引擎的工作簿核心状态、合并单元格、自动筛选、条件格式与智能填充算法。

use std::cmp::Ordering;
use std::fmt;
use std::path::Path;

use ironcalc::base::cell::CellValue as IcCellValue;
use ironcalc::base::expressions::types::Area as IcArea;
use ironcalc::base::types::{
    Alignment as IcAlignment, Border as IcBorder, BorderItem as IcBorderItem,
    BorderStyle as IcBorderStyle, Cell as IcCell, CellType as IcCellType, Color as IcColor,
    FormulaValue as IcFormulaValue, HorizontalAlignment as IcHAlign, SpillValue as IcSpillValue,
    Style as IcStyle, VerticalAlignment as IcVAlign,
};
use ironcalc::base::Model;
use plume_core::{
    BorderEdge, BorderLineStyle, Borders, CellStyle, ColorRgb, HorizontalAlign, PlumeError,
    PlumeResult, VerticalAlign,
};
use plume_io::{IronCalcCodec, SpreadsheetCodec, format_range_ref, parse_cell_ref, parse_range_ref};
use rayon::prelude::*;
use roaring::RoaringBitmap;
use rustc_hash::FxHashMap;

use crate::cf::{CellCfDecoration, ConditionalFormatRule, eval_three_color_scale};
use crate::evaluate_ext::{evaluate_model_with_extensions, has_extended_formulas};
use crate::large_grid::{CompactSheet, LargeGridWorkbook, should_use_large_grid_xlsx};
use crate::ooxml_aux::{
    SheetDrawingItem, SheetTableRegion, WorkbookAuxAssets, load_workbook_aux_from_path,
    load_xlsx_aux_from_bytes, load_xlsx_aux_tables_only,
};
use crate::types::{
    AutoFilterState, CellCoord, CellRange, CellRenderData, DEFAULT_COL_WIDTH_PX,
    DEFAULT_ROW_HEIGHT_PX, MAX_COLS, MAX_ROWS, MergedRegion, SelectionStats, SheetMetaInfo,
    SheetPageSetup, SortKey,
};

/// 单个工作表的外层轻量化视图状态（稀疏列宽/行高缓存、`RoaringBitmap` 隐藏/筛选位图、条件格式、批注、保护、合并区域索引与页面设置）。
#[derive(Debug, Clone)]
pub struct SheetViewExt {
    /// 稀疏自定义列宽覆盖（像素）。
    pub col_widths_px: FxHashMap<u32, f32>,
    /// 稀疏自定义行高覆盖（像素）。
    pub row_heights_px: FxHashMap<u32, f32>,
    /// 手动隐藏行位图。
    pub hidden_rows: RoaringBitmap,
    /// 自动筛选隐藏行位图。
    pub filtered_rows: RoaringBitmap,
    /// 手动隐藏列位图。
    pub hidden_cols: RoaringBitmap,
    /// 自动筛选配置（启用时为 `Some`）。
    pub auto_filter: Option<AutoFilterState>,
    /// 条件格式规则列表。
    pub cf_rules: Vec<ConditionalFormatRule>,
    /// 单元格批注映射 `(row, col) -> 批注文本`（对应 WPS 审阅 -> 批注）。
    pub comments: FxHashMap<(u32, u32), String>,
    /// 是否开启工作表只读保护（对应 WPS 审阅 -> 保护工作表）。
    pub protected: bool,
    /// 页面打印配置（对应 WPS 页面布局）。
    pub page_setup: SheetPageSetup,
    /// 自定义打印区域（对应 WPS 页面布局 -> 打印区域）。
    pub print_area: Option<CellRange>,
    /// 手动插入的水平分页符行号列表（从 0 开始）。
    pub page_break_rows: Vec<u32>,
    /// 工作表默认网格线显示标志（同步自 `.xlsx` `showGridLines`）。
    pub show_grid_lines: bool,
    /// 按 `(start_row, start_col)` 排序的合并区域缓存（支持 50,000 合并格下的 $O(\log N)$ 视口裁剪）。
    pub merged_regions_cache: Vec<MergedRegion>,
    /// 缓存合并区域的最大跨行高度（用于二分搜索下界剪枝）。
    pub max_merge_row_span: u32,
    /// 缓存已用数据区域最大行列索引 `(max_row, max_col)`，确保每帧滚动条与画布查询维持 $O(1)$。
    pub used_bounds: (u32, u32),
    /// 缓存 `row_heights_px` 中的最大行号，避免大表每帧遍历数十万自定义行高键。
    pub max_custom_row_height_idx: u32,
    /// 工作表内嵌浮动图片与图表列表（`.xlsx` drawing / richData 与 `.ods` draw:frame）。
    pub drawings: Vec<SheetDrawingItem>,
    /// 工作表超级表（Table）与数据透视表（PivotTable）样式区域列表。
    pub tables: Vec<SheetTableRegion>,
}

impl Default for SheetViewExt {
    fn default() -> Self {
        Self {
            col_widths_px: FxHashMap::default(),
            row_heights_px: FxHashMap::default(),
            hidden_rows: RoaringBitmap::new(),
            filtered_rows: RoaringBitmap::new(),
            hidden_cols: RoaringBitmap::new(),
            auto_filter: None,
            cf_rules: Vec::new(),
            comments: FxHashMap::default(),
            protected: false,
            page_setup: SheetPageSetup::default(),
            print_area: None,
            page_break_rows: Vec::new(),
            show_grid_lines: true,
            merged_regions_cache: Vec::new(),
            max_merge_row_span: 0,
            used_bounds: (0, 0),
            max_custom_row_height_idx: 0,
            drawings: Vec::new(),
            tables: Vec::new(),
        }
    }
}

impl SheetViewExt {
    /// 判断行是否可见（未被手动隐藏且未被筛选过滤）。
    #[inline]
    pub fn is_row_visible(&self, row: u32) -> bool {
        !self.hidden_rows.contains(row) && !self.filtered_rows.contains(row)
    }

    /// 判断列是否可见。
    #[inline]
    pub fn is_col_visible(&self, col: u32) -> bool {
        !self.hidden_cols.contains(col)
    }
}

/// 电子表格核心工作簿状态，底层直接复用 `ironcalc::base::Model` 完成稀疏存储与公式求值。
pub struct WorkbookState {
    /// IronCalc 计算模型（内部采用稀疏分块存储，不分配全量二维数组）。
    model: Model<'static>,
    /// 超大 `.xlsx` 紧凑列存极速引擎后端（未压缩工作表 XML >= 32 MB 时自动启用，直降 85% 内存与 5~10x 打开耗时）。
    large_grid: Option<LargeGridWorkbook>,
    /// 与各工作表一一对应的轻量 UI 视图扩展状态。
    sheet_exts: Vec<SheetViewExt>,
    /// 初始打开时应默认激活的工作表索引（来自 `.xlsx` `activeTab` 或首个非隐藏工作表）。
    initial_active_sheet: usize,
    /// 工作簿数据修订版本号（每次内容/筛选/行列变更递增，用于上层 $O(1)$ 选区统计缓存命中）。
    revision: u64,
}

impl fmt::Debug for WorkbookState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkbookState")
            .field("sheet_count", &self.sheet_count())
            .finish()
    }
}

impl WorkbookState {
    /// 创建空白工作簿（默认包含 `Sheet1`）。
    pub fn new_blank(name: &str) -> PlumeResult<Self> {
        let model = Model::new_empty("Workbook", "en", "UTC", "en").map_err(PlumeError::Formula)?;
        let state = Self::from_model(model);
        let _ = name;
        Ok(state)
    }

    /// 创建内置演示工作簿（包含合并标题、冻结表头、数据条条件格式、双工作表及实时 IronCalc 公式）。
    pub fn new_welcome_sample() -> PlumeResult<Self> {
        let mut state = Self::new_blank("2026季度销售汇总")?;
        let _ = state.rename_sheet(0, "销售汇总");

        let widths = [
            (0, 118.0),
            (1, 128.0),
            (2, 92.0),
            (3, 98.0),
            (4, 126.0),
            (5, 96.0),
            (6, 108.0),
        ];
        for (c, w) in widths {
            state.set_col_width_px(0, c, w);
        }
        state.set_row_height_px(0, 0, 32.0);
        state.set_row_height_px(0, 1, 26.0);

        // 标题与表头
        state.set_cell_input_no_eval(0, 0, 0, "Plume Office · 2026 Q4 区域销售明细与实时公式计算")?;
        let headers = ["区域", "产品线", "销量", "单价(元)", "销售额(元)", "达成率", "考核状态"];
        for (col, title) in headers.iter().enumerate() {
            state.set_cell_input_no_eval(0, 1, col as u32, title)?;
        }

        // 示例业务数据与公式
        let rows = [
            ("华东大区", "Plume 企业版", "128", "680", "=C3*D3", "=E3/$E$8", "=IF(E3>=60000,\"优秀\",\"达标\")"),
            ("华南大区", "Plume 专业版", "95", "480", "=C4*D4", "=E4/$E$8", "=IF(E4>=60000,\"优秀\",\"达标\")"),
            ("华北大区", "Plume 云协同", "160", "520", "=C5*D5", "=E5/$E$8", "=IF(E5>=60000,\"优秀\",\"达标\")"),
            ("西南大区", "Plume 个人版", "210", "198", "=C6*D6", "=E6/$E$8", "=IF(E6>=60000,\"优秀\",\"达标\")"),
            ("华中大区", "Plume 教育版", "140", "320", "=C7*D7", "=E7/$E$8", "=IF(E7>=60000,\"优秀\",\"达标\")"),
        ];
        for (idx, r) in rows.iter().enumerate() {
            let row = (idx + 2) as u32;
            state.set_cell_input_no_eval(0, row, 0, r.0)?;
            state.set_cell_input_no_eval(0, row, 1, r.1)?;
            state.set_cell_input_no_eval(0, row, 2, r.2)?;
            state.set_cell_input_no_eval(0, row, 3, r.3)?;
            state.set_cell_input_no_eval(0, row, 4, r.4)?;
            state.set_cell_input_no_eval(0, row, 5, r.5)?;
            state.set_cell_input_no_eval(0, row, 6, r.6)?;
        }

        // 汇总行与统计指标
        state.set_cell_input_no_eval(0, 7, 0, "合计")?;
        state.set_cell_input_no_eval(0, 7, 2, "=SUM(C3:C7)")?;
        state.set_cell_input_no_eval(0, 7, 3, "=AVERAGE(D3:D7)")?;
        state.set_cell_input_no_eval(0, 7, 4, "=SUM(E3:E7)")?;
        state.set_cell_input_no_eval(0, 7, 5, "=SUM(F3:F7)")?;
        state.set_cell_input_no_eval(0, 7, 6, "=COUNTIF(G3:G7,\"优秀\")")?;

        state.set_cell_input_no_eval(0, 9, 0, "最高单区销售额")?;
        state.set_cell_input_no_eval(0, 9, 1, "=MAX(E3:E7)")?;
        state.set_cell_input_no_eval(0, 10, 0, "平均区域销售额")?;
        state.set_cell_input_no_eval(0, 10, 1, "=AVERAGE(E3:E7)")?;

        // 样式美化与合并居中标题
        let title_style = CellStyle {
            font_family: "Microsoft YaHei".to_string(),
            font_size_tenth_pt: 130,
            bold: true,
            text_color: Some(ColorRgb::EXCEL_GREEN),
            fill_color: Some(ColorRgb::from_u32_rgb(0xF5FAF7)),
            h_align: HorizontalAlign::Center,
            ..CellStyle::default()
        };
        state.set_cell_style(0, 0, 0, &title_style)?;
        let _ = state.merge_cells_center(0, CellRange::new(CellCoord::new(0, 0), CellCoord::new(0, 6)));

        let header_style = CellStyle {
            font_family: "Microsoft YaHei".to_string(),
            font_size_tenth_pt: 105,
            bold: true,
            text_color: Some(ColorRgb::from_u32_rgb(0x1F2937)),
            fill_color: Some(ColorRgb::from_u32_rgb(0xE8F3EC)),
            h_align: HorizontalAlign::Center,
            ..CellStyle::default()
        };
        for col in 0..7 {
            state.set_cell_style(0, 1, col, &header_style)?;
        }

        let currency_style = CellStyle {
            number_format: Some("\"¥\"#,##0.00".to_string()),
            ..CellStyle::default()
        };
        let percent_style = CellStyle {
            number_format: Some("0.0%".to_string()),
            h_align: HorizontalAlign::Right,
            ..CellStyle::default()
        };
        let center_style = CellStyle {
            h_align: HorizontalAlign::Center,
            ..CellStyle::default()
        };
        for row in 2..7 {
            state.set_cell_style(0, row, 3, &currency_style)?;
            state.set_cell_style(0, row, 4, &currency_style)?;
            state.set_cell_style(0, row, 5, &percent_style)?;
            state.set_cell_style(0, row, 6, &center_style)?;
        }

        let total_style = CellStyle {
            bold: true,
            fill_color: Some(ColorRgb::from_u32_rgb(0xF3F7F4)),
            ..CellStyle::default()
        };
        let total_currency = CellStyle {
            bold: true,
            fill_color: Some(ColorRgb::from_u32_rgb(0xF3F7F4)),
            number_format: Some("\"¥\"#,##0.00".to_string()),
            ..CellStyle::default()
        };
        let total_percent = CellStyle {
            bold: true,
            fill_color: Some(ColorRgb::from_u32_rgb(0xF3F7F4)),
            number_format: Some("0.0%".to_string()),
            ..CellStyle::default()
        };
        for col in 0..7 {
            let st = match col {
                3 | 4 => &total_currency,
                5 => &total_percent,
                _ => &total_style,
            };
            state.set_cell_style(0, 7, col, st)?;
        }
        state.set_cell_style(0, 9, 1, &currency_style)?;
        state.set_cell_style(0, 10, 1, &currency_style)?;

        // 销售额列默认开启雅致的数据条条件格式，直观呈现区域业绩对比
        state.add_cf_rule(
            0,
            ConditionalFormatRule::DataBar {
                range: CellRange::new(CellCoord::new(2, 4), CellCoord::new(6, 4)),
                color: ColorRgb::from_u32_rgb(0x34A867),
            },
        );
        // 冻结前两行（标题 + 表头）
        state.set_frozen_panes(0, 2, 0);

        // 添加第二个工作表
        let s2 = state.add_sheet_named("预算指标");
        state.set_cell_input_no_eval(s2, 0, 0, "费用类别")?;
        state.set_cell_input_no_eval(s2, 0, 1, "年度预算")?;
        state.set_cell_input_no_eval(s2, 0, 2, "已执行")?;
        state.set_cell_input_no_eval(s2, 0, 3, "结余")?;
        state.set_cell_input_no_eval(s2, 1, 0, "研发投入")?;
        state.set_cell_input_no_eval(s2, 1, 1, "500000")?;
        state.set_cell_input_no_eval(s2, 1, 2, "362000")?;
        state.set_cell_input_no_eval(s2, 1, 3, "=B2-C2")?;
        state.set_cell_input_no_eval(s2, 2, 0, "云基础设施")?;
        state.set_cell_input_no_eval(s2, 2, 1, "180000")?;
        state.set_cell_input_no_eval(s2, 2, 2, "124500")?;
        state.set_cell_input_no_eval(s2, 2, 3, "=B3-C3")?;
        state.set_cell_input_no_eval(s2, 3, 0, "总计")?;
        state.set_cell_input_no_eval(s2, 3, 1, "=SUM(B2:B3)")?;
        state.set_cell_input_no_eval(s2, 3, 2, "=SUM(C2:C3)")?;
        state.set_cell_input_no_eval(s2, 3, 3, "=SUM(D2:D3)")?;

        state.evaluate();
        Ok(state)
    }

    /// 从已加载的 IronCalc 模型构造工作簿状态并同步视图扩展信息（列宽/行高/大字号撑高/合并缓存/批注/筛选/网格线/条件格式）。
    fn from_model(mut model: Model<'static>) -> Self {
        // 若导入工作簿含 EVALUATE / NUMBERSTRING 等扩展函数，立即按扩展引擎刷新以确保结果准确
        // （即便原工作簿携带 fullCalcOnLoad="1" 导致标准引擎将其重算为 0 / #NAME? 也可即刻修正）
        if has_extended_formulas(&model) {
            evaluate_model_with_extensions(&mut model);
            if model
                .workbook
                .worksheets
                .iter()
                .any(|ws| !ws.conditional_formatting.is_empty())
            {
                model.evaluate_conditional_formatting();
            }
        }
        let count = model.workbook.worksheets.len().max(1);
        let workbook_has_large_font = model.workbook.styles.fonts.iter().any(|f| f.sz > 13);
        let mut sheet_exts = Vec::with_capacity(count);
        for sheet_idx in 0..count {
            let mut ext = SheetViewExt::default();
            if let Ok(ws) = model.workbook.worksheet(sheet_idx as u32) {
                ext.show_grid_lines = ws.show_grid_lines;
                ext.used_bounds = compute_initial_used_bounds(ws);
                for col in &ws.cols {
                    let px = excel_col_width_to_px(col.width);
                    let start = col.min.saturating_sub(1) as u32;
                    let end = (col.max.saturating_sub(1) as u32).min(start + 512);
                    for c in start..=end {
                        if (px - DEFAULT_COL_WIDTH_PX).abs() > 0.5 {
                            ext.col_widths_px.insert(c, px);
                        }
                        if col.hidden {
                            ext.hidden_cols.insert(c);
                        }
                    }
                }
                for row in &ws.rows {
                    let r = row.r.saturating_sub(1) as u32;
                    // 同时采纳 Excel 自动适配行高（`row.height > 0` 即便未标 `customHeight="1"`），防止大字号行坍缩裁切
                    if row.custom_height || row.height > 0.0 {
                        let px = excel_row_height_to_px(row.height);
                        if row.custom_height || (px - DEFAULT_ROW_HEIGHT_PX).abs() > 0.5 {
                            ext.row_heights_px.insert(r, px);
                            ext.max_custom_row_height_idx = ext.max_custom_row_height_idx.max(r);
                        }
                    }
                    if row.hidden {
                        ext.hidden_rows.insert(r);
                    }
                }
                // 导入工作表批注
                for cmt in &ws.comments {
                    if let Some((r, c)) = parse_cell_ref(&cmt.cell_ref)
                        && !cmt.text.trim().is_empty()
                    {
                        ext.comments.insert((r, c), cmt.text.clone());
                    }
                }
                // 导入自动筛选区域
                if let Some(ref af) = ws.auto_filter
                    && let Some(((r0, c0), (r1, c1))) = parse_range_ref(&af.range)
                {
                    ext.auto_filter = Some(AutoFilterState {
                        header_row: r0,
                        start_col: c0,
                        end_col: c1,
                        end_row: r1,
                        column_filters: FxHashMap::default(),
                    });
                }
                // 仅当工作簿样式表存在 >13pt 大字号字体时，按行直接定位前 2000 行检查撑高，
                // 杜绝千万单元格大表走全表 `cells()` 扫描
                if workbook_has_large_font {
                    let mut explicit_custom_rows: rustc_hash::FxHashSet<u32> =
                        rustc_hash::FxHashSet::default();
                    for row in &ws.rows {
                        if row.r <= 2000 && row.custom_height && row.height > 0.0 {
                            explicit_custom_rows.insert(row.r.saturating_sub(1) as u32);
                        }
                    }
                    let mut style_sz_cache: FxHashMap<i32, i32> = FxHashMap::default();
                    let scan_max_r1 = ((ext.used_bounds.0 + 1) as i32).min(2000);
                    let scan_max_c1 = ((ext.used_bounds.1 + 1) as i32).clamp(1, MAX_COLS as i32);
                    for r1 in 1..=scan_max_r1 {
                        for (c1, cell) in ws.sheet_data.cells_in_row_between(r1, 1, scan_max_c1) {
                            let r = (r1 - 1) as u32;
                            let s_idx = cell.get_style();
                            let sz = *style_sz_cache.entry(s_idx).or_insert_with(|| {
                                model
                                    .get_style_for_cell(sheet_idx as u32, r1, c1)
                                    .map(|st| st.font.sz)
                                    .unwrap_or(11)
                            });
                            if sz > 13 {
                                let min_h = if explicit_custom_rows.contains(&r) {
                                    (sz as f32 * 1.18 * 1.28 + 6.0).ceil()
                                } else {
                                    excel_row_height_to_px(sz as f64 * 1.48)
                                };
                                let cur = ext
                                    .row_heights_px
                                    .get(&r)
                                    .copied()
                                    .unwrap_or(DEFAULT_ROW_HEIGHT_PX);
                                if min_h > cur + 1.0 {
                                    ext.row_heights_px.insert(r, min_h);
                                    ext.max_custom_row_height_idx =
                                        ext.max_custom_row_height_idx.max(r);
                                }
                            }
                        }
                    }
                }
            }
            let (merges, max_span) = build_sorted_merge_cache(&model, sheet_idx as u32);
            ext.merged_regions_cache = merges;
            ext.max_merge_row_span = max_span;
            sheet_exts.push(ext);
        }
        Self {
            model,
            large_grid: None,
            sheet_exts,
            initial_active_sheet: 0,
            revision: 1,
        }
    }

    /// 由紧凑列存大表后端构造工作簿状态（零 IronCalc 内存膨胀）。
    fn from_large_grid(lg: LargeGridWorkbook) -> PlumeResult<Self> {
        let model = Model::new_empty("LargeGrid", "en", "UTC", "en").map_err(PlumeError::Formula)?;
        let initial_active_sheet = lg.initial_active_sheet;
        let mut sheet_exts = Vec::with_capacity(lg.sheets.len());
        for sh in &lg.sheets {
            let mut ext = SheetViewExt {
                col_widths_px: sh.col_widths_px.clone(),
                row_heights_px: sh.row_heights_px.clone(),
                auto_filter: sh.auto_filter.clone(),
                show_grid_lines: sh.show_grid_lines,
                used_bounds: sh.used_bounds,
                ..SheetViewExt::default()
            };
            for &c in &sh.hidden_cols {
                ext.hidden_cols.insert(c);
            }
            for &r in &sh.hidden_rows {
                ext.hidden_rows.insert(r);
            }
            ext.max_custom_row_height_idx = ext
                .row_heights_px
                .keys()
                .copied()
                .max()
                .unwrap_or(0);
            let mut merges = sh.merges.clone();
            merges.sort_unstable_by_key(|m| (m.start_row, m.start_col));
            ext.max_merge_row_span = merges
                .iter()
                .map(|m| m.end_row.saturating_sub(m.start_row))
                .max()
                .unwrap_or(0);
            ext.merged_regions_cache = merges;
            sheet_exts.push(ext);
        }
        Ok(Self {
            model,
            large_grid: Some(lg),
            sheet_exts,
            initial_active_sheet,
            revision: 1,
        })
    }

    /// 返回当前是否正在运行紧凑列存大表极速后端。
    #[inline]
    pub fn is_large_grid(&self) -> bool {
        self.large_grid.is_some()
    }

    /// 返回供右侧属性面板展示的引擎说明文本。
    pub fn engine_description(&self) -> String {
        if let Some(ref lg) = self.large_grid {
            lg.engine_description()
        } else {
            format!("IronCalc 0.10 稀疏公式引擎 · {} 个工作表", self.sheet_count())
        }
    }

    /// 装载并合并工作簿辅助资源（初始活跃表、浮动图片/图表与超级表/数据透视表样式区域）。
    fn apply_aux_assets(&mut self, aux: WorkbookAuxAssets) {
        let count = self.sheet_exts.len();
        if count > 0 {
            self.initial_active_sheet = aux.initial_active_sheet.min(count - 1);
        }
        for (idx, drawings) in aux.sheet_drawings.into_iter().enumerate() {
            if let Some(ext) = self.sheet_exts.get_mut(idx) {
                ext.drawings = drawings;
            }
        }
        for (idx, tables) in aux.sheet_tables.into_iter().enumerate() {
            if let Some(ext) = self.sheet_exts.get_mut(idx) {
                ext.tables = tables;
            }
        }
    }

    /// 返回工作簿初始打开时应激活的工作表索引。
    #[inline]
    pub fn initial_active_sheet(&self) -> usize {
        self.initial_active_sheet
    }

    /// 返回指定工作表的浮动图片与图表列表。
    #[inline]
    pub fn sheet_drawings(&self, sheet: usize) -> &[SheetDrawingItem] {
        self.sheet_exts
            .get(sheet)
            .map(|e| e.drawings.as_slice())
            .unwrap_or(&[])
    }

    /// 返回指定工作表的超级表与数据透视表样式区域列表。
    #[inline]
    pub fn sheet_tables(&self, sheet: usize) -> &[SheetTableRegion] {
        self.sheet_exts
            .get(sheet)
            .map(|e| e.tables.as_slice())
            .unwrap_or(&[])
    }

    /// 返回当前工作簿数据修订版本号（供上层 UI 缓存选区统计等派生指标）。
    #[inline]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 通过 `plume-io` 适配层打开 `.xlsx` / `.xls` / `.ods` 文件（超大 `.xlsx` 自动启用零分配并行流式紧凑列存引擎）。
    pub fn open_file(path: &Path) -> PlumeResult<Self> {
        if should_use_large_grid_xlsx(path) {
            let lg = LargeGridWorkbook::open_xlsx(path)?;
            let sheet_count = lg.sheets.len();
            let aux = load_xlsx_aux_tables_only(path, sheet_count);
            let mut state = Self::from_large_grid(lg)?;
            state.apply_aux_assets(aux);
            return Ok(state);
        }
        let model = IronCalcCodec::new().open_file(path)?;
        let aux = load_workbook_aux_from_path(path, &model);
        let mut state = Self::from_model(model);
        state.apply_aux_assets(aux);
        Ok(state)
    }

    /// 通过 `plume-io` 适配层从内存 `.xlsx` 字节流打开工作簿。
    pub fn open_bytes(bytes: &[u8], name: &str) -> PlumeResult<Self> {
        let model = IronCalcCodec::new().open_bytes(bytes, name)?;
        let aux = load_xlsx_aux_from_bytes(bytes, &model);
        let mut state = Self::from_model(model);
        state.apply_aux_assets(aux);
        Ok(state)
    }

    /// 通过 `plume-io` 适配层保存工作簿到 `.xlsx` 文件。
    pub fn save_file(&self, path: &Path) -> PlumeResult<()> {
        if let Some(ref lg) = self.large_grid {
            return lg.save_file(path);
        }
        IronCalcCodec::new().save_file(&self.model, path)
    }

    /// 通过 `plume-io` 适配层将工作簿序列化为 `.xlsx` 字节流。
    pub fn save_bytes(&self) -> PlumeResult<Vec<u8>> {
        if let Some(ref lg) = self.large_grid {
            return lg.save_bytes();
        }
        IronCalcCodec::new().save_bytes(&self.model)
    }

    /// 触发 IronCalc 依赖图重算并刷新条件格式缓存（完整兼容 WPS `EVALUATE` 与 `NUMBERSTRING` 扩展函数）。
    pub fn evaluate(&mut self) {
        if self.large_grid.is_some() {
            self.revision = self.revision.wrapping_add(1);
            return;
        }
        evaluate_model_with_extensions(&mut self.model);
        if self
            .model
            .workbook
            .worksheets
            .iter()
            .any(|ws| !ws.conditional_formatting.is_empty())
        {
            self.model.evaluate_conditional_formatting();
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// 返回指定工作表的网格线默认显示状态（同步自 `.xlsx` `showGridLines`）。
    #[inline]
    pub fn show_grid_lines(&self, sheet: usize) -> bool {
        self.sheet_exts
            .get(sheet)
            .map(|e| e.show_grid_lines)
            .unwrap_or(true)
    }

    /// 刷新指定工作表的排序合并单元格缓存。
    fn refresh_merges_cache(&mut self, sheet: usize) {
        let (merges, max_span) = build_sorted_merge_cache(&self.model, sheet as u32);
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.merged_regions_cache = merges;
            ext.max_merge_row_span = max_span;
        }
    }

    /// 写入单元格用户输入但不立即求值，用于批量装载。
    pub fn set_cell_input_no_eval(
        &mut self,
        sheet: usize,
        row: u32,
        col: u32,
        input: &str,
    ) -> PlumeResult<()> {
        if row >= MAX_ROWS || col >= MAX_COLS {
            return Err(PlumeError::InvalidCoord { row, col });
        }
        if let Some(ref mut lg) = self.large_grid {
            lg.set_cell_input(sheet, row, col, input);
        } else {
            self.model
                .set_user_input(sheet as u32, (row + 1) as i32, (col + 1) as i32, input.to_string())
                .map_err(PlumeError::Formula)?;
        }
        if !input.is_empty()
            && let Some(ext) = self.sheet_exts.get_mut(sheet)
        {
            ext.used_bounds.0 = ext.used_bounds.0.max(row);
            ext.used_bounds.1 = ext.used_bounds.1.max(col);
        }
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }

    /// 写入单元格用户输入并立即驱动依赖图重算（自动同步更新 `EVALUATE` 等扩展公式及下游汇总）。
    pub fn set_cell_input(
        &mut self,
        sheet: usize,
        row: u32,
        col: u32,
        input: &str,
    ) -> PlumeResult<()> {
        self.set_cell_input_no_eval(sheet, row, col, input)?;
        self.evaluate();
        Ok(())
    }

    /// 获取单元格原始编辑内容（公式单元格带前导 `=`）。
    pub fn get_cell_input(&self, sheet: usize, row: u32, col: u32) -> String {
        if let Some(ref lg) = self.large_grid {
            return lg.get_cell_input(sheet, row, col);
        }
        let r1 = (row + 1) as i32;
        let c1 = (col + 1) as i32;
        if let Ok(Some(formula)) = self.model.get_cell_formula(sheet as u32, r1, c1) {
            return formula;
        }
        self.model
            .get_localized_cell_content(sheet as u32, r1, c1)
            .unwrap_or_default()
    }

    /// 获取单元格求值后的原始数值（非数值返回 `None`）。
    pub fn get_cell_number(&self, sheet: usize, row: u32, col: u32) -> Option<f64> {
        if let Some(ref lg) = self.large_grid {
            return lg.get_cell_number(sheet, row, col);
        }
        match self
            .model
            .get_cell_value_by_index(sheet as u32, (row + 1) as i32, (col + 1) as i32)
        {
            Ok(IcCellValue::Number(n)) => Some(n),
            _ => None,
        }
    }

    /// 评估指定单元格上的条件格式修饰结果（数据条、三色阶、高亮规则）。
    pub fn eval_cf_for_cell(&self, sheet: usize, row: u32, col: u32, display_text: &str) -> CellCfDecoration {
        let Some(ext) = self.sheet_exts.get(sheet) else {
            return CellCfDecoration::default();
        };
        if ext.cf_rules.is_empty() {
            return CellCfDecoration::default();
        }

        let mut deco = CellCfDecoration::default();
        let num_val = self.get_cell_number(sheet, row, col);

        for rule in &ext.cf_rules {
            if !rule.range().contains(row, col) {
                continue;
            }
            match rule {
                ConditionalFormatRule::DataBar { range, color } => {
                    if let Some(v) = num_val {
                        let (min_v, max_v) = self.range_numeric_bounds(sheet, *range);
                        let span = (max_v - min_v.min(0.0)).max(1e-9);
                        let ratio = ((v - min_v.min(0.0)) / span).clamp(0.04, 1.0) as f32;
                        deco.data_bar = Some((ratio, *color));
                    }
                }
                ConditionalFormatRule::ColorScale {
                    range,
                    min_color,
                    mid_color,
                    max_color,
                } => {
                    if let Some(v) = num_val {
                        let (min_v, max_v) = self.range_numeric_bounds(sheet, *range);
                        let ratio = if (max_v - min_v).abs() < 1e-9 {
                            0.5
                        } else {
                            ((v - min_v) / (max_v - min_v)) as f32
                        };
                        deco.fill_color = Some(eval_three_color_scale(
                            *min_color, *mid_color, *max_color, ratio,
                        ));
                    }
                }
                ConditionalFormatRule::HighlightGreaterThan {
                    threshold,
                    fill,
                    text,
                    ..
                } => {
                    if let Some(v) = num_val
                        && v > *threshold
                    {
                        deco.fill_color = Some(*fill);
                        deco.text_color = Some(*text);
                    }
                }
                ConditionalFormatRule::HighlightLessThan {
                    threshold,
                    fill,
                    text,
                    ..
                } => {
                    if let Some(v) = num_val
                        && v < *threshold
                    {
                        deco.fill_color = Some(*fill);
                        deco.text_color = Some(*text);
                    }
                }
                ConditionalFormatRule::HighlightTextContains {
                    keyword,
                    fill,
                    text,
                    ..
                } => {
                    if !keyword.is_empty()
                        && display_text
                            .to_lowercase()
                            .contains(&keyword.to_lowercase())
                    {
                        deco.fill_color = Some(*fill);
                        deco.text_color = Some(*text);
                    }
                }
            }
        }
        deco
    }

    /// 统计区域内数值的最小与最大值（供条件格式数据条与色阶归一化）。
    fn range_numeric_bounds(&self, sheet: usize, range: CellRange) -> (f64, f64) {
        let (tl, br) = range.normalized();
        let max_r = br.row.min(tl.row.saturating_add(2000));
        let max_c = br.col.min(tl.col.saturating_add(64));
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        for r in tl.row..=max_r {
            for c in tl.col..=max_c {
                if let Some(v) = self.get_cell_number(sheet, r, c) {
                    if v < min_v {
                        min_v = v;
                    }
                    if v > max_v {
                        max_v = v;
                    }
                }
            }
        }
        if !min_v.is_finite() || !max_v.is_finite() {
            (0.0, 1.0)
        } else {
            (min_v, max_v)
        }
    }

    /// 添加条件格式规则。
    pub fn add_cf_rule(&mut self, sheet: usize, rule: ConditionalFormatRule) {
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.cf_rules.push(rule);
        }
    }

    /// 清除与指定区域相交的条件格式规则。
    pub fn clear_cf_rules_in_range(&mut self, sheet: usize, range: CellRange) {
        let (tl, br) = range.normalized();
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.cf_rules.retain(|rule| {
                let (rtl, rbr) = rule.range().normalized();
                rbr.row < tl.row || rtl.row > br.row || rbr.col < tl.col || rtl.col > br.col
            });
        }
    }

    /// 获取用于 GPU 网格画布绘制的单元格完整渲染信息（按可见视口按需查询，完整融合 IronCalc 条件格式、数据条与四周边框）。
    pub fn get_cell_render_data(&self, sheet: usize, row: u32, col: u32) -> CellRenderData {
        let mut style_cache = FxHashMap::default();
        self.get_cell_render_data_cached(sheet, row, col, &mut style_cache)
    }

    /// 带帧级 `style_index -> CellStyle` 缓存的高性能单元格渲染查询，显著减少百万行大表每帧数百次重复样式转换分配。
    pub fn get_cell_render_data_cached(
        &self,
        sheet: usize,
        row: u32,
        col: u32,
        style_cache: &mut FxHashMap<i32, CellStyle>,
    ) -> CellRenderData {
        if let Some(ref lg) = self.large_grid {
            let mut rd = lg.get_cell_render_data(sheet, row, col);
            let has_local_cf = self
                .sheet_exts
                .get(sheet)
                .is_some_and(|e| !e.cf_rules.is_empty());
            if has_local_cf {
                let cf = self.eval_cf_for_cell(sheet, row, col, &rd.text);
                if cf.text_color.is_some() {
                    rd.text_color = cf.text_color;
                }
                if cf.fill_color.is_some() {
                    rd.fill_color = cf.fill_color;
                }
                if cf.data_bar.is_some() {
                    rd.data_bar = cf.data_bar;
                }
            }
            let tables_slice = self.sheet_tables(sheet);
            if !tables_slice.is_empty()
                && let Some(tbl) = tables_slice.iter().find(|t| t.contains(row, col))
            {
                apply_table_region_fallback(&mut rd, tbl, row);
            }
            return rd;
        }
        let r1 = (row + 1) as i32;
        let c1 = (col + 1) as i32;
        let s_idx = sheet as u32;

        let ws_opt = self.model.workbook.worksheet(s_idx).ok();
        let cell_opt = ws_opt.and_then(|ws| ws.cell(r1, c1));
        let has_ic_cf = ws_opt.is_some_and(|ws| !ws.conditional_formatting.is_empty());
        let has_local_cf = self
            .sheet_exts
            .get(sheet)
            .is_some_and(|e| !e.cf_rules.is_empty());
        let tables_slice = self.sheet_tables(sheet);
        let matched_table = if tables_slice.is_empty() {
            None
        } else {
            tables_slice.iter().find(|t| t.contains(row, col))
        };

        // 快速路径：无 IronCalc 条件格式且无本地条件格式时，按 `style_index` 复用帧级样式缓存
        if !has_ic_cf && !has_local_cf {
            let style_idx = match &cell_opt {
                Some(cell) => cell.get_style(),
                None => ws_opt.map(|ws| ws.get_style(r1, c1)).unwrap_or(0),
            };
            if cell_opt.is_none() && style_idx == 0 && matched_table.is_none() {
                return CellRenderData::default();
            }
            let style = style_cache.entry(style_idx).or_insert_with(|| {
                let ic_style = self
                    .model
                    .get_style_for_cell(s_idx, r1, c1)
                    .unwrap_or_default();
                ic_style_to_plume(&ic_style, &self.model.workbook.theme)
            });
            if cell_opt.is_none()
                && style.fill_color.is_none()
                && style.borders.is_empty()
                && matched_table.is_none()
            {
                return CellRenderData::default();
            }
            let (formatted, is_numeric, is_error, has_formula) = if let Some(cell) = cell_opt {
                let formatted = self
                    .model
                    .get_formatted_cell(s_idx, r1, c1)
                    .unwrap_or(ironcalc::base::FormattedCell {
                        text: String::new(),
                        color: None,
                    });
                let cell_type = cell.get_type();
                let has_formula = cell.has_formula();
                let is_numeric =
                    matches!(cell_type, IcCellType::Number) && !formatted.text.is_empty();
                let is_error = matches!(cell_type, IcCellType::ErrorValue);
                (formatted, is_numeric, is_error, has_formula)
            } else {
                (
                    ironcalc::base::FormattedCell {
                        text: String::new(),
                        color: None,
                    },
                    false,
                    false,
                    false,
                )
            };
            let text_color = formatted
                .color
                .as_deref()
                .and_then(ColorRgb::from_hex)
                .or(style.text_color);
            let mut rd = CellRenderData {
                text: formatted.text,
                is_numeric,
                is_error,
                has_formula,
                font_family: style.font_family.clone(),
                font_size_pt: style.font_size_pt(),
                bold: style.bold,
                italic: style.italic,
                underline: style.underline,
                strikethrough: style.strikethrough,
                text_color,
                fill_color: style.fill_color,
                data_bar: None,
                h_align: style.h_align,
                v_align: style.v_align,
                wrap_text: style.wrap_text,
                borders: style.borders,
            };
            if let Some(tbl) = matched_table {
                apply_table_region_fallback(&mut rd, tbl, row);
            }
            return rd;
        }

        let ext_style = self.model.get_extended_style_for_cell(s_idx, r1, c1).ok();

        // 空单元格若也无任何条件格式数据条、填充底色、边框与局部 CF 规则，走零分配快速返回
        if cell_opt.is_none() {
            let has_ext_visual = ext_style.as_ref().is_some_and(|es| {
                es.data_bar.is_some()
                    || !es.style.fill.color.to_rgb(&self.model.workbook.theme).is_empty()
                    || es.style.border.top.is_some()
                    || es.style.border.right.is_some()
                    || es.style.border.bottom.is_some()
                    || es.style.border.left.is_some()
            });
            if !has_ext_visual && !has_local_cf && matched_table.is_none() {
                return CellRenderData::default();
            }
        }

        let (formatted, is_numeric, is_error, has_formula) = if let Some(cell) = cell_opt {
            let formatted = self
                .model
                .get_formatted_cell(s_idx, r1, c1)
                .unwrap_or(ironcalc::base::FormattedCell {
                    text: String::new(),
                    color: None,
                });
            let cell_type = cell.get_type();
            let has_formula = cell.has_formula();
            let is_numeric = matches!(cell_type, IcCellType::Number) && !formatted.text.is_empty();
            let is_error = matches!(cell_type, IcCellType::ErrorValue);
            (formatted, is_numeric, is_error, has_formula)
        } else {
            (
                ironcalc::base::FormattedCell {
                    text: String::new(),
                    color: None,
                },
                false,
                false,
                false,
            )
        };

        let (ic_style, ic_data_bar) = match ext_style {
            Some(es) => {
                let db = es.data_bar.and_then(|bar| {
                    let ratio = bar.value as f32;
                    if ratio <= 0.001 {
                        return None;
                    }
                    let color_hex = bar.positive_color.to_rgb(&self.model.workbook.theme);
                    let color = ColorRgb::from_hex(&color_hex)
                        .unwrap_or_else(|| ColorRgb::from_u32_rgb(0x63C384));
                    Some((ratio.clamp(0.03, 1.0), color))
                });
                (es.style, db)
            }
            None => (
                self.model
                    .get_style_for_cell(s_idx, r1, c1)
                    .unwrap_or_default(),
                None,
            ),
        };
        let style = ic_style_to_plume(&ic_style, &self.model.workbook.theme);
        let cf = self.eval_cf_for_cell(sheet, row, col, &formatted.text);

        let text_color = cf
            .text_color
            .or_else(|| formatted.color.as_deref().and_then(ColorRgb::from_hex))
            .or(style.text_color);
        let fill_color = cf.fill_color.or(style.fill_color);
        let data_bar = cf.data_bar.or(ic_data_bar);

        let font_size_pt = style.font_size_pt();
        let mut rd = CellRenderData {
            text: formatted.text,
            is_numeric,
            is_error,
            has_formula,
            font_family: style.font_family,
            font_size_pt,
            bold: style.bold,
            italic: style.italic,
            underline: style.underline,
            strikethrough: style.strikethrough,
            text_color,
            fill_color,
            data_bar,
            h_align: style.h_align,
            v_align: style.v_align,
            wrap_text: style.wrap_text,
            borders: style.borders,
        };
        if let Some(tbl) = matched_table {
            apply_table_region_fallback(&mut rd, tbl, row);
        }
        rd
    }

    /// 读取单元格格式化后的显示文本。
    pub fn get_display_text(&self, sheet: usize, row: u32, col: u32) -> String {
        if let Some(ref lg) = self.large_grid {
            return lg.get_display_text(sheet, row, col);
        }
        self.model
            .get_formatted_cell_value(sheet as u32, (row + 1) as i32, (col + 1) as i32)
            .unwrap_or_default()
    }

    /// 读取单元格的内部样式结构。
    pub fn get_cell_style(&self, sheet: usize, row: u32, col: u32) -> CellStyle {
        if let Some(ref lg) = self.large_grid {
            return lg.cell_style(sheet, row, col);
        }
        let ic_style = self
            .model
            .get_style_for_cell(sheet as u32, (row + 1) as i32, (col + 1) as i32)
            .unwrap_or_default();
        ic_style_to_plume(&ic_style, &self.model.workbook.theme)
    }

    /// 设置单元格样式并同步到 IronCalc 样式表。
    pub fn set_cell_style(
        &mut self,
        sheet: usize,
        row: u32,
        col: u32,
        style: &CellStyle,
    ) -> PlumeResult<()> {
        if let Some(ref mut lg) = self.large_grid {
            lg.set_cell_style(sheet, row, col, style);
            return Ok(());
        }
        let mut ic_style = self
            .model
            .get_style_for_cell(sheet as u32, (row + 1) as i32, (col + 1) as i32)
            .unwrap_or_default();
        apply_plume_style_to_ic(style, &mut ic_style);
        self.model
            .set_cell_style(sheet as u32, (row + 1) as i32, (col + 1) as i32, &ic_style)
            .map_err(PlumeError::Formula)
    }

    // ==================== 合并单元格 ====================

    /// 获取工作表全部合并单元格区域（直接读取排序缓存，避免每帧重复向 IronCalc 全量分配）。
    pub fn merged_regions(&self, sheet: usize) -> Vec<MergedRegion> {
        self.sheet_exts
            .get(sheet)
            .map(|e| e.merged_regions_cache.clone())
            .unwrap_or_default()
    }

    /// 按视口行列闭区间执行 $O(\log N)$ 裁剪查询相交的合并单元格（50,000 合并格下保持 120 FPS）。
    pub fn merged_regions_in_viewport(
        &self,
        sheet: usize,
        min_row: u32,
        max_row: u32,
        min_col: u32,
        max_col: u32,
    ) -> Vec<MergedRegion> {
        let Some(ext) = self.sheet_exts.get(sheet) else {
            return Vec::new();
        };
        let cache = &ext.merged_regions_cache;
        if cache.is_empty() {
            return Vec::new();
        }
        let lower_row = min_row.saturating_sub(ext.max_merge_row_span);
        let start_idx = cache.partition_point(|m| m.start_row < lower_row);
        let end_idx = cache.partition_point(|m| m.start_row <= max_row);
        cache[start_idx..end_idx]
            .iter()
            .copied()
            .filter(|m| m.end_row >= min_row && m.end_col >= min_col && m.start_col <= max_col)
            .collect()
    }

    /// 查找覆盖指定单元格的合并区域（基于排序缓存二分裁剪，若未合并则返回 `None`）。
    pub fn find_merge_containing(&self, sheet: usize, row: u32, col: u32) -> Option<MergedRegion> {
        let ext = self.sheet_exts.get(sheet)?;
        let cache = &ext.merged_regions_cache;
        if cache.is_empty() {
            return None;
        }
        let lower_row = row.saturating_sub(ext.max_merge_row_span);
        let start_idx = cache.partition_point(|m| m.start_row < lower_row);
        let end_idx = cache.partition_point(|m| m.start_row <= row);
        cache[start_idx..end_idx]
            .iter()
            .copied()
            .find(|m| m.contains(row, col))
    }

    /// 对选区执行合并居中（若选区内存在多个非空单元格，自动保留左上角首个非空内容以兼容 Excel/WPS 行为）。
    pub fn merge_cells_center(&mut self, sheet: usize, range: CellRange) -> PlumeResult<()> {
        let (tl, br) = range.normalized();
        if tl == br {
            return Ok(());
        }
        // IronCalc 的 merge_cells 要求区域内至多一个非空格：保留首个非空格，清空其余格
        let mut kept: Option<(u32, u32)> = None;
        for r in tl.row..=br.row {
            for c in tl.col..=br.col {
                if !self.get_cell_input(sheet, r, c).is_empty() {
                    if kept.is_none() {
                        kept = Some((r, c));
                    } else {
                        let _ = self.set_cell_input_no_eval(sheet, r, c, "");
                    }
                }
            }
        }
        let area = IcArea {
            sheet: sheet as u32,
            row: (tl.row + 1) as i32,
            column: (tl.col + 1) as i32,
            width: (br.col - tl.col + 1) as i32,
            height: (br.row - tl.row + 1) as i32,
        };
        self.model
            .merge_cells_center(&area)
            .map_err(PlumeError::Document)?;
        self.refresh_merges_cache(sheet);
        self.evaluate();
        Ok(())
    }

    /// 取消与选区相交的全部合并单元格。
    pub fn unmerge_cells(&mut self, sheet: usize, range: CellRange) -> PlumeResult<()> {
        let (tl, br) = range.normalized();
        let area = IcArea {
            sheet: sheet as u32,
            row: (tl.row + 1) as i32,
            column: (tl.col + 1) as i32,
            width: (br.col - tl.col + 1) as i32,
            height: (br.row - tl.row + 1) as i32,
        };
        self.model
            .unmerge_cells(&area)
            .map_err(PlumeError::Document)?;
        self.refresh_merges_cache(sheet);
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }

    // ==================== 自动筛选（RoaringBitmap） ====================

    /// 查询工作表当前的自动筛选配置。
    pub fn auto_filter(&self, sheet: usize) -> Option<&AutoFilterState> {
        self.sheet_exts.get(sheet).and_then(|e| e.auto_filter.as_ref())
    }

    /// 在指定表头行与列范围启用或关闭自动筛选。
    pub fn toggle_auto_filter(
        &mut self,
        sheet: usize,
        header_row: u32,
        start_col: u32,
        end_col: u32,
    ) -> bool {
        let already_on = self
            .sheet_exts
            .get(sheet)
            .and_then(|e| e.auto_filter.as_ref())
            .is_some();
        if already_on {
            if let Some(ext) = self.sheet_exts.get_mut(sheet) {
                ext.auto_filter = None;
                ext.filtered_rows.clear();
            }
            self.revision = self.revision.wrapping_add(1);
            return false;
        }

        // 自动探测连续数据区末行
        let end_row = self.detect_data_end_row(sheet, header_row, start_col, end_col);
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.auto_filter = Some(AutoFilterState {
                header_row,
                start_col,
                end_col,
                end_row,
                column_filters: FxHashMap::default(),
            });
            ext.filtered_rows.clear();
        }
        true
    }

    /// 为自动筛选的某一列设置包含关键字过滤条件（`None` 或空串表示清除该列筛选），即时刷新 `RoaringBitmap`。
    pub fn set_column_filter(&mut self, sheet: usize, col: u32, keyword: Option<String>) {
        if let Some(ext) = self.sheet_exts.get_mut(sheet)
            && let Some(af) = ext.auto_filter.as_mut()
        {
            match keyword.filter(|s| !s.trim().is_empty()) {
                Some(k) => {
                    af.column_filters.insert(col, k);
                }
                None => {
                    af.column_filters.remove(&col);
                }
            }
        }
        self.recompute_filtered_rows(sheet);
    }

    /// 清除所有列的自动筛选条件（保留表头筛选箭头）。
    pub fn clear_all_filters(&mut self, sheet: usize) {
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            if let Some(af) = ext.auto_filter.as_mut() {
                af.column_filters.clear();
            }
            ext.filtered_rows.clear();
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// 收集自动筛选区域内某列的去重显示值（用于筛选下拉列表）。
    pub fn distinct_column_values(&self, sheet: usize, col: u32) -> Vec<String> {
        let Some(af) = self.auto_filter(sheet) else {
            return Vec::new();
        };
        let mut seen = Vec::new();
        for r in (af.header_row + 1)..=af.end_row {
            let txt = self.get_display_text(sheet, r, col);
            if !txt.is_empty() && !seen.contains(&txt) {
                seen.push(txt);
            }
        }
        seen
    }

    /// 重新计算 `filtered_rows` `RoaringBitmap` 位图。
    fn recompute_filtered_rows(&mut self, sheet: usize) {
        let Some(af) = self.auto_filter(sheet).cloned() else {
            return;
        };
        let mut hidden = RoaringBitmap::new();
        if !af.column_filters.is_empty() {
            for r in (af.header_row + 1)..=af.end_row {
                let mut matched = true;
                for (&col, kw) in &af.column_filters {
                    let cell_txt = self.get_display_text(sheet, r, col);
                    if !cell_txt.to_lowercase().contains(&kw.to_lowercase()) {
                        matched = false;
                        break;
                    }
                }
                if !matched {
                    hidden.insert(r);
                }
            }
        }
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.filtered_rows = hidden;
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// 探测指定表头下方连续非空数据区域的末行索引（遇到整行皆空即停止，符合 Excel/WPS 连续表区域规则）。
    pub fn detect_data_end_row(
        &self,
        sheet: usize,
        header_row: u32,
        start_col: u32,
        end_col: u32,
    ) -> u32 {
        let mut last = header_row;
        let max_scan = (header_row + 5000).min(MAX_ROWS - 1);
        for r in (header_row + 1)..=max_scan {
            let has_any = (start_col..=end_col)
                .any(|c| !self.get_cell_input(sheet, r, c).is_empty());
            if has_any {
                last = r;
            } else {
                break;
            }
        }
        last
    }

    // ==================== 多列排序与智能填充 ====================

    /// 对指定区域按多列关键字进行排序，返回排序前后单元格快照用于原子撤销。
    pub fn compute_sorted_rows(
        &self,
        sheet: usize,
        range: CellRange,
        keys: &[SortKey],
    ) -> Vec<(u32, u32, String, CellStyle, String, CellStyle)> {
        let (tl, br) = range.normalized();
        if tl.row >= br.row || keys.is_empty() {
            return Vec::new();
        }
        let max_r = br.row.min(tl.row.saturating_add(5000));
        let max_c = br.col.min(tl.col.saturating_add(128));

        // 读取每行原始输入、样式与用于比较的求值键
        let mut row_entries: Vec<(u32, Vec<(u32, String, CellStyle)>)> = Vec::new();
        for r in tl.row..=max_r {
            let mut cols = Vec::with_capacity((max_c - tl.col + 1) as usize);
            for c in tl.col..=max_c {
                let input = self.get_cell_input(sheet, r, c);
                let style = self.get_cell_style(sheet, r, c);
                cols.push((c, input, style));
            }
            row_entries.push((r, cols));
        }

        // 预先提取每行在各排序列上的比较值
        let mut sort_keys_cache: FxHashMap<(u32, u32), (Option<f64>, String)> = FxHashMap::default();
        for r in tl.row..=max_r {
            for k in keys {
                let num = self.get_cell_number(sheet, r, k.col);
                let txt = self.get_display_text(sheet, r, k.col);
                sort_keys_cache.insert((r, k.col), (num, txt));
            }
        }

        let mut sorted_order: Vec<usize> = (0..row_entries.len()).collect();
        sorted_order.sort_by(|&ai, &bi| {
            let ra = row_entries[ai].0;
            let rb = row_entries[bi].0;
            for key in keys {
                let (na, ta) = sort_keys_cache
                    .get(&(ra, key.col))
                    .cloned()
                    .unwrap_or((None, String::new()));
                let (nb, tb) = sort_keys_cache
                    .get(&(rb, key.col))
                    .cloned()
                    .unwrap_or((None, String::new()));

                let a_empty = na.is_none() && ta.is_empty();
                let b_empty = nb.is_none() && tb.is_empty();
                let ord = match (a_empty, b_empty) {
                    (true, true) => Ordering::Equal,
                    (true, false) => Ordering::Greater, // 空白单元格始终排末尾
                    (false, true) => Ordering::Less,
                    (false, false) => {
                        let base = match (na, nb) {
                            (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
                            (Some(_), None) => Ordering::Less,
                            (None, Some(_)) => Ordering::Greater,
                            (None, None) => ta.cmp(&tb),
                        };
                        if key.ascending { base } else { base.reverse() }
                    }
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            Ordering::Equal
        });

        let mut diff = Vec::new();
        for (dst_offset, &src_idx) in sorted_order.iter().enumerate() {
            let dst_row = tl.row + dst_offset as u32;
            let old_cols = &row_entries[dst_offset].1;
            let new_cols = &row_entries[src_idx].1;
            for ((col, old_in, old_st), (_, new_in, new_st)) in old_cols.iter().zip(new_cols.iter())
            {
                if old_in != new_in || old_st != new_st {
                    diff.push((
                        dst_row,
                        *col,
                        old_in.clone(),
                        old_st.clone(),
                        new_in.clone(),
                        new_st.clone(),
                    ));
                }
            }
        }
        diff
    }

    /// 计算智能填充柄从源区域 `source` 拖拽扩展到目标区域 `target` 产生的新单元格列表。
    /// 支持：
    /// 1. IronCalc 公式相对/绝对引用自动改写（`extend_to`，如 `=E3/$E$8` -> `=E4/$E$8`）；
    /// 2. 等差数值序列外推（如 `1, 2 -> 3, 4, 5`）；
    /// 3. 中文星期与字母数字后缀智能递增（如 `周一 -> 周二`、`Q1 -> Q2`、`第1周 -> 第2周`）。
    pub fn compute_smart_fill(
        &self,
        sheet: usize,
        source: CellRange,
        target: CellRange,
    ) -> Vec<(u32, u32, String, CellStyle, String, CellStyle)> {
        let (stl, sbr) = source.normalized();
        let (ttl, tbr) = target.normalized();
        let mut changes = Vec::new();

        let src_rows = sbr.row - stl.row + 1;
        let src_cols = sbr.col - stl.col + 1;

        // 优先判断纵向填充（向下扩展）
        if tbr.row > sbr.row {
            for col in stl.col..=sbr.col {
                let series_inputs: Vec<String> = (stl.row..=sbr.row)
                    .map(|r| self.get_cell_input(sheet, r, col))
                    .collect();
                let series_nums: Vec<Option<f64>> = (stl.row..=sbr.row)
                    .map(|r| self.get_cell_number(sheet, r, col))
                    .collect();

                for dst_row in (sbr.row + 1)..=tbr.row {
                    let step_idx = (dst_row - stl.row) as usize;
                    let src_offset = step_idx % (src_rows as usize);
                    let src_row = stl.row + src_offset as u32;
                    let src_input = &series_inputs[src_offset];
                    let src_style = self.get_cell_style(sheet, src_row, col);

                    let new_input = self.extrapolate_cell(
                        sheet,
                        src_row,
                        col,
                        dst_row,
                        col,
                        src_input,
                        &series_inputs,
                        &series_nums,
                        step_idx,
                    );
                    let old_input = self.get_cell_input(sheet, dst_row, col);
                    let old_style = self.get_cell_style(sheet, dst_row, col);
                    if old_input != new_input || old_style != src_style {
                        changes.push((dst_row, col, old_input, old_style, new_input, src_style));
                    }
                }
            }
        } else if tbr.col > sbr.col {
            // 横向填充（向右扩展）
            for row in stl.row..=sbr.row {
                let series_inputs: Vec<String> = (stl.col..=sbr.col)
                    .map(|c| self.get_cell_input(sheet, row, c))
                    .collect();
                let series_nums: Vec<Option<f64>> = (stl.col..=sbr.col)
                    .map(|c| self.get_cell_number(sheet, row, c))
                    .collect();

                for dst_col in (sbr.col + 1)..=tbr.col {
                    let step_idx = (dst_col - stl.col) as usize;
                    let src_offset = step_idx % (src_cols as usize);
                    let src_col = stl.col + src_offset as u32;
                    let src_input = &series_inputs[src_offset];
                    let src_style = self.get_cell_style(sheet, row, src_col);

                    let new_input = self.extrapolate_cell(
                        sheet,
                        row,
                        src_col,
                        row,
                        dst_col,
                        src_input,
                        &series_inputs,
                        &series_nums,
                        step_idx,
                    );
                    let old_input = self.get_cell_input(sheet, row, dst_col);
                    let old_style = self.get_cell_style(sheet, row, dst_col);
                    if old_input != new_input || old_style != src_style {
                        changes.push((row, dst_col, old_input, old_style, new_input, src_style));
                    }
                }
            }
        } else {
            let _ = ttl;
        }

        changes
    }

    #[allow(clippy::too_many_arguments)]
    fn extrapolate_cell(
        &self,
        sheet: usize,
        src_row: u32,
        src_col: u32,
        dst_row: u32,
        dst_col: u32,
        src_input: &str,
        series_inputs: &[String],
        series_nums: &[Option<f64>],
        step_idx: usize,
    ) -> String {
        // 1. 公式单元格：调用 IronCalc extend_to 自动改写相对/绝对引用
        if src_input.trim_start().starts_with('=') {
            if let Ok(rewritten) = self.model.extend_to(
                sheet as u32,
                (src_row + 1) as i32,
                (src_col + 1) as i32,
                (dst_row + 1) as i32,
                (dst_col + 1) as i32,
            ) {
                if !rewritten.is_empty() {
                    return rewritten;
                }
            }
            return src_input.to_string();
        }

        // 2. 多格纯数值等差序列外推（例如 [10, 20] -> 30, 40）
        if series_nums.len() >= 2 && series_nums.iter().all(|v| v.is_some()) {
            let first = series_nums[0].unwrap();
            let step = series_nums[1].unwrap() - first;
            let val = first + step * (step_idx as f64);
            if (val - val.round()).abs() < 1e-9 {
                return format!("{}", val.round() as i64);
            }
            return format!("{val}");
        }

        // 3. 单格中文星期循环或文本数字后缀递增（如 "周一" -> "周二"、"Q1" -> "Q2"、"第1周" -> "第2周"）
        if series_inputs.len() == 1 {
            if let Some(next_wk) = advance_chinese_weekday(src_input, step_idx) {
                return next_wk;
            }
            if let Some(next_pat) = advance_text_number_pattern(src_input, step_idx as i64) {
                return next_pat;
            }
        }

        src_input.to_string()
    }

    // ==================== 工作表管理 ====================

    /// 返回工作表总数。
    pub fn sheet_count(&self) -> usize {
        if let Some(ref lg) = self.large_grid {
            return lg.sheets.len();
        }
        self.model.workbook.worksheets.len()
    }

    /// 返回全部工作表元信息列表。
    pub fn sheets_meta(&self) -> Vec<SheetMetaInfo> {
        if let Some(ref lg) = self.large_grid {
            return lg
                .sheets
                .iter()
                .enumerate()
                .map(|(idx, sh)| SheetMetaInfo {
                    index: idx,
                    name: sh.name.clone(),
                    frozen_rows: sh.frozen_rows,
                    frozen_cols: sh.frozen_cols,
                })
                .collect();
        }
        self.model
            .get_worksheets_properties()
            .into_iter()
            .enumerate()
            .map(|(idx, prop)| SheetMetaInfo {
                index: idx,
                name: prop.name,
                frozen_rows: self.frozen_rows(idx),
                frozen_cols: self.frozen_cols(idx),
            })
            .collect()
    }

    /// 新增空白工作表并返回其 0 起始索引。
    pub fn add_sheet(&mut self) -> usize {
        if let Some(ref mut lg) = self.large_grid {
            let idx = lg.sheets.len();
            lg.sheets
                .push(CompactSheet::new_empty(format!("Sheet{}", idx + 1)));
            self.sheet_exts.push(SheetViewExt::default());
            return idx;
        }
        let (_, idx) = self.model.new_sheet();
        self.sheet_exts.push(SheetViewExt::default());
        idx as usize
    }

    /// 新增指定名称的工作表并返回其索引。
    pub fn add_sheet_named(&mut self, name: &str) -> usize {
        let idx = self.add_sheet();
        let _ = self.rename_sheet(idx, name);
        idx
    }

    /// 重命名指定索引的工作表。
    pub fn rename_sheet(&mut self, sheet: usize, new_name: &str) -> PlumeResult<()> {
        if let Some(ref mut lg) = self.large_grid {
            if let Some(sh) = lg.sheets.get_mut(sheet) {
                sh.name = new_name.to_string();
                return Ok(());
            }
            return Err(PlumeError::Document("工作表索引越界".to_string()));
        }
        self.model
            .rename_sheet_by_index(sheet as u32, new_name)
            .map_err(PlumeError::Document)
    }

    /// 删除指定工作表（至少保留 1 个工作表）。
    pub fn delete_sheet(&mut self, sheet: usize) -> PlumeResult<()> {
        if self.sheet_count() <= 1 {
            return Err(PlumeError::Document("工作簿至少需要保留一个工作表".to_string()));
        }
        if let Some(ref mut lg) = self.large_grid {
            if sheet < lg.sheets.len() {
                lg.sheets.remove(sheet);
            }
        } else {
            self.model
                .delete_sheet(sheet as u32)
                .map_err(PlumeError::Document)?;
        }
        if sheet < self.sheet_exts.len() {
            self.sheet_exts.remove(sheet);
        }
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }

    /// 查询列宽（像素），隐藏列返回 `0.0`。
    #[inline]
    pub fn col_width_px(&self, sheet: usize, col: u32) -> f32 {
        if let Some(ext) = self.sheet_exts.get(sheet) {
            if !ext.is_col_visible(col) {
                return 0.0;
            }
            if let Some(&w) = ext.col_widths_px.get(&col) {
                return w;
            }
        }
        DEFAULT_COL_WIDTH_PX
    }

    /// 设置自定义列宽（像素），直接与 IronCalc 像素接口同步（底层按 `COLUMN_WIDTH_FACTOR = 9.0` 折算为 OOXML 字符宽）。
    pub fn set_col_width_px(&mut self, sheet: usize, col: u32, width_px: f32) {
        let clamped = width_px.clamp(24.0, 600.0);
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.col_widths_px.insert(col, clamped);
        }
        let _ = self
            .model
            .set_column_width(sheet as u32, (col + 1) as i32, clamped as f64);
    }

    /// 双击列分隔线时按列内代表性非空单元格内容自动适配最佳列宽（对十万行大表限幅采样，避免全表扫描卡顿）。
    pub fn auto_fit_col_width(&mut self, sheet: usize, col: u32) -> f32 {
        let merges = self.merged_regions(sheet);
        let (ub_r, _) = self.used_bounds(sheet);
        let mut rows: Vec<u32> = Vec::new();
        let head_limit = ub_r.min(4000);
        if let Some(ref lg) = self.large_grid {
            if let Some(sh) = lg.sheets.get(sheet) {
                for r in 0..=head_limit {
                    if !sh.get_cell(r, col).is_empty() {
                        rows.push(r);
                    }
                }
                if ub_r > head_limit {
                    let tail_start = ub_r.saturating_sub(256).max(head_limit + 1);
                    for r in tail_start..=ub_r {
                        if !sh.get_cell(r, col).is_empty() {
                            rows.push(r);
                        }
                    }
                }
            }
        } else {
            let Ok(ws) = self.model.workbook.worksheet(sheet as u32) else {
                return self.col_width_px(sheet, col);
            };
            let target_c1 = (col + 1) as i32;
            for r in 0..=head_limit {
                if ws.sheet_data.cell((r + 1) as i32, target_c1).is_some() {
                    rows.push(r);
                }
            }
            if ub_r > head_limit {
                let tail_start = ub_r.saturating_sub(256).max(head_limit + 1);
                for r in tail_start..=ub_r {
                    if ws.sheet_data.cell((r + 1) as i32, target_c1).is_some() {
                        rows.push(r);
                    }
                }
            }
        }

        let mut max_w = 56.0f32;
        for r in rows {
            if merges
                .iter()
                .any(|m| m.contains(r, col) && m.end_col > m.start_col)
            {
                continue;
            }
            let data = self.get_cell_render_data(sheet, r, col);
            if data.text.is_empty() {
                continue;
            }
            let font_px = (data.font_size_pt * 1.18).clamp(9.0, 36.0);
            let bold_mult = if data.bold { 1.07 } else { 1.0 };
            let mut text_w = 0.0f32;
            for ch in data.text.chars() {
                text_w += if ch.is_ascii() {
                    font_px * 0.62
                } else {
                    font_px * 1.06
                };
            }
            max_w = max_w.max(text_w * bold_mult + 20.0);
        }

        let fitted = max_w.clamp(48.0, 520.0).round();
        self.set_col_width_px(sheet, col, fitted);
        fitted
    }

    /// 返回当前工作表是否存在自定义列宽配置。
    #[inline]
    pub fn has_custom_col_widths(&self, sheet: usize) -> bool {
        self.sheet_exts
            .get(sheet)
            .is_some_and(|ext| !ext.col_widths_px.is_empty() || !ext.hidden_cols.is_empty())
    }

    /// 返回当前工作表自定义行高所覆盖的最大行号（无自定义行高时返回 `0`，O(1) 缓存查询）。
    #[inline]
    pub fn max_custom_row(&self, sheet: usize) -> u32 {
        self.sheet_exts
            .get(sheet)
            .map(|ext| {
                let m1 = ext.max_custom_row_height_idx;
                let m2 = ext.hidden_rows.max().unwrap_or(0);
                let m3 = ext.filtered_rows.max().unwrap_or(0);
                m1.max(m2).max(m3)
            })
            .unwrap_or(0)
    }

    /// 查询行高（像素），隐藏/被筛选行返回 `0.0`。
    #[inline]
    pub fn row_height_px(&self, sheet: usize, row: u32) -> f32 {
        if let Some(ext) = self.sheet_exts.get(sheet) {
            if !ext.is_row_visible(row) {
                return 0.0;
            }
            if let Some(&h) = ext.row_heights_px.get(&row) {
                return h;
            }
        }
        DEFAULT_ROW_HEIGHT_PX
    }

    /// 设置自定义行高（像素），直接与 IronCalc 像素接口同步（底层按 `ROW_HEIGHT_FACTOR = 1.5625` 折算为 OOXML 磅值）。
    pub fn set_row_height_px(&mut self, sheet: usize, row: u32, height_px: f32) {
        let clamped = height_px.clamp(16.0, 400.0);
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.row_heights_px.insert(row, clamped);
            ext.max_custom_row_height_idx = ext.max_custom_row_height_idx.max(row);
        }
        let _ = self
            .model
            .set_row_height(sheet as u32, (row + 1) as i32, clamped as f64);
    }

    /// 双击行分隔线时按该行最大字号与自动换行行数自动适配最佳行高（直接 O(列数) 定位单行，绝不扫描全表）。
    pub fn auto_fit_row_height(&mut self, sheet: usize, row: u32) -> f32 {
        let Ok(ws) = self.model.workbook.worksheet(sheet as u32) else {
            return self.row_height_px(sheet, row);
        };
        let target_r1 = (row + 1) as i32;
        let cols: Vec<u32> = ws
            .sheet_data
            .columns_in_row(target_r1)
            .into_iter()
            .filter_map(|c1| (c1 > 0).then_some((c1 - 1) as u32))
            .collect();

        let mut max_h = DEFAULT_ROW_HEIGHT_PX;
        for c in cols {
            let data = self.get_cell_render_data(sheet, row, c);
            if data.text.is_empty() {
                continue;
            }
            let font_px = (data.font_size_pt * 1.18).clamp(9.0, 48.0);
            let single_h = (font_px * 1.55 + 6.0).max(DEFAULT_ROW_HEIGHT_PX);
            let lines = if data.wrap_text {
                let col_w = (self.col_width_px(sheet, c) - 12.0).max(24.0);
                let text_w: f32 = data
                    .text
                    .chars()
                    .map(|ch| if ch.is_ascii() { font_px * 0.62 } else { font_px * 1.06 })
                    .sum();
                (text_w / col_w).ceil().max(1.0)
            } else {
                data.text.lines().count().max(1) as f32
            };
            max_h = max_h.max(single_h * lines);
        }

        let fitted = max_h.clamp(22.0, 320.0).round();
        self.set_row_height_px(sheet, row, fitted);
        fitted
    }

    /// 设置指定行的手动隐藏状态（`RoaringBitmap` + IronCalc 双写同步）。
    pub fn set_row_hidden(&mut self, sheet: usize, row: u32, hidden: bool) {
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            if hidden {
                ext.hidden_rows.insert(row);
            } else {
                ext.hidden_rows.remove(row);
            }
        }
        let _ = self
            .model
            .set_row_hidden(sheet as u32, (row + 1) as i32, hidden);
        self.revision = self.revision.wrapping_add(1);
    }

    /// 判断指定行是否可见。
    #[inline]
    pub fn is_row_visible(&self, sheet: usize, row: u32) -> bool {
        self.sheet_exts
            .get(sheet)
            .map(|ext| ext.is_row_visible(row))
            .unwrap_or(true)
    }

    /// 查询冻结行数。
    pub fn frozen_rows(&self, sheet: usize) -> u32 {
        if let Some(ref lg) = self.large_grid {
            return lg.sheets.get(sheet).map(|s| s.frozen_rows).unwrap_or(0);
        }
        self.model
            .get_frozen_rows_count(sheet as u32)
            .unwrap_or(0)
            .max(0) as u32
    }

    /// 查询冻结列数。
    pub fn frozen_cols(&self, sheet: usize) -> u32 {
        if let Some(ref lg) = self.large_grid {
            return lg.sheets.get(sheet).map(|s| s.frozen_cols).unwrap_or(0);
        }
        self.model
            .get_frozen_columns_count(sheet as u32)
            .unwrap_or(0)
            .max(0) as u32
    }

    /// 设置冻结窗格行列数。
    pub fn set_frozen_panes(&mut self, sheet: usize, rows: u32, cols: u32) {
        if let Some(ref mut lg) = self.large_grid {
            if let Some(sh) = lg.sheets.get_mut(sheet) {
                sh.frozen_rows = rows;
                sh.frozen_cols = cols;
            }
            return;
        }
        let _ = self.model.set_frozen_rows(sheet as u32, rows as i32);
        let _ = self.model.set_frozen_columns(sheet as u32, cols as i32);
    }

    // ==================== 行列插删、批注、保护、页面设置与错误/查找扫描 ====================

    /// 在指定行上方插入若干空白行并自动平移下方公式与引用。
    pub fn insert_rows(&mut self, sheet: usize, row: u32, count: u32) -> PlumeResult<()> {
        let n = count.max(1);
        self.model
            .insert_rows(sheet as u32, (row + 1) as i32, n as i32)
            .map_err(PlumeError::Document)?;
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.used_bounds.0 = ext.used_bounds.0.saturating_add(n);
        }
        self.refresh_merges_cache(sheet);
        self.evaluate();
        Ok(())
    }

    /// 删除指定起始行起的若干行并自动重算依赖公式。
    pub fn delete_rows(&mut self, sheet: usize, row: u32, count: u32) -> PlumeResult<()> {
        let n = count.max(1);
        self.model
            .delete_rows(sheet as u32, (row + 1) as i32, n as i32)
            .map_err(PlumeError::Document)?;
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.used_bounds.0 = ext.used_bounds.0.saturating_sub(n);
        }
        self.refresh_merges_cache(sheet);
        self.evaluate();
        Ok(())
    }

    /// 在指定列左侧插入若干空白列并自动平移右侧公式与引用。
    pub fn insert_columns(&mut self, sheet: usize, col: u32, count: u32) -> PlumeResult<()> {
        let n = count.max(1);
        self.model
            .insert_columns(sheet as u32, (col + 1) as i32, n as i32)
            .map_err(PlumeError::Document)?;
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.used_bounds.1 = ext.used_bounds.1.saturating_add(n);
        }
        self.refresh_merges_cache(sheet);
        self.evaluate();
        Ok(())
    }

    /// 删除指定起始列起的若干列并自动重算依赖公式。
    pub fn delete_columns(&mut self, sheet: usize, col: u32, count: u32) -> PlumeResult<()> {
        let n = count.max(1);
        self.model
            .delete_columns(sheet as u32, (col + 1) as i32, n as i32)
            .map_err(PlumeError::Document)?;
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.used_bounds.1 = ext.used_bounds.1.saturating_sub(n);
        }
        self.refresh_merges_cache(sheet);
        self.evaluate();
        Ok(())
    }

    /// 取消当前工作表所有手动隐藏的行并同步至 IronCalc。
    pub fn unhide_all_rows(&mut self, sheet: usize) -> usize {
        let rows: Vec<u32> = self
            .sheet_exts
            .get(sheet)
            .map(|e| e.hidden_rows.iter().collect())
            .unwrap_or_default();
        let count = rows.len();
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.hidden_rows.clear();
        }
        for r in rows {
            let _ = self.model.set_row_hidden(sheet as u32, (r + 1) as i32, false);
        }
        if count > 0 {
            self.revision = self.revision.wrapping_add(1);
        }
        count
    }

    /// 设置或隐藏指定列。
    pub fn set_col_hidden(&mut self, sheet: usize, col: u32, hidden: bool) {
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            if hidden {
                ext.hidden_cols.insert(col);
            } else {
                ext.hidden_cols.remove(col);
            }
        }
        let _ = self
            .model
            .set_column_hidden(sheet as u32, (col + 1) as i32, hidden);
    }

    /// 取消当前工作表所有手动隐藏的列。
    pub fn unhide_all_cols(&mut self, sheet: usize) -> usize {
        let cols: Vec<u32> = self
            .sheet_exts
            .get(sheet)
            .map(|e| e.hidden_cols.iter().collect())
            .unwrap_or_default();
        let count = cols.len();
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.hidden_cols.clear();
        }
        for c in cols {
            let _ = self
                .model
                .set_column_hidden(sheet as u32, (c + 1) as i32, false);
        }
        count
    }

    /// 设置指定单元格批注（传空串等价于删除批注）。
    pub fn set_cell_comment(&mut self, sheet: usize, row: u32, col: u32, text: impl Into<String>) {
        let text = text.into();
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            if text.trim().is_empty() {
                ext.comments.remove(&(row, col));
            } else {
                ext.comments.insert((row, col), text);
            }
        }
    }

    /// 删除指定单元格批注。
    pub fn delete_cell_comment(&mut self, sheet: usize, row: u32, col: u32) -> bool {
        self.sheet_exts
            .get_mut(sheet)
            .and_then(|ext| ext.comments.remove(&(row, col)))
            .is_some()
    }

    /// 查询指定单元格批注文本。
    pub fn cell_comment(&self, sheet: usize, row: u32, col: u32) -> Option<&str> {
        self.sheet_exts
            .get(sheet)
            .and_then(|ext| ext.comments.get(&(row, col)))
            .map(String::as_str)
    }

    /// 返回当前工作表全部批注映射的克隆（供 GPU 画布绘制红色角标与批注便签）。
    pub fn comments_map(&self, sheet: usize) -> FxHashMap<(u32, u32), String> {
        self.sheet_exts
            .get(sheet)
            .map(|ext| ext.comments.clone())
            .unwrap_or_default()
    }

    /// 查询当前工作表是否开启保护模式。
    pub fn is_sheet_protected(&self, sheet: usize) -> bool {
        self.sheet_exts.get(sheet).is_some_and(|ext| ext.protected)
    }

    /// 切换工作表保护状态并返回切换后的状态。
    pub fn toggle_sheet_protected(&mut self, sheet: usize) -> bool {
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.protected = !ext.protected;
            ext.protected
        } else {
            false
        }
    }

    /// 读取当前工作表页面打印配置。
    pub fn page_setup(&self, sheet: usize) -> SheetPageSetup {
        self.sheet_exts
            .get(sheet)
            .map(|e| e.page_setup)
            .unwrap_or_default()
    }

    /// 修改当前工作表页面打印配置。
    pub fn mutate_page_setup(&mut self, sheet: usize, f: impl FnOnce(&mut SheetPageSetup)) {
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            f(&mut ext.page_setup);
        }
    }

    /// 读取打印区域。
    pub fn print_area(&self, sheet: usize) -> Option<CellRange> {
        self.sheet_exts.get(sheet).and_then(|e| e.print_area)
    }

    /// 设置或清除打印区域。
    pub fn set_print_area(&mut self, sheet: usize, area: Option<CellRange>) {
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.print_area = area;
        }
    }

    /// 在指定行上方切换手动水平分页符，返回切换后是否包含该分页符。
    pub fn toggle_page_break_row(&mut self, sheet: usize, row: u32) -> bool {
        let Some(ext) = self.sheet_exts.get_mut(sheet) else {
            return false;
        };
        if let Some(pos) = ext.page_break_rows.iter().position(|&r| r == row) {
            ext.page_break_rows.remove(pos);
            false
        } else {
            ext.page_break_rows.push(row);
            ext.page_break_rows.sort_unstable();
            true
        }
    }

    /// 返回当前工作表手动水平分页符列表。
    pub fn page_break_rows(&self, sheet: usize) -> Vec<u32> {
        self.sheet_exts
            .get(sheet)
            .map(|e| e.page_break_rows.clone())
            .unwrap_or_default()
    }

    /// 扫描工作表中下一个公式错误单元格（如 `#DIV/0!`、`#NAME?`、`#REF!`、`#VALUE!`）。
    pub fn find_next_error_cell(&self, sheet: usize, after: CellCoord) -> Option<CellCoord> {
        let Ok(ws) = self.model.workbook.worksheet(sheet as u32) else {
            return None;
        };
        let mut errs: Vec<CellCoord> = ws
            .sheet_data
            .cells()
            .filter_map(|(r1, c1, cell)| {
                if matches!(cell.get_type(), IcCellType::ErrorValue) && r1 > 0 && c1 > 0 {
                    Some(CellCoord::new((r1 - 1) as u32, (c1 - 1) as u32))
                } else {
                    None
                }
            })
            .collect();
        errs.sort_by_key(|c| (c.row, c.col));
        errs.iter()
            .copied()
            .find(|c| (c.row, c.col) > (after.row, after.col))
            .or_else(|| errs.first().copied())
    }

    /// 全表查找包含指定关键字的所有单元格坐标（按先行后列排序，用于表格 `Ctrl+F` 定位）。
    /// 对百万行大表采用共享字符串预匹配 + 直接匹配 `Cell` 载荷 + 上限截断，避免千万次格式化与字符串分配导致卡死。
    pub fn find_all_matching_cells(
        &self,
        sheet: usize,
        query: &str,
        case_sensitive: bool,
    ) -> Vec<CellCoord> {
        if let Some(ref lg) = self.large_grid {
            return lg.find_all_matching_cells(sheet, query, case_sensitive);
        }
        const MAX_FIND_HITS: usize = 5_000;
        if query.is_empty() {
            return Vec::new();
        }
        let Ok(ws) = self.model.workbook.worksheet(sheet as u32) else {
            return Vec::new();
        };
        let needle = if case_sensitive {
            query.to_string()
        } else {
            query.to_lowercase()
        };
        let matches_str = |s: &str| -> bool {
            if case_sensitive {
                s.contains(&needle)
            } else {
                s.to_lowercase().contains(&needle)
            }
        };

        // 预先对共享字符串表做一次性匹配判定，避免数百万单元格对相同共享字符串重复做 `to_lowercase()`
        let shared_strings = &self.model.workbook.shared_strings;
        let ss_match: Vec<bool> = shared_strings.iter().map(|s| matches_str(s)).collect();
        let true_hit = matches_str("TRUE");
        let false_hit = matches_str("FALSE");
        let needle_has_digit_or_sign = needle
            .bytes()
            .any(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+' | b'e' | b'E' | b','));

        let mut hits = Vec::new();
        for (r1, c1, cell) in ws.sheet_data.cells() {
            if r1 <= 0 || c1 <= 0 {
                continue;
            }
            let r = (r1 - 1) as u32;
            let c = (c1 - 1) as u32;
            let matched = match cell.as_ref() {
                IcCell::EmptyCell { .. } => false,
                IcCell::SharedString { si, .. } => {
                    ss_match.get(*si as usize).copied().unwrap_or(false)
                }
                IcCell::BooleanCell { v, .. } => {
                    if *v {
                        true_hit
                    } else {
                        false_hit
                    }
                }
                IcCell::NumberCell { v, .. } => {
                    if !needle_has_digit_or_sign {
                        false
                    } else {
                        let s = v.to_string();
                        if matches_str(&s) {
                            true
                        } else {
                            let disp = self.get_display_text(sheet, r, c);
                            matches_str(&disp)
                        }
                    }
                }
                IcCell::ErrorCell { .. }
                | IcCell::CellFormula { .. }
                | IcCell::ArrayFormula { .. }
                | IcCell::SpillCell { .. } => {
                    let disp = self.get_display_text(sheet, r, c);
                    if matches_str(&disp) {
                        true
                    } else {
                        let raw = self.get_cell_input(sheet, r, c);
                        matches_str(&raw)
                    }
                }
            };
            if matched {
                hits.push(CellCoord::new(r, c));
                if hits.len() >= MAX_FIND_HITS {
                    break;
                }
            }
        }
        hits
    }

    /// 返回工作表已用数据区域的最大行列索引 `(max_row, max_col)`（O(1) 缓存读取，用于 `Ctrl+A` 全选与滚动条范围动态计算）。
    #[inline]
    pub fn used_bounds(&self, sheet: usize) -> (u32, u32) {
        self.sheet_exts
            .get(sheet)
            .map(|e| e.used_bounds)
            .unwrap_or((0, 0))
    }

    /// 实时统计选中区域的计数、求和与平均值（按选区闭区间直接 O(选区行列) 定点访问，大选区自动 Rayon 并行规约，绝不扫描未选中区域）。
    pub fn selection_stats(&self, sheet: usize, range: CellRange) -> SelectionStats {
        if let Some(ref lg) = self.large_grid {
            return lg.selection_stats(sheet, range, |r| self.is_row_visible(sheet, r));
        }
        let (tl, br) = range.normalized();
        let (ub_r, ub_c) = self.used_bounds(sheet);
        if tl.row > ub_r || tl.col > ub_c {
            return SelectionStats::default();
        }
        let Ok(ws) = self.model.workbook.worksheet(sheet as u32) else {
            return SelectionStats::default();
        };
        let eff_br_row = br.row.min(ub_r);
        let eff_br_col = br.col.min(ub_c);
        let c1_start = (tl.col + 1) as i32;
        let c1_end = (eff_br_col + 1) as i32;
        let shared_strings = &self.model.workbook.shared_strings;

        let eval_row = |r0: u32| -> (usize, usize, f64) {
            if !self.is_row_visible(sheet, r0) {
                return (0, 0, 0.0);
            }
            let r1 = (r0 + 1) as i32;
            // 纯数值连续行零拷贝切片快路径
            if let Some(nums) = ws.sheet_data.numbers_in_row_between(r1, c1_start, c1_end) {
                let n = nums.len();
                let s: f64 = nums.iter().copied().sum();
                return (n, n, s);
            }
            let mut count = 0usize;
            let mut numeric_count = 0usize;
            let mut sum = 0.0f64;
            for (_, cell) in ws.sheet_data.cells_in_row_between(r1, c1_start, c1_end) {
                match cell.as_ref() {
                    IcCell::NumberCell { v, .. } => {
                        count += 1;
                        numeric_count += 1;
                        sum += *v;
                    }
                    IcCell::BooleanCell { .. } => {
                        count += 1;
                    }
                    IcCell::SharedString { si, .. } => {
                        if shared_strings
                            .get(*si as usize)
                            .is_some_and(|s| !s.is_empty())
                        {
                            count += 1;
                        }
                    }
                    IcCell::CellFormula { v, .. } | IcCell::ArrayFormula { v, .. } => match v {
                        IcFormulaValue::Number(n) => {
                            count += 1;
                            numeric_count += 1;
                            sum += *n;
                        }
                        IcFormulaValue::Text(s) if !s.is_empty() => {
                            count += 1;
                        }
                        IcFormulaValue::Boolean(_) => {
                            count += 1;
                        }
                        _ => {}
                    },
                    IcCell::SpillCell { v, .. } => match v {
                        IcSpillValue::Number(n) => {
                            count += 1;
                            numeric_count += 1;
                            sum += *n;
                        }
                        IcSpillValue::Text(s) if !s.is_empty() => {
                            count += 1;
                        }
                        IcSpillValue::Boolean(_) => {
                            count += 1;
                        }
                        _ => {}
                    },
                    IcCell::EmptyCell { .. } | IcCell::ErrorCell { .. } => {}
                }
            }
            (count, numeric_count, sum)
        };

        let row_span = eff_br_row - tl.row + 1;
        let (count, numeric_count, sum) = if row_span >= 2048 {
            (tl.row..=eff_br_row)
                .into_par_iter()
                .map(eval_row)
                .reduce(
                    || (0usize, 0usize, 0.0f64),
                    |a, b| (a.0 + b.0, a.1 + b.1, a.2 + b.2),
                )
        } else {
            let mut count = 0usize;
            let mut numeric_count = 0usize;
            let mut sum = 0.0f64;
            for r0 in tl.row..=eff_br_row {
                let (c, nc, s) = eval_row(r0);
                count += c;
                numeric_count += nc;
                sum += s;
            }
            (count, numeric_count, sum)
        };

        SelectionStats {
            count,
            numeric_count,
            sum,
            average: (numeric_count > 0).then_some(sum / numeric_count as f64),
        }
    }

    /// 智能推导当前活动单元格上方或左侧连续数值区域，生成 `=SUM(...)` / `=AVERAGE(...)` / `=COUNT(...)` / `=MAX(...)` / `=MIN(...)` 等汇总公式。
    pub fn suggest_auto_func_formula(&self, sheet: usize, target: CellCoord, func_name: &str) -> String {
        let fname = func_name.trim().to_ascii_uppercase();
        if target.row > 0 {
            let mut r = target.row - 1;
            let mut end_row = None;
            let mut start_row = None;
            loop {
                let is_num = self.get_cell_number(sheet, r, target.col).is_some();
                if is_num {
                    if end_row.is_none() {
                        end_row = Some(r);
                    }
                    start_row = Some(r);
                } else {
                    break;
                }
                if r == 0 {
                    break;
                }
                r -= 1;
            }
            if let (Some(sr), Some(er)) = (start_row, end_row) {
                return format!(
                    "={fname}({})",
                    format_range_ref(sr, target.col, er, target.col)
                );
            }
        }

        if target.col > 0 {
            let mut c = target.col - 1;
            let mut end_col = None;
            let mut start_col = None;
            loop {
                let is_num = self.get_cell_number(sheet, target.row, c).is_some();
                if is_num {
                    if end_col.is_none() {
                        end_col = Some(c);
                    }
                    start_col = Some(c);
                } else {
                    break;
                }
                if c == 0 {
                    break;
                }
                c -= 1;
            }
            if let (Some(sc), Some(ec)) = (start_col, end_col) {
                return format!(
                    "={fname}({})",
                    format_range_ref(target.row, sc, target.row, ec)
                );
            }
        }

        format!("={fname}()")
    }

    /// 智能推导当前活动单元格上方或左侧连续数值区域，生成 `=SUM(...)` 公式。
    pub fn suggest_auto_sum_formula(&self, sheet: usize, target: CellCoord) -> String {
        self.suggest_auto_func_formula(sheet, target, "SUM")
    }

    /// 将选区内容导出为制表符分隔（TSV）纯文本。
    pub fn export_range_tsv(&self, sheet: usize, range: CellRange) -> String {
        let (tl, br) = range.normalized();
        let max_rows = (br.row - tl.row + 1).min(10_000);
        let max_cols = (br.col - tl.col + 1).min(256);
        let mut lines = Vec::with_capacity(max_rows as usize);
        for r in tl.row..(tl.row + max_rows) {
            if !self.is_row_visible(sheet, r) {
                continue;
            }
            let mut cols = Vec::with_capacity(max_cols as usize);
            for c in tl.col..(tl.col + max_cols) {
                cols.push(self.get_display_text(sheet, r, c));
            }
            lines.push(cols.join("\t"));
        }
        lines.join("\r\n")
    }

    /// 将选区内容导出为带基础样式的 HTML 表格片段（用于 Windows `CF_HTML` 系统剪贴板互通）。
    pub fn export_range_html(&self, sheet: usize, range: CellRange) -> String {
        let (tl, br) = range.normalized();
        let max_rows = (br.row - tl.row + 1).min(2000);
        let max_cols = (br.col - tl.col + 1).min(128);
        let mut html = String::from("<table border=\"1\" cellspacing=\"0\" cellpadding=\"4\" style=\"border-collapse:collapse;font-family:SimSun;font-size:11pt;\">");
        for r in tl.row..(tl.row + max_rows) {
            if !self.is_row_visible(sheet, r) {
                continue;
            }
            html.push_str("<tr>");
            for c in tl.col..(tl.col + max_cols) {
                let data = self.get_cell_render_data(sheet, r, c);
                let mut css = String::new();
                if data.bold {
                    css.push_str("font-weight:bold;");
                }
                if data.italic {
                    css.push_str("font-style:italic;");
                }
                if let Some(bg) = data.fill_color {
                    css.push_str(&format!("background:{};", bg.to_hex_rgb()));
                }
                if let Some(fg) = data.text_color {
                    css.push_str(&format!("color:{};", fg.to_hex_rgb()));
                }
                let escaped = escape_html(&data.text);
                if css.is_empty() {
                    html.push_str(&format!("<td>{escaped}</td>"));
                } else {
                    html.push_str(&format!("<td style=\"{css}\">{escaped}</td>"));
                }
            }
            html.push_str("</tr>");
        }
        html.push_str("</table>");
        html
    }
}

/// HTML 文本转义。
fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

/// 中文星期循环递增（支持 `周一..周日` 与 `星期一..星期日`）。
fn advance_chinese_weekday(text: &str, delta: usize) -> Option<String> {
    const ZHOU: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
    const XINGQI: [&str; 7] = ["星期一", "星期二", "星期三", "星期四", "星期五", "星期六", "星期日"];
    let trimmed = text.trim();
    if let Some(pos) = ZHOU.iter().position(|&w| w == trimmed) {
        return Some(ZHOU[(pos + delta) % 7].to_string());
    }
    if let Some(pos) = XINGQI.iter().position(|&w| w == trimmed) {
        return Some(XINGQI[(pos + delta) % 7].to_string());
    }
    None
}

/// 文本中嵌入的数字递增（如 `Q1 -> Q2`、`第1季度 -> 第2季度`、`项目01 -> 项目02`）。
fn advance_text_number_pattern(text: &str, delta: i64) -> Option<String> {
    let bytes = text.as_bytes();
    // 从末尾向前查找最后一段连续 ASCII 数字
    let mut end = bytes.len();
    while end > 0 && !bytes[end - 1].is_ascii_digit() {
        end -= 1;
    }
    if end == 0 {
        return None;
    }
    let mut start = end;
    while start > 0 && bytes[start - 1].is_ascii_digit() {
        start -= 1;
    }
    // 纯数字不走文本模式递增，保留默认单格复制行为
    if start == 0 && end == bytes.len() {
        return None;
    }
    let digits = &text[start..end];
    let width = digits.len();
    let base: i64 = digits.parse().ok()?;
    let next = (base + delta).max(0);
    let formatted = if digits.starts_with('0') && width > 1 {
        format!("{next:0width$}")
    } else {
        next.to_string()
    };
    Some(format!("{}{}{}", &text[..start], formatted, &text[end..]))
}

/// 将 IronCalc 单元格样式转换为内部 [`CellStyle`]。
fn ic_style_to_plume(ic: &IcStyle, theme: &ironcalc::base::types::Theme) -> CellStyle {
    let text_color = {
        let hex = ic.font.color.to_rgb(theme);
        if hex.is_empty() {
            None
        } else {
            ColorRgb::from_hex(&hex)
        }
    };
    let fill_color = {
        let hex = ic.fill.color.to_rgb(theme);
        if hex.is_empty() {
            None
        } else {
            ColorRgb::from_hex(&hex)
        }
    };
    let (h_align, v_align, wrap_text) = if let Some(ref al) = ic.alignment {
        let h = match al.horizontal {
            IcHAlign::Left => HorizontalAlign::Left,
            IcHAlign::Center | IcHAlign::CenterContinuous => HorizontalAlign::Center,
            IcHAlign::Right => HorizontalAlign::Right,
            IcHAlign::Justify | IcHAlign::Distributed => HorizontalAlign::Justify,
            _ => HorizontalAlign::General,
        };
        let v = match al.vertical {
            IcVAlign::Top => VerticalAlign::Top,
            IcVAlign::Bottom => VerticalAlign::Bottom,
            _ => VerticalAlign::Middle,
        };
        (h, v, al.wrap_text)
    } else {
        (HorizontalAlign::General, VerticalAlign::Middle, false)
    };

    let font_family = if ic.font.name.is_empty() || ic.font.name == "Inter" {
        "SimSun".to_string()
    } else {
        ic.font.name.clone()
    };
    let font_size_tenth_pt = if ic.font.sz <= 0 || (ic.font.sz == 12 && ic.font.name == "Inter") {
        110
    } else {
        (ic.font.sz as u16) * 10
    };
    let num_fmt = if ic.num_fmt.is_empty() || ic.num_fmt.eq_ignore_ascii_case("general") {
        None
    } else {
        Some(ic.num_fmt.clone())
    };

    let borders = Borders {
        top: ic_border_item_to_edge(ic.border.top.as_ref(), theme),
        right: ic_border_item_to_edge(ic.border.right.as_ref(), theme),
        bottom: ic_border_item_to_edge(ic.border.bottom.as_ref(), theme),
        left: ic_border_item_to_edge(ic.border.left.as_ref(), theme),
    };

    CellStyle {
        font_family,
        font_size_tenth_pt,
        bold: ic.font.b,
        italic: ic.font.i,
        underline: ic.font.u,
        strikethrough: ic.font.strike,
        text_color,
        fill_color,
        h_align,
        v_align,
        wrap_text,
        borders,
        number_format: num_fmt,
    }
}

/// 从 IronCalc 工作表的 `<dimension>` 或稀疏行索引快速计算初始 `(max_row, max_col)`，避免大表全量遍历千万单元格。
fn compute_initial_used_bounds(ws: &ironcalc::base::types::Worksheet) -> (u32, u32) {
    let dim_trimmed = ws.dimension.trim();
    if let Some((_, (r1, c1))) = parse_range_ref(dim_trimmed)
        && (r1 > 0 || c1 > 0)
    {
        return (r1, c1);
    }
    if let Some((r, c)) = parse_cell_ref(dim_trimmed)
        && (r > 0 || c > 0)
    {
        return (r, c);
    }
    if ws.sheet_data.is_empty() {
        return (0, 0);
    }
    let rows = ws.sheet_data.rows();
    let max_r = rows.last().copied().unwrap_or(1).saturating_sub(1) as u32;
    let mut max_c = 0u32;
    if rows.len() <= 4096 {
        for r1 in rows {
            if let Some(&c1) = ws.sheet_data.columns_in_row(r1).last()
                && c1 > 0
            {
                max_c = max_c.max((c1 - 1) as u32);
            }
        }
    } else {
        // 缺失 <dimension> 的超大规模工作表：采样首尾与均匀步长行，控制在 1ms 内完成
        let step = (rows.len() / 256).max(1);
        for (i, &r1) in rows.iter().enumerate() {
            if i < 256 || i + 256 >= rows.len() || i % step == 0 {
                if let Some(&c1) = ws.sheet_data.columns_in_row(r1).last()
                    && c1 > 0
                {
                    max_c = max_c.max((c1 - 1) as u32);
                }
            }
        }
    }
    (max_r, max_c)
}

/// 从 IronCalc 构造按 `(start_row, start_col)` 排序的合并区域缓存与最大跨行数。
fn build_sorted_merge_cache(model: &Model<'static>, sheet_idx: u32) -> (Vec<MergedRegion>, u32) {
    let mut merges: Vec<MergedRegion> = model
        .get_merged_cells(sheet_idx)
        .map(|list| {
            list.iter()
                .map(|m| MergedRegion {
                    start_row: (m.row - 1).max(0) as u32,
                    start_col: (m.column - 1).max(0) as u32,
                    end_row: (m.row + m.height - 2).max(0) as u32,
                    end_col: (m.column + m.width - 2).max(0) as u32,
                })
                .collect()
        })
        .unwrap_or_default();
    merges.sort_unstable_by_key(|m| (m.start_row, m.start_col));
    let max_span = merges
        .iter()
        .map(|m| m.end_row.saturating_sub(m.start_row))
        .max()
        .unwrap_or(0);
    (merges, max_span)
}

/// 将 IronCalc 单侧边框项转换为内部 [`BorderEdge`]。
fn ic_border_item_to_edge(
    item: Option<&IcBorderItem>,
    theme: &ironcalc::base::types::Theme,
) -> BorderEdge {
    let Some(item) = item else {
        return BorderEdge::default();
    };
    let style = match item.style {
        IcBorderStyle::Thin => BorderLineStyle::Thin,
        IcBorderStyle::Medium => BorderLineStyle::Medium,
        IcBorderStyle::Thick => BorderLineStyle::Thick,
        IcBorderStyle::Double => BorderLineStyle::Double,
        IcBorderStyle::Dotted => BorderLineStyle::Dotted,
        IcBorderStyle::MediumDashed
        | IcBorderStyle::MediumDashDot
        | IcBorderStyle::MediumDashDotDot
        | IcBorderStyle::SlantDashDot => BorderLineStyle::Dashed,
    };
    let hex = item.color.to_rgb(theme);
    let color = if hex.is_empty() {
        None
    } else {
        ColorRgb::from_hex(&hex)
    };
    BorderEdge { style, color }
}

/// 将内部 [`BorderEdge`] 转换回 IronCalc 单侧边框项。
fn edge_to_ic_border_item(edge: BorderEdge) -> Option<IcBorderItem> {
    let style = match edge.style {
        BorderLineStyle::None => return None,
        BorderLineStyle::Thin => IcBorderStyle::Thin,
        BorderLineStyle::Medium => IcBorderStyle::Medium,
        BorderLineStyle::Thick => IcBorderStyle::Thick,
        BorderLineStyle::Dashed => IcBorderStyle::MediumDashed,
        BorderLineStyle::Dotted => IcBorderStyle::Dotted,
        BorderLineStyle::Double => IcBorderStyle::Double,
    };
    let color = match edge.color {
        Some(c) => IcColor::Rgb(c.to_hex_rgb()),
        None => IcColor::None,
    };
    Some(IcBorderItem { style, color })
}

/// 将内部 [`CellStyle`] 写回 IronCalc 样式对象。
fn apply_plume_style_to_ic(style: &CellStyle, ic: &mut IcStyle) {
    ic.font.name = style.font_family.clone();
    ic.font.sz = (style.font_size_tenth_pt / 10).max(6) as i32;
    ic.font.b = style.bold;
    ic.font.i = style.italic;
    ic.font.u = style.underline;
    ic.font.strike = style.strikethrough;
    ic.font.color = match style.text_color {
        Some(c) => IcColor::Rgb(c.to_hex_rgb()),
        None => IcColor::None,
    };
    ic.fill.color = match style.fill_color {
        Some(c) => IcColor::Rgb(c.to_hex_rgb()),
        None => IcColor::None,
    };
    ic.border = IcBorder {
        diagonal_up: ic.border.diagonal_up,
        diagonal_down: ic.border.diagonal_down,
        diagonal: ic.border.diagonal.clone(),
        top: edge_to_ic_border_item(style.borders.top),
        right: edge_to_ic_border_item(style.borders.right),
        bottom: edge_to_ic_border_item(style.borders.bottom),
        left: edge_to_ic_border_item(style.borders.left),
    };
    ic.alignment = Some(IcAlignment {
        horizontal: match style.h_align {
            HorizontalAlign::General => IcHAlign::General,
            HorizontalAlign::Left => IcHAlign::Left,
            HorizontalAlign::Center => IcHAlign::Center,
            HorizontalAlign::Right => IcHAlign::Right,
            HorizontalAlign::Justify => IcHAlign::Justify,
        },
        vertical: match style.v_align {
            VerticalAlign::Top => IcVAlign::Top,
            VerticalAlign::Middle => IcVAlign::Center,
            VerticalAlign::Bottom => IcVAlign::Bottom,
        },
        wrap_text: style.wrap_text,
    });
    ic.num_fmt = style
        .number_format
        .clone()
        .unwrap_or_else(|| "general".to_string());
}

/// Excel OOXML 字符列宽到逻辑像素的换算系数（与 `ironcalc_base::constants::COLUMN_WIDTH_FACTOR` 一致）。
const EXCEL_COL_WIDTH_PX_FACTOR: f64 = 9.0;

/// Excel OOXML 磅值行高到逻辑像素的换算系数（与 `ironcalc_base::constants::ROW_HEIGHT_FACTOR` 一致）。
const EXCEL_ROW_HEIGHT_PX_FACTOR: f64 = 1.5625;

/// 将 OOXML `<col width="..."/>`（Excel 字符宽）精确换算为画布逻辑像素宽度。
#[inline]
fn excel_col_width_to_px(width: f64) -> f32 {
    if width <= 0.0 {
        DEFAULT_COL_WIDTH_PX
    } else {
        (width * EXCEL_COL_WIDTH_PX_FACTOR).clamp(12.0, 1200.0) as f32
    }
}

/// 将 OOXML `<row ht="..."/>`（Excel 磅值）精确换算为画布逻辑像素高度。
#[inline]
fn excel_row_height_to_px(height: f64) -> f32 {
    if height <= 0.0 {
        DEFAULT_ROW_HEIGHT_PX
    } else {
        (height * EXCEL_ROW_HEIGHT_PX_FACTOR).clamp(16.0, 600.0) as f32
    }
}

/// 为落入 Excel 超级表（`Table`）或数据透视表（`PivotTable`）区域内的单元格叠加主题兜底样式（不覆盖单元格已有显式底色或边框）。
fn apply_table_region_fallback(rd: &mut CellRenderData, tbl: &SheetTableRegion, row: u32) {
    let thin_edge = BorderEdge {
        style: BorderLineStyle::Thin,
        color: Some(tbl.border_color),
    };
    let is_header = tbl.header_rows > 0 && row < tbl.start_row.saturating_add(tbl.header_rows);
    let is_totals = tbl.has_totals_row && row == tbl.end_row && row > tbl.start_row;

    if is_header {
        if rd.fill_color.is_none() {
            rd.fill_color = Some(tbl.header_fill);
            let dark_header = (tbl.header_fill.r as u32 * 299
                + tbl.header_fill.g as u32 * 587
                + tbl.header_fill.b as u32 * 114)
                < 130_000;
            let is_default_dark_text = rd
                .text_color
                .is_none_or(|c| c.r < 64 && c.g < 64 && c.b < 64);
            if rd.text_color.is_none() || (dark_header && is_default_dark_text) {
                rd.text_color = Some(tbl.header_text);
            }
        }
        rd.bold = true;
        if rd.borders.top.style == BorderLineStyle::None {
            rd.borders.top = thin_edge;
        }
        if rd.borders.bottom.style == BorderLineStyle::None {
            rd.borders.bottom = thin_edge;
        }
    } else if is_totals {
        if tbl.is_pivot && rd.fill_color.is_none() {
            rd.fill_color = Some(tbl.header_fill);
        }
        rd.bold = true;
        if rd.borders.top.style == BorderLineStyle::None {
            rd.borders.top = thin_edge;
        }
        if rd.borders.bottom.style == BorderLineStyle::None {
            rd.borders.bottom = BorderEdge {
                style: BorderLineStyle::Double,
                color: Some(tbl.border_color),
            };
        }
    } else {
        let data_idx = row.saturating_sub(tbl.start_row.saturating_add(tbl.header_rows));
        if tbl.show_row_stripes && data_idx % 2 == 0 && rd.fill_color.is_none() {
            rd.fill_color = Some(tbl.stripe_fill);
        }
        if !tbl.is_pivot && rd.borders.bottom.style == BorderLineStyle::None {
            rd.borders.bottom = BorderEdge {
                style: BorderLineStyle::Thin,
                color: Some(tbl.border_color),
            };
        }
    }
}
