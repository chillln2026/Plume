//! 电子表格可撤销命令集与面向上层 UI 的 [`SheetDocument`] 文档控制器。

use std::path::{Path, PathBuf};

use anyhow::Result;
use plume_core::{CellStyle, ColorRgb, Command, HorizontalAlign, PlumeResult, UndoStack};

use crate::types::{
    CellCoord, CellRange, CellRenderData, MAX_COLS, MAX_ROWS, SelectionStats, SheetMetaInfo,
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

/// 区域样式变更命令（支持加粗、斜体、对齐、填充、数字格式等批量撤销）。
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

/// 批量粘贴 TSV 文本命令。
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
        let title = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("未命名表格.xlsx")
            .to_string();
        Ok(Self::from_state(state, title, Some(path.to_path_buf())))
    }

    fn from_state(state: WorkbookState, title: String, file_path: Option<PathBuf>) -> Self {
        Self {
            state,
            undo_stack: UndoStack::new(500),
            active_sheet: 0,
            active_cell: CellCoord::new(0, 0),
            selection: CellRange::single(CellCoord::new(0, 0)),
            file_path,
            title,
            scroll_x: 0.0,
            scroll_y: 0.0,
            zoom: 1.0,
            show_gridlines: true,
        }
    }

    /// 保存到当前关联路径（若无路径则返回错误，由上层弹出另存为对话框）。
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

    /// 提交单元格编辑内容（写入撤销栈并即时重算公式）。
    pub fn commit_cell_edit(&mut self, coord: CellCoord, new_input: impl Into<String>) -> Result<()> {
        let new_input = new_input.into();
        let old_input = self
            .state
            .get_cell_input(self.active_sheet, coord.row, coord.col);
        if old_input == new_input {
            return Ok(());
        }
        let cmd = SetCellInputCmd {
            sheet: self.active_sheet,
            row: coord.row,
            col: coord.col,
            old_input,
            new_input,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)
    }

    /// 清空当前选区单元格内容（支持原子撤销）。
    pub fn clear_selection(&mut self) -> Result<()> {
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

    /// 切换当前选区加粗状态。
    pub fn toggle_bold(&mut self) -> Result<()> {
        let cur = self
            .state
            .get_cell_style(self.active_sheet, self.active_cell.row, self.active_cell.col)
            .bold;
        self.modify_selection_style("切换加粗", |s| s.bold = !cur)
    }

    /// 切换当前选区斜体状态。
    pub fn toggle_italic(&mut self) -> Result<()> {
        let cur = self
            .state
            .get_cell_style(self.active_sheet, self.active_cell.row, self.active_cell.col)
            .italic;
        self.modify_selection_style("切换斜体", |s| s.italic = !cur)
    }

    /// 切换当前选区下划线状态。
    pub fn toggle_underline(&mut self) -> Result<()> {
        let cur = self
            .state
            .get_cell_style(self.active_sheet, self.active_cell.row, self.active_cell.col)
            .underline;
        self.modify_selection_style("切换下划线", |s| s.underline = !cur)
    }

    /// 设置选区水平对齐方式。
    pub fn set_horizontal_align(&mut self, align: HorizontalAlign) -> Result<()> {
        self.modify_selection_style("设置对齐方式", |s| s.h_align = align)
    }

    /// 设置选区背景填充色。
    pub fn set_fill_color(&mut self, color: Option<ColorRgb>) -> Result<()> {
        self.modify_selection_style("设置填充色", |s| s.fill_color = color)
    }

    /// 设置选区字体颜色。
    pub fn set_text_color(&mut self, color: Option<ColorRgb>) -> Result<()> {
        self.modify_selection_style("设置字体颜色", |s| s.text_color = color)
    }

    /// 设置选区数字格式（例如 `"¥#,##0.00"`、`"0.00%"`、`"#,#0.00"`）。
    pub fn set_number_format(&mut self, fmt: Option<String>) -> Result<()> {
        self.modify_selection_style("设置数字格式", |s| s.number_format = fmt.clone())
    }

    /// 切换选区自动换行。
    pub fn toggle_wrap_text(&mut self) -> Result<()> {
        let cur = self
            .state
            .get_cell_style(self.active_sheet, self.active_cell.row, self.active_cell.col)
            .wrap_text;
        self.modify_selection_style("自动换行", |s| s.wrap_text = !cur)
    }

    /// 一键智能求和：向当前活动单元格写入自动推导的 `=SUM(...)` 公式。
    pub fn apply_auto_sum(&mut self) -> Result<String> {
        let formula = self
            .state
            .suggest_auto_sum_formula(self.active_sheet, self.active_cell);
        self.commit_cell_edit(self.active_cell, formula.clone())?;
        Ok(formula)
    }

    /// 从 TSV 剪贴板文本粘贴到当前活动单元格起始区域。
    pub fn paste_tsv(&mut self, tsv: &str) -> Result<()> {
        let mut changes = Vec::new();
        for (r_off, line) in tsv.lines().enumerate() {
            let row = self.active_cell.row.saturating_add(r_off as u32);
            if row >= MAX_ROWS {
                break;
            }
            for (c_off, cell_val) in line.split('\t').enumerate() {
                let col = self.active_cell.col.saturating_add(c_off as u32);
                if col >= MAX_COLS {
                    break;
                }
                let old = self.state.get_cell_input(self.active_sheet, row, col);
                let new_val = cell_val.to_string();
                if old != new_val {
                    changes.push((row, col, old, new_val));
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

    /// 导出当前选区为 TSV 剪贴板文本。
    pub fn copy_selection_tsv(&self) -> String {
        self.state.export_range_tsv(self.active_sheet, self.selection)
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
            self.selection = CellRange::single(self.active_cell);
            self.scroll_x = 0.0;
            self.scroll_y = 0.0;
        }
    }

    /// 新建工作表并自动切换激活。
    pub fn add_sheet(&mut self) -> usize {
        let idx = self.state.add_sheet();
        self.select_sheet(idx);
        idx
    }

    /// 移动活动单元格（支持方向键、Tab、Enter 导航）。
    pub fn move_active_cell(&mut self, d_row: i32, d_col: i32, extend_selection: bool) {
        let next_row = (self.active_cell.row as i64 + d_row as i64)
            .clamp(0, (MAX_ROWS - 1) as i64) as u32;
        let next_col = (self.active_cell.col as i64 + d_col as i64)
            .clamp(0, (MAX_COLS - 1) as i64) as u32;
        let next = CellCoord::new(next_row, next_col);
        if extend_selection {
            self.selection.end = next;
        } else {
            self.active_cell = next;
            self.selection = CellRange::single(next);
        }
    }

    /// 读取当前活动单元格公式栏内容。
    pub fn active_formula_bar_text(&self) -> String {
        self.state
            .get_cell_input(self.active_sheet, self.active_cell.row, self.active_cell.col)
    }

    /// 读取当前活动单元格样式。
    pub fn active_cell_style(&self) -> CellStyle {
        self.state
            .get_cell_style(self.active_sheet, self.active_cell.row, self.active_cell.col)
    }

    /// 查询渲染数据。
    pub fn cell_render_data(&self, row: u32, col: u32) -> CellRenderData {
        self.state.get_cell_render_data(self.active_sheet, row, col)
    }

    /// 查询全部工作表摘要。
    pub fn sheets_meta(&self) -> Vec<SheetMetaInfo> {
        self.state.sheets_meta()
    }

    /// 计算当前选区状态栏统计指标。
    pub fn selection_stats(&self) -> SelectionStats {
        self.state.selection_stats(self.active_sheet, self.selection)
    }
}
