//! Word 文档可撤销命令集与面向上层 UI 的 [`WordDocument`] 控制器。

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use anyhow::Result;
use plume_core::{ColorRgb, Command, PlumeError, PlumeResult, UndoStack};

use crate::layout::{
    CursorLocation, LazyPageLayout, locate_paragraph_cursor, paginate_lazy_with_setup,
};
use crate::model::{
    BodyBlockView, DocCursor, DocFloatingBox, DocFontSettings, DocNoteItem, DocRange, DocStats,
    FindMatch, PageMargins, PageSetup, ParagraphFormatSnapshot, ParagraphStyleKind, ParagraphView,
    TextAlignKind, WordState,
};
use crate::ooxml_aux::DocHeaderFooterView;

/// 单段文本修改命令（同时保存变更前后的 Run 列表，确保撤销/重做不丢失局部字符样式）。
#[derive(Debug)]
struct EditParagraphTextCmd {
    index: usize,
    old_runs: Vec<(String, DocFontSettings)>,
    new_runs: Vec<(String, DocFontSettings)>,
    fallback_font: DocFontSettings,
}

impl Command<WordState> for EditParagraphTextCmd {
    fn label(&self) -> &str {
        "编辑段落"
    }

    fn execute(&mut self, target: &mut WordState) -> Result<()> {
        target.restore_paragraph_runs(self.index, &self.new_runs, &self.fallback_font);
        Ok(())
    }

    fn undo(&mut self, target: &mut WordState) -> Result<()> {
        target.restore_paragraph_runs(self.index, &self.old_runs, &self.fallback_font);
        Ok(())
    }
}

/// 插入新段落命令（支持原子撤销删除）。
#[derive(Debug)]
struct InsertParagraphCmd {
    after_index: usize,
    text: String,
    inserted_index: usize,
}

impl Command<WordState> for InsertParagraphCmd {
    fn label(&self) -> &str {
        "插入段落"
    }

    fn execute(&mut self, target: &mut WordState) -> Result<()> {
        self.inserted_index = target.insert_paragraph_after(self.after_index, &self.text);
        Ok(())
    }

    fn undo(&mut self, target: &mut WordState) -> Result<()> {
        target.remove_paragraph(self.inserted_index);
        Ok(())
    }
}

/// 删除段落命令（支持撤销后精确恢复原段落内容）。
#[derive(Debug)]
struct DeleteParagraphCmd {
    index: usize,
    old_text: String,
}

impl Command<WordState> for DeleteParagraphCmd {
    fn label(&self) -> &str {
        "删除段落"
    }

    fn execute(&mut self, target: &mut WordState) -> Result<()> {
        target.remove_paragraph(self.index);
        Ok(())
    }

    fn undo(&mut self, target: &mut WordState) -> Result<()> {
        target.insert_paragraph_at(self.index, &self.old_text);
        Ok(())
    }
}

/// 批量查找替换命令（单次原子撤销可还原所有被替换的段落）。
#[derive(Debug)]
struct BatchReplaceTextCmd {
    changes: Vec<(usize, String, String)>,
}

impl Command<WordState> for BatchReplaceTextCmd {
    fn label(&self) -> &str {
        "查找替换"
    }

    fn execute(&mut self, target: &mut WordState) -> Result<()> {
        for (idx, _, new_text) in &self.changes {
            target.set_paragraph_text(*idx, new_text)?;
        }
        Ok(())
    }

    fn undo(&mut self, target: &mut WordState) -> Result<()> {
        for (idx, old_text, _) in &self.changes {
            target.set_paragraph_text(*idx, old_text)?;
        }
        Ok(())
    }
}

/// 跨段落或含换行符的全文连续范围替换命令（保留各段富文本 Run 与段落格式，单次原子撤销完整还原）。
#[derive(Debug)]
struct ReplaceDocRangeCmd {
    label: String,
    start_para: usize,
    old_first_snap: ParagraphFormatSnapshot,
    removed_tail_snaps: Vec<ParagraphFormatSnapshot>,
    new_first_runs: Vec<(String, DocFontSettings)>,
    first_fallback_font: DocFontSettings,
    inserted_tail_snaps: Vec<ParagraphFormatSnapshot>,
}

impl Command<WordState> for ReplaceDocRangeCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn execute(&mut self, target: &mut WordState) -> Result<()> {
        for _ in 0..self.removed_tail_snaps.len() {
            target.remove_paragraph(self.start_para + 1);
        }
        target.restore_paragraph_runs(
            self.start_para,
            &self.new_first_runs,
            &self.first_fallback_font,
        );
        for (i, snap) in self.inserted_tail_snaps.iter().enumerate() {
            target.insert_paragraph_after(self.start_para + i, "");
            target.restore_paragraph_full(self.start_para + i + 1, snap);
        }
        Ok(())
    }

    fn undo(&mut self, target: &mut WordState) -> Result<()> {
        for _ in 0..self.inserted_tail_snaps.len() {
            target.remove_paragraph(self.start_para + 1);
        }
        target.restore_paragraph_full(self.start_para, &self.old_first_snap);
        for (i, snap) in self.removed_tail_snaps.iter().enumerate() {
            target.insert_paragraph_after(self.start_para + i, "");
            target.restore_paragraph_full(self.start_para + i + 1, snap);
        }
        Ok(())
    }
}

/// 批量段落格式变更命令（支持加粗、斜体、下划线、字号、字体、颜色、对齐、缩进、行距与样式的原子 Ctrl+Z 撤销与重做）。
#[derive(Debug)]
struct FormatParagraphsCmd {
    label: String,
    changes: Vec<(usize, ParagraphFormatSnapshot, ParagraphFormatSnapshot)>,
}

impl Command<WordState> for FormatParagraphsCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn execute(&mut self, target: &mut WordState) -> Result<()> {
        for (idx, _, after) in &self.changes {
            target.restore_paragraph_format(*idx, after);
        }
        Ok(())
    }

    fn undo(&mut self, target: &mut WordState) -> Result<()> {
        for (idx, before, _) in &self.changes {
            target.restore_paragraph_format(*idx, before);
        }
        Ok(())
    }
}

/// 嵌入式表格单元格修改命令。
#[derive(Debug)]
struct EditTableCellCmd {
    table_index: usize,
    row: usize,
    col: usize,
    old_text: String,
    new_text: String,
}

impl Command<WordState> for EditTableCellCmd {
    fn label(&self) -> &str {
        "编辑表格单元格"
    }

    fn execute(&mut self, target: &mut WordState) -> Result<()> {
        target.set_table_cell_text(self.table_index, self.row, self.col, &self.new_text)?;
        Ok(())
    }

    fn undo(&mut self, target: &mut WordState) -> Result<()> {
        target.set_table_cell_text(self.table_index, self.row, self.col, &self.old_text)?;
        Ok(())
    }
}

/// 插入内嵌图片命令（支持原子 Ctrl+Z 撤销与 Ctrl+Y 重做，重做时复用已嵌入媒体关系零重复冗余）。
#[derive(Debug)]
struct InsertImageCmd {
    after_para: usize,
    create_new_para: bool,
    target_para: usize,
    bytes: Vec<u8>,
    filename: String,
    width_px: f32,
    height_px: f32,
    rel_id: Option<String>,
    inserted_run_index: usize,
    prev_align: Option<TextAlignKind>,
}

impl Command<WordState> for InsertImageCmd {
    fn label(&self) -> &str {
        "插入图片"
    }

    fn execute(&mut self, target: &mut WordState) -> Result<()> {
        let rel_id = match &self.rel_id {
            Some(id) if target.has_image_rel(id) => id.clone(),
            _ => {
                let id = target.embed_image_bytes(&self.bytes, &self.filename)?;
                self.rel_id = Some(id.clone());
                id
            }
        };
        if self.create_new_para {
            self.target_para = target.insert_paragraph_after(self.after_para, "");
            target.set_paragraph_alignment(self.target_para, TextAlignKind::Center);
        } else {
            self.target_para = self.after_para;
            if self.prev_align.is_none() {
                self.prev_align = target.paragraph_view(self.target_para).map(|p| p.alignment);
            }
            target.set_paragraph_alignment(self.target_para, TextAlignKind::Center);
        }
        self.inserted_run_index =
            target.append_picture_run(self.target_para, &rel_id, self.width_px, self.height_px)?;
        Ok(())
    }

    fn undo(&mut self, target: &mut WordState) -> Result<()> {
        if self.create_new_para {
            target.remove_paragraph(self.target_para);
        } else {
            let _ = target.remove_run_in_paragraph(self.target_para, self.inserted_run_index);
            if let Some(align) = self.prev_align {
                target.set_paragraph_alignment(self.target_para, align);
            }
        }
        Ok(())
    }
}

/// 调整图片显示尺寸命令（实时写回 OOXML EMU 尺寸，支持原子撤销/重做）。
#[derive(Debug)]
struct ResizeImageCmd {
    rel_id: String,
    old_width_px: f32,
    old_height_px: f32,
    new_width_px: f32,
    new_height_px: f32,
}

impl Command<WordState> for ResizeImageCmd {
    fn label(&self) -> &str {
        "调整图片大小"
    }

    fn execute(&mut self, target: &mut WordState) -> Result<()> {
        target.resize_image_by_rel_id(&self.rel_id, self.new_width_px, self.new_height_px)?;
        Ok(())
    }

    fn undo(&mut self, target: &mut WordState) -> Result<()> {
        target.resize_image_by_rel_id(&self.rel_id, self.old_width_px, self.old_height_px)?;
        Ok(())
    }
}

/// 替换图片二进制内容与等比高度命令（支持原子撤销/重做）。
#[derive(Debug)]
struct ReplaceImageCmd {
    rel_id: String,
    old_bytes: Vec<u8>,
    old_width_px: f32,
    old_height_px: f32,
    new_bytes: Vec<u8>,
    new_width_px: f32,
    new_height_px: f32,
}

impl Command<WordState> for ReplaceImageCmd {
    fn label(&self) -> &str {
        "替换图片"
    }

    fn execute(&mut self, target: &mut WordState) -> Result<()> {
        target.replace_image_by_rel_id(&self.rel_id, &self.new_bytes)?;
        target.resize_image_by_rel_id(&self.rel_id, self.new_width_px, self.new_height_px)?;
        Ok(())
    }

    fn undo(&mut self, target: &mut WordState) -> Result<()> {
        target.replace_image_by_rel_id(&self.rel_id, &self.old_bytes)?;
        target.resize_image_by_rel_id(&self.rel_id, self.old_width_px, self.old_height_px)?;
        Ok(())
    }
}

/// 删除段落内图片 Run 命令（撤销时优先复用仍存活的关系，若已被 `rdocx` 回收则自动重新嵌入原图字节与尺寸）。
#[derive(Debug)]
struct DeleteImageCmd {
    para_index: usize,
    run_index: usize,
    rel_id: String,
    bytes: Vec<u8>,
    filename: String,
    width_px: f32,
    height_px: f32,
    remove_empty_para: bool,
    old_align: TextAlignKind,
}

impl Command<WordState> for DeleteImageCmd {
    fn label(&self) -> &str {
        "删除图片"
    }

    fn execute(&mut self, target: &mut WordState) -> Result<()> {
        if self.remove_empty_para && target.paragraph_count() > 1 {
            target.remove_paragraph(self.para_index);
        } else {
            target.remove_run_in_paragraph(self.para_index, self.run_index)?;
        }
        Ok(())
    }

    fn undo(&mut self, target: &mut WordState) -> Result<()> {
        if self.remove_empty_para {
            target.insert_paragraph_at(self.para_index, "");
            target.set_paragraph_alignment(self.para_index, self.old_align);
        }
        if !target.has_image_rel(&self.rel_id) {
            self.rel_id = target.embed_image_bytes(&self.bytes, &self.filename)?;
        }
        self.run_index = target.append_picture_run(
            self.para_index,
            &self.rel_id,
            self.width_px,
            self.height_px,
        )?;
        Ok(())
    }
}

/// Word 文档控制器，封装 `rdocx` 状态、撤销重做栈、活动段落、页边距与按需懒分页窗口。
pub struct WordDocument {
    /// 底层 Word 文档状态。
    pub state: WordState,
    /// 可逆编辑历史栈。
    undo_stack: UndoStack<WordState>,
    /// 当前选中段落索引。
    pub active_paragraph: usize,
    /// 当前激活的嵌入式表格索引（供表格工具条高亮）。
    pub active_table: Option<usize>,
    /// 磁盘关联路径。
    pub file_path: Option<PathBuf>,
    /// 文档标题。
    pub title: String,
    /// 页面缩放比例（`1.0` 表示 100%）。
    pub zoom: f32,
    /// 是否显示顶部水平标尺。
    pub show_ruler: bool,
    /// 页面页边距配置（默认从 `.docx` 的 `<w:sectPr><w:pgMar>` 读取，支持常规 / 窄 / 宽切换并写回）。
    pub page_margins: PageMargins,
    /// 页面逻辑宽度（96 DPI，从 `<w:pgSz>` 读取，默认 A4 `794px`）。
    pub page_width_px: f32,
    /// 页面逻辑高度（96 DPI，从 `<w:pgSz>` 读取，默认 A4 `1123px`）。
    pub page_height_px: f32,
    /// 中文文档网格行跨度（磅，从 `<w:docGrid w:linePitch>` 读取）。
    pub doc_grid_line_pitch_pt: Option<f32>,
    /// 节分栏数（默认 `1` 栏，支持 `1..=4`）。
    pub column_count: u8,
    /// 分栏间距（像素）。
    pub column_space_px: f32,
    /// 是否显示左侧行号。
    pub show_line_numbers: bool,
    /// 主节页眉文本缓存。
    header_text: Option<String>,
    /// 主节页脚文本缓存。
    footer_text: Option<String>,
    /// 主节页眉富视图（含对齐与页眉内嵌图片）。
    header_view: Option<DocHeaderFooterView>,
    /// 主节页脚富视图（含对齐与页脚内嵌图片）。
    footer_view: Option<DocHeaderFooterView>,
    /// 文档脚注与尾注条目缓存。
    notes: Vec<(i32, String)>,
    /// 结构化脚注与尾注列表（区分脚注/尾注及超链接样式）。
    doc_notes: Vec<DocNoteItem>,
    /// 懒分页当前已展开排版的页数上限（首屏优先排版前 4 页，滚动按需增量扩展）。
    pub rendered_page_limit: usize,
    /// 非撤销栈格式/表格结构变更脏标记（确保仅修改格式或插表后退出同样触发未保存提示）。
    format_dirty: bool,
    /// 正文块快照缓存（避免每帧绘制重复走全文档 OOXML 样式继承解析）。
    body_blocks_cache: RefCell<Option<Vec<BodyBlockView>>>,
    /// 页面级绝对定位浮动对象缓存（背景底图、装饰形状与定位文本框）。
    floating_boxes_cache: RefCell<Option<(PageSetup, Vec<DocFloatingBox>)>>,
    /// 按 `(rendered_page_limit, PageSetup)` 键化的懒分页布局缓存。
    layout_cache: RefCell<Option<(usize, PageSetup, LazyPageLayout)>>,
}

impl WordDocument {
    /// 创建空白 Word 文档。
    pub fn new_blank(title: impl Into<String>) -> Self {
        Self::from_state(WordState::new_blank(), title.into(), None)
    }

    /// 创建内置中文排版与嵌入式表格示例文档。
    pub fn new_welcome_sample() -> Self {
        Self::from_state(
            WordState::new_welcome_sample(),
            "Plume架构白皮书.docx".to_string(),
            None,
        )
    }

    /// 从本地 `.docx` 文件打开文档。
    pub fn open(path: impl AsRef<Path>) -> PlumeResult<Self> {
        let path = path.as_ref();
        let state = WordState::open_file(path)?;
        let title = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("未命名文档.docx")
            .to_string();
        Ok(Self::from_state(state, title, Some(path.to_path_buf())))
    }

    fn from_state(state: WordState, title: String, file_path: Option<PathBuf>) -> Self {
        let setup = state.page_setup();
        let header_text = state.header_text();
        let footer_text = state.footer_text();
        let header_view = state.header_view();
        let footer_view = state.footer_view();
        let notes = state.notes();
        let doc_notes = state.doc_notes();
        let starts_with_table = state.first_body_block_is_table();
        Self {
            state,
            undo_stack: UndoStack::new(500),
            active_paragraph: 0,
            active_table: starts_with_table.then_some(0),
            file_path,
            title,
            zoom: 1.0,
            show_ruler: true,
            page_margins: setup.margins,
            page_width_px: setup.width_px,
            page_height_px: setup.height_px,
            doc_grid_line_pitch_pt: setup.doc_grid_line_pitch_pt,
            column_count: setup.column_count,
            column_space_px: setup.column_space_px,
            show_line_numbers: setup.show_line_numbers,
            header_text,
            footer_text,
            header_view,
            footer_view,
            notes,
            doc_notes,
            rendered_page_limit: 4,
            format_dirty: false,
            body_blocks_cache: RefCell::new(None),
            floating_boxes_cache: RefCell::new(None),
            layout_cache: RefCell::new(None),
        }
    }

    /// 清除正文视图与懒分页布局缓存（任何文档内容/样式/表格修改后调用）。
    #[inline]
    pub fn invalidate_layout_cache(&self) {
        *self.body_blocks_cache.borrow_mut() = None;
        *self.floating_boxes_cache.borrow_mut() = None;
        *self.layout_cache.borrow_mut() = None;
    }

    /// 返回缓存的主节页眉纯文本。
    #[inline]
    pub fn header_text(&self) -> Option<&str> {
        self.header_text.as_deref()
    }

    /// 返回缓存的主节页脚纯文本。
    #[inline]
    pub fn footer_text(&self) -> Option<&str> {
        self.footer_text.as_deref()
    }

    /// 返回缓存的主节页眉富视图（含对齐与页眉图片）。
    #[inline]
    pub fn header_view(&self) -> Option<&DocHeaderFooterView> {
        self.header_view.as_ref()
    }

    /// 返回缓存的主节页脚富视图（含对齐与页脚图片）。
    #[inline]
    pub fn footer_view(&self) -> Option<&DocHeaderFooterView> {
        self.footer_view.as_ref()
    }

    /// 返回缓存的文档脚注与尾注条目列表。
    #[inline]
    pub fn notes(&self) -> &[(i32, String)] {
        &self.notes
    }

    /// 返回结构化脚注与尾注列表（区分脚注/尾注及超链接标记）。
    #[inline]
    pub fn doc_notes(&self) -> &[DocNoteItem] {
        &self.doc_notes
    }

    /// 切换页面页边距预设并同步写回 `.docx` 底层 `<w:sectPr><w:pgMar>`。
    pub fn set_page_margins(&mut self, margins: PageMargins) {
        self.page_margins = margins;
        self.state.set_page_margins(margins);
        self.format_dirty = true;
        *self.layout_cache.borrow_mut() = None;
    }

    /// 返回当前生效的完整页面配置（纸张尺寸、页边距、多栏、行号与文档网格）。
    pub fn effective_page_setup(&self) -> PageSetup {
        PageSetup {
            width_px: self.page_width_px,
            height_px: self.page_height_px,
            margins: self.page_margins,
            doc_grid_line_pitch_pt: self.doc_grid_line_pitch_pt,
            column_count: self.column_count,
            column_space_px: self.column_space_px,
            show_line_numbers: self.show_line_numbers,
        }
    }

    /// 保存至关联路径。
    pub fn save(&mut self) -> PlumeResult<()> {
        let Some(path) = self.file_path.clone() else {
            return Err(PlumeError::Document("文档尚未指定保存路径".to_string()));
        };
        self.save_as(path)
    }

    /// 另存为指定 `.docx` 路径并清除脏标记。
    pub fn save_as(&mut self, path: impl AsRef<Path>) -> PlumeResult<()> {
        let path = path.as_ref();
        self.state.save_file(path)?;
        self.file_path = Some(path.to_path_buf());
        if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
            self.title = name.to_string();
        }
        self.undo_stack.mark_saved();
        self.format_dirty = false;
        Ok(())
    }

    /// 提交段落文本修改并入撤销栈（整段替换为单一文本，同时保留撤销还原原始多 Run 的能力）。
    pub fn commit_paragraph_text(&mut self, index: usize, new_text: impl Into<String>) -> Result<()> {
        let new_text = new_text.into();
        let old_text = self.state.paragraph_text(index);
        if old_text == new_text {
            return Ok(());
        }
        let old_runs = self.state.capture_paragraph_runs(index);
        let fallback_font = self
            .state
            .paragraph_view(index)
            .map(|v| v.to_font_settings())
            .unwrap_or_default();
        let new_runs = if new_text.is_empty() {
            Vec::new()
        } else {
            vec![(new_text, fallback_font.clone())]
        };
        let cmd = EditParagraphTextCmd {
            index,
            old_runs,
            new_runs,
            fallback_font,
        };
        let res = self.undo_stack.execute(Box::new(cmd), &mut self.state);
        self.invalidate_layout_cache();
        res
    }

    /// 跨段落连续范围替换（统一承载整篇文档打字、跨段删除、Enter 分段、Backspace/Delete 合并与多行粘贴，完整保留富文本 Run 与原子 Ctrl+Z 撤销）。
    pub fn replace_doc_range(&mut self, range: DocRange, replacement: &str) -> Result<DocCursor> {
        let p_count = self.state.paragraph_count();
        if p_count == 0 {
            return Ok(DocCursor::default());
        }
        let (mut start, mut end) = range.ordered();
        start.para = start.para.min(p_count - 1);
        end.para = end.para.min(p_count - 1);

        let first_old = self.state.paragraph_text(start.para);
        let last_old = if end.para == start.para {
            first_old.clone()
        } else {
            self.state.paragraph_text(end.para)
        };
        start.offset = clamp_utf8_boundary(&first_old, start.offset);
        end.offset = clamp_utf8_boundary(&last_old, end.offset);

        let normalized = replacement.replace("\r\n", "\n").replace('\r', "\n");
        let parts: Vec<&str> = normalized.split('\n').collect();

        // 快速路径：单段内且不含换行符（保留段内其它未触及 Run 的独立字符样式）
        if start.para == end.para && parts.len() == 1 {
            let new_cursor = DocCursor::new(start.para, start.offset + parts[0].len());
            if start.offset == end.offset && parts[0].is_empty() {
                self.active_paragraph = start.para;
                return Ok(new_cursor);
            }
            let old_runs = self.state.capture_paragraph_runs(start.para);
            let fallback_font = self
                .state
                .paragraph_view(start.para)
                .map(|v| v.to_font_settings())
                .unwrap_or_default();
            self.state.splice_paragraph_text_preserving_runs(
                start.para,
                start.offset,
                end.offset,
                parts[0],
            )?;
            let new_runs = self.state.capture_paragraph_runs(start.para);
            if new_runs != old_runs {
                self.state
                    .restore_paragraph_runs(start.para, &old_runs, &fallback_font);
                let cmd = EditParagraphTextCmd {
                    index: start.para,
                    old_runs,
                    new_runs,
                    fallback_font,
                };
                self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
                self.invalidate_layout_cache();
            }
            self.active_paragraph = start.para;
            return Ok(new_cursor);
        }

        let Some(old_first_snap) = self.state.capture_paragraph_format(start.para) else {
            return Ok(DocCursor::default());
        };
        let mut removed_tail_snaps = Vec::new();
        for p in (start.para + 1)..=end.para {
            if let Some(snap) = self.state.capture_paragraph_format(p) {
                removed_tail_snaps.push(snap);
            }
        }

        let active_font = self
            .state
            .font_at_doc_range(DocRange::collapsed(start));
        let prefix_runs = slice_runs_range(&old_first_snap.runs, 0, start.offset);
        let last_runs = removed_tail_snaps
            .last()
            .map(|s| s.runs.as_slice())
            .unwrap_or(old_first_snap.runs.as_slice());
        let suffix_runs = slice_runs_range(last_runs, end.offset, last_old.len());

        let (new_first_runs, inserted_tail_snaps, new_cursor) = if parts.len() == 1 {
            let mut merged = prefix_runs;
            if !parts[0].is_empty() {
                merged.push((parts[0].to_string(), active_font.clone()));
            }
            merged.extend(suffix_runs);
            (
                merged,
                Vec::new(),
                DocCursor::new(start.para, start.offset + parts[0].len()),
            )
        } else {
            let mut new_first = prefix_runs;
            if !parts[0].is_empty() {
                new_first.push((parts[0].to_string(), active_font.clone()));
            }
            let mut base_tail = old_first_snap.clone();
            base_tail.paragraph.page_break_before = false;
            base_tail.font = active_font.clone();

            let mut tails = Vec::with_capacity(parts.len() - 1);
            for mid in &parts[1..parts.len() - 1] {
                let mut snap = base_tail.clone();
                snap.runs = if mid.is_empty() {
                    Vec::new()
                } else {
                    vec![((*mid).to_string(), active_font.clone())]
                };
                tails.push(snap);
            }
            let last_part = *parts.last().unwrap_or(&"");
            let mut last_snap = base_tail;
            let mut last_tail_runs = Vec::new();
            if !last_part.is_empty() {
                last_tail_runs.push((last_part.to_string(), active_font.clone()));
            }
            last_tail_runs.extend(suffix_runs);
            if let Some((_, first_f)) = last_tail_runs.first() {
                last_snap.font = first_f.clone();
            }
            last_snap.runs = last_tail_runs;
            tails.push(last_snap);

            let final_para = start.para + tails.len();
            let final_off = last_part.len();
            (new_first, tails, DocCursor::new(final_para, final_off))
        };

        let label = if parts.len() > 1 {
            "分段/粘贴多段"
        } else if !removed_tail_snaps.is_empty() {
            "跨段编辑"
        } else {
            "编辑文档"
        };

        let first_fallback_font = old_first_snap.font.clone();
        let cmd = ReplaceDocRangeCmd {
            label: label.to_string(),
            start_para: start.para,
            old_first_snap,
            removed_tail_snaps,
            new_first_runs,
            first_fallback_font,
            inserted_tail_snaps,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
        self.invalidate_layout_cache();
        self.active_paragraph = new_cursor
            .para
            .min(self.state.paragraph_count().saturating_sub(1));
        Ok(new_cursor)
    }

    /// 查询指定选区起点（或光标处）的有效字符级字体属性（供工具栏、迷你工具栏与「字体」对话框精确回显）。
    pub fn font_at_range(&self, range: DocRange) -> DocFontSettings {
        self.state.font_at_doc_range(range)
    }

    /// 仅对指定选区（段内局部文字或跨段局部选区）应用字符级格式修改并写入原子撤销栈：
    /// - 当 `range` 非空时：**严格仅修改被选中的 UTF-8 字节区间**，同段未选中的前后文字样式保持原样；
    /// - 当 `range` 为空时（仅光标定位未拖选）：作用于光标所在整段，空段同步更新段落 mark 样式。
    pub fn apply_char_format_to_range(
        &mut self,
        label: impl Into<String>,
        range: DocRange,
        mut f: impl FnMut(&mut DocFontSettings),
    ) {
        let count = self.state.paragraph_count();
        if count == 0 {
            return;
        }
        if range.is_empty() {
            let p = range.head.para.min(count - 1);
            self.apply_to_para_span_labeled(label, (p, p), |st, idx| {
                let len = st.paragraph_text(idx).len();
                if len > 0 {
                    st.format_paragraph_byte_range(idx, 0, len, &mut f);
                } else if let Some(view) = st.paragraph_view(idx) {
                    let mut font = view.to_font_settings();
                    f(&mut font);
                    st.apply_font_settings(idx, &font);
                }
            });
            return;
        }

        let (mut start, mut end) = range.ordered();
        start.para = start.para.min(count - 1);
        end.para = end.para.min(count - 1);
        let norm = DocRange::new(start, end);

        self.apply_to_para_span_labeled(label, (start.para, end.para), |st, p| {
            let len = st.paragraph_text(p).len();
            if let Some(br) = norm.byte_range_in_para(p, len) {
                if br.start < br.end {
                    st.format_paragraph_byte_range(p, br.start, br.end, &mut f);
                } else if len == 0 && p > start.para && p < end.para {
                    if let Some(view) = st.paragraph_view(p) {
                        let mut font = view.to_font_settings();
                        f(&mut font);
                        st.apply_font_settings(p, &font);
                    }
                }
            }
        });
    }

    /// 提取指定跨段选区对应的纯文本内容（段落间以 `\r\n` 分隔，供复制/剪切使用）。
    pub fn extract_range_text(&self, range: DocRange) -> String {
        if range.is_empty() {
            return String::new();
        }
        let p_count = self.state.paragraph_count();
        if p_count == 0 {
            return String::new();
        }
        let (mut start, mut end) = range.ordered();
        start.para = start.para.min(p_count - 1);
        end.para = end.para.min(p_count - 1);
        if start.para == end.para {
            let txt = self.state.paragraph_text(start.para);
            let s = clamp_utf8_boundary(&txt, start.offset);
            let e = clamp_utf8_boundary(&txt, end.offset).max(s);
            return txt[s..e].to_string();
        }
        let mut lines = Vec::with_capacity(end.para - start.para + 1);
        for p in start.para..=end.para {
            let txt = self.state.paragraph_text(p);
            if p == start.para {
                let s = clamp_utf8_boundary(&txt, start.offset);
                lines.push(txt[s..].to_string());
            } else if p == end.para {
                let e = clamp_utf8_boundary(&txt, end.offset);
                lines.push(txt[..e].to_string());
            } else {
                lines.push(txt);
            }
        }
        lines.join("\r\n")
    }

    /// 对跨段落闭区间批量应用格式修改操作并写入原子撤销栈（确保框选多段后点击加粗/字号/对齐同时生效且支持 Ctrl+Z 撤销）。
    pub fn apply_to_para_span(
        &mut self,
        span: (usize, usize),
        mut f: impl FnMut(&mut WordState, usize),
    ) {
        self.apply_to_para_span_labeled("设置段落格式", span, |st, p| f(st, p));
    }

    /// 带撤销标签的跨段落格式变更提交（自动采集前后格式快照并写入撤销栈）。
    pub fn apply_to_para_span_labeled(
        &mut self,
        label: impl Into<String>,
        span: (usize, usize),
        mut f: impl FnMut(&mut WordState, usize),
    ) {
        let count = self.state.paragraph_count();
        if count == 0 {
            return;
        }
        let lo = span.0.min(span.1).min(count - 1);
        let hi = span.0.max(span.1).min(count - 1);
        let mut before_list = Vec::with_capacity(hi - lo + 1);
        for p in lo..=hi {
            if let Some(snap) = self.state.capture_paragraph_format(p) {
                before_list.push((p, snap));
            }
        }
        for p in lo..=hi {
            f(&mut self.state, p);
        }
        let mut changes = Vec::new();
        for (p, before) in before_list {
            if let Some(after) = self.state.capture_paragraph_format(p)
                && after != before
            {
                changes.push((p, before, after));
            }
        }
        if !changes.is_empty() {
            // 先回滚到变更前再经由 undo_stack.execute 统一落盘，确保撤销/重做与脏状态完全一致
            for (p, before, _) in &changes {
                self.state.restore_paragraph_format(*p, before);
            }
            let cmd = FormatParagraphsCmd {
                label: label.into(),
                changes,
            };
            let _ = self.undo_stack.execute(Box::new(cmd), &mut self.state);
            self.invalidate_layout_cache();
        }
    }

    /// 在当前段落后插入新段落（可撤销）。
    pub fn add_paragraph_after_active(&mut self, text: &str) {
        let cmd = InsertParagraphCmd {
            after_index: self.active_paragraph,
            text: text.to_string(),
            inserted_index: self.active_paragraph + 1,
        };
        if self
            .undo_stack
            .execute(Box::new(cmd), &mut self.state)
            .is_ok()
        {
            self.invalidate_layout_cache();
            self.active_paragraph =
                (self.active_paragraph + 1).min(self.state.paragraph_count().saturating_sub(1));
        }
    }

    /// 删除当前活动段落（至少保留 1 段，可撤销）。
    pub fn delete_active_paragraph(&mut self) -> Result<bool> {
        if self.state.paragraph_count() <= 1 {
            return Ok(false);
        }
        let idx = self
            .active_paragraph
            .min(self.state.paragraph_count().saturating_sub(1));
        let old_text = self.state.paragraph_text(idx);
        let cmd = DeleteParagraphCmd {
            index: idx,
            old_text,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
        self.invalidate_layout_cache();
        self.active_paragraph = idx.min(self.state.paragraph_count().saturating_sub(1));
        Ok(true)
    }

    /// 设置当前活动段落样式（正文 / 标题 1 / 标题 2 / 标题 3，支持撤销）。
    pub fn set_active_style(&mut self, style: ParagraphStyleKind) {
        let p = self.active_paragraph;
        self.apply_to_para_span_labeled("切换段落样式", (p, p), |st, idx| {
            st.set_paragraph_style(idx, style);
        });
    }

    /// 设置当前活动段落对齐方式（支持撤销）。
    pub fn set_active_alignment(&mut self, align: TextAlignKind) {
        let p = self.active_paragraph;
        self.apply_to_para_span_labeled("设置对齐方式", (p, p), |st, idx| {
            st.set_paragraph_alignment(idx, align);
        });
    }

    /// 设置当前活动段落中文字号（0.1 磅为单位，支持撤销）。
    pub fn set_active_font_size(&mut self, tenth_pt: u16) {
        let p = self.active_paragraph;
        self.apply_to_para_span_labeled("设置字号", (p, p), |st, idx| {
            st.set_paragraph_font_size(idx, tenth_pt);
        });
    }

    /// 设置当前活动段落字体族（支持撤销）。
    pub fn set_active_font_family(&mut self, font_name: &str) {
        let p = self.active_paragraph;
        self.apply_to_para_span_labeled("切换字体", (p, p), |st, idx| {
            st.set_paragraph_font_family(idx, font_name);
        });
    }

    /// 设置当前活动段落字体颜色（支持撤销）。
    pub fn set_active_text_color(&mut self, color: Option<ColorRgb>) {
        let p = self.active_paragraph;
        self.apply_to_para_span_labeled("设置文字颜色", (p, p), |st, idx| {
            st.set_paragraph_text_color(idx, color);
        });
    }

    /// 设置当前活动段落倍距行高（1.0 / 1.5 / 2.0，支持撤销）。
    pub fn set_active_line_spacing(&mut self, multiple: f32) {
        let p = self.active_paragraph;
        self.apply_to_para_span_labeled("设置行距", (p, p), |st, idx| {
            st.set_paragraph_line_spacing(idx, multiple);
        });
    }

    /// 切换当前活动段落中文两字符首行缩进（21pt，支持撤销）。
    pub fn toggle_active_first_line_indent(&mut self) -> bool {
        let p = self.active_paragraph;
        let cur = self
            .state
            .paragraph_view(p)
            .map(|v| v.first_line_indent_pt)
            .unwrap_or(0.0);
        let enable = cur <= 0.5;
        self.apply_to_para_span_labeled("切换首行缩进", (p, p), |st, idx| {
            st.set_paragraph_first_line_indent(idx, if enable { 21.0 } else { 0.0 });
        });
        enable
    }

    /// 增加或减少当前活动段落左缩进（每次 ±18pt，支持撤销）。
    pub fn adjust_active_left_indent(&mut self, increase: bool) {
        let p = self.active_paragraph;
        let delta = if increase { 18.0 } else { -18.0 };
        self.apply_to_para_span_labeled("调整左缩进", (p, p), |st, idx| {
            st.adjust_paragraph_left_indent(idx, delta);
        });
    }

    /// 切换当前活动段落前的分页符（支持撤销）。
    pub fn toggle_active_page_break(&mut self) -> bool {
        let p = self.active_paragraph;
        let mut after = false;
        self.apply_to_para_span_labeled("切换分页符", (p, p), |st, idx| {
            after = st.toggle_paragraph_page_break_before(idx);
        });
        after
    }

    /// 切换当前段落加粗（支持撤销）。
    pub fn toggle_bold(&mut self) {
        let p = self.active_paragraph;
        self.apply_to_para_span_labeled("切换加粗", (p, p), |st, idx| {
            st.toggle_paragraph_bold(idx);
        });
    }

    /// 切换当前段落斜体（支持撤销）。
    pub fn toggle_italic(&mut self) {
        let p = self.active_paragraph;
        self.apply_to_para_span_labeled("切换斜体", (p, p), |st, idx| {
            st.toggle_paragraph_italic(idx);
        });
    }

    /// 切换当前段落下划线（支持撤销）。
    pub fn toggle_underline(&mut self) {
        let p = self.active_paragraph;
        self.apply_to_para_span_labeled("切换下划线", (p, p), |st, idx| {
            st.toggle_paragraph_underline(idx);
        });
    }

    /// 切换指定段落区间的项目符号（`• `）或编号（`1. `）列表前缀（支持原子 Ctrl+Z 撤销）。
    pub fn toggle_list_prefix_for_span(&mut self, span: (usize, usize), numbered: bool) -> Result<bool> {
        let count = self.state.paragraph_count();
        if count == 0 {
            return Ok(false);
        }
        let lo = span.0.min(span.1).min(count - 1);
        let hi = span.0.max(span.1).min(count - 1);

        let all_already = (lo..=hi).all(|p| {
            let t = self.state.paragraph_text(p);
            if numbered {
                strip_numbered_prefix(&t).is_some()
            } else {
                t.starts_with("• ")
            }
        });

        let mut changes = Vec::new();
        for (offset, p) in (lo..=hi).enumerate() {
            let old = self.state.paragraph_text(p);
            let stripped = old
                .strip_prefix("• ")
                .or_else(|| strip_numbered_prefix(&old))
                .unwrap_or(&old);
            let next = if all_already {
                stripped.to_string()
            } else if numbered {
                format!("{}. {}", offset + 1, stripped)
            } else {
                format!("• {stripped}")
            };
            if next != old {
                changes.push((p, old, next));
            }
        }
        if changes.is_empty() {
            return Ok(false);
        }
        let cmd = BatchReplaceTextCmd { changes };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
        self.invalidate_layout_cache();
        Ok(!all_already)
    }

    // ==================== 嵌入式表格控制 ====================

    /// 在当前段落后插入新表格，并设为激活表格。
    pub fn insert_table_after_active(&mut self, rows: usize, cols: usize) -> usize {
        let idx = self
            .state
            .insert_table_after_paragraph(self.active_paragraph, rows, cols);
        self.active_table = Some(idx);
        self.format_dirty = true;
        self.invalidate_layout_cache();
        idx
    }

    /// 提交表格单元格编辑（写入撤销栈）。
    pub fn commit_table_cell_text(
        &mut self,
        table_index: usize,
        row: usize,
        col: usize,
        new_text: impl Into<String>,
    ) -> Result<()> {
        let new_text = new_text.into();
        let old_text = self.state.table_cell_text(table_index, row, col);
        if old_text == new_text {
            return Ok(());
        }
        let cmd = EditTableCellCmd {
            table_index,
            row,
            col,
            old_text,
            new_text,
        };
        let res = self.undo_stack.execute(Box::new(cmd), &mut self.state);
        self.invalidate_layout_cache();
        res
    }

    /// 为指定表格追加一行。
    pub fn add_row_to_table(&mut self, table_index: usize) -> PlumeResult<usize> {
        let res = self.state.add_table_row(table_index)?;
        self.format_dirty = true;
        self.invalidate_layout_cache();
        Ok(res)
    }

    /// 删除指定表格末行。
    pub fn remove_last_row_from_table(&mut self, table_index: usize) -> PlumeResult<bool> {
        let cur = self
            .body_blocks_view()
            .into_iter()
            .find_map(|b| match b {
                BodyBlockView::Table(t) if t.table_index == table_index => Some(t.rows.len()),
                _ => None,
            })
            .unwrap_or(0);
        if cur <= 1 {
            return Ok(false);
        }
        let ok = self.state.remove_table_row(table_index, cur - 1)?;
        if ok {
            self.format_dirty = true;
            self.invalidate_layout_cache();
        }
        Ok(ok)
    }

    /// 为指定表格追加一列。
    pub fn add_col_to_table(&mut self, table_index: usize) -> PlumeResult<()> {
        self.state.add_table_column(table_index)?;
        self.format_dirty = true;
        self.invalidate_layout_cache();
        Ok(())
    }

    /// 删除指定表格。
    pub fn delete_table(&mut self, table_index: usize) -> bool {
        let ok = self.state.remove_table(table_index);
        if ok {
            self.format_dirty = true;
            self.invalidate_layout_cache();
            if self.active_table == Some(table_index) {
                self.active_table = None;
            }
        }
        ok
    }

    // ==================== 图片插入与交互式编辑 ====================

    /// 计算当前页面的正文可用宽度（96 DPI 像素，供图片自适应排版与百分比预设使用）。
    pub fn content_width_px(&self) -> f32 {
        (self.page_width_px - self.page_margins.left_px - self.page_margins.right_px)
            .clamp(220.0, 1200.0)
    }

    /// 在当前活动段落（空段直接放入；非空段在其下方自动新起居中图片段）插入图片并写入撤销栈，返回 `(para_idx, img_idx)`。
    pub fn insert_image_at_active(
        &mut self,
        bytes: Vec<u8>,
        filename: &str,
    ) -> Result<(usize, usize)> {
        let (nat_w, nat_h) = WordState::probe_image_dimensions_px(&bytes);
        let max_w = (self.content_width_px() * 0.90).max(160.0);
        let max_h = ((self.page_height_px
            - self.page_margins.top_px
            - self.page_margins.bottom_px)
            * 0.65)
            .max(180.0);
        let scale = (max_w / nat_w.max(1.0)).min(max_h / nat_h.max(1.0)).min(1.0);
        let width_px = (nat_w * scale).clamp(32.0, max_w).round();
        let height_px = (nat_h * scale).clamp(32.0, max_h).round();

        let p_count = self.state.paragraph_count();
        let active = self.active_paragraph.min(p_count.saturating_sub(1));
        let active_view = self.state.paragraph_view(active);
        let create_new_para = active_view.as_ref().is_some_and(|v| {
            !v.text.trim().is_empty() || !v.images.is_empty()
        });
        let target_para = if create_new_para { active + 1 } else { active };

        let cmd = InsertImageCmd {
            after_para: active,
            create_new_para,
            target_para,
            bytes,
            filename: filename.to_string(),
            width_px,
            height_px,
            rel_id: None,
            inserted_run_index: 0,
            prev_align: None,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
        self.invalidate_layout_cache();
        let final_para = target_para.min(self.state.paragraph_count().saturating_sub(1));
        self.active_paragraph = final_para;
        let img_idx = self
            .state
            .paragraph_view(final_para)
            .map(|p| p.images.len().saturating_sub(1))
            .unwrap_or(0);
        Ok((final_para, img_idx))
    }

    /// 精确修改指定段落中第 `img_index` 张图片的显示宽高（96 DPI 像素，支持 Ctrl+Z 撤销并持久化至 `.docx`）。
    pub fn resize_image(
        &mut self,
        para_index: usize,
        img_index: usize,
        new_width_px: f32,
        new_height_px: f32,
    ) -> Result<()> {
        let Some(para) = self.state.paragraph_view(para_index) else {
            return Ok(());
        };
        let Some(im) = para.images.get(img_index) else {
            return Ok(());
        };
        let max_w = self.content_width_px();
        let nw = new_width_px.clamp(32.0, max_w).round();
        let nh = new_height_px.clamp(24.0, 1100.0).round();
        if (nw - im.width_px).abs() < 0.5 && (nh - im.height_px).abs() < 0.5 {
            return Ok(());
        }
        let cmd = ResizeImageCmd {
            rel_id: im.rel_id.clone(),
            old_width_px: im.width_px,
            old_height_px: im.height_px,
            new_width_px: nw,
            new_height_px: nh,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
        self.invalidate_layout_cache();
        Ok(())
    }

    /// 按比例因子缩放图片（锁定原始宽高比，例如 `1.15` 放大 / `0.85` 缩小）。
    pub fn scale_image_by_factor(
        &mut self,
        para_index: usize,
        img_index: usize,
        factor: f32,
    ) -> Result<()> {
        let Some(im) = self
            .state
            .paragraph_view(para_index)
            .and_then(|p| p.images.into_iter().nth(img_index))
        else {
            return Ok(());
        };
        let aspect = (im.height_px / im.width_px.max(1.0)).clamp(0.05, 20.0);
        let max_w = self.content_width_px();
        let nw = (im.width_px * factor).clamp(32.0, max_w);
        let nh = (nw * aspect).clamp(24.0, 960.0);
        let final_w = (nh / aspect).clamp(32.0, max_w);
        self.resize_image(para_index, img_index, final_w, nh)
    }

    /// 将图片宽度设置为正文栏宽的指定比例（如 `0.25` / `0.5` / `0.75` / `1.0`，自动锁定纵横比）。
    pub fn set_image_width_ratio(
        &mut self,
        para_index: usize,
        img_index: usize,
        ratio: f32,
    ) -> Result<()> {
        let Some(im) = self
            .state
            .paragraph_view(para_index)
            .and_then(|p| p.images.into_iter().nth(img_index))
        else {
            return Ok(());
        };
        let aspect = (im.height_px / im.width_px.max(1.0)).clamp(0.05, 20.0);
        let max_w = self.content_width_px();
        let nw = (max_w * ratio.clamp(0.15, 1.0)).clamp(32.0, max_w);
        let nh = (nw * aspect).clamp(24.0, 960.0);
        self.resize_image(para_index, img_index, nw, nh)
    }

    /// 将图片恢复为自身原始像素尺寸（若超过页宽则等比收敛至页面正文宽）。
    pub fn reset_image_original_size(
        &mut self,
        para_index: usize,
        img_index: usize,
    ) -> Result<()> {
        let Some(im) = self
            .state
            .paragraph_view(para_index)
            .and_then(|p| p.images.into_iter().nth(img_index))
        else {
            return Ok(());
        };
        let (nat_w, nat_h) = WordState::probe_image_dimensions_px(&im.bytes);
        let max_w = self.content_width_px();
        let scale = (max_w / nat_w.max(1.0)).min(1.0);
        self.resize_image(para_index, img_index, nat_w * scale, nat_h * scale)
    }

    /// 设置图片所在段落的水平对齐方式（左对齐 / 居中 / 右对齐，可撤销）。
    pub fn set_image_alignment(&mut self, para_index: usize, align: TextAlignKind) {
        self.apply_to_para_span_labeled("设置图片对齐", (para_index, para_index), |st, idx| {
            st.set_paragraph_alignment(idx, align);
        });
    }

    /// 替换指定图片的内容（保持当前宽度并按新图纵横比自动适配高度，支持 Ctrl+Z 撤销）。
    pub fn replace_image(
        &mut self,
        para_index: usize,
        img_index: usize,
        new_bytes: Vec<u8>,
    ) -> Result<()> {
        let Some(im) = self
            .state
            .paragraph_view(para_index)
            .and_then(|p| p.images.into_iter().nth(img_index))
        else {
            return Ok(());
        };
        let (nat_w, nat_h) = WordState::probe_image_dimensions_px(&new_bytes);
        let aspect = (nat_h / nat_w.max(1.0)).clamp(0.05, 20.0);
        let max_w = self.content_width_px();
        let nw = im.width_px.clamp(32.0, max_w);
        let nh = (nw * aspect).clamp(24.0, 960.0);

        let cmd = ReplaceImageCmd {
            rel_id: im.rel_id.clone(),
            old_bytes: (*im.bytes).clone(),
            old_width_px: im.width_px,
            old_height_px: im.height_px,
            new_bytes,
            new_width_px: nw,
            new_height_px: nh,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
        self.invalidate_layout_cache();
        Ok(())
    }

    /// 删除指定段落中的第 `img_index` 张图片（若该段无其它文字与图片且非末段，自动收拢空段；完整支持 Ctrl+Z 撤销）。
    pub fn delete_image(&mut self, para_index: usize, img_index: usize) -> Result<bool> {
        let Some(para) = self.state.paragraph_view(para_index) else {
            return Ok(false);
        };
        let Some(im) = para.images.get(img_index) else {
            return Ok(false);
        };
        let remove_empty_para =
            para.text.trim().is_empty() && para.images.len() == 1 && self.state.paragraph_count() > 1;
        let ext = match im.format {
            crate::model::DocImageFormat::Png => "png",
            crate::model::DocImageFormat::Jpeg => "jpg",
            crate::model::DocImageFormat::Gif => "gif",
            crate::model::DocImageFormat::Webp => "webp",
            crate::model::DocImageFormat::Bmp => "bmp",
            crate::model::DocImageFormat::Svg => "svg",
            crate::model::DocImageFormat::Unknown => "png",
        };
        let cmd = DeleteImageCmd {
            para_index,
            run_index: im.run_index,
            rel_id: im.rel_id.clone(),
            bytes: (*im.bytes).clone(),
            filename: format!("restored.{ext}"),
            width_px: im.width_px,
            height_px: im.height_px,
            remove_empty_para,
            old_align: para.alignment,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
        self.invalidate_layout_cache();
        self.active_paragraph = para_index.min(self.state.paragraph_count().saturating_sub(1));
        Ok(true)
    }

    // ==================== 查找与替换 ====================

    /// 检索全篇文档中的匹配位置列表。
    pub fn find_matches(&self, needle: &str, case_sensitive: bool) -> Vec<FindMatch> {
        self.state.find_matches(needle, case_sensitive)
    }

    /// 替换单个命中项（写入撤销栈）。
    pub fn replace_single_match(&mut self, m: &FindMatch, replacement: &str) -> Result<bool> {
        let old = self.state.paragraph_text(m.para_index);
        if m.byte_end > old.len() || m.byte_start > m.byte_end {
            return Ok(false);
        }
        let next = format!("{}{}{}", &old[..m.byte_start], replacement, &old[m.byte_end..]);
        self.commit_paragraph_text(m.para_index, next)?;
        self.active_paragraph = m.para_index;
        Ok(true)
    }

    /// 全文批量查找替换（写入撤销栈，单步 Ctrl+Z 可完整还原），返回替换次数。
    pub fn replace_all_undoable(
        &mut self,
        needle: &str,
        replacement: &str,
        case_sensitive: bool,
    ) -> Result<usize> {
        let (changes, count) = self
            .state
            .compute_replace_all(needle, replacement, case_sensitive);
        if changes.is_empty() {
            return Ok(0);
        }
        let cmd = BatchReplaceTextCmd { changes };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)?;
        self.invalidate_layout_cache();
        Ok(count)
    }

    // ==================== 懒分页与状态查询 ====================

    /// 按需懒分页计算（命中缓存零重算，严格采用文档真实纸张、页边距、多栏与文档网格）。
    pub fn layout_pages(&self) -> LazyPageLayout {
        let setup = self.effective_page_setup();
        if let Some((lim, cached_setup, ref layout)) = *self.layout_cache.borrow()
            && lim == self.rendered_page_limit
            && cached_setup == setup
        {
            return layout.clone();
        }
        let blocks = self.body_blocks_view();
        let layout = paginate_lazy_with_setup(&blocks, setup, self.rendered_page_limit);
        *self.layout_cache.borrow_mut() = Some((self.rendered_page_limit, setup, layout.clone()));
        layout
    }

    /// 向后按需扩展懒分页窗口（每次增量排版 4 页）。
    pub fn load_more_pages(&mut self) {
        self.rendered_page_limit = self.rendered_page_limit.saturating_add(4);
    }

    /// 展开全部页面（用于“展开全部页”或全文跳转到末尾命中段落）。
    pub fn expand_all_pages(&mut self) {
        self.rendered_page_limit = usize::MAX / 2;
    }

    /// 计算活动段落与字符列对应的精确页码/行号/列号。
    pub fn cursor_location(&self, char_col: usize) -> CursorLocation {
        let layout = self.layout_pages();
        // 当文档以嵌入式表格开头且当前激活焦点停留在表内时，按该表格首页报告页码（避免首页误报末页）
        if let Some(t_idx) = self.active_table {
            for page in &layout.pages {
                if page.blocks.iter().any(|b| {
                    matches!(
                        b,
                        crate::layout::PageBlock::Table { table, .. } if table.table_index == t_idx
                    )
                }) {
                    return CursorLocation {
                        page: page.page_number,
                        total_pages: layout.estimated_total_pages.max(1),
                        section: 1,
                        line: 1,
                        col: char_col + 1,
                    };
                }
            }
        }
        locate_paragraph_cursor(&layout, self.active_paragraph, char_col)
    }

    /// 撤销上一步编辑。
    pub fn undo(&mut self) -> Result<Option<String>> {
        let res = self.undo_stack.undo(&mut self.state)?;
        self.invalidate_layout_cache();
        self.active_paragraph = self
            .active_paragraph
            .min(self.state.paragraph_count().saturating_sub(1));
        Ok(res)
    }

    /// 重做上一步撤销的编辑。
    pub fn redo(&mut self) -> Result<Option<String>> {
        let res = self.undo_stack.redo(&mut self.state)?;
        self.invalidate_layout_cache();
        self.active_paragraph = self
            .active_paragraph
            .min(self.state.paragraph_count().saturating_sub(1));
        Ok(res)
    }

    /// 是否可撤销。
    pub fn can_undo(&self) -> bool {
        self.undo_stack.can_undo()
    }

    /// 是否可重做。
    pub fn can_redo(&self) -> bool {
        self.undo_stack.can_redo()
    }

    /// 是否存在未保存更改。
    pub fn is_dirty(&self) -> bool {
        self.undo_stack.is_dirty() || self.format_dirty
    }

    /// 获取全部段落渲染视图（优先复用正文块缓存避免重复样式继承计算）。
    pub fn paragraphs_view(&self) -> Vec<ParagraphView> {
        self.body_blocks_view()
            .into_iter()
            .filter_map(|b| match b {
                BodyBlockView::Paragraph(p) => Some(p),
                _ => None,
            })
            .collect()
    }

    /// 获取页面级绝对定位浮动对象列表（背景底图、装饰边框形状与定位文本框，按 `(PageSetup)` 惰性缓存）。
    pub fn floating_boxes(&self) -> Vec<DocFloatingBox> {
        let setup = self.effective_page_setup();
        if let Some((cached_setup, ref list)) = *self.floating_boxes_cache.borrow()
            && cached_setup == setup
        {
            return list.clone();
        }
        let list = self.state.floating_boxes(&setup);
        *self.floating_boxes_cache.borrow_mut() = Some((setup, list.clone()));
        list
    }

    /// 获取有序正文块（段落 + 表格 + 文本框）渲染视图（带惰性缓存）。
    pub fn body_blocks_view(&self) -> Vec<BodyBlockView> {
        if let Some(ref cached) = *self.body_blocks_cache.borrow() {
            return cached.clone();
        }
        let blocks = self.state.body_blocks_view();
        *self.body_blocks_cache.borrow_mut() = Some(blocks.clone());
        blocks
    }

    /// 获取实时文档统计。
    pub fn stats(&self) -> DocStats {
        self.state.stats()
    }
}

/// 剥离行首有序编号前缀（如 `"1. "`、`"12. "`），返回正文切片。
fn strip_numbered_prefix(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i > 0 && i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1] == b' ' {
        Some(&s[i + 2..])
    } else {
        None
    }
}

/// 从段落富文本 Run 列表中按 UTF-8 字节区间 `[start..end]` 精确切片，保留各局部字符格式。
fn slice_runs_range(
    runs: &[(String, DocFontSettings)],
    start: usize,
    end: usize,
) -> Vec<(String, DocFontSettings)> {
    if start >= end {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cursor = 0usize;
    for (txt, font) in runs {
        let len = txt.len();
        let next = cursor + len;
        if next > start && cursor < end {
            let a = clamp_utf8_boundary(txt, start.saturating_sub(cursor));
            let b = clamp_utf8_boundary(txt, end.min(next) - cursor).max(a);
            if b > a {
                out.push((txt[a..b].to_string(), font.clone()));
            }
        }
        cursor = next;
    }
    out
}

/// 将字节偏移安全收敛到合法 UTF-8 字符边界。
#[inline]
fn clamp_utf8_boundary(s: &str, offset: usize) -> usize {
    let mut i = offset.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}
