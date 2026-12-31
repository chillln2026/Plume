//! 轻量 GPUI 原生单行/多行文本输入框控件，支持 Windows 中文 IME 精确定位、自动折行测高、光标选区与剪贴板操作。

use std::ops::Range;

use gpui::{
    App, AvailableSpace, Bounds, ClipboardItem, Context, CursorStyle, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    GlobalElementId, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, Pixels, Point, Rgba, SharedString, Size, Style, TextRun,
    UTF16Selection, UnderlineStyle, Window, WrappedLine, actions, div, fill, hsla, point,
    prelude::*, px, relative, rgb, rgba, size,
};
use unicode_segmentation::UnicodeSegmentation;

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
    ]);
}

/// 文本输入框对外发出的交互事件。
#[derive(Debug, Clone)]
pub enum TextInputEvent {
    /// 文本内容发生变化。
    Changed(String),
    /// 用户按下 Enter 提交编辑。
    Submitted(String),
    /// 用户按下 Tab 或 Shift+Tab 提交并跳转。
    TabSubmitted { value: String, shift: bool },
    /// 用户按下 Escape 取消编辑。
    Cancelled,
}

/// 轻量自研 GPUI 文本输入框（同时支持单行公式/查找编辑与多行自动折行 Word 段落编辑）。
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
    /// 是否启用多行自动折行并按内容自动撑开高度（Word 段落与表格单元格编辑开启）。
    pub multiline: bool,
    /// 光标与选区主题强调色（表格绿 `#1D6F42` / 文字蓝 `#2B579A`）。
    pub accent_color: Rgba,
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
            multiline: false,
            accent_color: rgb(0x1D6F42),
        }
    }

    /// 计算当前配置下的单行视觉行高（像素）。
    #[inline]
    fn computed_line_height(&self) -> Pixels {
        let mult = if self.multiline { 1.55 } else { 1.38 };
        px((self.font_size_px * mult).max(self.font_size_px + 5.0))
    }

    /// 读取当前完整文本。
    pub fn text(&self) -> &str {
        self.content.as_ref()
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
        self.content = next;
        self.selected_range = len..len;
        self.selection_reversed = false;
        self.marked_range = None;
        self.scroll_x = px(0.0);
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
            self.move_to(0, window, cx);
            return;
        }
        if let Some(ref wrapped) = self.last_wrapped {
            let lh = self.last_line_height;
            let cur = clamp_char_boundary(&wrapped.text, self.cursor_offset());
            if let Some(pos) = wrapped.position_for_index(cur, lh) {
                if pos.y >= lh * 0.5 {
                    let target_pt = point(pos.x, (pos.y - lh).max(px(0.0)) + lh * 0.5);
                    let idx = match wrapped.closest_index_for_position(target_pt, lh) {
                        Ok(i) | Err(i) => i,
                    };
                    self.move_to(idx, window, cx);
                } else {
                    self.move_to(0, window, cx);
                }
            }
        }
    }

    fn down(&mut self, _: &InputDown, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline {
            self.move_to(self.content.len(), window, cx);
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
                } else {
                    self.move_to(self.content.len(), window, cx);
                }
            }
        }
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

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let (Some(bounds), Some(wrapped)) = (self.last_bounds.as_ref(), self.last_wrapped.as_ref())
        else {
            return self.content.len();
        };
        let local_x = (position.x - bounds.left() + self.scroll_x).max(px(0.0));
        let local_y = if self.multiline {
            (position.y - bounds.top()).max(px(0.0))
        } else {
            px(0.0)
        };
        let idx = match wrapped.closest_index_for_position(point(local_x, local_y), self.last_line_height)
        {
            Ok(i) | Err(i) => i,
        };
        clamp_char_boundary(&self.content, idx)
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
        let x0 = (p0.x - self.scroll_x).max(px(0.0));
        let x1 = if (p1.y - p0.y).abs() < px(1.0) {
            (p1.x - self.scroll_x).max(x0 + px(1.5))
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

/// 构造当前输入框对应的 `TextRun` 列表（含 IME 组合态下划线标记）。
fn build_input_runs(
    content: &SharedString,
    placeholder: &SharedString,
    marked_range: Option<&Range<usize>>,
    style: &gpui::TextStyle,
) -> (SharedString, Vec<TextRun>) {
    let (display_text, text_color) = if content.is_empty() {
        (placeholder.clone(), hsla(0.0, 0.0, 0.52, 0.78))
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
        (display_text, runs)
    } else {
        (display_text, vec![base_run])
    }
}

struct InputTextElement {
    input: Entity<PlumeTextInput>,
}

struct InputPrepaint {
    wrapped: Option<WrappedLine>,
    line_height: Pixels,
    scroll_x: Pixels,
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
                        _ => None,
                    })
                    .unwrap_or(px(480.0))
                    .max(px(24.0));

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
                    input.marked_range.as_ref(),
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
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let font_size = px(input.font_size_px);
        let line_height = input.computed_line_height();
        let multiline = input.multiline;
        let accent = input.accent_color;
        let prev_scroll_x = input.scroll_x;

        let (display_text, runs) = build_input_runs(
            &content,
            &input.placeholder,
            input.marked_range.as_ref(),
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
            let cx_pos = bounds.left() + caret_pos.x - scroll_x;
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

            if (p0.y - p1.y).abs() < px(1.0) {
                selections.push(fill(
                    Bounds::from_corners(
                        point(bounds.left() + p0.x - scroll_x, base_y + p0.y),
                        point(bounds.left() + p1.x - scroll_x, base_y + p0.y + line_height),
                    ),
                    sel_fill,
                ));
            } else {
                // 跨行选区：首行至右端 + 中间整行 + 末行左端至选区尾
                selections.push(fill(
                    Bounds::from_corners(
                        point(bounds.left() + p0.x, base_y + p0.y),
                        point(bounds.right(), base_y + p0.y + line_height),
                    ),
                    sel_fill,
                ));
                let mut mid_y = p0.y + line_height;
                while mid_y + px(1.0) < p1.y {
                    selections.push(fill(
                        Bounds::from_corners(
                            point(bounds.left(), base_y + mid_y),
                            point(bounds.right(), base_y + mid_y + line_height),
                        ),
                        sel_fill,
                    ));
                    mid_y += line_height;
                }
                selections.push(fill(
                    Bounds::from_corners(
                        point(bounds.left(), base_y + p1.y),
                        point(bounds.left() + p1.x, base_y + p1.y + line_height),
                    ),
                    sel_fill,
                ));
            }
        }

        InputPrepaint {
            wrapped,
            line_height,
            scroll_x,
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

        if let Some(wrapped) = prepaint.wrapped.take() {
            let _ = wrapped.paint(
                point(bounds.left() - prepaint.scroll_x, base_y),
                lh,
                gpui::TextAlign::Left,
                Some(bounds),
                window,
                cx,
            );
            self.input.update(cx, |input, _| {
                input.last_wrapped = Some(wrapped);
                input.last_line_height = lh;
                input.last_bounds = Some(bounds);
                input.scroll_x = prepaint.scroll_x;
            });
        } else {
            self.input.update(cx, |input, _| {
                input.last_wrapped = None;
                input.last_line_height = lh;
                input.last_bounds = Some(bounds);
                input.scroll_x = prepaint.scroll_x;
            });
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
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(InputTextElement { input: cx.entity() });

        base
    }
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
