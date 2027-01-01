//! 轻量 GPUI 原生单行/多行文本输入框控件，支持 Windows 中文 IME 精确定位、自动折行测高、光标选区与剪贴板操作。

use std::ops::Range;

use gpui::{
    App, AvailableSpace, Bounds, ClipboardItem, Context, CursorStyle, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    GlobalElementId, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, Pixels, Point, Rgba, SharedString, Size, Style, TextAlign, TextRun,
    UTF16Selection, UnderlineStyle, Window, WrappedLine, actions, div, fill, point,
    prelude::*, px, relative, rgb, rgba, size,
};
use plume_sheet::extract_formula_references;
use unicode_segmentation::UnicodeSegmentation;

use crate::sheet_canvas::FORMULA_REF_PALETTE;

actions!(
    plume_input,
    [
        InputBackspace,
        InputDelete,
        InputLeft,
        InputRight,
        InputUp,
        InputDown,
        InputSelectLeft,
        InputSelectRight,
        InputSelectAll,
        InputHome,
        InputEnd,
        InputPaste,
        InputCut,
        InputCopy,
        InputSubmit,
        InputTab,
        InputShiftTab,
        InputCancel,
        InputUndo,
        InputRedo,
        InputF4,
    ]
);

/// 注册文本输入框的全局快捷键绑定（限定在 `PlumeTextInput` 焦点上下文内生效）。
pub fn register_text_input_keybindings(cx: &mut App) {
    let ctx = Some("PlumeTextInput");
    cx.bind_keys([
        KeyBinding::new("backspace", InputBackspace, ctx),
        KeyBinding::new("delete", InputDelete, ctx),
        KeyBinding::new("left", InputLeft, ctx),
        KeyBinding::new("right", InputRight, ctx),
        KeyBinding::new("up", InputUp, ctx),
        KeyBinding::new("down", InputDown, ctx),
        KeyBinding::new("shift-left", InputSelectLeft, ctx),
        KeyBinding::new("shift-right", InputSelectRight, ctx),
        KeyBinding::new("ctrl-a", InputSelectAll, ctx),
        KeyBinding::new("ctrl-v", InputPaste, ctx),
        KeyBinding::new("ctrl-c", InputCopy, ctx),
        KeyBinding::new("ctrl-x", InputCut, ctx),
        KeyBinding::new("home", InputHome, ctx),
        KeyBinding::new("end", InputEnd, ctx),
        KeyBinding::new("enter", InputSubmit, ctx),
        KeyBinding::new("tab", InputTab, ctx),
        KeyBinding::new("shift-tab", InputShiftTab, ctx),
        KeyBinding::new("escape", InputCancel, ctx),
        KeyBinding::new("ctrl-z", InputUndo, ctx),
        KeyBinding::new("ctrl-y", InputRedo, ctx),
        KeyBinding::new("ctrl-shift-z", InputRedo, ctx),
        KeyBinding::new("f4", InputF4, ctx),
    ]);
}

/// 文本输入框对外发出的交互事件。
#[derive(Debug, Clone)]
pub enum TextInputEvent {
    /// 文本内容发生变化。
    Changed(String),
    /// 用户按下 Enter 提交编辑（或 Word 段落回车分段）。
    Submitted(String),
    /// 用户按下 Tab 或 Shift+Tab 提交并跳转。
    TabSubmitted { value: String, shift: bool },
    /// 用户按下 Escape 取消编辑。
    Cancelled,
    /// 多行模式下光标位于段首 `0` 且无选区时按下 Backspace（用于 Word 向上合并段落）。
    BackspaceAtStart,
    /// 多行模式下光标位于首行继续按上方向键（用于 Word 跨段向上移动光标）。
    MoveOutUp,
    /// 多行模式下光标位于末行继续按下方向键（用于 Word 跨段向下移动光标）。
    MoveOutDown,
    /// 用户在输入框聚焦状态下按下 `Ctrl+Z`（交由上层撤销或还原当前行内编辑）。
    Undo,
    /// 用户在输入框聚焦状态下按下 `Ctrl+Y` / `Ctrl+Shift+Z`（交由上层重做）。
    Redo,
    /// 用户按下 `F4` 切换公式光标处单元格引用的绝对/相对模式（`E6` -> `$E$6` -> `E$6` -> `$E6`）。
    CycleRefAbs,
    /// 用户通过鼠标点击主动聚焦了输入框（用于公式栏直接点击激活同步编辑态）。
    Focused,
}

/// 轻量自研 GPUI 文本输入框（同时支持单行公式/查找编辑与多行无边框所见即所得 Word 段落编辑）。
pub struct PlumeTextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_wrapped: Option<WrappedLine>,
    last_line_height: Pixels,
    last_bounds: Option<Bounds<Pixels>>,
    /// 单行模式下的水平滚动偏移（确保长公式末尾光标始终可见）。
    scroll_x: Pixels,
    is_selecting: bool,
    /// 自定义字体大小（像素），默认 `13.0`。
    pub font_size_px: f32,
    /// 可选自定义视觉行高（像素），用于与 Word 静态段落倍距行高完全像素对齐。
    pub custom_line_height_px: Option<f32>,
    /// 水平对齐方式（与 Word 段落的左对齐/居中/右对齐保持完全一致）。
    pub text_align: TextAlign,
    /// 是否启用多行自动折行并按内容自动撑开高度（Word 段落与表格单元格编辑开启）。
    pub multiline: bool,
    /// 光标颜色（默认深灰/主题强调色）。
    pub accent_color: Rgba,
    /// 首次进入编辑态时记录的鼠标点击坐标，首帧排版完成后直接将光标落点对准点击字间。
    pub pending_click_pos: Option<Point<Pixels>>,
    /// 是否启用 Excel 公式引用彩色高亮（公式栏与单元格原位编辑开启，使 `E6` 等引用与网格彩框同色呼应）。
    pub formula_highlight: bool,
    /// 单行模式下是否将 `↑` / `↓` 方向键作为 `MoveOutUp` / `MoveOutDown` 上抛（用于公式自动补全菜单键盘上下选择）。
    pub intercept_up_down: bool,
    /// 是否隐藏空态占位提示文本（用于表格单元格原位编辑，避免空单元格内露出公式栏占位提示语）。
    pub hide_placeholder: bool,
}

impl EventEmitter<TextInputEvent> for PlumeTextInput {}

impl PlumeTextInput {
    /// 创建带占位提示文本的新输入框（默认单行模式）。
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: SharedString::default(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_wrapped: None,
            last_line_height: px(20.0),
            last_bounds: None,
            scroll_x: px(0.0),
            is_selecting: false,
            font_size_px: 13.0,
            custom_line_height_px: None,
            text_align: TextAlign::Left,
            multiline: false,
            accent_color: rgb(0x1D6F42),
            pending_click_pos: None,
            formula_highlight: false,
            intercept_up_down: false,
            hide_placeholder: false,
        }
    }

    /// 计算当前配置下的单行视觉行高（像素）。
    #[inline]
    fn computed_line_height(&self) -> Pixels {
        if let Some(custom) = self.custom_line_height_px {
            return px(custom.max(self.font_size_px + 4.0));
        }
        let mult = if self.multiline { 1.55 } else { 1.38 };
        px((self.font_size_px * mult).max(self.font_size_px + 5.0))
    }

    /// 读取当前完整文本。
    pub fn text(&self) -> &str {
        self.content.as_ref()
    }

    /// 读取当前光标所在 UTF-8 字节偏移量。
    pub fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    /// 读取当前文本选区 UTF-8 字节范围。
    pub fn selected_range(&self) -> Range<usize> {
        self.selected_range.clone()
    }

    /// 以编程方式设置文本内容并将光标移至末尾。
    pub fn set_text(
        &mut self,
        text: impl Into<SharedString>,
        window: Option<&Window>,
        cx: &mut Context<Self>,
    ) {
        let next: SharedString = text.into();
        let len = next.len();
        self.set_text_with_cursor(next, len, window, cx);
    }

    /// 以编程方式设置文本内容并选中指定 UTF-8 字节范围（用于自动求和选中 `E3:E7` 便于直接改拖区域）。
    pub fn set_text_with_selection(
        &mut self,
        text: impl Into<SharedString>,
        sel: Range<usize>,
        window: Option<&Window>,
        cx: &mut Context<Self>,
    ) {
        let next: SharedString = text.into();
        let s = clamp_char_boundary(&next, sel.start);
        let e = clamp_char_boundary(&next, sel.end).max(s);
        self.content = next;
        self.selected_range = s..e;
        self.selection_reversed = false;
        self.marked_range = None;
        self.scroll_x = px(0.0);
        self.pending_click_pos = None;
        if let Some(w) = window {
            w.notify_text_input_changed(&self.focus_handle);
        }
        cx.notify();
    }

    /// 以编程方式设置文本内容并指定光标落点（自动安全对齐 UTF-8 字符边界）。
    pub fn set_text_with_cursor(
        &mut self,
        text: impl Into<SharedString>,
        cursor: usize,
        window: Option<&Window>,
        cx: &mut Context<Self>,
    ) {
        let next: SharedString = text.into();
        let clamped = clamp_char_boundary(&next, cursor);
        self.content = next;
        self.selected_range = clamped..clamped;
        self.selection_reversed = false;
        self.marked_range = None;
        self.scroll_x = px(0.0);
        self.pending_click_pos = None;
        if let Some(w) = window {
            w.notify_text_input_changed(&self.focus_handle);
        }
        cx.notify();
    }

    /// 在当前光标处插入文本。
    pub fn insert_text_at_cursor(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(None, text, window, cx);
    }

    fn left(&mut self, _: &InputLeft, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx);
        }
    }

    fn right(&mut self, _: &InputRight, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx);
        }
    }

    fn up(&mut self, _: &InputUp, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline {
            if self.intercept_up_down {
                cx.emit(TextInputEvent::MoveOutUp);
            } else {
                self.move_to(0, window, cx);
            }
            return;
        }
        if let Some(ref wrapped) = self.last_wrapped {
            let lh = self.last_line_height;
            let cur = clamp_char_boundary(&wrapped.text, self.cursor_offset());
            if let Some(pos) = wrapped.position_for_index(cur, lh)
                && pos.y >= lh * 0.5
            {
                let target_pt = point(pos.x, (pos.y - lh).max(px(0.0)) + lh * 0.5);
                let idx = match wrapped.closest_index_for_position(target_pt, lh) {
                    Ok(i) | Err(i) => i,
                };
                self.move_to(idx, window, cx);
                return;
            }
        }
        cx.emit(TextInputEvent::MoveOutUp);
    }

    fn down(&mut self, _: &InputDown, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline {
            if self.intercept_up_down {
                cx.emit(TextInputEvent::MoveOutDown);
            } else {
                self.move_to(self.content.len(), window, cx);
            }
            return;
        }
        if let Some(ref wrapped) = self.last_wrapped {
            let lh = self.last_line_height;
            let total_h = wrapped.size(lh).height;
            let cur = clamp_char_boundary(&wrapped.text, self.cursor_offset());
            if let Some(pos) = wrapped.position_for_index(cur, lh) {
                let next_y = pos.y + lh;
                if next_y < total_h {
                    let target_pt = point(pos.x, next_y + lh * 0.5);
                    let idx = match wrapped.closest_index_for_position(target_pt, lh) {
                        Ok(i) | Err(i) => i,
                    };
                    self.move_to(idx, window, cx);
                    return;
                }
            }
        }
        cx.emit(TextInputEvent::MoveOutDown);
    }

    fn select_left(&mut self, _: &InputSelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &InputSelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_all(&mut self, _: &InputSelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx);
    }

    fn home(&mut self, _: &InputHome, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &InputEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), window, cx);
    }

    fn backspace(&mut self, _: &InputBackspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                if self.multiline {
                    cx.emit(TextInputEvent::BackspaceAtStart);
                }
                return;
            }
            self.select_to(prev, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, _: &InputDelete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                return;
            }
            self.select_to(next, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn submit(&mut self, _: &InputSubmit, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Submitted(self.content.to_string()));
    }

    fn tab(&mut self, _: &InputTab, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::TabSubmitted {
            value: self.content.to_string(),
            shift: false,
        });
    }

    fn shift_tab(&mut self, _: &InputShiftTab, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::TabSubmitted {
            value: self.content.to_string(),
            shift: true,
        });
    }

    fn cancel(&mut self, _: &InputCancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Cancelled);
    }

    fn paste(&mut self, _: &InputPaste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let clean = text.replace(['\r', '\n'], " ");
            self.replace_text_in_range(None, &clean, window, cx);
        }
    }

    fn copy(&mut self, _: &InputCopy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }

    fn cut(&mut self, _: &InputCut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn undo(&mut self, _: &InputUndo, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Undo);
    }

    fn redo(&mut self, _: &InputRedo, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Redo);
    }

    fn cycle_ref_abs(&mut self, _: &InputF4, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::CycleRefAbs);
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        window.prevent_default();
        self.is_selecting = true;
        window.focus(&self.focus_handle, cx);
        let idx = self.index_for_mouse_position(event.position);
        if event.modifiers.shift {
            self.select_to(idx, window, cx);
        } else {
            self.move_to(idx, window, cx);
        }
        cx.emit(TextInputEvent::Focused);
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            let idx = self.index_for_mouse_position(event.position);
            self.select_to(idx, window, cx);
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        let clamped = clamp_char_boundary(&self.content, offset);
        self.selected_range = clamped..clamped;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let (Some(bounds), Some(wrapped)) = (self.last_bounds.as_ref(), self.last_wrapped.as_ref())
        else {
            return self.content.len();
        };
        hit_test_wrapped_index(
            wrapped,
            &self.content,
            bounds,
            position,
            self.last_line_height,
            self.multiline,
            self.text_align,
            self.scroll_x,
        )
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        let clamped = clamp_char_boundary(&self.content, offset);
        if self.selection_reversed {
            self.selected_range.start = clamped;
        } else {
            self.selected_range.end = clamped;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }
}

impl EntityInputHandler for PlumeTextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());

        let clean = new_text.replace(['\r', '\n'], "");
        let next = format!(
            "{}{}{}",
            &self.content[..range.start],
            clean,
            &self.content[range.end..]
        );
        self.content = next.clone().into();
        let caret = range.start + clean.len();
        self.selected_range = caret..caret;
        self.selection_reversed = false;
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(TextInputEvent::Changed(next));
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());

        let next = format!(
            "{}{}{}",
            &self.content[..range.start],
            new_text,
            &self.content[range.end..]
        );
        self.content = next.clone().into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let insert_start_u16 = self.offset_to_utf16(range.start);
        let inserted_len_u16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|sel| {
                self.range_from_utf16(
                    &(insert_start_u16 + sel.start.min(inserted_len_u16)
                        ..insert_start_u16 + sel.end.min(inserted_len_u16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(TextInputEvent::Changed(next));
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let lh = self.last_line_height;
        let fallback_top = bounds.top() + px(1.0);
        let fallback_bot = (fallback_top + lh).min(bounds.bottom().max(fallback_top + px(14.0)));

        // 首字符尚未完成首帧整形时返回精确锚框，避免中文 IME 候选框跳至屏幕左上角
        let Some(wrapped) = self.last_wrapped.as_ref() else {
            return Some(Bounds::from_corners(
                point(bounds.left(), fallback_top),
                point(bounds.left() + px(2.0), fallback_bot),
            ));
        };
        if self.content.is_empty() {
            return Some(Bounds::from_corners(
                point(bounds.left(), fallback_top),
                point(bounds.left() + px(2.0), fallback_bot),
            ));
        }

        let range = self.range_from_utf16(&range_utf16);
        let safe_start = clamp_char_boundary(&wrapped.text, range.start);
        let safe_end = clamp_char_boundary(&wrapped.text, range.end);
        let p0 = wrapped
            .position_for_index(safe_start, lh)
            .unwrap_or(point(px(0.0), px(0.0)));
        let p1 = wrapped.position_for_index(safe_end, lh).unwrap_or(p0);
        let y_off = if self.multiline {
            p0.y
        } else {
            ((bounds.size.height - lh) * 0.5).max(px(0.0))
        };
        let line_ix = line_index_for_y(p0.y, lh);
        let align_off = align_x_offset(
            self.text_align,
            bounds.size.width,
            visual_line_width(wrapped, line_ix),
        );
        let x0 = (align_off + p0.x - self.scroll_x).max(px(0.0));
        let x1 = if (p1.y - p0.y).abs() < px(1.0) {
            (align_off + p1.x - self.scroll_x).max(x0 + px(1.5))
        } else {
            x0 + px(2.0)
        };
        Some(Bounds::from_corners(
            point(bounds.left() + x0, bounds.top() + y_off),
            point(bounds.left() + x1, bounds.top() + y_off + lh),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point_pos: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let utf8_idx = self.index_for_mouse_position(point_pos);
        Some(self.offset_to_utf16(utf8_idx))
    }
}

/// 构造当前输入框对应的 `TextRun` 列表（含 IME 组合态下划线与可选 Excel 公式引用彩色高亮）。
fn build_input_runs(
    content: &SharedString,
    placeholder: &SharedString,
    hide_placeholder: bool,
    marked_range: Option<&Range<usize>>,
    formula_highlight: bool,
    style: &gpui::TextStyle,
) -> (SharedString, Vec<TextRun>) {
    let (display_text, text_color) = if content.is_empty() {
        if hide_placeholder {
            (SharedString::default(), style.color)
        } else {
            let mut ph = style.color;
            ph.a = 0.52;
            (placeholder.clone(), ph)
        }
    } else {
        (content.clone(), style.color)
    };

    let base_run = TextRun {
        len: display_text.len(),
        font: style.font(),
        color: text_color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };

    if let Some(marked) = marked_range
        && !content.is_empty()
    {
        let ms = marked.start.min(display_text.len());
        let me = marked.end.min(display_text.len()).max(ms);
        let runs = vec![
            TextRun {
                len: ms,
                ..base_run.clone()
            },
            TextRun {
                len: me - ms,
                underline: Some(UnderlineStyle {
                    color: Some(base_run.color),
                    thickness: px(1.0),
                    wavy: false,
                }),
                ..base_run.clone()
            },
            TextRun {
                len: display_text.len().saturating_sub(me),
                ..base_run
            },
        ]
        .into_iter()
        .filter(|r| r.len > 0)
        .collect();
        return (display_text, runs);
    }

    if formula_highlight && content.trim_start().starts_with('=') {
        let refs = extract_formula_references(content);
        if !refs.is_empty() {
            let mut runs = Vec::with_capacity(refs.len() * 2 + 1);
            let mut pos = 0usize;
            for href in refs {
                let rs = href.span.start.min(display_text.len());
                let re = href.span.end.min(display_text.len());
                if rs < pos || re <= rs {
                    continue;
                }
                if rs > pos {
                    runs.push(TextRun {
                        len: rs - pos,
                        ..base_run.clone()
                    });
                }
                let (fg_hex, bg_hex) =
                    FORMULA_REF_PALETTE[href.color_index % FORMULA_REF_PALETTE.len()];
                runs.push(TextRun {
                    len: re - rs,
                    color: rgb(fg_hex).into(),
                    background_color: Some(rgba(bg_hex).into()),
                    ..base_run.clone()
                });
                pos = re;
            }
            if pos < display_text.len() {
                runs.push(TextRun {
                    len: display_text.len() - pos,
                    ..base_run.clone()
                });
            }
            if !runs.is_empty() {
                return (display_text, runs);
            }
        }
    }

    (display_text, vec![base_run])
}

struct InputTextElement {
    input: Entity<PlumeTextInput>,
}

struct InputPrepaint {
    wrapped: Option<WrappedLine>,
    line_height: Pixels,
    text_align: TextAlign,
    scroll_x: Pixels,
    resolved_click_idx: Option<usize>,
    cursor: Option<PaintQuad>,
    selections: Vec<PaintQuad>,
}

impl gpui::Element for InputTextElement {
    type RequestLayoutState = gpui::TextStyle;
    type PrepaintState = InputPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        // 在 layout 阶段提前捕获当前父容器继承的字体与颜色样式（避免 Taffy 回调时栈已弹出）
        let inherited_style = window.text_style();
        let style_for_measure = inherited_style.clone();
        let input_entity = self.input.clone();
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.min_size.width = px(0.0).into();
        style.flex_grow = 1.0;

        // 使用实测布局：多行模式按可用宽度精确测算折行总高度，单行模式保证最小固有行高，彻底避免 0px 高度折叠
        let layout_id = window.request_measured_layout(
            style,
            move |known_dimensions, available_space, window, cx| {
                let input = input_entity.read(cx);
                let font_size = px(input.font_size_px);
                let line_height = input.computed_line_height();
                let multiline = input.multiline;
                let width = known_dimensions
                    .width
                    .or_else(|| match available_space.width {
                        AvailableSpace::Definite(w) => Some(w),
                        AvailableSpace::MinContent => Some(px(24.0)),
                        AvailableSpace::MaxContent => Some(if multiline { px(480.0) } else { px(120.0) }),
                    })
                    .unwrap_or(if multiline { px(480.0) } else { px(24.0) })
                    .max(px(16.0));

                if !multiline {
                    let h = known_dimensions
                        .height
                        .unwrap_or(line_height)
                        .max(line_height);
                    return Size { width, height: h };
                }

                let (display_text, runs) = build_input_runs(
                    &input.content,
                    &input.placeholder,
                    input.hide_placeholder,
                    input.marked_range.as_ref(),
                    input.formula_highlight,
                    &style_for_measure,
                );
                let measured_h = window
                    .text_system()
                    .shape_text(display_text, font_size, &runs, Some(width), None)
                    .ok()
                    .and_then(|mut lines| lines.drain(..).next())
                    .map(|wl| wl.size(line_height).height)
                    .unwrap_or(line_height)
                    .max(line_height);

                Size {
                    width,
                    height: known_dimensions.height.unwrap_or(measured_h).max(measured_h),
                }
            },
        );
        let _ = cx;
        (layout_id, inherited_style)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        inherited_style: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let mut selected_range = input.selected_range.clone();
        let mut cursor = input.cursor_offset();
        let font_size = px(input.font_size_px);
        let line_height = input.computed_line_height();
        let text_align = input.text_align;
        let multiline = input.multiline;
        let accent = input.accent_color;
        let prev_scroll_x = input.scroll_x;
        let pending_click = input.pending_click_pos;

        let (display_text, runs) = build_input_runs(
            &content,
            &input.placeholder,
            input.hide_placeholder,
            input.marked_range.as_ref(),
            input.formula_highlight,
            inherited_style,
        );

        let wrap_width = if multiline {
            Some(bounds.size.width.max(px(24.0)))
        } else {
            None
        };

        let wrapped = window
            .text_system()
            .shape_text(display_text, font_size, &runs, wrap_width, None)
            .ok()
            .and_then(|mut lines| lines.drain(..).next());

        // 首次点击静态段落进入编辑态时，首帧即把光标精准落在鼠标点击的字间，消除跳到段尾的割裂感
        let mut resolved_click_idx = None;
        if let (Some(click_pt), Some(wl)) = (pending_click, wrapped.as_ref()) {
            let idx = if content.is_empty() {
                0
            } else {
                hit_test_wrapped_index(
                    wl,
                    &content,
                    &bounds,
                    click_pt,
                    line_height,
                    multiline,
                    text_align,
                    if multiline { px(0.0) } else { prev_scroll_x },
                )
            };
            selected_range = idx..idx;
            cursor = idx;
            resolved_click_idx = Some(idx);
        }

        let mut scroll_x = if multiline { px(0.0) } else { prev_scroll_x };
        let caret_pos = if content.is_empty() {
            point(px(0.0), px(0.0))
        } else if let Some(ref wl) = wrapped {
            let safe_cur = clamp_char_boundary(&wl.text, cursor);
            wl.position_for_index(safe_cur, line_height)
                .unwrap_or(point(px(0.0), px(0.0)))
        } else {
            point(px(0.0), px(0.0))
        };

        // 单行超长公式/文本自动水平滚动以保持光标始终处于可视区
        if !multiline {
            let vis_w = (bounds.size.width - px(4.0)).max(px(16.0));
            if caret_pos.x - scroll_x > vis_w {
                scroll_x = caret_pos.x - vis_w;
            } else if caret_pos.x < scroll_x {
                scroll_x = caret_pos.x;
            }
            if content.is_empty() {
                scroll_x = px(0.0);
            }
        }

        let base_y = if multiline {
            bounds.top()
        } else {
            bounds.top() + ((bounds.size.height - line_height) * 0.5).max(px(0.0))
        };

        let mut selections = Vec::new();
        let mut cursor_quad = None;

        if selected_range.is_empty() {
            let caret_line_w = if content.is_empty() {
                px(0.0)
            } else if let Some(ref wl) = wrapped {
                visual_line_width(wl, line_index_for_y(caret_pos.y, line_height))
            } else {
                px(0.0)
            };
            let align_off = align_x_offset(text_align, bounds.size.width, caret_line_w);
            let cx_pos = (bounds.left() + align_off + caret_pos.x - scroll_x)
                .min((bounds.right() - px(1.5)).max(bounds.left()));
            let cy_pos = base_y + caret_pos.y + px(2.0);
            let ch = (line_height - px(4.0)).max(px(12.0));
            cursor_quad = Some(fill(
                Bounds::new(point(cx_pos, cy_pos), size(px(1.5), ch)),
                accent,
            ));
        } else if !content.is_empty()
            && let Some(ref wl) = wrapped
        {
            let sel_fill = rgba(0x2B579A38);
            let s0 = clamp_char_boundary(&wl.text, selected_range.start);
            let s1 = clamp_char_boundary(&wl.text, selected_range.end);
            let p0 = wl
                .position_for_index(s0, line_height)
                .unwrap_or(point(px(0.0), px(0.0)));
            let p1 = wl.position_for_index(s1, line_height).unwrap_or(p0);
            let l0 = line_index_for_y(p0.y, line_height);
            let l1 = line_index_for_y(p1.y, line_height);
            let off0 = align_x_offset(text_align, bounds.size.width, visual_line_width(wl, l0));
            let off1 = align_x_offset(text_align, bounds.size.width, visual_line_width(wl, l1));

            if (p0.y - p1.y).abs() < px(1.0) {
                selections.push(fill(
                    Bounds::from_corners(
                        point(bounds.left() + off0 + p0.x - scroll_x, base_y + p0.y),
                        point(
                            bounds.left() + off0 + p1.x - scroll_x,
                            base_y + p0.y + line_height,
                        ),
                    ),
                    sel_fill,
                ));
            } else {
                // 跨行选区：首行至行尾 + 中间整行 + 末行行首至选区尾
                let w0 = visual_line_width(wl, l0);
                selections.push(fill(
                    Bounds::from_corners(
                        point(bounds.left() + off0 + p0.x, base_y + p0.y),
                        point(bounds.left() + off0 + w0, base_y + p0.y + line_height),
                    ),
                    sel_fill,
                ));
                let mut cur_line = l0 + 1;
                while cur_line < l1 {
                    let mw = visual_line_width(wl, cur_line);
                    let moff = align_x_offset(text_align, bounds.size.width, mw);
                    let my = cur_line as f32 * line_height;
                    selections.push(fill(
                        Bounds::from_corners(
                            point(bounds.left() + moff, base_y + my),
                            point(bounds.left() + moff + mw, base_y + my + line_height),
                        ),
                        sel_fill,
                    ));
                    cur_line += 1;
                }
                selections.push(fill(
                    Bounds::from_corners(
                        point(bounds.left() + off1, base_y + p1.y),
                        point(bounds.left() + off1 + p1.x, base_y + p1.y + line_height),
                    ),
                    sel_fill,
                ));
            }
        }

        InputPrepaint {
            wrapped,
            line_height,
            text_align,
            scroll_x,
            resolved_click_idx,
            cursor: cursor_quad,
            selections,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        let multiline = self.input.read(cx).multiline;
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );

        for sel in prepaint.selections.drain(..) {
            window.paint_quad(sel);
        }

        let lh = prepaint.line_height;
        let base_y = if multiline {
            bounds.top()
        } else {
            bounds.top() + ((bounds.size.height - lh) * 0.5).max(px(0.0))
        };

        let resolved_idx = prepaint.resolved_click_idx.take();
        if let Some(wrapped) = prepaint.wrapped.take() {
            let _ = wrapped.paint(
                point(bounds.left() - prepaint.scroll_x, base_y),
                lh,
                prepaint.text_align,
                Some(bounds),
                window,
                cx,
            );
            self.input.update(cx, |input, _| {
                input.last_wrapped = Some(wrapped);
                input.last_line_height = lh;
                input.last_bounds = Some(bounds);
                input.scroll_x = prepaint.scroll_x;
                input.pending_click_pos = None;
                if let Some(idx) = resolved_idx {
                    input.selected_range = idx..idx;
                    input.selection_reversed = false;
                }
            });
        } else {
            self.input.update(cx, |input, _| {
                input.last_wrapped = None;
                input.last_line_height = lh;
                input.last_bounds = Some(bounds);
                input.scroll_x = prepaint.scroll_x;
                input.pending_click_pos = None;
            });
        }
        if resolved_idx.is_some() {
            window.notify_text_selection_changed(&focus_handle);
        }

        if focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }
    }
}

impl Focusable for PlumeTextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PlumeTextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let min_h = self.computed_line_height();
        let base = div()
            .w_full()
            .min_w_0()
            .min_h(min_h)
            .flex()
            .when(self.multiline, |d| d.flex_col().items_stretch())
            .when(!self.multiline, |d| d.flex_row().items_center().overflow_hidden())
            .key_context("PlumeTextInput")
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::shift_tab))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::cycle_ref_abs))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(InputTextElement { input: cx.entity() });

        base
    }
}

/// 根据视觉纵坐标计算所在折行行号（0 基）。
fn line_index_for_y(y: Pixels, line_height: Pixels) -> usize {
    let lh = f32::from(line_height).max(1.0);
    (f32::from(y).max(0.0) / lh).floor() as usize
}

/// 计算指定视觉折行的实际渲染像素宽度（用于居中/右对齐光标与选区精确对齐）。
fn visual_line_width(wl: &WrappedLine, line_ix: usize) -> Pixels {
    let start_x = if line_ix == 0 {
        px(0.0)
    } else if let Some(b) = wl.wrap_boundaries.get(line_ix - 1) {
        wl.unwrapped_layout
            .runs
            .get(b.run_ix)
            .and_then(|r| r.glyphs.get(b.glyph_ix))
            .map(|g| g.position.x)
            .unwrap_or(px(0.0))
    } else {
        return px(0.0);
    };
    let end_x = if let Some(b) = wl.wrap_boundaries.get(line_ix) {
        wl.unwrapped_layout
            .runs
            .get(b.run_ix)
            .and_then(|r| r.glyphs.get(b.glyph_ix))
            .map(|g| g.position.x)
            .unwrap_or(wl.unwrapped_layout.width)
    } else {
        wl.unwrapped_layout.width
    };
    (end_x - start_x).max(px(0.0))
}

/// 计算不同水平对齐方式下的行首水平像素偏移量（与 GPUI `WrappedLine::paint` 保持一致）。
fn align_x_offset(align: TextAlign, container_width: Pixels, line_width: Pixels) -> Pixels {
    match align {
        TextAlign::Left => px(0.0),
        TextAlign::Center => ((container_width - line_width) * 0.5).max(px(0.0)),
        TextAlign::Right => (container_width - line_width).max(px(0.0)),
    }
}

/// 将窗口鼠标坐标映射至 `WrappedLine` 中最接近的 UTF-8 字符边界索引（完整支持多行与居中/右对齐）。
#[allow(clippy::too_many_arguments)]
fn hit_test_wrapped_index(
    wrapped: &WrappedLine,
    content: &str,
    bounds: &Bounds<Pixels>,
    position: Point<Pixels>,
    line_height: Pixels,
    multiline: bool,
    text_align: TextAlign,
    scroll_x: Pixels,
) -> usize {
    let local_y = if multiline {
        (position.y - bounds.top()).max(px(0.0))
    } else {
        px(0.0)
    };
    let line_ix = line_index_for_y(local_y, line_height);
    let align_off = align_x_offset(
        text_align,
        bounds.size.width,
        visual_line_width(wrapped, line_ix),
    );
    let local_x = (position.x - bounds.left() - align_off + scroll_x).max(px(0.0));
    let idx = match wrapped.closest_index_for_position(point(local_x, local_y), line_height) {
        Ok(i) | Err(i) => i,
    };
    clamp_char_boundary(content, idx)
}

/// 将任意字节偏移安全收敛到合法 UTF-8 字符边界（用于中文 IME 组合框边界保护）。
fn clamp_char_boundary(s: &str, byte_offset: usize) -> usize {
    let mut idx = byte_offset.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_char_boundary_clamp_protects_chinese_ime_offsets() {
        let s = "中文IME测试";
        assert_eq!(clamp_char_boundary(s, 0), 0);
        assert_eq!(clamp_char_boundary(s, 1), 0);
        assert_eq!(clamp_char_boundary(s, 2), 0);
        assert_eq!(clamp_char_boundary(s, 3), 3);
        assert_eq!(clamp_char_boundary(s, 999), s.len());
    }
}
