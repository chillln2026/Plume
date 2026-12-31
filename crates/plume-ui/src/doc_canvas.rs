//! 文字处理 A4 纸张工作台画布与水平厘米标尺组件（浅灰工作台 + 居中 A4 白纸 + 四角页边距裁剪标记）。

use gpui::{
    AnyElement, Entity, FontStyle, FontWeight, MouseButton, div, prelude::*, px, rgb,
};
use plume_doc::{ParagraphStyleKind, ParagraphView, TextAlignKind, WordDocument};

use crate::text_input::PlumeTextInput;
use crate::theme::{OfficeTheme, color_rgb_to_hsla};

/// 标准 A4 逻辑像素宽度（96 DPI 下 210mm ≈ 794px）。
pub const A4_WIDTH_PX: f32 = 794.0;

/// 标准 A4 逻辑像素最小高度（96 DPI 下 297mm ≈ 1123px）。
pub const A4_HEIGHT_PX: f32 = 1123.0;

/// 渲染文字模式上下文栏：可开关的厘米刻度水平标尺（24px）。
pub fn render_horizontal_ruler(theme: OfficeTheme, zoom: f32) -> AnyElement {
    let paper_w = (A4_WIDTH_PX * zoom).clamp(480.0, 1200.0);
    let margin_px = 76.0 * zoom;
    let body_w = (paper_w - margin_px * 2.0).max(200.0);
    let ticks = 16usize;

    let mut ruler_ticks = div()
        .w(px(body_w))
        .h_full()
        .bg(theme.surface_white)
        .flex()
        .flex_row()
        .items_end()
        .justify_between()
        .px_1();

    for i in 1..=ticks {
        ruler_ticks = ruler_ticks.child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(9.5))
                        .text_color(theme.text_muted)
                        .child(format!("{i}")),
                )
                .child(div().w(px(1.0)).h(px(5.0)).bg(rgb(0xB8C0CC))),
        );
    }

    div()
        .h(px(24.0))
        .w_full()
        .bg(theme.header_bg)
        .border_b_1()
        .border_color(theme.border_subtle)
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .w(px(paper_w))
                .h(px(18.0))
                .bg(rgb(0xE1E6EE))
                .border_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_row()
                .items_center()
                .child(div().w(px(margin_px)).h_full())
                .child(ruler_ticks)
                .child(div().w(px(margin_px)).h_full()),
        )
        .into_any_element()
}

/// 渲染四角 WPS 经典 L 形页边距裁剪标记。
fn crop_mark_corner(top: bool, left: bool) -> impl IntoElement {
    let mark_color = rgb(0xBAC3CF);
    let mut c = div().absolute().w(px(14.0)).h(px(14.0));
    c = if top { c.top(px(58.0)) } else { c.bottom(px(58.0)) };
    c = if left { c.left(px(58.0)) } else { c.right(px(58.0)) };

    // 水平段与垂直段拼出 L 形直角标记
    let h_bar = if top {
        div().absolute().bottom_0().left_0().w_full().h(px(1.0)).bg(mark_color)
    } else {
        div().absolute().top_0().left_0().w_full().h(px(1.0)).bg(mark_color)
    };
    let v_bar = if left {
        div().absolute().top_0().right_0().w(px(1.0)).h_full().bg(mark_color)
    } else {
        div().absolute().top_0().left_0().w(px(1.0)).h_full().bg(mark_color)
    };

    c.child(h_bar).child(v_bar)
}

/// 渲染文字模式核心画布（居中 A4 白纸 + 细腻阴影 + 四角裁剪标记 + 段落所见即所得编辑）。
pub fn render_doc_canvas(
    doc: &WordDocument,
    theme: OfficeTheme,
    editing_para: Option<usize>,
    editor: &Entity<PlumeTextInput>,
    on_select_para: impl Fn(usize, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
) -> AnyElement {
    let zoom = doc.zoom.clamp(0.6, 1.8);
    let paper_w = A4_WIDTH_PX * zoom;
    let paper_min_h = A4_HEIGHT_PX * zoom;
    let pad_x = 76.0 * zoom;
    let pad_y = 72.0 * zoom;

    let paragraphs = doc.paragraphs_view();
    let active_idx = doc.active_paragraph;

    let mut content_col = div().flex().flex_col().gap(px(10.0 * zoom)).w_full();

    for para in paragraphs {
        let p_idx = para.index;
        let is_active = p_idx == active_idx;
        let is_editing = editing_para == Some(p_idx);
        let on_click_cb = on_select_para.clone();

        let para_el = if is_editing {
            div()
                .id(("doc-para-edit", p_idx))
                .w_full()
                .min_h(px(30.0 * zoom))
                .px_2()
                .py_1()
                .rounded(px(3.0))
                .bg(rgb(0xF6F9FE))
                .border_1()
                .border_color(theme.accent)
                .child(editor.clone())
        } else {
            render_paragraph_line(&para, is_active, zoom, theme)
                .id(("doc-para", p_idx))
                .cursor_text()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    on_click_cb(p_idx, window, cx);
                })
        };

        content_col = content_col.child(para_el);
    }

    let paper = div()
        .relative()
        .w(px(paper_w))
        .min_h(px(paper_min_h))
        .bg(theme.surface_white)
        .border_1()
        .border_color(rgb(0xD5DCE6))
        .shadow_md()
        .px(px(pad_x))
        .py(px(pad_y))
        .child(crop_mark_corner(true, true))
        .child(crop_mark_corner(true, false))
        .child(crop_mark_corner(false, true))
        .child(crop_mark_corner(false, false))
        .child(content_col);

    div()
        .id("doc-workspace-scroll")
        .flex_1()
        .size_full()
        .bg(theme.doc_desk_bg)
        .overflow_y_scroll()
        .flex()
        .justify_center()
        .py(px(24.0))
        .px(px(24.0))
        .child(paper)
        .into_any_element()
}

/// 渲染单条静态排版段落视图（支持标题级别、中文字号、粗斜体与对齐）。
fn render_paragraph_line(
    para: &ParagraphView,
    is_active: bool,
    zoom: f32,
    theme: OfficeTheme,
) -> gpui::Div {
    let base_pt = para.font_size_tenth_pt as f32 / 10.0;
    let font_px = (base_pt * 1.333 * zoom).clamp(11.0, 46.0);
    let line_h = match para.style {
        ParagraphStyleKind::Heading1 => font_px * 1.45,
        ParagraphStyleKind::Heading2 | ParagraphStyleKind::Heading3 => font_px * 1.4,
        ParagraphStyleKind::Normal => font_px * 1.65,
    };

    let mut row = div()
        .w_full()
        .px_1()
        .py(px(2.0))
        .rounded(px(2.0))
        .text_size(px(font_px))
        .line_height(px(line_h))
        .font_family(para.font_family.clone())
        .text_color(
            para.text_color
                .map(color_rgb_to_hsla)
                .unwrap_or_else(|| theme.text_primary.into()),
        );

    if para.bold {
        row = row.font_weight(FontWeight::BOLD);
    }
    if para.italic {
        row = row.italic();
    }
    if para.underline {
        row = row.underline();
    }

    row = match para.alignment {
        TextAlignKind::Center => row.text_center(),
        TextAlignKind::Right => row.text_right(),
        _ => row.text_left(),
    };

    if is_active {
        row = row.bg(rgb(0xF3F7FD));
    }

    let display = if para.text.is_empty() {
        "（点击此处输入段落内容...）".to_string()
    } else {
        para.text.clone()
    };
    if para.text.is_empty() {
        row = row.text_color(theme.text_muted);
    }

    let _ = FontStyle::Normal;
    row.child(display)
}
