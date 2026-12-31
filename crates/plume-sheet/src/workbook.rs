//! 基于 `ironcalc` 引擎的工作簿核心状态与稀疏视图缓存（列宽、行高、`RoaringBitmap` 隐藏位图）。

use std::fmt;
use std::path::Path;

use ironcalc::base::cell::CellValue as IcCellValue;
use ironcalc::base::types::{
    Alignment as IcAlignment, CellType as IcCellType, Color as IcColor,
    HorizontalAlignment as IcHAlign, Style as IcStyle, VerticalAlignment as IcVAlign,
};
use ironcalc::base::{DEFAULT_COLUMN_WIDTH, DEFAULT_ROW_HEIGHT, Model};
use plume_core::{
    CellStyle, ColorRgb, HorizontalAlign, PlumeError, PlumeResult, VerticalAlign,
};
use plume_io::{IronCalcCodec, SpreadsheetCodec, format_range_ref};
use rayon::prelude::*;
use roaring::RoaringBitmap;
use rustc_hash::FxHashMap;

use crate::types::{
    CellCoord, CellRange, CellRenderData, DEFAULT_COL_WIDTH_PX, DEFAULT_ROW_HEIGHT_PX, MAX_COLS,
    MAX_ROWS, SelectionStats, SheetMetaInfo,
};

/// 单个工作表的外层轻量化视图状态（稀疏列宽/行高缓存 + `RoaringBitmap` 隐藏/筛选行位图）。
#[derive(Debug, Clone, Default)]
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
    /// IronCalc 计算模型（内部采用稀疏行列存储，不分配全量二维数组）。
    model: Model<'static>,
    /// 与各工作表一一对应的轻量 UI 视图扩展状态。
    sheet_exts: Vec<SheetViewExt>,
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

    /// 创建内置演示工作簿（包含双工作表、中文财务数据、样式及实时 IronCalc 公式）。
    pub fn new_welcome_sample() -> PlumeResult<Self> {
        let mut state = Self::new_blank("2026季度销售汇总")?;
        let _ = state.rename_sheet(0, "销售汇总");

        // 设置列宽以优雅展示中文表头与金额
        let widths = [
            (0, 118.0),
            (1, 128.0),
            (2, 92.0),
            (3, 98.0),
            (4, 118.0),
            (5, 96.0),
            (6, 108.0),
        ];
        for (c, w) in widths {
            state.set_col_width_px(0, c, w);
        }
        state.set_row_height_px(0, 0, 30.0);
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

        // 样式美化
        let title_style = CellStyle {
            font_family: "Microsoft YaHei".to_string(),
            font_size_tenth_pt: 130,
            bold: true,
            text_color: Some(ColorRgb::EXCEL_GREEN),
            ..CellStyle::default()
        };
        state.set_cell_style(0, 0, 0, &title_style)?;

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

        // 添加第二个工作表，方便验证多工作表切换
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

    /// 从已加载的 IronCalc 模型构造工作簿状态并同步视图扩展信息。
    fn from_model(model: Model<'static>) -> Self {
        let count = model.workbook.worksheets.len().max(1);
        let mut sheet_exts = Vec::with_capacity(count);
        for sheet_idx in 0..count {
            let mut ext = SheetViewExt::default();
            if let Ok(ws) = model.workbook.worksheet(sheet_idx as u32) {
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
                    if row.custom_height {
                        let px = excel_row_height_to_px(row.height);
                        ext.row_heights_px.insert(r, px);
                    }
                    if row.hidden {
                        ext.hidden_rows.insert(r);
                    }
                }
            }
            sheet_exts.push(ext);
        }
        Self { model, sheet_exts }
    }

    /// 通过 `plume-io` 适配层打开 `.xlsx` / `.xls` / `.ods` 文件。
    pub fn open_file(path: &Path) -> PlumeResult<Self> {
        let model = IronCalcCodec::new().open_file(path)?;
        Ok(Self::from_model(model))
    }

    /// 通过 `plume-io` 适配层从内存 `.xlsx` 字节流打开工作簿。
    pub fn open_bytes(bytes: &[u8], name: &str) -> PlumeResult<Self> {
        let model = IronCalcCodec::new().open_bytes(bytes, name)?;
        Ok(Self::from_model(model))
    }

    /// 通过 `plume-io` 适配层保存工作簿到 `.xlsx` 文件。
    pub fn save_file(&self, path: &Path) -> PlumeResult<()> {
        IronCalcCodec::new().save_file(&self.model, path)
    }

    /// 通过 `plume-io` 适配层将工作簿序列化为 `.xlsx` 字节流。
    pub fn save_bytes(&self) -> PlumeResult<Vec<u8>> {
        IronCalcCodec::new().save_bytes(&self.model)
    }

    /// 触发 IronCalc 依赖图全量/增量求值。
    pub fn evaluate(&mut self) {
        self.model.evaluate();
    }

    /// 写入单元格用户输入（文本、数字或以 `=` 开头的公式）但不立即求值，用于批量装载。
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
        self.model
            .set_user_input(sheet as u32, (row + 1) as i32, (col + 1) as i32, input.to_string())
            .map_err(PlumeError::Formula)
    }

    /// 写入单元格用户输入并立即驱动 IronCalc 重新计算所有依赖公式。
    pub fn set_cell_input(
        &mut self,
        sheet: usize,
        row: u32,
        col: u32,
        input: &str,
    ) -> PlumeResult<()> {
        self.set_cell_input_no_eval(sheet, row, col, input)?;
        self.model.evaluate();
        Ok(())
    }

    /// 获取单元格原始编辑内容（供公式栏与双击编辑框使用；公式单元格带前导 `=`）。
    pub fn get_cell_input(&self, sheet: usize, row: u32, col: u32) -> String {
        let r1 = (row + 1) as i32;
        let c1 = (col + 1) as i32;
        if let Ok(Some(formula)) = self.model.get_cell_formula(sheet as u32, r1, c1) {
            return formula;
        }
        self.model
            .get_localized_cell_content(sheet as u32, r1, c1)
            .unwrap_or_default()
    }

    /// 获取用于 GPU 网格画布绘制的单元格完整渲染信息（按可见视口按需查询）。
    pub fn get_cell_render_data(&self, sheet: usize, row: u32, col: u32) -> CellRenderData {
        let r1 = (row + 1) as i32;
        let c1 = (col + 1) as i32;
        let s_idx = sheet as u32;

        // 快速路径：检查单元格是否存在，绝大多数空单元格直接返回默认轻量视图
        let cell_opt = self
            .model
            .workbook
            .worksheet(s_idx)
            .ok()
            .and_then(|ws| ws.cell(r1, c1));

        let Some(cell) = cell_opt else {
            return CellRenderData::default();
        };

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

        let ic_style = self
            .model
            .get_style_for_cell(s_idx, r1, c1)
            .unwrap_or_default();
        let style = ic_style_to_plume(&ic_style, &self.model.workbook.theme);
        let text_color = formatted
            .color
            .as_deref()
            .and_then(ColorRgb::from_hex)
            .or(style.text_color);

        let font_size_pt = style.font_size_pt();
        CellRenderData {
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
            fill_color: style.fill_color,
            h_align: style.h_align,
            v_align: style.v_align,
            wrap_text: style.wrap_text,
        }
    }

    /// 读取单元格格式化后的显示文本。
    pub fn get_display_text(&self, sheet: usize, row: u32, col: u32) -> String {
        self.model
            .get_formatted_cell_value(sheet as u32, (row + 1) as i32, (col + 1) as i32)
            .unwrap_or_default()
    }

    /// 读取单元格的内部样式结构。
    pub fn get_cell_style(&self, sheet: usize, row: u32, col: u32) -> CellStyle {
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
        let mut ic_style = self
            .model
            .get_style_for_cell(sheet as u32, (row + 1) as i32, (col + 1) as i32)
            .unwrap_or_default();
        apply_plume_style_to_ic(style, &mut ic_style);
        self.model
            .set_cell_style(sheet as u32, (row + 1) as i32, (col + 1) as i32, &ic_style)
            .map_err(PlumeError::Formula)
    }

    /// 返回工作表总数。
    pub fn sheet_count(&self) -> usize {
        self.model.workbook.worksheets.len()
    }

    /// 返回全部工作表元信息列表。
    pub fn sheets_meta(&self) -> Vec<SheetMetaInfo> {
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
        self.model
            .rename_sheet_by_index(sheet as u32, new_name)
            .map_err(PlumeError::Document)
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

    /// 设置自定义列宽（像素），同步至稀疏缓存与 IronCalc 工作表。
    pub fn set_col_width_px(&mut self, sheet: usize, col: u32, width_px: f32) {
        let clamped = width_px.clamp(24.0, 600.0);
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.col_widths_px.insert(col, clamped);
        }
        let excel_w = px_to_excel_col_width(clamped);
        let _ = self
            .model
            .set_column_width(sheet as u32, (col + 1) as i32, excel_w);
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

    /// 设置自定义行高（像素），同步至稀疏缓存与 IronCalc 工作表。
    pub fn set_row_height_px(&mut self, sheet: usize, row: u32, height_px: f32) {
        let clamped = height_px.clamp(16.0, 400.0);
        if let Some(ext) = self.sheet_exts.get_mut(sheet) {
            ext.row_heights_px.insert(row, clamped);
        }
        let excel_h = px_to_excel_row_height(clamped);
        let _ = self
            .model
            .set_row_height(sheet as u32, (row + 1) as i32, excel_h);
    }

    /// 设置指定行的隐藏状态（`RoaringBitmap` + IronCalc 双写同步）。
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
        self.model
            .get_frozen_rows_count(sheet as u32)
            .unwrap_or(0)
            .max(0) as u32
    }

    /// 查询冻结列数。
    pub fn frozen_cols(&self, sheet: usize) -> u32 {
        self.model
            .get_frozen_columns_count(sheet as u32)
            .unwrap_or(0)
            .max(0) as u32
    }

    /// 设置冻结窗格行列数。
    pub fn set_frozen_panes(&mut self, sheet: usize, rows: u32, cols: u32) {
        let _ = self.model.set_frozen_rows(sheet as u32, rows as i32);
        let _ = self.model.set_frozen_columns(sheet as u32, cols as i32);
    }

    /// 实时统计选中区域的计数、求和与平均值（针对大选区采用稀疏迭代，避免 O(N^2) 扫描）。
    pub fn selection_stats(&self, sheet: usize, range: CellRange) -> SelectionStats {
        let (tl, br) = range.normalized();
        let Ok(ws) = self.model.workbook.worksheet(sheet as u32) else {
            return SelectionStats::default();
        };

        let coords: Vec<(i32, i32)> = ws
            .sheet_data
            .cells()
            .filter_map(|(r1, c1, _)| {
                let r0 = (r1 - 1) as u32;
                let c0 = (c1 - 1) as u32;
                if r0 >= tl.row
                    && r0 <= br.row
                    && c0 >= tl.col
                    && c0 <= br.col
                    && self.is_row_visible(sheet, r0)
                {
                    Some((r1, c1))
                } else {
                    None
                }
            })
            .collect();

        // 选区单元格超过 4096 个时自动启用 Rayon 并行规约统计
        let (count, numeric_count, sum) = if coords.len() >= 4096 {
            coords
                .par_iter()
                .map(|&(r1, c1)| match self.model.get_cell_value_by_index(sheet as u32, r1, c1) {
                    Ok(IcCellValue::Number(n)) => (1usize, 1usize, n),
                    Ok(IcCellValue::String(s)) if !s.is_empty() => (1, 0, 0.0),
                    Ok(IcCellValue::Boolean(_)) => (1, 0, 0.0),
                    _ => (0, 0, 0.0),
                })
                .reduce(
                    || (0usize, 0usize, 0.0f64),
                    |a, b| (a.0 + b.0, a.1 + b.1, a.2 + b.2),
                )
        } else {
            let mut count = 0usize;
            let mut numeric_count = 0usize;
            let mut sum = 0.0f64;
            for (r1, c1) in coords {
                if let Ok(val) = self.model.get_cell_value_by_index(sheet as u32, r1, c1) {
                    match val {
                        IcCellValue::None => {}
                        IcCellValue::Number(n) => {
                            count += 1;
                            numeric_count += 1;
                            sum += n;
                        }
                        IcCellValue::String(s) if !s.is_empty() => {
                            count += 1;
                        }
                        IcCellValue::Boolean(_) => {
                            count += 1;
                        }
                        _ => {}
                    }
                }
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

    /// 智能推导当前活动单元格上方或左侧连续数值区域，生成 `=SUM(...)` 公式。
    pub fn suggest_auto_sum_formula(&self, sheet: usize, target: CellCoord) -> String {
        // 优先向上探测连续数值区域
        if target.row > 0 {
            let mut r = target.row - 1;
            let mut end_row = None;
            let mut start_row = None;
            loop {
                let is_num = matches!(
                    self.model
                        .get_cell_value_by_index(sheet as u32, (r + 1) as i32, (target.col + 1) as i32),
                    Ok(IcCellValue::Number(_))
                );
                if is_num {
                    if end_row.is_none() {
                        end_row = Some(r);
                    }
                    start_row = Some(r);
                } else if end_row.is_some() {
                    break;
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
                    "=SUM({})",
                    format_range_ref(sr, target.col, er, target.col)
                );
            }
        }

        // 其次向左探测连续数值区域
        if target.col > 0 {
            let mut c = target.col - 1;
            let mut end_col = None;
            let mut start_col = None;
            loop {
                let is_num = matches!(
                    self.model
                        .get_cell_value_by_index(sheet as u32, (target.row + 1) as i32, (c + 1) as i32),
                    Ok(IcCellValue::Number(_))
                );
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
                    "=SUM({})",
                    format_range_ref(target.row, sc, target.row, ec)
                );
            }
        }

        "=SUM()".to_string()
    }

    /// 将选区内容导出为制表符分隔（TSV）纯文本，便于与 Windows 系统剪贴板互通。
    pub fn export_range_tsv(&self, sheet: usize, range: CellRange) -> String {
        let (tl, br) = range.normalized();
        let max_rows = (br.row - tl.row + 1).min(10_000);
        let max_cols = (br.col - tl.col + 1).min(256);
        let mut lines = Vec::with_capacity(max_rows as usize);
        for r in tl.row..(tl.row + max_rows) {
            let mut cols = Vec::with_capacity(max_cols as usize);
            for c in tl.col..(tl.col + max_cols) {
                cols.push(self.get_display_text(sheet, r, c));
            }
            lines.push(cols.join("\t"));
        }
        lines.join("\r\n")
    }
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
    let font_size_tenth_pt = if ic.font.sz <= 0 || ic.font.sz == 12 && ic.font.name == "Inter" {
        110
    } else {
        (ic.font.sz as u16) * 10
    };
    let num_fmt = if ic.num_fmt.is_empty() || ic.num_fmt.eq_ignore_ascii_case("general") {
        None
    } else {
        Some(ic.num_fmt.clone())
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
        borders: plume_core::Borders::default(),
        number_format: num_fmt,
    }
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

#[inline]
fn excel_col_width_to_px(width: f64) -> f32 {
    if width <= 0.0 {
        DEFAULT_COL_WIDTH_PX
    } else {
        ((width / DEFAULT_COLUMN_WIDTH) * DEFAULT_COL_WIDTH_PX as f64) as f32
    }
}

#[inline]
fn px_to_excel_col_width(px: f32) -> f64 {
    (px as f64 / DEFAULT_COL_WIDTH_PX as f64) * DEFAULT_COLUMN_WIDTH
}

#[inline]
fn excel_row_height_to_px(height: f64) -> f32 {
    if height <= 0.0 {
        DEFAULT_ROW_HEIGHT_PX
    } else {
        ((height / DEFAULT_ROW_HEIGHT) * DEFAULT_ROW_HEIGHT_PX as f64) as f32
    }
}

#[inline]
fn px_to_excel_row_height(px: f32) -> f64 {
    (px as f64 / DEFAULT_ROW_HEIGHT_PX as f64) * DEFAULT_ROW_HEIGHT
}
