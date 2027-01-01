//! Word 整篇文档连续直接编辑控制器与统一 GPUI DirectWrite 段落元素（支持跨段拖选、全选、回车分段、退格/删除跨段合并、多行粘贴与精准中文 IME）。

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, AvailableSpace, Bounds, ClipboardItem, Context, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font, GlobalElementId, Hsla,
    KeyBinding, LayoutId, PaintQuad, Pixels, Point, ShapedLine, SharedString, Size,
    StrikethroughStyle, Style, TextAlign, TextRun, TextStyle, UTF16Selection, UnderlineStyle,
    Window, WrappedLine, actions, div, fill, point, prelude::*, px, relative, rgba, size,
};
use plume_doc::{DocCursor, DocRange, is_kinsoku_no_end, is_kinsoku_no_start};
use rustc_hash::FxHashMap;
use unicode_segmentation::UnicodeSegmentation;

actions!(
    plume_doc_editor,
    [
        DocBackspace,
        DocDelete,
        DocEnter,
        DocTab,
        DocLeft,
        DocRight,
        DocUp,
        DocDown,
        DocSelectLeft,
        DocSelectRight,
        DocSelectUp,
        DocSelectDown,
        DocHome,
        DocEnd,
        DocSelectHome,
        DocSelectEnd,
        DocDocStart,
        DocDocEnd,
        DocSelectAll,
        DocCopy,
        DocCut,
        DocPaste,
        DocUndo,
        DocRedo,
        DocBold,
        DocItalic,
        DocUnderline,
        DocSave,
        DocSaveAs,
        DocFind,
        DocReplace,
        DocFontDialog,
        DocHyperlink,
        DocEscape,
    ]
);

/// 注册 Word 全文直接编辑器的全局快捷键绑定（限定在 `PlumeDocEditor` 焦点上下文内生效）。
pub fn register_doc_editor_keybindings(cx: &mut App) {
    let ctx = Some("PlumeDocEditor");
    cx.bind_keys([
        KeyBinding::new("backspace", DocBackspace, ctx),
        KeyBinding::new("delete", DocDelete, ctx),
        KeyBinding::new("enter", DocEnter, ctx),
        KeyBinding::new("tab", DocTab, ctx),
        KeyBinding::new("left", DocLeft, ctx),
        KeyBinding::new("right", DocRight, ctx),
        KeyBinding::new("up", DocUp, ctx),
        KeyBinding::new("down", DocDown, ctx),
        KeyBinding::new("shift-left", DocSelectLeft, ctx),
        KeyBinding::new("shift-right", DocSelectRight, ctx),
        KeyBinding::new("shift-up", DocSelectUp, ctx),
        KeyBinding::new("shift-down", DocSelectDown, ctx),
        KeyBinding::new("home", DocHome, ctx),
        KeyBinding::new("end", DocEnd, ctx),
        KeyBinding::new("shift-home", DocSelectHome, ctx),
        KeyBinding::new("shift-end", DocSelectEnd, ctx),
        KeyBinding::new("ctrl-home", DocDocStart, ctx),
        KeyBinding::new("ctrl-end", DocDocEnd, ctx),
        KeyBinding::new("ctrl-a", DocSelectAll, ctx),
        KeyBinding::new("ctrl-c", DocCopy, ctx),
        KeyBinding::new("ctrl-x", DocCut, ctx),
        KeyBinding::new("ctrl-v", DocPaste, ctx),
        KeyBinding::new("ctrl-z", DocUndo, ctx),
        KeyBinding::new("ctrl-y", DocRedo, ctx),
        KeyBinding::new("ctrl-shift-z", DocRedo, ctx),
        KeyBinding::new("ctrl-b", DocBold, ctx),
        KeyBinding::new("ctrl-i", DocItalic, ctx),
        KeyBinding::new("ctrl-u", DocUnderline, ctx),
        KeyBinding::new("ctrl-s", DocSave, ctx),
        KeyBinding::new("ctrl-shift-s", DocSaveAs, ctx),
        KeyBinding::new("ctrl-f", DocFind, ctx),
        KeyBinding::new("ctrl-h", DocReplace, ctx),
        KeyBinding::new("ctrl-d", DocFontDialog, ctx),
        KeyBinding::new("ctrl-k", DocHyperlink, ctx),
        KeyBinding::new("escape", DocEscape, ctx),
    ]);
}

/// Word 全文连续编辑器向主工作台发出的事件。
#[derive(Debug, Clone)]
pub enum DocEditorEvent {
    /// 对文档连续范围执行原子可撤销替换（涵盖输入、删除、回车分段、跨段合并与多行粘贴）。
    ReplaceRange {
        /// 若来自中文 IME 组合提交，先将目标段还原至组合前基准文本再写入撤销栈。
        restore_ime_base: Option<(usize, String)>,
        range: DocRange,
        text: String,
    },
    /// 中文 IME 拼音组合过程中的临时预览（不写入撤销栈）。
    ImePreview { para: usize, text: String },
    /// 取消 IME 组合态并恢复组合前文本。
    ImeRevert { para: usize, original_text: String },
    /// 光标或跨段选区发生变化（同步活动段落、水平标尺与状态栏行列号）。
    SelectionChanged(DocRange),
    /// 撤销 / 重做。
    Undo,
    Redo,
    /// 快捷格式（作用于当前选区覆盖的所有段落）。
    ToggleBold,
    ToggleItalic,
    ToggleUnderline,
    /// 保存 / 另存为。
    Save { save_as: bool },
    /// 打开查找 / 替换栏。
    OpenFind { focus_replace: bool },
    /// 打开 WPS「字体」对话框（`Ctrl+D`）。
    OpenFontDialog,
    /// 插入超链接（`Ctrl+K`）。
    InsertHyperlink,
    /// 按下 Escape 收起浮层或折叠选区。
    Escape,
}

/// 段落内单个字符级样式片段（直接映射到 DirectWrite `TextRun` 或混排字号 `ShapedLine`）。
#[derive(Clone, Debug)]
pub struct DocRenderRun {
    /// 在段落完整文本中的起始 UTF-8 字节偏移。
    pub byte_start: usize,
    /// 在段落完整文本中的结束 UTF-8 字节偏移。
    pub byte_end: usize,
    /// 字体族、字重（粗体）与字形（斜体）。
    pub font: Font,
    /// 有效渲染字号（已叠加缩放比例与上下标缩放）。
    pub font_size: Pixels,
    /// 字符前景色（已适配夜间护眼反转及隐藏透明度）。
    pub color: Hsla,
    /// 可选荧光笔背景色（已适配夜间柔化）。
    pub background_color: Option<Hsla>,
    /// 可选下划线线型。
    pub underline: Option<UnderlineStyle>,
    /// 可选删除线样式。
    pub strikethrough: Option<StrikethroughStyle>,
    /// 垂直基线偏移（正值下沉/下标，负值上浮/上标，像素）。
    pub y_shift: Pixels,
}

/// 混排字号或两端对齐视觉行内的单个已整形 Run 片段。
#[derive(Clone)]
pub struct MixedSegment {
    pub byte_start: usize,
    pub byte_end: usize,
    pub x_in_line: Pixels,
    pub y_shift: Pixels,
    /// 可选荧光笔背景色（用于两端对齐时自动桥接微字距缝隙，保持荧光笔连贯无裂纹）。
    pub background_color: Option<Hsla>,
    pub shaped: Rc<ShapedLine>,
}

/// 混排字号/上下标场景下的单条视觉折行（行内不同字号片段共享精确底基线对齐）。
#[derive(Clone)]
pub struct MixedVisualLine {
    pub byte_start: usize,
    pub byte_end: usize,
    pub y_top: Pixels,
    pub line_height: Pixels,
    pub max_ascent: Pixels,
    pub max_descent: Pixels,
    pub total_width: Pixels,
    pub is_first_line: bool,
    pub segments: Vec<MixedSegment>,
}

/// 单段经过 GPUI DirectWrite 整形后的屏幕布局快照（支持统一字号多 Run 与混排字号/上下标精确基线对齐及双向坐标映射）。
#[derive(Clone)]
pub struct ParaLayoutSnapshot {
    pub bounds: Bounds<Pixels>,
    pub line_height: Pixels,
    pub text_align: TextAlign,
    pub first_indent_px: Pixels,
    pub text: SharedString,
    /// 首行缩进且发生折行时，首行对应的 `WrappedLine`（同字号多 Run 快速路径）。
    pub first_line: Option<Rc<WrappedLine>>,
    /// 首行结束的 UTF-8 字节边界（`0` 表示未拆分，整段由 `rest_line` 渲染）。
    pub split_byte: usize,
    /// 剩余文本（或未拆分时的整段文本）对应的 `WrappedLine`（同字号多 Run 快速路径）。
    pub rest_line: Option<Rc<WrappedLine>>,
    /// 当段内存在不同字号或上下标/位置偏移时启用的逐行混排快照。
    pub mixed_lines: Option<Vec<MixedVisualLine>>,
}

impl ParaLayoutSnapshot {
    /// 返回指定段落内 UTF-8 字节偏移对应的局部视觉位置 `(x, y)`（含首行缩进与对齐补偿）。
    pub fn local_position_for_offset(&self, byte_offset: usize) -> Point<Pixels> {
        let lh = self.line_height;
        let clamped = clamp_char_boundary(&self.text, byte_offset);
        if self.text.is_empty() {
            let align_off = align_x_offset(
                self.text_align,
                (self.bounds.size.width - self.first_indent_px).max(px(0.0)),
                px(0.0),
            );
            return point(self.first_indent_px + align_off, px(0.0));
        }

        if let Some(ref lines) = self.mixed_lines {
            let (pt, _, _) = self.mixed_caret_metrics(lines, clamped);
            return pt;
        }

        if let Some(ref first) = self.first_line {
            if clamped < self.split_byte
                || (clamped == self.split_byte && self.rest_line.is_none())
            {
                let p = first
                    .position_for_index(clamped.min(first.text.len()), lh)
                    .unwrap_or(point(px(0.0), px(0.0)));
                let line_w = visual_line_width(first, 0);
                let avail = (self.bounds.size.width - self.first_indent_px).max(px(0.0));
                let align_off = align_x_offset(self.text_align, avail, line_w);
                return point(self.first_indent_px + align_off + p.x, px(0.0));
            }
            if let Some(ref rest) = self.rest_line {
                let rel = clamped.saturating_sub(self.split_byte);
                let p = rest
                    .position_for_index(rel.min(rest.text.len()), lh)
                    .unwrap_or(point(px(0.0), px(0.0)));
                let lix = line_index_for_y(p.y, lh);
                let align_off = align_x_offset(
                    self.text_align,
                    self.bounds.size.width,
                    visual_line_width(rest, lix),
                );
                return point(align_off + p.x, lh + p.y);
            }
        }

        if let Some(ref wl) = self.rest_line {
            let p = wl
                .position_for_index(clamped.min(wl.text.len()), lh)
                .unwrap_or(point(px(0.0), px(0.0)));
            let lix = line_index_for_y(p.y, lh);
            let indent = if lix == 0 {
                self.first_indent_px
            } else {
                px(0.0)
            };
            let avail = (self.bounds.size.width - indent).max(px(0.0));
            let align_off = align_x_offset(self.text_align, avail, visual_line_width(wl, lix));
            return point(indent + align_off + p.x, p.y);
        }

        point(self.first_indent_px, px(0.0))
    }

    /// 返回指定偏移所在视觉行的 `(局部左上坐标, 行高, 该位置字号)`，用于混排字号下的精确光标绘制与选区包围框。
    pub fn caret_metrics_for_offset(
        &self,
        byte_offset: usize,
        default_font_size: Pixels,
    ) -> (Point<Pixels>, Pixels, Pixels) {
        let clamped = clamp_char_boundary(&self.text, byte_offset);
        if let Some(ref lines) = self.mixed_lines {
            return self.mixed_caret_metrics(lines, clamped);
        }
        (
            self.local_position_for_offset(clamped),
            self.line_height,
            default_font_size,
        )
    }

    fn mixed_caret_metrics(
        &self,
        lines: &[MixedVisualLine],
        clamped: usize,
    ) -> (Point<Pixels>, Pixels, Pixels) {
        let Some(first_l) = lines.first() else {
            return (point(self.first_indent_px, px(0.0)), self.line_height, px(14.0));
        };
        let line = lines
            .iter()
            .find(|l| clamped < l.byte_end || (clamped == l.byte_end && l.byte_end == self.text.len()))
            .or_else(|| lines.last())
            .unwrap_or(first_l);

        let indent = if line.is_first_line {
            self.first_indent_px
        } else {
            px(0.0)
        };
        let avail = (self.bounds.size.width - indent).max(px(0.0));
        let line_x0 = indent + align_x_offset(self.text_align, avail, line.total_width);

        for seg in &line.segments {
            if clamped <= seg.byte_end {
                let rel = clamped.saturating_sub(seg.byte_start).min(seg.shaped.len());
                let x = line_x0 + seg.x_in_line + seg.shaped.x_for_index(rel);
                return (point(x, line.y_top), line.line_height, seg.shaped.font_size);
            }
        }
        if let Some(last_seg) = line.segments.last() {
            let x = line_x0 + last_seg.x_in_line + last_seg.shaped.width();
            return (point(x, line.y_top), line.line_height, last_seg.shaped.font_size);
        }
        (point(line_x0, line.y_top), line.line_height, px(14.0))
    }

    /// 将窗口绝对鼠标坐标映射为该段落内最接近的 UTF-8 字符边界字节偏移。
    pub fn hit_test_offset(&self, pos: Point<Pixels>) -> usize {
        if self.text.is_empty() {
            return 0;
        }
        let lh = self.line_height;
        let local_y = (pos.y - self.bounds.top()).max(px(0.0));

        if let Some(ref lines) = self.mixed_lines
            && !lines.is_empty()
        {
            let line = lines
                .iter()
                .find(|l| local_y < l.y_top + l.line_height)
                .or_else(|| lines.last())
                .unwrap();
            let indent = if line.is_first_line {
                self.first_indent_px
            } else {
                px(0.0)
            };
            let avail = (self.bounds.size.width - indent).max(px(0.0));
            let line_x0 = indent + align_x_offset(self.text_align, avail, line.total_width);
            let lx = (pos.x - self.bounds.left() - line_x0).max(px(0.0));

            for seg in &line.segments {
                let seg_end_x = seg.x_in_line + seg.shaped.width();
                if lx <= seg_end_x {
                    let rel = seg
                        .shaped
                        .closest_index_for_x((lx - seg.x_in_line).max(px(0.0)));
                    return clamp_char_boundary(&self.text, seg.byte_start + rel);
                }
            }
            return clamp_char_boundary(&self.text, line.byte_end);
        }

        if let Some(ref first) = self.first_line {
            if local_y < lh || self.rest_line.is_none() {
                let avail = (self.bounds.size.width - self.first_indent_px).max(px(0.0));
                let align_off = align_x_offset(self.text_align, avail, visual_line_width(first, 0));
                let lx = (pos.x - self.bounds.left() - self.first_indent_px - align_off).max(px(0.0));
                let idx = match first.closest_index_for_position(point(lx, px(0.0)), lh) {
                    Ok(i) | Err(i) => i,
                };
                return clamp_char_boundary(&self.text, idx.min(self.split_byte));
            }
            if let Some(ref rest) = self.rest_line {
                let rest_y = (local_y - lh).max(px(0.0));
                let lix = line_index_for_y(rest_y, lh);
                let align_off = align_x_offset(
                    self.text_align,
                    self.bounds.size.width,
                    visual_line_width(rest, lix),
                );
                let lx = (pos.x - self.bounds.left() - align_off).max(px(0.0));
                let rel = match rest.closest_index_for_position(point(lx, rest_y), lh) {
                    Ok(i) | Err(i) => i,
                };
                return clamp_char_boundary(&self.text, self.split_byte + rel);
            }
        }

        if let Some(ref wl) = self.rest_line {
            let lix = line_index_for_y(local_y, lh);
            let indent = if lix == 0 {
                self.first_indent_px
            } else {
                px(0.0)
            };
            let avail = (self.bounds.size.width - indent).max(px(0.0));
            let align_off = align_x_offset(self.text_align, avail, visual_line_width(wl, lix));
            let lx = (pos.x - self.bounds.left() - indent - align_off).max(px(0.0));
            let idx = match wl.closest_index_for_position(point(lx, local_y), lh) {
                Ok(i) | Err(i) => i,
            };
            return clamp_char_boundary(&self.text, idx);
        }

        self.text.len()
    }

    /// 返回指定偏移所在的视觉行序号（0 基）与各行中线纵坐标，用于上下方向键精确跨行。
    pub fn line_index_for_offset(&self, byte_offset: usize) -> usize {
        if let Some(ref lines) = self.mixed_lines {
            let clamped = clamp_char_boundary(&self.text, byte_offset);
            for (i, l) in lines.iter().enumerate() {
                if clamped < l.byte_end || (clamped == l.byte_end && l.byte_end == self.text.len()) {
                    return i;
                }
            }
            return lines.len().saturating_sub(1);
        }
        let pt = self.local_position_for_offset(byte_offset);
        line_index_for_y(pt.y, self.line_height)
    }

    /// 返回指定视觉行序号（0 基）的局部垂直中线坐标。
    pub fn center_y_for_line(&self, line_ix: usize) -> Pixels {
        if let Some(ref lines) = self.mixed_lines
            && let Some(l) = lines.get(line_ix)
        {
            return l.y_top + l.line_height * 0.5;
        }
        line_ix as f32 * self.line_height + self.line_height * 0.5
    }

    /// 返回该段落渲染后的视觉总行数（至少为 1）。
    pub fn visual_line_count(&self) -> usize {
        if let Some(ref lines) = self.mixed_lines {
            return lines.len().max(1);
        }
        let lh = f32::from(self.line_height).max(1.0);
        if let Some(ref rest) = self.rest_line {
            let rest_lines = ((f32::from(rest.size(self.line_height).height) / lh).round() as usize).max(1);
            if self.first_line.is_some() {
                1 + rest_lines
            } else {
                rest_lines
            }
        } else {
            1
        }
    }
}

/// Word 整篇文档连续直接编辑器实体（承载统一焦点、跨段选区、跨段拖选与 Windows 中文 IME/TSF）。
pub struct PlumeDocEditor {
    focus_handle: FocusHandle,
    /// 当前文档全部段落文本镜像（与 `WordDocument` 实时同步）。
    para_texts: Vec<String>,
    /// 当前全文连续选区（支持单段与跨多段选区）。
    selection: DocRange,
    /// 当前正在中文 IME 拼音组合的段落与字节区间。
    marked_range: Option<(usize, Range<usize>)>,
    /// IME 开始组合前保存的原段落文本与替换起始区间（确保提交后只产生一条干净的撤销记录）。
    ime_base: Option<(usize, String, Range<usize>)>,
    /// 鼠标左键跨段拖选标志。
    is_selecting: bool,
    /// 本帧所有可见段落的屏幕几何布局快照。
    layouts: Rc<RefCell<FxHashMap<usize, ParaLayoutSnapshot>>>,
}

impl EventEmitter<DocEditorEvent> for PlumeDocEditor {}

impl Focusable for PlumeDocEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl PlumeDocEditor {
    /// 创建全新的 Word 整篇连续编辑器实例。
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            para_texts: vec![String::new()],
            selection: DocRange::default(),
            marked_range: None,
            ime_base: None,
            is_selecting: false,
            layouts: Rc::new(RefCell::new(FxHashMap::default())),
        }
    }

    /// 返回当前全文选区。
    #[inline]
    pub fn selection(&self) -> DocRange {
        self.selection
    }

    /// 返回当前光标位置（选区活动端）。
    #[inline]
    pub fn cursor(&self) -> DocCursor {
        self.selection.head
    }

    /// 返回当前选区覆盖的段落闭区间 `(lo, hi)`。
    #[inline]
    pub fn selected_para_span(&self) -> (usize, usize) {
        self.selection.para_span()
    }

    /// 返回当前光标在所在段落中的字符列号（供状态栏实时显示）。
    pub fn active_char_col(&self) -> usize {
        let p = self.selection.head.para;
        let Some(txt) = self.para_texts.get(p) else {
            return 0;
        };
        let off = clamp_char_boundary(txt, self.selection.head.offset);
        txt[..off].chars().count()
    }

    /// 返回共享段落布局快照表（供 `DocParagraphElement` 写入与鼠标命中测试读取）。
    pub fn layouts_handle(&self) -> Rc<RefCell<FxHashMap<usize, ParaLayoutSnapshot>>> {
        self.layouts.clone()
    }

    /// 计算当前非空文本选区在窗口坐标系中的包围矩形（供 WPS 选中浮动迷你工具栏精准锚定于选区正上方）。
    pub fn selection_screen_bounds(&self) -> Option<Bounds<Pixels>> {
        if self.selection.is_empty() {
            return None;
        }
        let layouts = self.layouts.borrow();
        let (s, e) = self.selection.ordered();
        let snap_s = layouts.get(&s.para)?;
        let p0 = snap_s.local_position_for_offset(s.offset);
        let top = snap_s.bounds.top() + p0.y;
        let left_s = snap_s.bounds.left() + p0.x;

        if s.para == e.para {
            let (p1, lh1, _) = snap_s.caret_metrics_for_offset(e.offset, px(14.0));
            let bottom = snap_s.bounds.top() + p1.y + lh1;
            let (left, right) = if (p0.y - p1.y).abs() < px(1.0) {
                let l = left_s.min(snap_s.bounds.left() + p1.x);
                let r = left_s.max(snap_s.bounds.left() + p1.x);
                (l, (r - l).max(px(12.0)) + l)
            } else {
                (snap_s.bounds.left(), snap_s.bounds.right())
            };
            return Some(Bounds::from_corners(point(left, top), point(right, bottom)));
        }

        let snap_e = layouts.get(&e.para).unwrap_or(snap_s);
        let (p1, lh1, _) = snap_e.caret_metrics_for_offset(e.offset, px(14.0));
        let bottom = snap_e.bounds.top() + p1.y + lh1;
        Some(Bounds::from_corners(
            point(left_s.min(snap_s.bounds.left()), top),
            point(snap_s.bounds.right().max(snap_e.bounds.right()), bottom),
        ))
    }

    /// 返回指定段落上的 IME 组合下划线范围（若有）。
    pub fn marked_range_in_para(&self, para_idx: usize) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .and_then(|(p, r)| (*p == para_idx).then(|| r.clone()))
    }

    /// 在每帧绘制开始前清空上一帧残留的段落布局快照。
    pub fn clear_frame_layouts(&self) {
        self.layouts.borrow_mut().clear();
    }

    /// 从最新 `WordDocument` 同步全部段落文本并将选区安全钳制在有效边界内。
    pub fn sync_from_paragraphs(
        &mut self,
        texts: Vec<String>,
        override_selection: Option<DocRange>,
        window: Option<&Window>,
        cx: &mut Context<Self>,
    ) {
        self.para_texts = if texts.is_empty() {
            vec![String::new()]
        } else {
            texts
        };
        if let Some(sel) = override_selection {
            self.selection = self.clamp_range(sel);
        } else {
            self.selection = self.clamp_range(self.selection);
        }
        self.marked_range = None;
        self.ime_base = None;
        if let Some(w) = window {
            w.notify_text_input_changed(&self.focus_handle);
        }
        cx.notify();
    }

    /// 将光标定位到指定位置（可选择是否保持锚点以扩展选区）。
    pub fn set_selection(
        &mut self,
        range: DocRange,
        window: Option<&Window>,
        cx: &mut Context<Self>,
    ) {
        let clamped = self.clamp_range(range);
        self.selection = clamped;
        if let Some(w) = window {
            w.notify_text_selection_changed(&self.focus_handle);
        }
        cx.emit(DocEditorEvent::SelectionChanged(clamped));
        cx.notify();
    }

    /// 全选整篇文档（所有段落首尾完整覆盖）。
    pub fn select_all_document(&mut self, window: &Window, cx: &mut Context<Self>) {
        let last_p = self.para_texts.len().saturating_sub(1);
        let last_len = self.para_texts.get(last_p).map(String::len).unwrap_or(0);
        self.set_selection(
            DocRange::new(DocCursor::new(0, 0), DocCursor::new(last_p, last_len)),
            Some(window),
            cx,
        );
    }

    /// 提取当前选区对应的跨段纯文本（供右键复制/剪切与快捷键共用）。
    pub fn selected_text(&self) -> String {
        if self.selection.is_empty() {
            return String::new();
        }
        let (s, e) = self.selection.ordered();
        if s.para == e.para {
            let txt = self.para_text(s.para);
            let a = clamp_char_boundary(txt, s.offset);
            let b = clamp_char_boundary(txt, e.offset).max(a);
            return txt[a..b].to_string();
        }
        let mut out = Vec::with_capacity(e.para - s.para + 1);
        for p in s.para..=e.para {
            let txt = self.para_text(p);
            if p == s.para {
                out.push(txt[clamp_char_boundary(txt, s.offset)..].to_string());
            } else if p == e.para {
                out.push(txt[..clamp_char_boundary(txt, e.offset)].to_string());
            } else {
                out.push(txt.to_string());
            }
        }
        out.join("\r\n")
    }

    /// 处理 A4 纸张任意位置的左键按下（支持精准落点、双击选词、三击选段、Shift 扩选与跨段拖选）。
    pub fn handle_mouse_down(
        &mut self,
        pos: Point<Pixels>,
        click_count: usize,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_ime_if_needed(cx);
        window.focus(&self.focus_handle, cx);
        let hit = self.hit_test_doc_cursor(pos);

        if click_count >= 3 {
            // 三击选中整段
            let len = self.para_text(hit.para).len();
            self.is_selecting = false;
            self.set_selection(
                DocRange::new(DocCursor::new(hit.para, 0), DocCursor::new(hit.para, len)),
                Some(window),
                cx,
            );
            return;
        }
        if click_count == 2 {
            // 双击选中当前词或连续词段
            let txt = self.para_text(hit.para);
            let (ws, we) = word_bounds_around(txt, hit.offset);
            self.is_selecting = false;
            self.set_selection(
                DocRange::new(DocCursor::new(hit.para, ws), DocCursor::new(hit.para, we)),
                Some(window),
                cx,
            );
            return;
        }

        self.is_selecting = true;
        if shift {
            self.set_selection(DocRange::new(self.selection.anchor, hit), Some(window), cx);
        } else {
            self.set_selection(DocRange::collapsed(hit), Some(window), cx);
        }
    }

    /// 处理右键按下时的光标定位（若右键落在当前选区内则保留选区以便复制/格式化，否则移至点击位置）。
    pub fn handle_right_mouse_down(
        &mut self,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_ime_if_needed(cx);
        window.focus(&self.focus_handle, cx);
        let hit = self.hit_test_doc_cursor(pos);
        if !self.selection.is_empty() {
            let (s, e) = self.selection.ordered();
            if hit >= s && hit <= e {
                return;
            }
        }
        self.set_selection(DocRange::collapsed(hit), Some(window), cx);
    }

    /// 处理鼠标拖拽过程中的实时跨段落选区扩展。
    pub fn handle_mouse_move(
        &mut self,
        pos: Point<Pixels>,
        dragging: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_selecting {
            return;
        }
        if !dragging {
            self.is_selecting = false;
            return;
        }
        let hit = self.hit_test_doc_cursor(pos);
        if hit != self.selection.head {
            self.set_selection(DocRange::new(self.selection.anchor, hit), Some(window), cx);
        }
    }

    /// 结束鼠标拖选。
    pub fn handle_mouse_up(&mut self) {
        self.is_selecting = false;
    }

    /// 执行复制动作（有选区复制选区，无选区复制当前整段）。
    pub fn copy_selection_to_clipboard(&self, cx: &mut Context<Self>) -> bool {
        let txt = if self.selection.is_empty() {
            self.para_text(self.selection.head.para).to_string()
        } else {
            self.selected_text()
        };
        if txt.is_empty() {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(txt));
        true
    }

    /// 执行剪切动作。
    pub fn cut_selection_to_clipboard(&mut self, cx: &mut Context<Self>) -> bool {
        if self.selection.is_empty() {
            return false;
        }
        let txt = self.selected_text();
        cx.write_to_clipboard(ClipboardItem::new_string(txt));
        let range = self.selection;
        cx.emit(DocEditorEvent::ReplaceRange {
            restore_ime_base: None,
            range,
            text: String::new(),
        });
        true
    }

    /// 执行粘贴动作（完整保留换行符以支持多段落粘贴）。
    pub fn paste_from_clipboard(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return false;
        };
        let range = self.selection;
        cx.emit(DocEditorEvent::ReplaceRange {
            restore_ime_base: None,
            range,
            text,
        });
        true
    }

    /// 将任意窗口坐标命中测试为全篇文档中最接近的 [`DocCursor`]。
    pub fn hit_test_doc_cursor(&self, pos: Point<Pixels>) -> DocCursor {
        let layouts = self.layouts.borrow();
        if layouts.is_empty() {
            let last_p = self.para_texts.len().saturating_sub(1);
            return DocCursor::new(last_p, self.para_text(last_p).len());
        }

        let mut ordered: Vec<(usize, &ParaLayoutSnapshot)> =
            layouts.iter().map(|(&idx, snap)| (idx, snap)).collect();
        ordered.sort_by_key(|(idx, _)| *idx);

        // 1. 优先命中纵坐标严格落入其垂直区间内的段落（含行尾空白与左右页边距）
        for &(idx, snap) in &ordered {
            if pos.y >= snap.bounds.top() && pos.y <= snap.bounds.bottom() {
                return DocCursor::new(idx, snap.hit_test_offset(pos));
            }
        }

        // 2. 点击在首段上方 -> 首段开头
        if let Some(&(first_idx, first_snap)) = ordered.first()
            && pos.y < first_snap.bounds.top()
        {
            return DocCursor::new(first_idx, 0);
        }

        // 3. 点击在末段下方空白纸面 -> 文末（永不退出编辑态）
        if let Some(&(last_idx, last_snap)) = ordered.last()
            && pos.y > last_snap.bounds.bottom()
        {
            return DocCursor::new(last_idx, self.para_text(last_idx).len());
        }

        // 4. 落在段落间距或表格区域 -> 选择垂直距离最近的段落并沿 X 定位
        let mut best = ordered[0];
        let mut best_dist = f32::INFINITY;
        for &(idx, snap) in &ordered {
            let dist = if pos.y < snap.bounds.top() {
                f32::from(snap.bounds.top() - pos.y)
            } else {
                f32::from(pos.y - snap.bounds.bottom())
            };
            if dist < best_dist {
                best_dist = dist;
                best = (idx, snap);
            }
        }
        DocCursor::new(best.0, best.1.hit_test_offset(pos))
    }

    // ==================== 键盘导航与编辑 Action 处理 ====================

    fn para_text(&self, idx: usize) -> &str {
        self.para_texts.get(idx).map(String::as_str).unwrap_or("")
    }

    fn clamp_cursor(&self, c: DocCursor) -> DocCursor {
        let p = c.para.min(self.para_texts.len().saturating_sub(1));
        let off = clamp_char_boundary(self.para_text(p), c.offset);
        DocCursor::new(p, off)
    }

    fn clamp_range(&self, r: DocRange) -> DocRange {
        DocRange::new(self.clamp_cursor(r.anchor), self.clamp_cursor(r.head))
    }

    fn prev_cursor(&self, c: DocCursor) -> DocCursor {
        let txt = self.para_text(c.para);
        if c.offset > 0 {
            let prev = txt
                .grapheme_indices(true)
                .rev()
                .find_map(|(i, _)| (i < c.offset).then_some(i))
                .unwrap_or(0);
            DocCursor::new(c.para, prev)
        } else if c.para > 0 {
            let prev_p = c.para - 1;
            DocCursor::new(prev_p, self.para_text(prev_p).len())
        } else {
            c
        }
    }

    fn next_cursor(&self, c: DocCursor) -> DocCursor {
        let txt = self.para_text(c.para);
        if c.offset < txt.len() {
            let next = txt
                .grapheme_indices(true)
                .find_map(|(i, _)| (i > c.offset).then_some(i))
                .unwrap_or(txt.len());
            DocCursor::new(c.para, next)
        } else if c.para + 1 < self.para_texts.len() {
            DocCursor::new(c.para + 1, 0)
        } else {
            c
        }
    }

    fn vertical_cursor(&self, c: DocCursor, up: bool) -> DocCursor {
        let layouts = self.layouts.borrow();
        if let Some(snap) = layouts.get(&c.para) {
            let cur_pt = snap.local_position_for_offset(c.offset);
            let total_lines = snap.visual_line_count();
            let cur_line = snap.line_index_for_offset(c.offset);

            if up && cur_line > 0 {
                let target_pos = point(
                    snap.bounds.left() + cur_pt.x,
                    snap.bounds.top() + snap.center_y_for_line(cur_line - 1),
                );
                return DocCursor::new(c.para, snap.hit_test_offset(target_pos));
            }
            if !up && cur_line + 1 < total_lines {
                let target_pos = point(
                    snap.bounds.left() + cur_pt.x,
                    snap.bounds.top() + snap.center_y_for_line(cur_line + 1),
                );
                return DocCursor::new(c.para, snap.hit_test_offset(target_pos));
            }

            // 跨越到相邻段落并尽量保持水平视觉 X 对齐
            let target_x = snap.bounds.left() + cur_pt.x;
            if up && c.para > 0 {
                let prev_p = c.para - 1;
                if let Some(prev_snap) = layouts.get(&prev_p) {
                    let y = (prev_snap.bounds.bottom() - prev_snap.line_height * 0.5)
                        .max(prev_snap.bounds.top());
                    return DocCursor::new(prev_p, prev_snap.hit_test_offset(point(target_x, y)));
                }
                return DocCursor::new(prev_p, self.para_text(prev_p).len());
            }
            if !up && c.para + 1 < self.para_texts.len() {
                let next_p = c.para + 1;
                if let Some(next_snap) = layouts.get(&next_p) {
                    let y = next_snap.bounds.top() + next_snap.line_height * 0.5;
                    return DocCursor::new(next_p, next_snap.hit_test_offset(point(target_x, y)));
                }
                return DocCursor::new(next_p, 0);
            }
        }

        if up && c.para > 0 {
            let prev_p = c.para - 1;
            DocCursor::new(prev_p, self.para_text(prev_p).len())
        } else if !up && c.para + 1 < self.para_texts.len() {
            DocCursor::new(c.para + 1, 0)
        } else {
            c
        }
    }

    fn finish_ime_if_needed(&mut self, cx: &mut Context<Self>) {
        if let Some((p, orig, _)) = self.ime_base.take() {
            self.marked_range = None;
            if let Some(slot) = self.para_texts.get_mut(p) {
                *slot = orig.clone();
            }
            cx.emit(DocEditorEvent::ImeRevert {
                para: p,
                original_text: orig,
            });
        } else {
            self.marked_range = None;
        }
    }

    fn on_left(&mut self, _: &DocLeft, window: &mut Window, cx: &mut Context<Self>) {
        let next = if self.selection.is_empty() {
            self.prev_cursor(self.selection.head)
        } else {
            self.selection.ordered().0
        };
        self.set_selection(DocRange::collapsed(next), Some(window), cx);
    }

    fn on_right(&mut self, _: &DocRight, window: &mut Window, cx: &mut Context<Self>) {
        let next = if self.selection.is_empty() {
            self.next_cursor(self.selection.head)
        } else {
            self.selection.ordered().1
        };
        self.set_selection(DocRange::collapsed(next), Some(window), cx);
    }

    fn on_up(&mut self, _: &DocUp, window: &mut Window, cx: &mut Context<Self>) {
        let base = if self.selection.is_empty() {
            self.selection.head
        } else {
            self.selection.ordered().0
        };
        let next = self.vertical_cursor(base, true);
        self.set_selection(DocRange::collapsed(next), Some(window), cx);
    }

    fn on_down(&mut self, _: &DocDown, window: &mut Window, cx: &mut Context<Self>) {
        let base = if self.selection.is_empty() {
            self.selection.head
        } else {
            self.selection.ordered().1
        };
        let next = self.vertical_cursor(base, false);
        self.set_selection(DocRange::collapsed(next), Some(window), cx);
    }

    fn on_select_left(&mut self, _: &DocSelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.prev_cursor(self.selection.head);
        self.set_selection(DocRange::new(self.selection.anchor, next), Some(window), cx);
    }

    fn on_select_right(&mut self, _: &DocSelectRight, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.next_cursor(self.selection.head);
        self.set_selection(DocRange::new(self.selection.anchor, next), Some(window), cx);
    }

    fn on_select_up(&mut self, _: &DocSelectUp, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.vertical_cursor(self.selection.head, true);
        self.set_selection(DocRange::new(self.selection.anchor, next), Some(window), cx);
    }

    fn on_select_down(&mut self, _: &DocSelectDown, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.vertical_cursor(self.selection.head, false);
        self.set_selection(DocRange::new(self.selection.anchor, next), Some(window), cx);
    }

    fn on_home(&mut self, _: &DocHome, window: &mut Window, cx: &mut Context<Self>) {
        let c = DocCursor::new(self.selection.head.para, 0);
        self.set_selection(DocRange::collapsed(c), Some(window), cx);
    }

    fn on_end(&mut self, _: &DocEnd, window: &mut Window, cx: &mut Context<Self>) {
        let p = self.selection.head.para;
        let c = DocCursor::new(p, self.para_text(p).len());
        self.set_selection(DocRange::collapsed(c), Some(window), cx);
    }

    fn on_select_home(&mut self, _: &DocSelectHome, window: &mut Window, cx: &mut Context<Self>) {
        let c = DocCursor::new(self.selection.head.para, 0);
        self.set_selection(DocRange::new(self.selection.anchor, c), Some(window), cx);
    }

    fn on_select_end(&mut self, _: &DocSelectEnd, window: &mut Window, cx: &mut Context<Self>) {
        let p = self.selection.head.para;
        let c = DocCursor::new(p, self.para_text(p).len());
        self.set_selection(DocRange::new(self.selection.anchor, c), Some(window), cx);
    }

    fn on_doc_start(&mut self, _: &DocDocStart, window: &mut Window, cx: &mut Context<Self>) {
        self.set_selection(DocRange::collapsed(DocCursor::new(0, 0)), Some(window), cx);
    }

    fn on_doc_end(&mut self, _: &DocDocEnd, window: &mut Window, cx: &mut Context<Self>) {
        let last_p = self.para_texts.len().saturating_sub(1);
        let len = self.para_text(last_p).len();
        self.set_selection(DocRange::collapsed(DocCursor::new(last_p, len)), Some(window), cx);
    }

    fn on_select_all(&mut self, _: &DocSelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.select_all_document(window, cx);
    }

    fn on_backspace(&mut self, _: &DocBackspace, _window: &mut Window, cx: &mut Context<Self>) {
        let range = if !self.selection.is_empty() {
            self.selection
        } else {
            let head = self.selection.head;
            let prev = self.prev_cursor(head);
            if prev == head {
                return;
            }
            DocRange::new(prev, head)
        };
        cx.emit(DocEditorEvent::ReplaceRange {
            restore_ime_base: None,
            range,
            text: String::new(),
        });
    }

    fn on_delete(&mut self, _: &DocDelete, _window: &mut Window, cx: &mut Context<Self>) {
        let range = if !self.selection.is_empty() {
            self.selection
        } else {
            let head = self.selection.head;
            let next = self.next_cursor(head);
            if next == head {
                return;
            }
            DocRange::new(head, next)
        };
        cx.emit(DocEditorEvent::ReplaceRange {
            restore_ime_base: None,
            range,
            text: String::new(),
        });
    }

    fn on_enter(&mut self, _: &DocEnter, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DocEditorEvent::ReplaceRange {
            restore_ime_base: None,
            range: self.selection,
            text: "\n".to_string(),
        });
    }

    fn on_tab(&mut self, _: &DocTab, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DocEditorEvent::ReplaceRange {
            restore_ime_base: None,
            range: self.selection,
            text: "    ".to_string(),
        });
    }

    fn on_copy(&mut self, _: &DocCopy, _window: &mut Window, cx: &mut Context<Self>) {
        self.copy_selection_to_clipboard(cx);
    }

    fn on_cut(&mut self, _: &DocCut, _window: &mut Window, cx: &mut Context<Self>) {
        self.cut_selection_to_clipboard(cx);
    }

    fn on_paste(&mut self, _: &DocPaste, _window: &mut Window, cx: &mut Context<Self>) {
        self.paste_from_clipboard(cx);
    }

    fn on_undo(&mut self, _: &DocUndo, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DocEditorEvent::Undo);
    }

    fn on_redo(&mut self, _: &DocRedo, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DocEditorEvent::Redo);
    }

    fn on_bold(&mut self, _: &DocBold, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DocEditorEvent::ToggleBold);
    }

    fn on_italic(&mut self, _: &DocItalic, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DocEditorEvent::ToggleItalic);
    }

    fn on_underline(&mut self, _: &DocUnderline, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DocEditorEvent::ToggleUnderline);
    }

    fn on_save(&mut self, _: &DocSave, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DocEditorEvent::Save { save_as: false });
    }

    fn on_save_as(&mut self, _: &DocSaveAs, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DocEditorEvent::Save { save_as: true });
    }

    fn on_find(&mut self, _: &DocFind, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DocEditorEvent::OpenFind {
            focus_replace: false,
        });
    }

    fn on_replace(&mut self, _: &DocReplace, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DocEditorEvent::OpenFind {
            focus_replace: true,
        });
    }

    fn on_font_dialog(&mut self, _: &DocFontDialog, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DocEditorEvent::OpenFontDialog);
    }

    fn on_hyperlink(&mut self, _: &DocHyperlink, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DocEditorEvent::InsertHyperlink);
    }

    fn on_escape(&mut self, _: &DocEscape, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selection.is_empty() {
            let head = self.selection.head;
            self.set_selection(DocRange::collapsed(head), Some(window), cx);
        }
        cx.emit(DocEditorEvent::Escape);
    }

    // ==================== UTF-16 换算辅助（针对当前光标所在段落） ====================

    fn active_para_text(&self) -> &str {
        self.para_text(self.selection.head.para)
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8 = 0;
        let mut u16_cnt = 0;
        for ch in self.active_para_text().chars() {
            if u16_cnt >= offset {
                break;
            }
            u16_cnt += ch.len_utf16();
            utf8 += ch.len_utf8();
        }
        utf8
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut u16_cnt = 0;
        let mut utf8 = 0;
        for ch in self.active_para_text().chars() {
            if utf8 >= offset {
                break;
            }
            utf8 += ch.len_utf8();
            u16_cnt += ch.len_utf16();
        }
        u16_cnt
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }
}

impl EntityInputHandler for PlumeDocEditor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        let txt = self.active_para_text();
        let s = clamp_char_boundary(txt, range.start);
        let e = clamp_char_boundary(txt, range.end).max(s);
        Some(txt[s..e].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let p = self.selection.head.para;
        let len = self.para_text(p).len();
        let (start, end, reversed) = if self.selection.anchor.para == p {
            let (s, e) = self.selection.ordered();
            (s.offset.min(len), e.offset.min(len), self.selection.head < self.selection.anchor)
        } else {
            let off = self.selection.head.offset.min(len);
            (off, off, false)
        };
        Some(UTF16Selection {
            range: self.range_to_utf16(&(start..end)),
            reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = self.range_from_utf16(&range_utf16);
        let p = self.selection.head.para;
        self.set_selection(
            DocRange::new(DocCursor::new(p, r.start), DocCursor::new(p, r.end)),
            Some(window),
            cx,
        );
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.active_para_text().encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let p = self.selection.head.para;
        self.marked_range
            .as_ref()
            .and_then(|(mp, r)| (*mp == p).then(|| self.range_to_utf16(r)))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_ime_if_needed(cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 情况 A：结束中文 IME 组合提交 -> 基于组合前基准文本执行单步可撤销替换
        if let Some((base_p, base_txt, base_r)) = self.ime_base.take() {
            self.marked_range = None;
            if let Some(slot) = self.para_texts.get_mut(base_p) {
                *slot = base_txt.clone();
            }
            cx.emit(DocEditorEvent::ReplaceRange {
                restore_ime_base: Some((base_p, base_txt)),
                range: DocRange::new(
                    DocCursor::new(base_p, base_r.start),
                    DocCursor::new(base_p, base_r.end),
                ),
                text: new_text.to_string(),
            });
            return;
        }

        // 情况 B：存在跨段选区时直接覆盖整段跨段选区
        if !self.selection.is_empty() && self.selection.anchor.para != self.selection.head.para {
            cx.emit(DocEditorEvent::ReplaceRange {
                restore_ime_base: None,
                range: self.selection,
                text: new_text.to_string(),
            });
            return;
        }

        let p = self.selection.head.para;
        let doc_range = if let Some(ref r16) = range_utf16 {
            let r = self.range_from_utf16(r16);
            DocRange::new(DocCursor::new(p, r.start), DocCursor::new(p, r.end))
        } else {
            self.selection
        };

        cx.emit(DocEditorEvent::ReplaceRange {
            restore_ime_base: None,
            range: doc_range,
            text: new_text.to_string(),
        });
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 若在跨段选区上起笔中文拼音，先清掉跨段选区再组合
        if !self.selection.is_empty() && self.selection.anchor.para != self.selection.head.para {
            let sel = self.selection;
            let start = sel.ordered().0;
            cx.emit(DocEditorEvent::ReplaceRange {
                restore_ime_base: None,
                range: sel,
                text: String::new(),
            });
            self.selection = DocRange::collapsed(start);
        }

        let p = self.selection.head.para;
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| {
                self.marked_range
                    .as_ref()
                    .and_then(|(mp, r)| (*mp == p).then(|| r.clone()))
            })
            .unwrap_or_else(|| {
                let (s, e) = self.selection.ordered();
                s.offset..e.offset
            });

        if self.ime_base.is_none() {
            let orig = self.para_text(p).to_string();
            let s = clamp_char_boundary(&orig, range.start);
            let e = clamp_char_boundary(&orig, range.end).max(s);
            self.ime_base = Some((p, orig, s..e));
        }

        let cur = self.para_text(p);
        let s = clamp_char_boundary(cur, range.start);
        let e = clamp_char_boundary(cur, range.end).max(s);
        let next = format!("{}{}{}", &cur[..s], new_text, &cur[e..]);
        if let Some(slot) = self.para_texts.get_mut(p) {
            *slot = next.clone();
        }

        if new_text.is_empty() {
            self.marked_range = None;
        } else {
            self.marked_range = Some((p, s..s + new_text.len()));
        }

        let insert_start_u16 = self.offset_to_utf16(s);
        let inserted_len_u16 = new_text.encode_utf16().count();
        let next_sel = new_selected_range_utf16
            .map(|sel| {
                let r = self.range_from_utf16(
                    &(insert_start_u16 + sel.start.min(inserted_len_u16)
                        ..insert_start_u16 + sel.end.min(inserted_len_u16)),
                );
                DocRange::new(DocCursor::new(p, r.start), DocCursor::new(p, r.end))
            })
            .unwrap_or_else(|| DocRange::collapsed(DocCursor::new(p, s + new_text.len())));
        self.selection = next_sel;
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(DocEditorEvent::ImePreview {
            para: p,
            text: next,
        });
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        fallback_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let p = self.selection.head.para;
        let layouts = self.layouts.borrow();
        let Some(snap) = layouts.get(&p) else {
            return Some(Bounds::from_corners(
                fallback_bounds.origin,
                point(fallback_bounds.left() + px(2.0), fallback_bounds.top() + px(20.0)),
            ));
        };
        let r = self.range_from_utf16(&range_utf16);
        let p0 = snap.local_position_for_offset(r.start);
        let p1 = snap.local_position_for_offset(r.end);
        let lh = snap.line_height;
        let x0 = snap.bounds.left() + p0.x;
        let x1 = if (p1.y - p0.y).abs() < px(1.0) {
            (snap.bounds.left() + p1.x).max(x0 + px(1.5))
        } else {
            x0 + px(2.0)
        };
        Some(Bounds::from_corners(
            point(x0, snap.bounds.top() + p0.y),
            point(x1, snap.bounds.top() + p0.y + lh),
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
        let hit = self.hit_test_doc_cursor(point_pos);
        if hit.para == self.selection.head.para {
            Some(self.offset_to_utf16(hit.offset))
        } else {
            None
        }
    }
}

impl gpui::Render for PlumeDocEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 挂载 1×1 透明无背景焦点与 Windows TSF/IME 输入锚点：不设 opacity(0) 以防止渲染器裁剪 paint()
        div()
            .id("plume-doc-editor-focus-host")
            .absolute()
            .top_0()
            .left_0()
            .w(px(1.0))
            .h(px(1.0))
            .key_context("PlumeDocEditor")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_backspace))
            .on_action(cx.listener(Self::on_delete))
            .on_action(cx.listener(Self::on_enter))
            .on_action(cx.listener(Self::on_tab))
            .on_action(cx.listener(Self::on_left))
            .on_action(cx.listener(Self::on_right))
            .on_action(cx.listener(Self::on_up))
            .on_action(cx.listener(Self::on_down))
            .on_action(cx.listener(Self::on_select_left))
            .on_action(cx.listener(Self::on_select_right))
            .on_action(cx.listener(Self::on_select_up))
            .on_action(cx.listener(Self::on_select_down))
            .on_action(cx.listener(Self::on_home))
            .on_action(cx.listener(Self::on_end))
            .on_action(cx.listener(Self::on_select_home))
            .on_action(cx.listener(Self::on_select_end))
            .on_action(cx.listener(Self::on_doc_start))
            .on_action(cx.listener(Self::on_doc_end))
            .on_action(cx.listener(Self::on_select_all))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_cut))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .on_action(cx.listener(Self::on_bold))
            .on_action(cx.listener(Self::on_italic))
            .on_action(cx.listener(Self::on_underline))
            .on_action(cx.listener(Self::on_save))
            .on_action(cx.listener(Self::on_save_as))
            .on_action(cx.listener(Self::on_find))
            .on_action(cx.listener(Self::on_replace))
            .on_action(cx.listener(Self::on_font_dialog))
            .on_action(cx.listener(Self::on_hyperlink))
            .on_action(cx.listener(Self::on_escape))
            .child(DocInputHookElement {
                editor: cx.entity(),
            })
    }
}

/// 在 Word 文档画布根部挂载的一次性透明输入钩子元素：保证每帧都将 `PlumeDocEditor` 注册给 Windows TSF/IME。
pub struct DocInputHookElement {
    pub editor: Entity<PlumeDocEditor>,
}

impl gpui::Element for DocInputHookElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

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
        let mut style = Style::default();
        style.size.width = px(1.0).into();
        style.size.height = px(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.editor.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
    }
}

/// 统一 Word 段落 DirectWrite 渲染元素（完整支持单段内多 Run 字符级局部混排、异字号/上下标底基线对齐、中文避头尾禁则、两端对齐、首行缩进、荧光笔高亮、跨段选区与实时光标）。
pub struct DocParagraphElement {
    pub editor: Entity<PlumeDocEditor>,
    pub para_index: usize,
    pub text: SharedString,
    pub font_size: Pixels,
    pub line_height: Pixels,
    /// 倍距行高系数（混排大字号时自动按系数扩展该行高度；固定值行距时仍受 `exact_line_height` 约束）。
    pub line_spacing_mult: f32,
    /// 若段落设置了固定值行距（像素），则混排行优先遵守该行高下限。
    pub exact_line_height: Option<Pixels>,
    pub text_align: TextAlign,
    /// 是否启用 Word / WPS 中文两端对齐（满行均匀分配剩余像素至字间/词间，末行保持左对齐）。
    pub justify: bool,
    /// 是否启用中文标点避头尾禁则（避免逗号、句号等避头标点孤立出现在行首）。
    pub kinsoku: bool,
    pub first_indent_px: Pixels,
    /// 段落内所有字符级富文本 Run（按字节偏移升序覆盖整个段落）。
    pub runs: Vec<DocRenderRun>,
}

pub struct DocParaPrepaint {
    snapshot: ParaLayoutSnapshot,
    selections: Vec<PaintQuad>,
    cursor: Option<PaintQuad>,
}

impl gpui::Element for DocParagraphElement {
    type RequestLayoutState = TextStyle;
    type PrepaintState = DocParaPrepaint;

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
        _cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let inherited = window.text_style();
        let style_for_measure = inherited.clone();
        let text = self.text.clone();
        let font_size = self.font_size;
        let line_height = self.line_height;
        let line_spacing_mult = self.line_spacing_mult;
        let exact_line_height = self.exact_line_height;
        let justify = self.justify;
        let kinsoku = self.kinsoku;
        let first_indent = self.first_indent_px;
        let runs = self.runs.clone();

        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.min_size.width = px(0.0).into();

        let layout_id = window.request_measured_layout(
            style,
            move |known_dimensions, available_space, window, _cx| {
                let width = known_dimensions
                    .width
                    .or_else(|| match available_space.width {
                        AvailableSpace::Definite(w) => Some(w),
                        _ => None,
                    })
                    .unwrap_or(px(560.0))
                    .max(px(32.0));

                if text.is_empty() {
                    return Size {
                        width,
                        height: known_dimensions.height.unwrap_or(line_height).max(line_height),
                    };
                }

                let total_h = if justify
                    || text.contains('\n')
                    || text.contains('\r')
                    || needs_mixed_size_layout(&runs, font_size)
                {
                    let mixed = shape_mixed_lines(
                        &text,
                        &runs,
                        None,
                        &style_for_measure,
                        font_size,
                        line_height,
                        line_spacing_mult,
                        exact_line_height,
                        justify,
                        kinsoku,
                        width,
                        first_indent,
                        window,
                    );
                    mixed
                        .last()
                        .map(|l| l.y_top + l.line_height)
                        .unwrap_or(line_height)
                } else {
                    let (_, _, h) = shape_paragraph_with_indent(
                        &text,
                        &runs,
                        None,
                        &style_for_measure,
                        font_size,
                        line_height,
                        width,
                        first_indent,
                        window,
                    );
                    h
                };
                let h = total_h.max(line_height);
                Size {
                    width,
                    height: known_dimensions.height.unwrap_or(h).max(h),
                }
            },
        );
        (layout_id, inherited)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        inherited: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let editor_ref = self.editor.read(cx);
        let selection = editor_ref.selection;
        let marked = editor_ref.marked_range_in_para(self.para_index);
        let is_focused = editor_ref.focus_handle.is_focused(window);

        let width = bounds.size.width.max(px(32.0));
        let (first_line, split_byte, rest_line, mixed_lines) = if self.text.is_empty() {
            (None, 0, None, None)
        } else if self.justify
            || self.text.contains('\n')
            || self.text.contains('\r')
            || needs_mixed_size_layout(&self.runs, self.font_size)
        {
            let mixed = shape_mixed_lines(
                &self.text,
                &self.runs,
                marked.as_ref(),
                inherited,
                self.font_size,
                self.line_height,
                self.line_spacing_mult,
                self.exact_line_height,
                self.justify,
                self.kinsoku,
                width,
                self.first_indent_px,
                window,
            );
            (None, 0, None, Some(mixed))
        } else {
            let (fl, sb, rl) = shape_paragraph_with_indent_parts(
                &self.text,
                &self.runs,
                marked.as_ref(),
                inherited,
                self.font_size,
                width,
                self.first_indent_px,
                window,
            );
            (fl.map(Rc::new), sb, rl.map(Rc::new), None)
        };

        let snapshot = ParaLayoutSnapshot {
            bounds,
            line_height: self.line_height,
            text_align: self.text_align,
            first_indent_px: self.first_indent_px,
            text: self.text.clone(),
            first_line,
            split_byte,
            rest_line,
            mixed_lines,
        };

        // 计算本段内的选区蓝色高亮块（完整支持同字号多 Run 与混排字号跨行/跨段选区）
        let mut selections = Vec::new();
        if let Some(byte_range) = selection.byte_range_in_para(self.para_index, self.text.len()) {
            let sel_fill = rgba(0x2B579A38);
            let lh = self.line_height;
            if self.text.is_empty() {
                let p0 = snapshot.local_position_for_offset(0);
                selections.push(fill(
                    Bounds::new(
                        point(bounds.left() + p0.x, bounds.top()),
                        size(px(8.0), lh),
                    ),
                    sel_fill,
                ));
            } else if let Some(ref lines) = snapshot.mixed_lines {
                for line in lines {
                    if line.byte_end <= byte_range.start || line.byte_start >= byte_range.end {
                        continue;
                    }
                    let s_off = byte_range.start.max(line.byte_start);
                    let e_off = byte_range.end.min(line.byte_end);
                    let indent = if line.is_first_line {
                        self.first_indent_px
                    } else {
                        px(0.0)
                    };
                    let avail = (bounds.size.width - indent).max(px(0.0));
                    let line_x0 = indent + align_x_offset(self.text_align, avail, line.total_width);
                    let x0 = mixed_x_in_line(line, s_off, line_x0);
                    let x1 = if byte_range.end > line.byte_end {
                        bounds.size.width
                    } else {
                        mixed_x_in_line(line, e_off, line_x0)
                    };
                    if x1 > x0 {
                        selections.push(fill(
                            Bounds::from_corners(
                                point(bounds.left() + x0, bounds.top() + line.y_top),
                                point(
                                    bounds.left() + x1,
                                    bounds.top() + line.y_top + line.line_height,
                                ),
                            ),
                            sel_fill,
                        ));
                    }
                }
            } else {
                let p0 = snapshot.local_position_for_offset(byte_range.start);
                let p1 = snapshot.local_position_for_offset(byte_range.end);
                if (p0.y - p1.y).abs() < px(1.0) {
                    selections.push(fill(
                        Bounds::from_corners(
                            point(bounds.left() + p0.x, bounds.top() + p0.y),
                            point(bounds.left() + p1.x, bounds.top() + p0.y + lh),
                        ),
                        sel_fill,
                    ));
                } else {
                    selections.push(fill(
                        Bounds::from_corners(
                            point(bounds.left() + p0.x, bounds.top() + p0.y),
                            point(bounds.right(), bounds.top() + p0.y + lh),
                        ),
                        sel_fill,
                    ));
                    let mut mid_y = p0.y + lh;
                    while mid_y + px(1.0) < p1.y {
                        selections.push(fill(
                            Bounds::from_corners(
                                point(bounds.left(), bounds.top() + mid_y),
                                point(bounds.right(), bounds.top() + mid_y + lh),
                            ),
                            sel_fill,
                        ));
                        mid_y += lh;
                    }
                    selections.push(fill(
                        Bounds::from_corners(
                            point(bounds.left(), bounds.top() + p1.y),
                            point(bounds.left() + p1.x, bounds.top() + p1.y + lh),
                        ),
                        sel_fill,
                    ));
                }
            }
        }

        // 若光标位于本段且选区折叠且文档处于焦点态，按当前字号垂直居中绘制 1.5px 锐利光标
        let cursor = if is_focused && selection.is_empty() && selection.head.para == self.para_index {
            let (pt, cur_lh, cur_fs) =
                snapshot.caret_metrics_for_offset(selection.head.offset, self.font_size);
            let cx_pos = (bounds.left() + pt.x).min((bounds.right() - px(1.5)).max(bounds.left()));
            let ch = (cur_fs * 1.18)
                .min(cur_lh - px(2.0))
                .max(px(12.0));
            let cy_pos = bounds.top() + pt.y + ((cur_lh - ch) * 0.45).max(px(0.0));
            Some(fill(
                Bounds::new(point(cx_pos, cy_pos), size(px(1.5), ch)),
                inherited.color,
            ))
        } else {
            None
        };

        DocParaPrepaint {
            snapshot,
            selections,
            cursor,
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
        self.editor
            .read(cx)
            .layouts
            .borrow_mut()
            .insert(self.para_index, prepaint.snapshot.clone());

        for sel in prepaint.selections.drain(..) {
            window.paint_quad(sel);
        }

        let lh = prepaint.snapshot.line_height;
        let align = prepaint.snapshot.text_align;
        let indent = prepaint.snapshot.first_indent_px;

        if let Some(ref lines) = prepaint.snapshot.mixed_lines {
            for line in lines {
                let line_indent = if line.is_first_line { indent } else { px(0.0) };
                let avail = (bounds.size.width - line_indent).max(px(16.0));
                let line_x0 = bounds.left()
                    + line_indent
                    + align_x_offset(align, avail, line.total_width);
                let line_pad_top =
                    ((line.line_height - line.max_ascent - line.max_descent) * 0.5).max(px(0.0));
                let baseline_y = bounds.top() + line.y_top + line_pad_top + line.max_ascent;

                for (s_idx, seg) in line.segments.iter().enumerate() {
                    let seg_h = (seg.shaped.ascent + seg.shaped.descent).max(px(4.0));
                    let seg_origin = point(
                        line_x0 + seg.x_in_line,
                        baseline_y - seg.shaped.ascent + seg.y_shift,
                    );
                    let _ = seg.shaped.paint_background(
                        seg_origin,
                        seg_h,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                    // 两端对齐切分的相邻同色荧光笔片段之间自动桥接微缝隙，保持荧光笔连贯无裂纹
                    if let Some(bg) = seg.background_color
                        && let Some(next_seg) = line.segments.get(s_idx + 1)
                        && next_seg.background_color == Some(bg)
                    {
                        let gap_start = line_x0 + seg.x_in_line + seg.shaped.width();
                        let gap_end = line_x0 + next_seg.x_in_line;
                        if gap_end > gap_start && gap_end - gap_start < px(18.0) {
                            window.paint_quad(fill(
                                Bounds::from_corners(
                                    point(gap_start, seg_origin.y),
                                    point(gap_end, seg_origin.y + seg_h),
                                ),
                                bg,
                            ));
                        }
                    }
                    let _ = seg.shaped.paint(
                        seg_origin,
                        seg_h,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            }
        } else if let Some(ref first) = prepaint.snapshot.first_line {
            let first_bounds = Bounds::new(
                point(bounds.left() + indent, bounds.top()),
                size((bounds.size.width - indent).max(px(16.0)), lh),
            );
            let _ = first.paint_background(
                first_bounds.origin,
                lh,
                align,
                Some(first_bounds),
                window,
                cx,
            );
            let _ = first.paint(first_bounds.origin, lh, align, Some(first_bounds), window, cx);
            if let Some(ref rest) = prepaint.snapshot.rest_line {
                let rest_bounds = Bounds::new(
                    point(bounds.left(), bounds.top() + lh),
                    size(bounds.size.width, (bounds.size.height - lh).max(lh)),
                );
                let _ = rest.paint_background(
                    rest_bounds.origin,
                    lh,
                    align,
                    Some(rest_bounds),
                    window,
                    cx,
                );
                let _ = rest.paint(rest_bounds.origin, lh, align, Some(rest_bounds), window, cx);
            }
        } else if let Some(ref wl) = prepaint.snapshot.rest_line {
            let single_bounds = Bounds::new(
                point(bounds.left() + indent, bounds.top()),
                size((bounds.size.width - indent).max(px(16.0)), bounds.size.height),
            );
            let _ = wl.paint_background(
                single_bounds.origin,
                lh,
                align,
                Some(single_bounds),
                window,
                cx,
            );
            let _ = wl.paint(single_bounds.origin, lh, align, Some(single_bounds), window, cx);
        }

        if let Some(cursor) = prepaint.cursor.take() {
            window.paint_quad(cursor);
        }
    }
}

// ==================== 多 Run 富文本与混排字号 DirectWrite 整形辅助 ====================

/// 判断段落内是否存在异字号或上下标/位置偏移，从而切换至逐片段底基线对齐混排引擎。
#[inline]
fn needs_mixed_size_layout(runs: &[DocRenderRun], base_font_size: Pixels) -> bool {
    runs.iter().any(|r| {
        (f32::from(r.font_size) - f32::from(base_font_size)).abs() > 0.35
            || f32::from(r.y_shift).abs() > 0.35
    })
}

/// 将任意字节偏移映射到指定混排视觉行内的局部 X 坐标。
fn mixed_x_in_line(line: &MixedVisualLine, byte_offset: usize, line_x0: Pixels) -> Pixels {
    for seg in &line.segments {
        if byte_offset <= seg.byte_end {
            let rel = byte_offset
                .saturating_sub(seg.byte_start)
                .min(seg.shaped.len());
            return line_x0 + seg.x_in_line + seg.shaped.x_for_index(rel);
        }
    }
    line_x0 + line.total_width
}

/// 将多 Run 样式列表投影到指定切片 `[slice_origin .. slice_origin + slice_text.len()]` 上，并叠加中文 IME 组合下划线。
fn build_slice_text_runs(
    slice_text: &str,
    slice_origin: usize,
    runs: &[DocRenderRun],
    marked: Option<&Range<usize>>,
    fallback: &TextStyle,
) -> Vec<TextRun> {
    let slice_len = slice_text.len();
    if slice_len == 0 {
        return Vec::new();
    }
    let slice_end = slice_origin + slice_len;
    let fallback_run = TextRun {
        len: slice_len,
        font: fallback.font(),
        color: fallback.color,
        background_color: fallback.background_color,
        underline: fallback.underline,
        strikethrough: fallback.strikethrough,
    };

    let mut base_runs: Vec<TextRun> = Vec::with_capacity(runs.len().max(1));
    let mut covered = slice_origin;

    for r in runs {
        if r.byte_end <= covered {
            continue;
        }
        if r.byte_start >= slice_end {
            break;
        }
        if r.byte_start > covered {
            let gap = r.byte_start.min(slice_end) - covered;
            if gap > 0 {
                base_runs.push(TextRun {
                    len: gap,
                    ..fallback_run.clone()
                });
                covered += gap;
            }
        }
        let seg_end = r.byte_end.min(slice_end);
        if seg_end > covered {
            base_runs.push(TextRun {
                len: seg_end - covered,
                font: r.font.clone(),
                color: r.color,
                background_color: r.background_color,
                underline: r.underline,
                strikethrough: r.strikethrough,
            });
            covered = seg_end;
        }
    }

    if covered < slice_end {
        let tail_template = base_runs.last().cloned().unwrap_or(fallback_run);
        base_runs.push(TextRun {
            len: slice_end - covered,
            ..tail_template
        });
    }

    if let Some(m) = marked {
        let ms = clamp_char_boundary(slice_text, m.start);
        let me = clamp_char_boundary(slice_text, m.end).max(ms);
        if ms < me {
            let mut with_ime = Vec::with_capacity(base_runs.len() + 2);
            let mut pos = 0usize;
            for r in base_runs {
                let r_end = pos + r.len;
                if r_end <= ms || pos >= me {
                    with_ime.push(r);
                } else {
                    if ms > pos {
                        with_ime.push(TextRun {
                            len: ms - pos,
                            ..r.clone()
                        });
                    }
                    let ov_s = pos.max(ms);
                    let ov_e = r_end.min(me);
                    if ov_e > ov_s {
                        with_ime.push(TextRun {
                            len: ov_e - ov_s,
                            underline: Some(UnderlineStyle {
                                color: Some(r.color),
                                thickness: px(1.2),
                                wavy: false,
                            }),
                            ..r.clone()
                        });
                    }
                    if r_end > me {
                        with_ime.push(TextRun {
                            len: r_end - me,
                            ..r
                        });
                    }
                }
                pos = r_end;
            }
            return with_ime;
        }
    }

    base_runs
}

/// 对包含异字号或上下标/位置偏移的多 Run 段落执行逐片段 DirectWrite 整形、自动折行与底基线对齐排版。
#[allow(clippy::too_many_arguments)]
fn shape_mixed_lines(
    text: &SharedString,
    runs: &[DocRenderRun],
    marked: Option<&Range<usize>>,
    fallback: &TextStyle,
    base_font_size: Pixels,
    base_line_height: Pixels,
    line_spacing_mult: f32,
    exact_line_height: Option<Pixels>,
    justify: bool,
    kinsoku: bool,
    width: Pixels,
    first_indent: Pixels,
    window: &Window,
) -> Vec<MixedVisualLine> {
    let total_len = text.len();
    if total_len == 0 {
        return Vec::new();
    }

    // 1. 构造覆盖整段 `[0..total_len]` 的标准化片段列表（含 IME 组合下划线叠加）
    struct RawPiece {
        byte_start: usize,
        byte_end: usize,
        font_size: Pixels,
        y_shift: Pixels,
        run: TextRun,
    }

    let mut pieces: Vec<RawPiece> = Vec::with_capacity(runs.len().max(1) + 2);
    let mut covered = 0usize;
    let fallback_run = TextRun {
        len: total_len,
        font: fallback.font(),
        color: fallback.color,
        background_color: fallback.background_color,
        underline: fallback.underline,
        strikethrough: fallback.strikethrough,
    };

    for r in runs {
        if r.byte_end <= covered {
            continue;
        }
        if r.byte_start >= total_len {
            break;
        }
        if r.byte_start > covered {
            let e = clamp_char_boundary(text, r.byte_start.min(total_len));
            if e > covered {
                pieces.push(RawPiece {
                    byte_start: covered,
                    byte_end: e,
                    font_size: base_font_size,
                    y_shift: px(0.0),
                    run: TextRun {
                        len: e - covered,
                        ..fallback_run.clone()
                    },
                });
                covered = e;
            }
        }
        let e = clamp_char_boundary(text, r.byte_end.min(total_len));
        if e > covered {
            pieces.push(RawPiece {
                byte_start: covered,
                byte_end: e,
                font_size: r.font_size,
                y_shift: r.y_shift,
                run: TextRun {
                    len: e - covered,
                    font: r.font.clone(),
                    color: r.color,
                    background_color: r.background_color,
                    underline: r.underline,
                    strikethrough: r.strikethrough,
                },
            });
            covered = e;
        }
    }
    if covered < total_len {
        let tmpl = pieces.last().map(|p| (p.font_size, p.y_shift, p.run.clone()));
        let (fs, ys, r) = tmpl.unwrap_or((base_font_size, px(0.0), fallback_run));
        pieces.push(RawPiece {
            byte_start: covered,
            byte_end: total_len,
            font_size: fs,
            y_shift: ys,
            run: TextRun {
                len: total_len - covered,
                ..r
            },
        });
    }

    if let Some(m) = marked {
        let ms = clamp_char_boundary(text, m.start);
        let me = clamp_char_boundary(text, m.end).max(ms);
        if ms < me {
            let mut split_pieces = Vec::with_capacity(pieces.len() + 2);
            for p in pieces {
                if p.byte_end <= ms || p.byte_start >= me {
                    split_pieces.push(p);
                } else {
                    if ms > p.byte_start {
                        split_pieces.push(RawPiece {
                            byte_start: p.byte_start,
                            byte_end: ms,
                            font_size: p.font_size,
                            y_shift: p.y_shift,
                            run: TextRun {
                                len: ms - p.byte_start,
                                ..p.run.clone()
                            },
                        });
                    }
                    let ov_s = p.byte_start.max(ms);
                    let ov_e = p.byte_end.min(me);
                    if ov_e > ov_s {
                        split_pieces.push(RawPiece {
                            byte_start: ov_s,
                            byte_end: ov_e,
                            font_size: p.font_size,
                            y_shift: p.y_shift,
                            run: TextRun {
                                len: ov_e - ov_s,
                                underline: Some(UnderlineStyle {
                                    color: Some(p.run.color),
                                    thickness: px(1.2),
                                    wavy: false,
                                }),
                                ..p.run.clone()
                            },
                        });
                    }
                    if p.byte_end > me {
                        split_pieces.push(RawPiece {
                            byte_start: me,
                            byte_end: p.byte_end,
                            font_size: p.font_size,
                            y_shift: p.y_shift,
                            run: TextRun {
                                len: p.byte_end - me,
                                ..p.run
                            },
                        });
                    }
                }
            }
            pieces = split_pieces;
        }
    }

    // 2. 逐片段整形并通过 `ShapedLine::split_at` 按可用行宽自动断行与底基线汇总
    let mut lines: Vec<MixedVisualLine> = Vec::new();
    let mut cur_segments: Vec<MixedSegment> = Vec::new();
    let mut cur_x = px(0.0);
    let mut running_y = px(0.0);
    let mult = line_spacing_mult.max(1.0);

    let finalize_line = |segs: &mut Vec<MixedSegment>,
                         lines: &mut Vec<MixedVisualLine>,
                         running_y: &mut Pixels| {
        if segs.is_empty() {
            return;
        }
        let taken = std::mem::take(segs);
        let byte_start = taken.first().map(|s| s.byte_start).unwrap_or(0);
        let byte_end = taken.last().map(|s| s.byte_end).unwrap_or(byte_start);
        let mut max_ascent = px(0.0);
        let mut max_descent = px(0.0);
        let mut max_font = px(0.0);
        let mut total_w = px(0.0);
        for s in &taken {
            max_ascent = max_ascent.max(s.shaped.ascent);
            max_descent = max_descent.max(s.shaped.descent);
            max_font = max_font.max(s.shaped.font_size);
            total_w = total_w.max(s.x_in_line + s.shaped.width());
        }
        let natural_h = (max_font * mult)
            .max(max_ascent + max_descent + px(4.0))
            .max(base_line_height);
        let lh = exact_line_height
            .map(|ex| ex.max(max_ascent + max_descent + px(2.0)))
            .unwrap_or(natural_h);
        let y_top = *running_y;
        *running_y += lh;
        lines.push(MixedVisualLine {
            byte_start,
            byte_end,
            y_top,
            line_height: lh,
            max_ascent,
            max_descent,
            total_width: total_w,
            is_first_line: lines.is_empty(),
            segments: taken,
        });
    };

    for piece in pieces {
        let piece_bg = piece.run.background_color;
        let raw_piece = &text[piece.byte_start..piece.byte_end];
        // 防御段落软回车（`\n`/`\r`）直接进入 `shape_line` 触发 GPUI panic：按换行拆分子片段并强制起新视觉行
        let mut sub_start = 0usize;
        let mut sub_spans: Vec<(usize, usize, bool)> = Vec::new();
        for (rel, ch) in raw_piece.char_indices() {
            if ch == '\n' || ch == '\r' {
                sub_spans.push((sub_start, rel, ch == '\n'));
                sub_start = rel + ch.len_utf8();
            }
        }
        if sub_start <= raw_piece.len() {
            sub_spans.push((sub_start, raw_piece.len(), false));
        }

        for (seg_rel_s, seg_rel_e, forced_break) in sub_spans {
            let abs_s = piece.byte_start + seg_rel_s;
            let abs_e = piece.byte_start + seg_rel_e;
            if abs_s < abs_e {
                let piece_str: SharedString = text[abs_s..abs_e].to_string().into();
                let mut sub_run = piece.run.clone();
                sub_run.len = piece_str.len();
                let mut rem_shaped =
                    window
                        .text_system()
                        .shape_line(piece_str, piece.font_size, &[sub_run], None);
                let mut rem_start = abs_s;
                let piece_end = abs_e;

                while rem_start < piece_end {
                    let is_first = lines.is_empty();
                    let avail = if is_first && width > first_indent + px(28.0) {
                        (width - first_indent).max(px(24.0))
                    } else {
                        width.max(px(24.0))
                    };
                    let rem_w = (avail - cur_x).max(px(0.0));
                    let shaped_w = rem_shaped.width();

                    if shaped_w <= rem_w + px(0.5) {
                        cur_segments.push(MixedSegment {
                            byte_start: rem_start,
                            byte_end: piece_end,
                            x_in_line: cur_x,
                            y_shift: piece.y_shift,
                            background_color: piece_bg,
                            shaped: Rc::new(rem_shaped),
                        });
                        cur_x += shaped_w;
                        break;
                    }

                    let rem_slice = &text[rem_start..piece_end];
                    let raw_idx = rem_shaped.index_for_x(rem_w).unwrap_or_else(|| {
                        let mut guess = rem_shaped.closest_index_for_x(rem_w);
                        while guess > 0 && rem_shaped.x_for_index(guess) > rem_w {
                            guess = prev_char_boundary(rem_slice, guess);
                        }
                        guess
                    });
                    let mut cut = clamp_char_boundary(rem_slice, raw_idx);
                    while cut > 0 && rem_shaped.x_for_index(cut) > rem_w + px(0.5) {
                        cut = prev_char_boundary(rem_slice, cut);
                    }

                    // 1. 西文单词完整性：尽量避免从英文/数字单词中间硬切断
                    if cut > 0
                        && cut < rem_slice.len()
                        && rem_slice[cut..]
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_alphanumeric())
                        && rem_slice[..cut]
                            .chars()
                            .next_back()
                            .is_some_and(|c| c.is_ascii_alphanumeric())
                    {
                        let mut wb = cut;
                        while wb > 0
                            && rem_slice[..wb]
                                .chars()
                                .next_back()
                                .is_some_and(|c| c.is_ascii_alphanumeric())
                        {
                            wb = prev_char_boundary(rem_slice, wb);
                        }
                        if wb > 0 || !cur_segments.is_empty() {
                            cut = wb;
                        }
                    }

                    // 2. 中文标点避头尾禁则（防止逗号、句号、顿号等避头标点孤立掉入下一行首，或前括号/书名号孤立留在行尾）
                    if kinsoku && cut > 0 && cut < rem_slice.len() {
                        if let Some(next_ch) = rem_slice[cut..].chars().next()
                            && is_kinsoku_no_start(next_ch)
                        {
                            let next_end = cut + next_ch.len_utf8();
                            let overflow_allow = if is_cjk_justify_char(next_ch) {
                                piece.font_size * 0.48
                            } else {
                                px(6.0)
                            };
                            if rem_shaped.x_for_index(next_end) <= rem_w + overflow_allow {
                                // 允许避头标点按 Word/WPS `w:overflowPunct` 规则微溢出纳入当前行尾
                                cut = next_end;
                            } else {
                                let back = prev_char_boundary(rem_slice, cut);
                                if back > 0 {
                                    cut = back;
                                }
                            }
                        }
                        while cut > 0
                            && rem_slice[..cut]
                                .chars()
                                .next_back()
                                .is_some_and(is_kinsoku_no_end)
                        {
                            let back = prev_char_boundary(rem_slice, cut);
                            if back == 0 && cur_segments.is_empty() {
                                break;
                            }
                            cut = back;
                        }
                    }

                    if cut == 0 {
                        if !cur_segments.is_empty() {
                            finalize_line(&mut cur_segments, &mut lines, &mut running_y);
                            cur_x = px(0.0);
                            continue;
                        }
                        // 极窄容器保底推进 1 个字符，杜绝死循环
                        cut = rem_slice
                            .chars()
                            .next()
                            .map(char::len_utf8)
                            .unwrap_or(rem_slice.len());
                    }

                    if cut >= rem_slice.len() {
                        cur_segments.push(MixedSegment {
                            byte_start: rem_start,
                            byte_end: piece_end,
                            x_in_line: cur_x,
                            y_shift: piece.y_shift,
                            background_color: piece_bg,
                            shaped: Rc::new(rem_shaped),
                        });
                        cur_x += shaped_w;
                        break;
                    }

                    let (head_shaped, tail_shaped) = rem_shaped.split_at(cut);
                    cur_segments.push(MixedSegment {
                        byte_start: rem_start,
                        byte_end: rem_start + cut,
                        x_in_line: cur_x,
                        y_shift: piece.y_shift,
                        background_color: piece_bg,
                        shaped: Rc::new(head_shaped),
                    });
                    finalize_line(&mut cur_segments, &mut lines, &mut running_y);
                    cur_x = px(0.0);
                    rem_start += cut;
                    rem_shaped = tail_shaped;
                }
            }
            if forced_break {
                if cur_segments.is_empty() {
                    let y_top = running_y;
                    running_y += base_line_height;
                    lines.push(MixedVisualLine {
                        byte_start: abs_e,
                        byte_end: abs_e,
                        y_top,
                        line_height: base_line_height,
                        max_ascent: base_font_size * 0.8,
                        max_descent: base_font_size * 0.2,
                        total_width: px(0.0),
                        is_first_line: lines.is_empty(),
                        segments: Vec::new(),
                    });
                } else {
                    finalize_line(&mut cur_segments, &mut lines, &mut running_y);
                }
                cur_x = px(0.0);
            }
        }
    }

    finalize_line(&mut cur_segments, &mut lines, &mut running_y);
    if justify && lines.len() > 1 {
        apply_justify_to_lines(text, &mut lines, width, first_indent);
    }
    lines
}

/// 判断字符是否可在中文两端对齐（Justify）时作为字间伸展锚点（涵盖 CJK 汉字与全角中文标点）。
#[inline]
fn is_cjk_justify_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x2E80..=0x2EFF
            | 0x3000..=0x303F
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFFEF
            | 0x20000..=0x2A6DF
    ) || matches!(ch, '“' | '”' | '‘' | '’' | '—' | '…' | '·')
}

/// 对非末行满行执行真正的 Word / WPS 中文与中西文混排两端对齐（零重新整形，直接切分 `ShapedLine` 并均分余量至字间与空格）。
fn apply_justify_to_lines(
    text: &str,
    lines: &mut [MixedVisualLine],
    width: Pixels,
    first_indent: Pixels,
) {
    let line_count = lines.len();
    for line in lines.iter_mut().take(line_count.saturating_sub(1)) {
        let avail = if line.is_first_line && width > first_indent + px(28.0) {
            (width - first_indent).max(px(24.0))
        } else {
            width.max(px(24.0))
        };
        // 扣除行末残留半角空格的不可见宽，避免中西文混排在英文单词换行处右侧虚空
        let trailing_space_w = line
            .segments
            .last()
            .and_then(|seg| {
                let s = text.get(seg.byte_start..seg.byte_end)?;
                let trimmed = s.trim_end_matches(' ');
                if trimmed.len() < s.len() {
                    Some(seg.shaped.width() - seg.shaped.x_for_index(trimmed.len()))
                } else {
                    None
                }
            })
            .unwrap_or(px(0.0));
        let visual_w = (line.total_width - trailing_space_w).max(px(0.0));
        let extra = avail - visual_w;
        if f32::from(extra) <= 0.6 || f32::from(extra) > f32::from(avail) * 0.45 {
            continue;
        }

        // 统计本行所有可扩展槽位（汉字字间、中西文交界与 ASCII 空格；保持英文单词内部紧密不断裂）
        let mut seg_cuts: Vec<Vec<usize>> = Vec::with_capacity(line.segments.len());
        let mut inter_seg_expand: Vec<bool> = Vec::with_capacity(line.segments.len());
        let mut total_slots = 0usize;

        for (i, seg) in line.segments.iter().enumerate() {
            let slice = text.get(seg.byte_start..seg.byte_end).unwrap_or("");
            let mut cuts = Vec::new();
            let mut prev_ch: Option<char> = None;
            for (rel, ch) in slice.char_indices() {
                if let Some(p) = prev_ch {
                    let expand = p == ' ' || is_cjk_justify_char(p) || is_cjk_justify_char(ch);
                    if expand && rel > 0 && rel < slice.len() {
                        cuts.push(rel);
                        total_slots += 1;
                    }
                }
                prev_ch = Some(ch);
            }
            seg_cuts.push(cuts);

            if i + 1 < line.segments.len() {
                let next_seg = &line.segments[i + 1];
                let left_ch = slice.chars().next_back();
                let right_ch = text
                    .get(next_seg.byte_start..next_seg.byte_end)
                    .and_then(|s| s.chars().next());
                let between = match (left_ch, right_ch) {
                    (Some(a), Some(b)) => {
                        a == ' ' || is_cjk_justify_char(a) || is_cjk_justify_char(b)
                    }
                    _ => false,
                };
                if between {
                    total_slots += 1;
                }
                inter_seg_expand.push(between);
            }
        }

        if total_slots == 0 {
            continue;
        }
        let gap_px = (extra / total_slots as f32).min(px(14.0));
        let old_segs = std::mem::take(&mut line.segments);
        let mut new_segs = Vec::with_capacity(old_segs.len() + total_slots);
        let mut x_cursor = px(0.0);

        for (i, seg) in old_segs.into_iter().enumerate() {
            let cuts = &seg_cuts[i];
            if cuts.is_empty() {
                let seg_w = seg.shaped.width();
                new_segs.push(MixedSegment {
                    byte_start: seg.byte_start,
                    byte_end: seg.byte_end,
                    x_in_line: x_cursor,
                    y_shift: seg.y_shift,
                    background_color: seg.background_color,
                    shaped: seg.shaped,
                });
                x_cursor += seg_w;
            } else {
                let mut rem_shaped = (*seg.shaped).clone();
                let mut prev_rel = 0usize;
                for &rel in cuts {
                    let step = rel.saturating_sub(prev_rel);
                    if step == 0 || step >= rem_shaped.len() {
                        continue;
                    }
                    let (head, tail) = rem_shaped.split_at(step);
                    let head_w = head.width();
                    new_segs.push(MixedSegment {
                        byte_start: seg.byte_start + prev_rel,
                        byte_end: seg.byte_start + rel,
                        x_in_line: x_cursor,
                        y_shift: seg.y_shift,
                        background_color: seg.background_color,
                        shaped: Rc::new(head),
                    });
                    x_cursor += head_w + gap_px;
                    prev_rel = rel;
                    rem_shaped = tail;
                }
                if seg.byte_start + prev_rel < seg.byte_end {
                    let tail_w = rem_shaped.width();
                    new_segs.push(MixedSegment {
                        byte_start: seg.byte_start + prev_rel,
                        byte_end: seg.byte_end,
                        x_in_line: x_cursor,
                        y_shift: seg.y_shift,
                        background_color: seg.background_color,
                        shaped: Rc::new(rem_shaped),
                    });
                    x_cursor += tail_w;
                }
            }

            if inter_seg_expand.get(i).copied().unwrap_or(false) {
                x_cursor += gap_px;
            }
        }

        line.total_width = x_cursor;
        line.segments = new_segs;
    }
}

/// 退回至指定字节偏移之前的上一个合法 UTF-8 字符边界。
#[inline]
fn prev_char_boundary(s: &str, offset: usize) -> usize {
    let mut i = offset.min(s.len()).saturating_sub(1);
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// 测算含首行缩进的多 Run 同字号段落总视觉高度（用于 `request_measured_layout`）。
#[allow(clippy::too_many_arguments)]
fn shape_paragraph_with_indent(
    text: &SharedString,
    runs: &[DocRenderRun],
    marked: Option<&Range<usize>>,
    style: &TextStyle,
    font_size: Pixels,
    line_height: Pixels,
    width: Pixels,
    first_indent: Pixels,
    window: &Window,
) -> (Option<WrappedLine>, Option<WrappedLine>, Pixels) {
    let (fl, _, rl) = shape_paragraph_with_indent_parts(
        text,
        runs,
        marked,
        style,
        font_size,
        width,
        first_indent,
        window,
    );
    let total_h = match (&fl, &rl) {
        (Some(_), Some(rest)) => line_height + rest.size(line_height).height,
        (Some(_), None) => line_height,
        (None, Some(all)) => all.size(line_height).height,
        (None, None) => line_height,
    };
    (fl, rl, total_h)
}

/// 对带首行缩进的多 Run 段落执行二段式 DirectWrite 折行：首行按 `width - first_indent` 断行，后续行按满宽 `width` 断行。
#[allow(clippy::too_many_arguments)]
fn shape_paragraph_with_indent_parts(
    text: &SharedString,
    runs: &[DocRenderRun],
    marked: Option<&Range<usize>>,
    style: &TextStyle,
    font_size: Pixels,
    width: Pixels,
    first_indent: Pixels,
    window: &Window,
) -> (Option<WrappedLine>, usize, Option<WrappedLine>) {
    let full_runs = build_slice_text_runs(text, 0, runs, marked, style);
    if f32::from(first_indent) < 1.0 || width <= first_indent + px(28.0) {
        let wl = window
            .text_system()
            .shape_text(text.clone(), font_size, &full_runs, Some(width), None)
            .ok()
            .and_then(|mut lines| lines.drain(..).next());
        return (None, 0, wl);
    }

    let first_w = (width - first_indent).max(px(24.0));
    let probe = window
        .text_system()
        .shape_text(text.clone(), font_size, &full_runs, Some(first_w), None)
        .ok()
        .and_then(|mut lines| lines.drain(..).next());

    let Some(probed) = probe else {
        return (None, 0, None);
    };
    let Some(first_wrap) = probed.wrap_boundaries.first() else {
        return (None, 0, Some(probed));
    };

    let raw_split = probed
        .unwrapped_layout
        .runs
        .get(first_wrap.run_ix)
        .and_then(|r| r.glyphs.get(first_wrap.glyph_ix))
        .map(|g| g.index)
        .unwrap_or(0);
    let split = clamp_char_boundary(text, raw_split);
    if split == 0 || split >= text.len() {
        return (None, 0, Some(probed));
    }

    let head_str: SharedString = text[..split].to_string().into();
    let tail_str: SharedString = text[split..].to_string().into();
    let head_marked = marked.and_then(|m| {
        let s = m.start.min(split);
        let e = m.end.min(split);
        (s < e).then_some(s..e)
    });
    let tail_marked = marked.and_then(|m| {
        let s = m.start.saturating_sub(split);
        let e = m.end.saturating_sub(split);
        (s < e).then_some(s..e)
    });

    let head_runs = build_slice_text_runs(&head_str, 0, runs, head_marked.as_ref(), style);
    let tail_runs = build_slice_text_runs(&tail_str, split, runs, tail_marked.as_ref(), style);

    let fl = window
        .text_system()
        .shape_text(head_str, font_size, &head_runs, None, None)
        .ok()
        .and_then(|mut lines| lines.drain(..).next());
    let rl = window
        .text_system()
        .shape_text(tail_str, font_size, &tail_runs, Some(width), None)
        .ok()
        .and_then(|mut lines| lines.drain(..).next());

    (fl, split, rl)
}

/// 根据视觉纵坐标计算所在折行行号（0 基）。
fn line_index_for_y(y: Pixels, line_height: Pixels) -> usize {
    let lh = f32::from(line_height).max(1.0);
    (f32::from(y).max(0.0) / lh).floor() as usize
}

/// 计算指定视觉折行的实际渲染像素宽度。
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

/// 计算不同水平对齐方式下的行首水平像素偏移量。
fn align_x_offset(align: TextAlign, container_width: Pixels, line_width: Pixels) -> Pixels {
    match align {
        TextAlign::Left => px(0.0),
        TextAlign::Center => ((container_width - line_width) * 0.5).max(px(0.0)),
        TextAlign::Right => (container_width - line_width).max(px(0.0)),
    }
}

/// 双击时查找光标附近的词/连续字符段边界（兼容英文单词、数字与中文短语）。
fn word_bounds_around(s: &str, offset: usize) -> (usize, usize) {
    if s.is_empty() {
        return (0, 0);
    }
    let idx = clamp_char_boundary(s, offset);
    let mut best = (idx, idx);
    for (start, word) in s.unicode_word_indices() {
        let end = start + word.len();
        if idx >= start && idx <= end {
            return (start, end);
        }
        best = (start, end);
    }
    let _ = best;
    // 若落在标点或空白上则选中当前单个字素
    for (start, g) in s.grapheme_indices(true) {
        let end = start + g.len();
        if idx >= start && idx < end {
            return (start, end);
        }
    }
    (0, s.len())
}

/// 将任意字节偏移安全收敛到合法 UTF-8 字符边界。
fn clamp_char_boundary(s: &str, byte_offset: usize) -> usize {
    let mut idx = byte_offset.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}
