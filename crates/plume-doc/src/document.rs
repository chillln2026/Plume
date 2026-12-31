//! Word 文档可撤销命令集与面向上层 UI 的 [`WordDocument`] 控制器。

use std::path::{Path, PathBuf};

use anyhow::Result;
use plume_core::{Command, PlumeError, PlumeResult, UndoStack};

use crate::model::{DocStats, ParagraphStyleKind, ParagraphView, TextAlignKind, WordState};

/// 段落文本修改命令。
#[derive(Debug)]
struct EditParagraphTextCmd {
    index: usize,
    old_text: String,
    new_text: String,
}

impl Command<WordState> for EditParagraphTextCmd {
    fn label(&self) -> &str {
        "编辑段落"
    }

    fn execute(&mut self, target: &mut WordState) -> Result<()> {
        target.set_paragraph_text(self.index, &self.new_text)?;
        Ok(())
    }

    fn undo(&mut self, target: &mut WordState) -> Result<()> {
        target.set_paragraph_text(self.index, &self.old_text)?;
        Ok(())
    }
}

/// Word 文档控制器，封装 `rdocx` 状态、撤销重做栈、活动段落与缩放标尺状态。
pub struct WordDocument {
    /// 底层 Word 文档状态。
    pub state: WordState,
    /// 可逆编辑历史栈。
    undo_stack: UndoStack<WordState>,
    /// 当前选中段落索引。
    pub active_paragraph: usize,
    /// 磁盘关联路径。
    pub file_path: Option<PathBuf>,
    /// 文档标题。
    pub title: String,
    /// 页面缩放比例（`1.0` 表示 100%）。
    pub zoom: f32,
    /// 是否显示顶部水平标尺。
    pub show_ruler: bool,
}

impl WordDocument {
    /// 创建空白 Word 文档。
    pub fn new_blank(title: impl Into<String>) -> Self {
        Self::from_state(WordState::new_blank(), title.into(), None)
    }

    /// 创建内置中文排版示例文档。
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
        Self {
            state,
            undo_stack: UndoStack::new(500),
            active_paragraph: 0,
            file_path,
            title,
            zoom: 1.0,
            show_ruler: true,
        }
    }

    /// 保存至关联路径。
    pub fn save(&mut self) -> PlumeResult<()> {
        let Some(path) = self.file_path.clone() else {
            return Err(PlumeError::Document("文档尚未指定保存路径".to_string()));
        };
        self.save_as(path)
    }

    /// 另存为指定 `.docx` 路径。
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

    /// 提交段落文本修改并入撤销栈。
    pub fn commit_paragraph_text(&mut self, index: usize, new_text: impl Into<String>) -> Result<()> {
        let new_text = new_text.into();
        let old_text = self.state.paragraph_text(index);
        if old_text == new_text {
            return Ok(());
        }
        let cmd = EditParagraphTextCmd {
            index,
            old_text,
            new_text,
        };
        self.undo_stack.execute(Box::new(cmd), &mut self.state)
    }

    /// 在当前段落后追加新段落。
    pub fn add_paragraph_after_active(&mut self, text: &str) {
        let insert_idx = (self.active_paragraph + 1).min(self.state.paragraph_count());
        self.state.insert_paragraph(insert_idx, text);
        self.active_paragraph = insert_idx;
    }

    /// 设置当前活动段落样式。
    pub fn set_active_style(&mut self, style: ParagraphStyleKind) {
        self.state.set_paragraph_style(self.active_paragraph, style);
    }

    /// 设置当前活动段落对齐方式。
    pub fn set_active_alignment(&mut self, align: TextAlignKind) {
        self.state
            .set_paragraph_alignment(self.active_paragraph, align);
    }

    /// 设置当前活动段落中文字号（0.1 磅为单位）。
    pub fn set_active_font_size(&mut self, tenth_pt: u16) {
        self.state
            .set_paragraph_font_size(self.active_paragraph, tenth_pt);
    }

    /// 切换当前段落加粗。
    pub fn toggle_bold(&mut self) {
        self.state.toggle_paragraph_bold(self.active_paragraph);
    }

    /// 切换当前段落斜体。
    pub fn toggle_italic(&mut self) {
        self.state.toggle_paragraph_italic(self.active_paragraph);
    }

    /// 切换当前段落下划线。
    pub fn toggle_underline(&mut self) {
        self.state.toggle_paragraph_underline(self.active_paragraph);
    }

    /// 撤销上一步文本修改。
    pub fn undo(&mut self) -> Result<Option<String>> {
        self.undo_stack.undo(&mut self.state)
    }

    /// 重做上一步撤销的文本修改。
    pub fn redo(&mut self) -> Result<Option<String>> {
        self.undo_stack.redo(&mut self.state)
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
        self.undo_stack.is_dirty()
    }

    /// 获取全部段落渲染视图。
    pub fn paragraphs_view(&self) -> Vec<ParagraphView> {
        self.state.paragraphs_view()
    }

    /// 获取实时文档统计。
    pub fn stats(&self) -> DocStats {
        self.state.stats()
    }
}
