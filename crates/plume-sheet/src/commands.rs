//! 电子表格可撤销命令集与面向上层 UI 的 [`SheetDocument`] 文档控制器。

use std::cell::Cell;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use plume_core::{
    CellStyle, ColorRgb, Command, HorizontalAlign, PlumeResult, UndoStack, VerticalAlign,
};
use rustc_hash::FxHashMap;

use crate::cf::ConditionalFormatRule;
use crate::formula::adjust_number_format_decimals;
use crate::types::{
    AutoFilterState, CellCoord, CellRange, CellRenderData, MAX_COLS, MAX_ROWS, MergedRegion,
    SelectionStats, SheetMetaInfo, SheetViewMode, SheetVisualTheme, SortKey, TableStylePreset,
};
use crate::workbook::WorkbookState;

/// 单格编辑命令（完整记录修改前后输入字符串以支持无损撤销/重做与公式联动重算）。
#[derive(Debug)]
struct SetCellInputCmd {
    sheet: usize,
    row: u32,
    col: u32,
    old_input: String,
    new_input: String,
}

impl Command<WorkbookState> for SetCellInputCmd {
    fn label(&self) -> &str {
        "编辑单元格"
    }

    fn execute(&mut self, target: &mut WorkbookState) -> Result<()> {
        target.set_cell_input(self.sheet, self.row, self.col, &self.new_input)?;
        Ok(())
    }

    fn undo(&mut self, target: &mut WorkbookState) -> Result<()> {
        target.set_cell_input(self.sheet, self.row, self.col, &self.old_input)?;
        Ok(())
    }
}

/// 区域清空内容命令。
#[derive(Debug)]
struct ClearRangeCmd {
    sheet: usize,
    cells: Vec<(u32, u32, String)>,
}

impl Command<WorkbookState> for ClearRangeCmd {
    fn label(&self) -> &str {
        "清除内容"
    }

    fn execute(&mut self, target: &mut WorkbookState) -> Result<()> {
        for &(r, c, _) in &self.cells {
            target.set_cell_input_no_eval(self.sheet, r, c, "")?;
        }
        target.evaluate();
        Ok(())
    }

    fn undo(&mut self, target: &mut WorkbookState) -> Result<()> {
        for (r, c, old) in &self.cells {
            target.set_cell_input_no_eval(self.sheet, *r, *c, old)?;
        }
        target.evaluate();
        Ok(())
    }
}

/// 区域样式变更命令（支持加粗、斜体、对齐、填充、数字格式、格式刷等批量撤销）。
#[derive(Debug)]
struct SetRangeStyleCmd {
    label: String,
    sheet: usize,
    changes: Vec<(u32, u32, CellStyle, CellStyle)>,
}

impl Command<WorkbookState> for SetRangeStyleCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn execute(&mut self, target: &mut WorkbookState) -> Result<()> {
        for (r, c, _, new_style) in &self.changes {
            target.set_cell_style(self.sheet, *r, *c, new_style)?;
        }
        Ok(())
    }

    fn undo(&mut self, target: &mut WorkbookState) -> Result<()> {
        for (r, c, old_style, _) in &self.changes {
            target.set_cell_style(self.sheet, *r, *c, old_style)?;
        }
        Ok(())
    }
}

/// 批量粘贴多行单元格命令。
#[derive(Debug)]
struct PasteCellsCmd {
    sheet: usize,
    changes: Vec<(u32, u32, String, String)>,
}

impl Command<WorkbookState> for PasteCellsCmd {
    fn label(&self) -> &str {
        "粘贴单元格"
    }

    fn execute(&mut self, target: &mut WorkbookState) -> Result<()> {
        for (r, c, _, new_val) in &self.changes {
            target.set_cell_input_no_eval(self.sheet, *r, *c, new_val)?;
        }
        target.evaluate();
        Ok(())
    }

    fn undo(&mut self, target: &mut WorkbookState) -> Result<()> {
        for (r, c, old_val, _) in &self.changes {
            target.set_cell_input_no_eval(self.sheet, *r, *c, old_val)?;
        }
        target.evaluate();
        Ok(())
    }
}

/// 批量修改单元格内容与样式命令（供排序与智能填充柄共用，支持原子撤销）。
#[derive(Debug)]
struct BatchCellsAndStylesCmd {
    label: String,
    sheet: usize,
    changes: Vec<(u32, u32, String, CellStyle, String, CellStyle)>,
}

impl Command<WorkbookState> for BatchCellsAndStylesCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn execute(&mut self, target: &mut WorkbookState) -> Result<()> {
        for (r, c, _, _, new_in, new_st) in &self.changes {
            target.set_cell_input_no_eval(self.sheet, *r, *c, new_in)?;
            target.set_cell_style(self.sheet, *r, *c, new_st)?;
        }
        target.evaluate();
        Ok(())
    }

    fn undo(&mut self, target: &mut WorkbookState) -> Result<()> {
        for (r, c, old_in, old_st, _, _) in &self.changes {
            target.set_cell_input_no_eval(self.sheet, *r, *c, old_in)?;
            target.set_cell_style(self.sheet, *r, *c, old_st)?;
        }
        target.evaluate();
        Ok(())
    }
}

/// 合并/取消合并单元格命令。
#[derive(Debug)]
struct MergeToggleCmd {
    sheet: usize,
    range: CellRange,
    do_merge: bool,
}

impl Command<WorkbookState> for MergeToggleCmd {
    fn label(&self) -> &str {
        if self.do_merge {
            "合并居中"
        } else {
            "取消合并"
        }
    }

    fn execute(&mut self, target: &mut WorkbookState) -> Result<()> {
        if self.do_merge {
            target.merge_cells_center(self.sheet, self.range)?;
        } else {
            target.unmerge_cells(self.sheet, self.range)?;
        }
        Ok(())
    }

    fn undo(&mut self, target: &mut WorkbookState) -> Result<()> {
        if self.do_merge {
            target.unmerge_cells(self.sheet, self.range)?;
        } else {
            target.merge_cells_center(self.sheet, self.range)?;
        }
        Ok(())
    }
}

/// 电子表格文档控制器，组合底层工作簿状态、撤销重做栈、当前选区与视口滚动状态。
pub struct SheetDocument {
    /// 底层工作簿与 IronCalc 计算引擎。
    pub state: WorkbookState,
    /// 可逆编辑命令历史栈。
    undo_stack: UndoStack<WorkbookState>,
    /// 当前激活工作表索引。
    pub active_sheet: usize,
    /// 当前活动焦点单元格。
    pub active_cell: CellCoord,
    /// 当前高亮选区范围。
    pub selection: CellRange,
    /// 关联的本地磁盘路径（新建未保存文档为 `None`）。
    pub file_path: Option<PathBuf>,
    /// 标签页与标题栏显示标题。
    pub title: String,
    /// 水平滚动像素偏移。
    pub scroll_x: f32,
    /// 垂直滚动像素偏移。
    pub scroll_y: f32,
    /// 视图缩放比例（`1.0` 表示 100%）。
    pub zoom: f32,
    /// 是否显示网格线。
    pub show_gridlines: bool,
    /// 是否显示顶部公式编辑栏（对应 WPS 视图 -> 编辑栏）。
    pub show_formula_bar: bool,
    /// 是否显示左侧行号与顶部列标（对应 WPS 视图 -> 显示行号列标）。
    pub show_headers: bool,
    /// WPS 经典阅读模式（聚光灯十字高亮当前活动单元格所在整行与整列）。
    pub reading_mode: bool,
    /// 是否在画布上常驻展开全部批注便签（对应 WPS 审阅 -> 显示所有批注）。
    pub show_comments: bool,
    /// 是否持续追踪显示当前活动公式单元格的前驱引用区域（对应 WPS 公式 -> 追踪引用单元格）。
    pub trace_precedents: bool,
    /// 是否在单元格中直接显示原始公式文本而非计算结果（对应 WPS 公式 -> 显示公式）。
    pub show_formulas: bool,
    /// 视图模式（普通视图 / 分页预览）。
    pub view_mode: SheetViewMode,
    /// 视觉护眼主题（默认白底 / 护眼豆沙绿 / 夜间模式）。
    pub visual_theme: SheetVisualTheme,
    /// 选区状态栏统计缓存 `(sheet_idx, selection, workbook_revision, stats)`，避免每帧重算（且保持 `Send`）。
    stats_cache: Cell<Option<(usize, CellRange, u64, SelectionStats)>>,
}

impl SheetDocument {
    /// 创建空白工作簿文档。
    pub fn new_blank(title: impl Into<String>) -> PlumeResult<Self> {
        let title = title.into();
        let state = WorkbookState::new_blank(&title)?;
        Ok(Self::from_state(state, title, None))
    }

    /// 创建包含中文业务表格与实时公式的演示工作簿文档。
    pub fn new_welcome_sample() -> PlumeResult<Self> {
        let state = WorkbookState::new_welcome_sample()?;
        let mut doc = Self::from_state(state, "2026季度销售汇总.xlsx".to_string(), None);
        doc.active_cell = CellCoord::new(2, 4);
        doc.selection = CellRange::new(CellCoord::new(2, 4), CellCoord::new(6, 4));
        Ok(doc)
    }

    /// 从本地文件（`.xlsx` / `.xls` / `.ods`）打开电子表格。
    pub fn open(path: impl AsRef<Path>) -> PlumeResult<Self> {
        let path = path.as_ref();
        let state = WorkbookState::open_file(path)?;
        Ok(Self::from_opened_state(state, path.to_path_buf()))
    }

    /// 由后台线程已加载完成的 [`WorkbookState`] 在 UI 主线程零开销组装为 [`SheetDocument`]。
    pub fn from_opened_state(state: WorkbookState, path: PathBuf) -> Self {
        let title = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("未命名表格.xlsx")
            .to_string();
        Self::from_state(state, title, Some(path))
    }

    fn from_state(state: WorkbookState, title: String, file_path: Option<PathBuf>) -> Self {
        let initial_sheet = state
            .initial_active_sheet()
            .min(state.sheet_count().saturating_sub(1));
        let initial_gridlines = state.show_grid_lines(initial_sheet);
        let initial_selection = state
            .find_merge_containing(initial_sheet, 0, 0)
            .map(|m| m.to_range())
            .unwrap_or_else(|| CellRange::single(CellCoord::new(0, 0)));
        Self {
            state,
            undo_stack: UndoStack::new(500),
            active_sheet: initial_sheet,
            active_cell: CellCoord::new(0, 0),
            selection: initial_selection,
            file_path,
            title,
            scroll_x: 0.0,
            scroll_y: 0.0,
            zoom: 1.0,
            show_gridlines: initial_gridlines,
            show_formula_bar: true,
            show_headers: true,
            reading_mode: false,
            show_comments: false,
            trace_precedents: false,
            show_formulas: false,
            view_mode: SheetViewMode::Normal,
            visual_theme: SheetVisualTheme::Default,
            stats_cache: Cell::new(None),
        }
    }

    /// 保存到当前关联路径。
    pub fn save(&mut self) -> PlumeResult<()> {
        let Some(path) = self.file_path.clone() else {
            return Err(plume_core::PlumeError::Document(
                "文档尚未指定保存路径".to_string(),
            ));
        };
        self.save_as(path)
    }

    /// 另存为指定 `.xlsx` 路径并清除未保存脏标记。
    pub fn save_as(&mut self, path: impl AsRef<Path>) -> PlumeResult<()> {
        let path = path.as_ref();
        self.state.save_file(path)?;
        self.file_path = Some(path.to_path_buf());
        if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
            self.title = name.to_string();
        }
        self.undo_stack.mark_saved();
        Ok(())
    }

    /// 提交单元格编辑内容（写入撤销栈并即时重算公式，受保护工作表会拦截修改）。
    pub fn commit_cell_edit(&mut self, coord: CellCoord, new_input: impl Into<String>) -> Result<()> {
        if self.state.is_sheet_protected(self.active_sheet) {
            bail!("当前工作表已开启保护，请先在「审阅」中取消保护");
        }
        let anchor = self.resolve_merge_anchor(coord);
        let new_input = new_input.into();
        let old_input = self
            .state
            .get_cell_input(self.active_sheet, anchor.row, anchor.col);
        if old_input == new_input {
            return Ok(());
        }
        let cmd = SetCellInputCmd {
            sheet: self.active_sheet,
            row: anchor.row,
            col: anchor.col,
            old_input,
            new_input,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)
    }

    /// 若坐标落在合并单元格内部，自动解析为其左上主格坐标。
    pub fn resolve_merge_anchor(&self, coord: CellCoord) -> CellCoord {
        if let Some(m) = self
            .state
            .find_merge_containing(self.active_sheet, coord.row, coord.col)
        {
            CellCoord::new(m.start_row, m.start_col)
        } else {
            coord
        }
    }

    /// 清空当前选区单元格内容（支持原子撤销）。
    pub fn clear_selection(&mut self) -> Result<()> {
        if self.state.is_sheet_protected(self.active_sheet) {
            bail!("当前工作表已开启保护，请先在「审阅」中取消保护");
        }
        let (tl, br) = self.selection.normalized();
        let max_r = br.row.min(tl.row.saturating_add(5000));
        let max_c = br.col.min(tl.col.saturating_add(256));
        let mut cells = Vec::new();
        for r in tl.row..=max_r {
            for c in tl.col..=max_c {
                let old = self.state.get_cell_input(self.active_sheet, r, c);
                if !old.is_empty() {
                    cells.push((r, c, old));
                }
            }
        }
        if cells.is_empty() {
            return Ok(());
        }
        let cmd = ClearRangeCmd {
            sheet: self.active_sheet,
            cells,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)
    }

    /// 批量修改当前选区样式（支持原子撤销）。
    pub fn modify_selection_style(
        &mut self,
        label: impl Into<String>,
        mutate: impl Fn(&mut CellStyle),
    ) -> Result<()> {
        let (tl, br) = self.selection.normalized();
        let max_r = br.row.min(tl.row.saturating_add(2000));
        let max_c = br.col.min(tl.col.saturating_add(128));
        let mut changes = Vec::new();
        for r in tl.row..=max_r {
            for c in tl.col..=max_c {
                let old = self.state.get_cell_style(self.active_sheet, r, c);
                let mut next = old.clone();
                mutate(&mut next);
                if next != old {
                    changes.push((r, c, old, next));
                }
            }
        }
        if changes.is_empty() {
            return Ok(());
        }
        let cmd = SetRangeStyleCmd {
            label: label.into(),
            sheet: self.active_sheet,
            changes,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)
    }

    /// 应用格式刷样式到当前选区（支持原子撤销）。
    pub fn apply_format_painter_style(&mut self, copied_style: &CellStyle) -> Result<()> {
        let target = copied_style.clone();
        self.modify_selection_style("格式刷", |s| *s = target.clone())
    }

    /// 切换当前选区加粗状态。
    pub fn toggle_bold(&mut self) -> Result<()> {
        let cur = self.active_cell_style().bold;
        self.modify_selection_style("切换加粗", |s| s.bold = !cur)
    }

    /// 切换当前选区斜体状态。
    pub fn toggle_italic(&mut self) -> Result<()> {
        let cur = self.active_cell_style().italic;
        self.modify_selection_style("切换斜体", |s| s.italic = !cur)
    }

    /// 切换当前选区下划线状态。
    pub fn toggle_underline(&mut self) -> Result<()> {
        let cur = self.active_cell_style().underline;
        self.modify_selection_style("切换下划线", |s| s.underline = !cur)
    }

    /// 设置选区水平对齐方式。
    pub fn set_horizontal_align(&mut self, align: HorizontalAlign) -> Result<()> {
        self.modify_selection_style("设置对齐方式", |s| s.h_align = align)
    }

    /// 设置选区垂直对齐方式（顶对齐 / 垂直居中 / 底对齐）。
    pub fn set_vertical_align(&mut self, align: VerticalAlign) -> Result<()> {
        self.modify_selection_style("设置垂直对齐", |s| s.v_align = align)
    }

    /// 增大或减小选区字号（按 0.1 磅为单位步进，钳制在 8pt..=48pt）。
    pub fn step_font_size(&mut self, delta_tenth_pt: i16) -> Result<()> {
        let label = if delta_tenth_pt >= 0 {
            "增大字号"
        } else {
            "减小字号"
        };
        self.modify_selection_style(label, |s| {
            let cur = s.font_size_tenth_pt as i16;
            s.font_size_tenth_pt = (cur + delta_tenth_pt).clamp(80, 480) as u16;
        })
    }

    /// 设置选区字体族（如 `SimSun` / `Microsoft YaHei` / `SimHei` / `KaiTi`）。
    pub fn set_font_family(&mut self, family: &str) -> Result<()> {
        let fam = family.to_string();
        self.modify_selection_style("切换字体", |s| s.font_family = fam.clone())
    }

    /// 为当前选区套用 WPS 风格表格样式（深色粗体表头 + 隔行斑马纹底色，支持原子撤销）。
    pub fn apply_table_style(&mut self, preset: TableStylePreset) -> Result<()> {
        let (tl, br) = self.selection.normalized();
        let max_r = br.row.min(tl.row.saturating_add(1000));
        let max_c = br.col.min(tl.col.saturating_add(64));
        let (hdr_bg, hdr_fg, stripe_bg) = match preset {
            TableStylePreset::ClassicGreen => (
                ColorRgb::from_u32_rgb(0x1D6F42),
                ColorRgb::from_u32_rgb(0xFFFFFF),
                ColorRgb::from_u32_rgb(0xEEF6F1),
            ),
            TableStylePreset::BusinessBlue => (
                ColorRgb::from_u32_rgb(0x2B579A),
                ColorRgb::from_u32_rgb(0xFFFFFF),
                ColorRgb::from_u32_rgb(0xEDF3FB),
            ),
            TableStylePreset::SlateGray => (
                ColorRgb::from_u32_rgb(0x475569),
                ColorRgb::from_u32_rgb(0xFFFFFF),
                ColorRgb::from_u32_rgb(0xF1F5F9),
            ),
        };
        let mut changes = Vec::new();
        for r in tl.row..=max_r {
            for c in tl.col..=max_c {
                let old = self.state.get_cell_style(self.active_sheet, r, c);
                let mut next = old.clone();
                if r == tl.row {
                    next.bold = true;
                    next.fill_color = Some(hdr_bg);
                    next.text_color = Some(hdr_fg);
                    next.h_align = HorizontalAlign::Center;
                } else if (r - tl.row) % 2 == 0 {
                    next.fill_color = Some(stripe_bg);
                    if next.text_color == Some(ColorRgb::from_u32_rgb(0xFFFFFF)) {
                        next.text_color = None;
                    }
                } else {
                    next.fill_color = None;
                    if next.text_color == Some(ColorRgb::from_u32_rgb(0xFFFFFF)) {
                        next.text_color = None;
                    }
                }
                if next != old {
                    changes.push((r, c, old, next));
                }
            }
        }
        if changes.is_empty() {
            return Ok(());
        }
        let cmd = SetRangeStyleCmd {
            label: "套用表格样式".to_string(),
            sheet: self.active_sheet,
            changes,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)
    }

    /// 在选区内高亮所有重复出现的非空值（标红底深红字，支持原子撤销，返回高亮格数）。
    pub fn highlight_duplicates_in_selection(&mut self) -> Result<usize> {
        let (tl, br) = self.selection.normalized();
        let max_r = br.row.min(tl.row.saturating_add(5000));
        let max_c = br.col.min(tl.col.saturating_add(64));
        let mut counts: FxHashMap<String, usize> = FxHashMap::default();
        for r in tl.row..=max_r {
            for c in tl.col..=max_c {
                let txt = self.state.get_display_text(self.active_sheet, r, c);
                if !txt.trim().is_empty() {
                    *counts.entry(txt).or_insert(0) += 1;
                }
            }
        }
        let mut changes = Vec::new();
        for r in tl.row..=max_r {
            for c in tl.col..=max_c {
                let txt = self.state.get_display_text(self.active_sheet, r, c);
                if counts.get(&txt).copied().unwrap_or(0) > 1 {
                    let old = self.state.get_cell_style(self.active_sheet, r, c);
                    let mut next = old.clone();
                    next.fill_color = Some(ColorRgb::from_u32_rgb(0xFDE2E1));
                    next.text_color = Some(ColorRgb::from_u32_rgb(0xB91C1C));
                    if next != old {
                        changes.push((r, c, old, next));
                    }
                }
            }
        }
        let hit_count = changes.len();
        if !changes.is_empty() {
            let cmd = SetRangeStyleCmd {
                label: "高亮重复项".to_string(),
                sheet: self.active_sheet,
                changes,
            };
            self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
        }
        Ok(hit_count)
    }

    /// 删除选区内重复行（按整行显示文本去重，保留首次出现，支持原子撤销，返回删除行数）。
    pub fn remove_duplicates_in_selection(&mut self) -> Result<usize> {
        if self.state.is_sheet_protected(self.active_sheet) {
            bail!("当前工作表已开启保护，请先在「审阅」中取消保护");
        }
        let (tl, br) = self.selection.normalized();
        let max_r = br.row.min(tl.row.saturating_add(5000));
        let max_c = br.col.min(tl.col.saturating_add(64));
        let mut seen = rustc_hash::FxHashSet::default();
        let mut kept_rows: Vec<Vec<(String, CellStyle)>> = Vec::new();
        let mut removed = 0usize;

        for r in tl.row..=max_r {
            let key: Vec<String> = (tl.col..=max_c)
                .map(|c| self.state.get_display_text(self.active_sheet, r, c))
                .collect();
            let all_empty = key.iter().all(|s| s.trim().is_empty());
            if !all_empty && !seen.insert(key) {
                removed += 1;
                continue;
            }
            let row_data = (tl.col..=max_c)
                .map(|c| {
                    (
                        self.state.get_cell_input(self.active_sheet, r, c),
                        self.state.get_cell_style(self.active_sheet, r, c),
                    )
                })
                .collect();
            kept_rows.push(row_data);
        }

        if removed == 0 {
            return Ok(0);
        }

        let mut changes = Vec::new();
        for (offset, r) in (tl.row..=max_r).enumerate() {
            for (ci, c) in (tl.col..=max_c).enumerate() {
                let old_in = self.state.get_cell_input(self.active_sheet, r, c);
                let old_st = self.state.get_cell_style(self.active_sheet, r, c);
                let (new_in, new_st) = kept_rows
                    .get(offset)
                    .and_then(|row| row.get(ci))
                    .cloned()
                    .unwrap_or_else(|| (String::new(), CellStyle::default()));
                if old_in != new_in || old_st != new_st {
                    changes.push((r, c, old_in, old_st, new_in, new_st));
                }
            }
        }
        let cmd = BatchCellsAndStylesCmd {
            label: "删除重复项".to_string(),
            sheet: self.active_sheet,
            changes,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
        Ok(removed)
    }

    /// 文本分列：按常见分隔符（逗号/中文逗号/空格/分号/制表符）将当前选区首列拆分到右侧相邻列，支持原子撤销。
    pub fn split_selection_text_to_columns(&mut self) -> Result<usize> {
        if self.state.is_sheet_protected(self.active_sheet) {
            bail!("当前工作表已开启保护，请先在「审阅」中取消保护");
        }
        let (tl, br) = self.selection.normalized();
        let max_r = br.row.min(tl.row.saturating_add(2000));
        let src_col = tl.col;
        let mut changes = Vec::new();
        let mut split_rows = 0usize;

        for r in tl.row..=max_r {
            let txt = self.state.get_display_text(self.active_sheet, r, src_col);
            let parts: Vec<&str> = txt
                .split(|ch: char| matches!(ch, ',' | '，' | ';' | '；' | '\t' | ' '))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if parts.len() <= 1 {
                continue;
            }
            split_rows += 1;
            for (idx, part) in parts.into_iter().enumerate() {
                let c = src_col + idx as u32;
                if c >= MAX_COLS {
                    break;
                }
                let old_in = self.state.get_cell_input(self.active_sheet, r, c);
                if old_in != part {
                    changes.push((r, c, old_in, part.to_string()));
                }
            }
        }
        if !changes.is_empty() {
            let cmd = PasteCellsCmd {
                sheet: self.active_sheet,
                changes,
            };
            self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
        }
        Ok(split_rows)
    }

    /// 基于当前选区一键生成分类汇总 / 数据透视汇总工作表（按首列分组统计计数与数值列求和）。
    pub fn create_pivot_summary_sheet(&mut self) -> Result<(usize, usize)> {
        let (tl, br) = if !self.selection.is_single() && self.selection.row_count() >= 2 {
            self.selection.normalized()
        } else {
            let end_r = self.state.detect_data_end_row(self.active_sheet, 0, 0, 8);
            (CellCoord::new(0, 0), CellCoord::new(end_r.max(1), 6))
        };
        let max_r = br.row.min(tl.row.saturating_add(5000));
        let max_c = br.col.min(tl.col.saturating_add(24));
        let src_sheet = self.active_sheet;

        // 寻找第一个含数值的列作为汇总值列
        let val_col = ((tl.col + 1)..=max_c)
            .find(|&c| {
                ((tl.row + 1)..=max_r)
                    .any(|r| self.state.get_cell_number(src_sheet, r, c).is_some())
            })
            .unwrap_or(tl.col);

        let key_header = {
            let h = self.state.get_display_text(src_sheet, tl.row, tl.col);
            if h.is_empty() { "分组维度".to_string() } else { h }
        };
        let val_header = {
            let h = self.state.get_display_text(src_sheet, tl.row, val_col);
            if h.is_empty() || val_col == tl.col {
                "数值合计".to_string()
            } else {
                format!("{h}（合计）")
            }
        };

        let mut order: Vec<String> = Vec::new();
        let mut groups: FxHashMap<String, (usize, f64)> = FxHashMap::default();
        for r in (tl.row + 1)..=max_r {
            let key = self.state.get_display_text(src_sheet, r, tl.col);
            if key.trim().is_empty() {
                continue;
            }
            let num = self
                .state
                .get_cell_number(src_sheet, r, val_col)
                .unwrap_or(0.0);
            if !groups.contains_key(&key) {
                order.push(key.clone());
            }
            let entry = groups.entry(key).or_insert((0, 0.0));
            entry.0 += 1;
            entry.1 += num;
        }
        let group_count = order.len();
        let sheet_name = format!("透视汇总{}", self.state.sheet_count() + 1);
        let new_idx = self.state.add_sheet_named(&sheet_name);
        self.state.set_col_width_px(new_idx, 0, 148.0);
        self.state.set_col_width_px(new_idx, 1, 92.0);
        self.state.set_col_width_px(new_idx, 2, 136.0);
        let _ = self.state.set_cell_input_no_eval(new_idx, 0, 0, &key_header);
        let _ = self.state.set_cell_input_no_eval(new_idx, 0, 1, "计数");
        let _ = self.state.set_cell_input_no_eval(new_idx, 0, 2, &val_header);

        for (i, k) in order.iter().enumerate() {
            let r = (i + 1) as u32;
            let (cnt, sum) = groups[k];
            let _ = self.state.set_cell_input_no_eval(new_idx, r, 0, k);
            let _ = self
                .state
                .set_cell_input_no_eval(new_idx, r, 1, &cnt.to_string());
            let _ = self
                .state
                .set_cell_input_no_eval(new_idx, r, 2, &format!("{sum:.2}"));
        }
        let total_r = (group_count + 1) as u32;
        let _ = self.state.set_cell_input_no_eval(new_idx, total_r, 0, "总计");
        if group_count > 0 {
            let _ = self.state.set_cell_input_no_eval(
                new_idx,
                total_r,
                1,
                &format!("=SUM(B2:B{})", group_count + 1),
            );
            let _ = self.state.set_cell_input_no_eval(
                new_idx,
                total_r,
                2,
                &format!("=SUM(C2:C{})", group_count + 1),
            );
        }
        self.state.evaluate();
        self.select_sheet(new_idx);
        self.selection = CellRange::new(CellCoord::new(0, 0), CellCoord::new(total_r, 2));
        let _ = self.apply_table_style(TableStylePreset::ClassicGreen);
        self.selection = CellRange::single(CellCoord::new(0, 0));
        Ok((new_idx, group_count))
    }

    /// 对当前选区中文内容执行简繁一键互转（支持原子撤销，返回转换单元格数）。
    pub fn convert_selection_trad_simp(&mut self, to_traditional: bool) -> Result<usize> {
        if self.state.is_sheet_protected(self.active_sheet) {
            bail!("当前工作表已开启保护，请先在「审阅」中取消保护");
        }
        let (tl, br) = self.selection.normalized();
        let max_r = br.row.min(tl.row.saturating_add(2000));
        let max_c = br.col.min(tl.col.saturating_add(64));
        let mut changes = Vec::new();
        for r in tl.row..=max_r {
            for c in tl.col..=max_c {
                let raw = self.state.get_cell_input(self.active_sheet, r, c);
                if raw.is_empty() || raw.starts_with('=') {
                    continue;
                }
                let converted = plume_core::convert_zh_script(&raw, to_traditional);
                if converted != raw {
                    changes.push((r, c, raw, converted));
                }
            }
        }
        let count = changes.len();
        if !changes.is_empty() {
            let cmd = PasteCellsCmd {
                sheet: self.active_sheet,
                changes,
            };
            self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
        }
        Ok(count)
    }

    /// 在当前活动行上方插入一行。
    pub fn insert_row_at_active(&mut self) -> Result<()> {
        if self.state.is_sheet_protected(self.active_sheet) {
            bail!("当前工作表已开启保护，请先在「审阅」中取消保护");
        }
        self.state.insert_rows(self.active_sheet, self.active_cell.row, 1)?;
        Ok(())
    }

    /// 删除当前活动行。
    pub fn delete_active_row(&mut self) -> Result<()> {
        if self.state.is_sheet_protected(self.active_sheet) {
            bail!("当前工作表已开启保护，请先在「审阅」中取消保护");
        }
        self.state.delete_rows(self.active_sheet, self.active_cell.row, 1)?;
        Ok(())
    }

    /// 在当前活动列左侧插入一列。
    pub fn insert_col_at_active(&mut self) -> Result<()> {
        if self.state.is_sheet_protected(self.active_sheet) {
            bail!("当前工作表已开启保护，请先在「审阅」中取消保护");
        }
        self.state.insert_columns(self.active_sheet, self.active_cell.col, 1)?;
        Ok(())
    }

    /// 删除当前活动列。
    pub fn delete_active_col(&mut self) -> Result<()> {
        if self.state.is_sheet_protected(self.active_sheet) {
            bail!("当前工作表已开启保护，请先在「审阅」中取消保护");
        }
        self.state.delete_columns(self.active_sheet, self.active_cell.col, 1)?;
        Ok(())
    }

    /// 设置选区背景填充色。
    pub fn set_fill_color(&mut self, color: Option<ColorRgb>) -> Result<()> {
        self.modify_selection_style("设置填充色", |s| s.fill_color = color)
    }

    /// 设置选区字体颜色。
    pub fn set_text_color(&mut self, color: Option<ColorRgb>) -> Result<()> {
        self.modify_selection_style("设置字体颜色", |s| s.text_color = color)
    }

    /// 设置选区数字格式。
    pub fn set_number_format(&mut self, fmt: Option<String>) -> Result<()> {
        self.modify_selection_style("设置数字格式", |s| s.number_format = fmt.clone())
    }

    /// 增加或减少选区数字的小数位数。
    pub fn adjust_decimals(&mut self, increase: bool) -> Result<()> {
        let label = if increase { "增加小数位" } else { "减少小数位" };
        self.modify_selection_style(label, |s| {
            let next = adjust_number_format_decimals(s.number_format.as_deref(), increase);
            s.number_format = Some(next);
        })
    }

    /// 切换选区自动换行。
    pub fn toggle_wrap_text(&mut self) -> Result<()> {
        let cur = self.active_cell_style().wrap_text;
        self.modify_selection_style("自动换行", |s| s.wrap_text = !cur)
    }

    /// 切换选区的合并居中状态（已包含合并则取消合并，否则合并居中，支持撤销/重做）。
    pub fn toggle_merge_center(&mut self) -> Result<bool> {
        let (tl, br) = self.selection.normalized();
        let has_merge = self
            .state
            .merged_regions(self.active_sheet)
            .into_iter()
            .any(|m| {
                m.end_row >= tl.row
                    && m.start_row <= br.row
                    && m.end_col >= tl.col
                    && m.start_col <= br.col
            });

        if !has_merge && tl == br {
            return Ok(false);
        }

        let cmd = MergeToggleCmd {
            sheet: self.active_sheet,
            range: self.selection,
            do_merge: !has_merge,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
        Ok(!has_merge)
    }

    /// 查询当前工作表全部合并区域。
    pub fn merged_regions(&self) -> Vec<MergedRegion> {
        self.state.merged_regions(self.active_sheet)
    }

    /// 判断当前活动单元格是否处于合并区域中。
    pub fn is_active_merged(&self) -> bool {
        self.state
            .find_merge_containing(self.active_sheet, self.active_cell.row, self.active_cell.col)
            .is_some()
    }

    /// 按当前选区或智能数据区对指定多列进行排序（默认自动识别首行是否为文本表头，支持原子撤销）。
    pub fn sort_by_columns(&mut self, keys: &[SortKey]) -> Result<usize> {
        let (tl, br) = if !self.selection.is_single() && self.selection.row_count() > 1 {
            self.selection.normalized()
        } else {
            // 单格选区自动探测周围连续表格数据区域
            let start_row = if self.active_cell.row > 0
                && !self
                    .state
                    .get_cell_input(self.active_sheet, self.active_cell.row - 1, self.active_cell.col)
                    .is_empty()
            {
                let mut r = self.active_cell.row;
                while r > 0
                    && !self
                        .state
                        .get_cell_input(self.active_sheet, r - 1, self.active_cell.col)
                        .is_empty()
                {
                    r -= 1;
                }
                // 若顶行是文字表头且下一行含数值，自动跳过表头行
                if self.state.get_cell_number(self.active_sheet, r, self.active_cell.col).is_none()
                    && self
                        .state
                        .get_cell_number(self.active_sheet, r + 1, self.active_cell.col)
                        .is_some()
                {
                    r + 1
                } else {
                    r
                }
            } else {
                self.active_cell.row
            };

            let mut left_col = self.active_cell.col;
            while left_col > 0
                && !self
                    .state
                    .get_cell_input(self.active_sheet, start_row, left_col - 1)
                    .is_empty()
            {
                left_col -= 1;
            }
            let mut right_col = self.active_cell.col;
            while right_col + 1 < MAX_COLS
                && !self
                    .state
                    .get_cell_input(self.active_sheet, start_row, right_col + 1)
                    .is_empty()
            {
                right_col += 1;
            }
            let end_row = self
                .state
                .detect_data_end_row(self.active_sheet, start_row, left_col, right_col);
            (CellCoord::new(start_row, left_col), CellCoord::new(end_row, right_col))
        };

        let sort_range = CellRange::new(tl, br);
        let changes = self
            .state
            .compute_sorted_rows(self.active_sheet, sort_range, keys);
        let changed = changes.len();
        if changes.is_empty() {
            return Ok(0);
        }
        let cmd = BatchCellsAndStylesCmd {
            label: "多列排序".to_string(),
            sheet: self.active_sheet,
            changes,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
        Ok(changed)
    }

    /// 快捷按当前活动列升序或降序排序。
    pub fn sort_active_column(&mut self, ascending: bool) -> Result<usize> {
        let key = SortKey {
            col: self.active_cell.col,
            ascending,
        };
        self.sort_by_columns(&[key])
    }

    /// 开关自动筛选（基于当前选区首行或活动单元格所在表头行）。
    pub fn toggle_auto_filter(&mut self) -> bool {
        let (tl, br) = if !self.selection.is_single() {
            self.selection.normalized()
        } else {
            let r = self.active_cell.row;
            let mut left_c = self.active_cell.col;
            while left_c > 0
                && !self
                    .state
                    .get_cell_input(self.active_sheet, r, left_c - 1)
                    .is_empty()
            {
                left_c -= 1;
            }
            let mut right_c = self.active_cell.col;
            while right_c + 1 < MAX_COLS
                && !self
                    .state
                    .get_cell_input(self.active_sheet, r, right_c + 1)
                    .is_empty()
            {
                right_c += 1;
            }
            (CellCoord::new(r, left_c), CellCoord::new(r, right_c))
        };
        self.state
            .toggle_auto_filter(self.active_sheet, tl.row, tl.col, br.col)
    }

    /// 查询当前工作表自动筛选状态。
    pub fn auto_filter(&self) -> Option<&AutoFilterState> {
        self.state.auto_filter(self.active_sheet)
    }

    /// 执行智能填充柄拖拽填充（支持公式引用自动改写与序列递增，原子撤销）。
    pub fn apply_smart_fill(&mut self, target_range: CellRange) -> Result<usize> {
        let changes =
            self.state
                .compute_smart_fill(self.active_sheet, self.selection, target_range);
        let count = changes.len();
        if changes.is_empty() {
            return Ok(0);
        }
        let cmd = BatchCellsAndStylesCmd {
            label: "智能填充".to_string(),
            sheet: self.active_sheet,
            changes,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
        self.selection = target_range;
        Ok(count)
    }

    /// 为当前选区添加数据条条件格式。
    pub fn add_cf_data_bar(&mut self, color: ColorRgb) {
        self.state.add_cf_rule(
            self.active_sheet,
            ConditionalFormatRule::DataBar {
                range: self.selection,
                color,
            },
        );
    }

    /// 为当前选区添加三色阶热力图条件格式（绿-黄-红或淡红-白-绿）。
    pub fn add_cf_color_scale(&mut self) {
        self.state.add_cf_rule(
            self.active_sheet,
            ConditionalFormatRule::ColorScale {
                range: self.selection,
                min_color: ColorRgb::from_u32_rgb(0xF8D7DA),
                mid_color: ColorRgb::from_u32_rgb(0xFFF9DB),
                max_color: ColorRgb::from_u32_rgb(0xC8EBD4),
            },
        );
    }

    /// 为当前选区添加高于平均值的醒目高亮规则。
    pub fn add_cf_highlight_above_average(&mut self) {
        let avg = self.selection_stats().average.unwrap_or(0.0);
        self.state.add_cf_rule(
            self.active_sheet,
            ConditionalFormatRule::HighlightGreaterThan {
                range: self.selection,
                threshold: avg,
                fill: ColorRgb::from_u32_rgb(0xD8F3E2),
                text: ColorRgb::from_u32_rgb(0x14532D),
            },
        );
    }

    /// 清除当前选区的全部条件格式规则。
    pub fn clear_cf_in_selection(&mut self) {
        self.state
            .clear_cf_rules_in_range(self.active_sheet, self.selection);
    }

    /// 一键智能求和：向当前活动单元格写入自动推导的 `=SUM(...)` 公式。
    pub fn apply_auto_sum(&mut self) -> Result<String> {
        self.apply_auto_func("SUM")
    }

    /// 推导智能汇总公式（如 `SUM` / `AVERAGE` / `COUNT` / `MAX` / `MIN`），供交互式编辑高亮或直接写入。
    pub fn suggest_auto_func(&self, func_name: &str) -> String {
        self.state
            .suggest_auto_func_formula(self.active_sheet, self.active_cell, func_name)
    }

    /// 向当前活动单元格写入自动推导的汇总函数公式（`SUM` / `AVERAGE` / `COUNT` / `MAX` / `MIN`）。
    pub fn apply_auto_func(&mut self, func_name: &str) -> Result<String> {
        let formula = self.suggest_auto_func(func_name);
        self.commit_cell_edit(self.active_cell, formula.clone())?;
        Ok(formula)
    }

    /// 将二维字符串矩阵粘贴到当前活动单元格起始区域（供 TSV 与 `CF_HTML` 剪贴板共用）。
    pub fn paste_rows(&mut self, rows: &[Vec<String>]) -> Result<()> {
        let mut changes = Vec::new();
        for (r_off, cols) in rows.iter().enumerate() {
            let row = self.active_cell.row.saturating_add(r_off as u32);
            if row >= MAX_ROWS {
                break;
            }
            for (c_off, cell_val) in cols.iter().enumerate() {
                let col = self.active_cell.col.saturating_add(c_off as u32);
                if col >= MAX_COLS {
                    break;
                }
                let old = self.state.get_cell_input(self.active_sheet, row, col);
                if &old != cell_val {
                    changes.push((row, col, old, cell_val.clone()));
                }
            }
        }
        if changes.is_empty() {
            return Ok(());
        }
        let cmd = PasteCellsCmd {
            sheet: self.active_sheet,
            changes,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)
    }

    /// 从 TSV 剪贴板文本粘贴到当前活动单元格起始区域。
    pub fn paste_tsv(&mut self, tsv: &str) -> Result<()> {
        let rows: Vec<Vec<String>> = tsv
            .lines()
            .map(|line| line.split('\t').map(str::to_string).collect())
            .collect();
        self.paste_rows(&rows)
    }

    /// 导出当前选区为 TSV 剪贴板文本。
    pub fn copy_selection_tsv(&self) -> String {
        self.state.export_range_tsv(self.active_sheet, self.selection)
    }

    /// 导出当前选区为带样式的 HTML 表格片段（用于 Win32 `CF_HTML`）。
    pub fn copy_selection_html(&self) -> String {
        self.state.export_range_html(self.active_sheet, self.selection)
    }

    /// 撤销上一步编辑。
    pub fn undo(&mut self) -> Result<Option<String>> {
        self.undo_stack.undo(&mut self.state)
    }

    /// 重做上一步撤销的编辑。
    pub fn redo(&mut self) -> Result<Option<String>> {
        self.undo_stack.redo(&mut self.state)
    }

    /// 是否可撤销。
    #[inline]
    pub fn can_undo(&self) -> bool {
        self.undo_stack.can_undo()
    }

    /// 是否可重做。
    #[inline]
    pub fn can_redo(&self) -> bool {
        self.undo_stack.can_redo()
    }

    /// 是否存在未保存更改。
    #[inline]
    pub fn is_dirty(&self) -> bool {
        self.undo_stack.is_dirty()
    }

    /// 切换激活工作表。
    pub fn select_sheet(&mut self, index: usize) {
        if index < self.state.sheet_count() {
            self.active_sheet = index;
            self.active_cell = CellCoord::new(0, 0);
            self.selection = self
                .state
                .find_merge_containing(index, 0, 0)
                .map(|m| m.to_range())
                .unwrap_or_else(|| CellRange::single(self.active_cell));
            self.show_gridlines = self.state.show_grid_lines(index);
            self.scroll_x = 0.0;
            self.scroll_y = 0.0;
        }
    }

    /// 按视口行列范围查询相交的合并单元格（50,000 合并格场景下保持 $O(\log N)$）。
    pub fn merged_regions_in_viewport(
        &self,
        min_row: u32,
        max_row: u32,
        min_col: u32,
        max_col: u32,
    ) -> Vec<MergedRegion> {
        self.state
            .merged_regions_in_viewport(self.active_sheet, min_row, max_row, min_col, max_col)
    }

    /// 新建工作表并自动切换激活。
    pub fn add_sheet(&mut self) -> usize {
        let idx = self.state.add_sheet();
        self.select_sheet(idx);
        idx
    }

    /// 重命名当前激活工作表。
    pub fn rename_active_sheet(&mut self, new_name: &str) -> PlumeResult<()> {
        self.state.rename_sheet(self.active_sheet, new_name)
    }

    /// 删除当前激活工作表并自动切换相邻工作表。
    pub fn delete_active_sheet(&mut self) -> PlumeResult<()> {
        let idx = self.active_sheet;
        self.state.delete_sheet(idx)?;
        let next = idx.min(self.state.sheet_count().saturating_sub(1));
        self.select_sheet(next);
        Ok(())
    }

    /// 移动活动单元格（支持方向键、Tab、Enter 导航，自动跨出合并单元格并跳过隐藏/筛选行）。
    pub fn move_active_cell(&mut self, d_row: i32, d_col: i32, extend_selection: bool) {
        let base = if extend_selection {
            self.selection.end
        } else if let Some(m) =
            self.state
                .find_merge_containing(self.active_sheet, self.active_cell.row, self.active_cell.col)
        {
            // 从合并区域边缘出发，避免方向键被困在合并格内部
            let r = if d_row > 0 {
                m.end_row
            } else if d_row < 0 {
                m.start_row
            } else {
                self.active_cell.row
            };
            let c = if d_col > 0 {
                m.end_col
            } else if d_col < 0 {
                m.start_col
            } else {
                self.active_cell.col
            };
            CellCoord::new(r, c)
        } else {
            self.active_cell
        };
        let mut next_row =
            (base.row as i64 + d_row as i64).clamp(0, (MAX_ROWS - 1) as i64) as u32;
        // 纵向移动时自动跳过被筛选或隐藏的行
        if d_row != 0 {
            let step = if d_row > 0 { 1i64 } else { -1i64 };
            let mut guard = 0;
            while !self.state.is_row_visible(self.active_sheet, next_row) && guard < 10_000 {
                let cand = next_row as i64 + step;
                if cand < 0 || cand >= MAX_ROWS as i64 {
                    break;
                }
                next_row = cand as u32;
                guard += 1;
            }
        }
        let next_col =
            (base.col as i64 + d_col as i64).clamp(0, (MAX_COLS - 1) as i64) as u32;
        let landed_merge = self
            .state
            .find_merge_containing(self.active_sheet, next_row, next_col);
        let next = landed_merge
            .map(|m| CellCoord::new(m.start_row, m.start_col))
            .unwrap_or_else(|| CellCoord::new(next_row, next_col));
        if extend_selection {
            self.selection.end = next;
        } else {
            self.active_cell = next;
            self.selection = landed_merge
                .map(|m| m.to_range())
                .unwrap_or_else(|| CellRange::single(next));
        }
    }

    /// 读取当前活动单元格公式栏内容。
    pub fn active_formula_bar_text(&self) -> String {
        let anchor = self.resolve_merge_anchor(self.active_cell);
        self.state
            .get_cell_input(self.active_sheet, anchor.row, anchor.col)
    }

    /// 读取当前活动单元格样式。
    pub fn active_cell_style(&self) -> CellStyle {
        let anchor = self.resolve_merge_anchor(self.active_cell);
        self.state
            .get_cell_style(self.active_sheet, anchor.row, anchor.col)
    }

    /// 查询渲染数据（若开启「显示公式」则对含公式单元格展示原始公式字符串）。
    pub fn cell_render_data(&self, row: u32, col: u32) -> CellRenderData {
        let mut data = self.state.get_cell_render_data(self.active_sheet, row, col);
        if self.show_formulas && data.has_formula {
            data.text = self.state.get_cell_input(self.active_sheet, row, col);
            data.h_align = HorizontalAlign::Left;
        }
        data
    }

    /// 带帧级样式缓存的单元格渲染查询（供虚拟化画布单帧批量采样复用样式转换结果）。
    pub fn cell_render_data_cached(
        &self,
        row: u32,
        col: u32,
        style_cache: &mut FxHashMap<i32, CellStyle>,
    ) -> CellRenderData {
        let mut data =
            self.state
                .get_cell_render_data_cached(self.active_sheet, row, col, style_cache);
        if self.show_formulas && data.has_formula {
            data.text = self.state.get_cell_input(self.active_sheet, row, col);
            data.h_align = HorizontalAlign::Left;
        }
        data
    }

    /// 查询全部工作表摘要。
    pub fn sheets_meta(&self) -> Vec<SheetMetaInfo> {
        self.state.sheets_meta()
    }

    /// 计算当前选区状态栏统计指标（按 `(active_sheet, selection, revision)` 走 O(1) 缓存，避免每帧重复扫描）。
    pub fn selection_stats(&self) -> SelectionStats {
        let rev = self.state.revision();
        if let Some((s, sel, cached_rev, stats)) = self.stats_cache.get()
            && s == self.active_sheet
            && sel == self.selection
            && cached_rev == rev
        {
            return stats;
        }
        let stats = self.state.selection_stats(self.active_sheet, self.selection);
        self.stats_cache
            .set(Some((self.active_sheet, self.selection, rev, stats)));
        stats
    }
}
