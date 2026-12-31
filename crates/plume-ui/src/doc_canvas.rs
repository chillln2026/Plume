//! 文字处理多页 A4 懒分页纸张画布、中文标点避头尾排版渲染、嵌入式表格与水平厘米标尺组件。

use gpui::{
    AnyElement, App, Entity, FontStyle, FontWeight, MouseButton, Pixels, Point, Window, div,
    prelude::*, px, rgb,
};
use plume_doc::{
    A4_HEIGHT_PX, A4_WIDTH_PX, DocPage, FindMatch, PageBlock, PageMargins, ParagraphView,
    TableView, TextAlignKind, WordDocument, WrappedLine, paragraph_metrics_px,
};

use crate::icons::{LucideIcon, lucide_icon};
use crate::text_input::PlumeTextInput;
use crate::theme::{OfficeTheme, color_rgb_to_hsla};

/// A4 文档画布向主工作台回调的用户交互动作。
#[derive(Debug, Clone, PartialEq)]
pub enum DocCanvasAction {
    /// 点击段落启动无边框所见即所得行内编辑 `(段落序号, 鼠标点击坐标)`。
    EditParagraph(usize, Point<Pixels>),
    /// 点击嵌入式表格单元格启动无边框行内编辑 `(表格序号, 行, 列, 鼠标点击坐标)`。
    EditTableCell(usize, usize, usize, Point<Pixels>),
    /// 点击纸张空白区提交当前活动段落/单元格编辑并退出编辑态。
    CommitActiveEdit,
    /// 向指定表格末尾追加一行。
    AddTableRow(usize),
    /// 删除指定表格末行。
    RemoveTableRow(usize),
    /// 向指定表格右侧追加一列。
    AddTableCol(usize),
    /// 删除指定表格。
    DeleteTable(usize),
    /// 按需向后展开更多懒分页页面。
    LoadMorePages,
}

/// A4 文档画布渲染参数上下文。
pub struct DocCanvasOptions<'a> {
    /// 当前处于编辑态的段落序号。
    pub editing_para: Option<usize>,
    /// 当前处于编辑态的表格单元格 `(表格序号, 行, 列)`。
    pub editing_table_cell: Option<(usize, usize, usize)>,
    /// 共享行内单行文本输入框实体。
    pub editor: &'a Entity<PlumeTextInput>,
    /// 当前查找关键字（非空时对命中段落高亮标注）。
    pub find_query: &'a str,
    /// 当前文档查找命中结果集。
    pub find_matches: &'a [FindMatch],
    /// 当前聚焦的命中条目索引。
    pub active_match_index: usize,
}

/// 渲染文字模式上下文栏：可开关的厘米刻度水平标尺（联动当前页边距与段落缩进滑标）。
pub fn render_horizontal_ruler(
    theme: OfficeTheme,
    zoom: f32,
    margins: PageMargins,
    indent_left_pt: f32,
    first_line_indent_pt: f32,
) -> AnyElement {
    let paper_w = (A4_WIDTH_PX * zoom).clamp(480.0, 1280.0);
    let left_m = margins.left_px * zoom;
    let right_m = margins.right_px * zoom;
    let body_w = (paper_w - left_m - right_m).max(200.0);
    let ticks = 16usize;

    let left_indent_px = (indent_left_pt * 1.333 * zoom).clamp(0.0, body_w * 0.45);
    let first_indent_px =
        ((indent_left_pt + first_line_indent_pt) * 1.333 * zoom).clamp(0.0, body_w * 0.55);

    let mut ruler_ticks = div()
        .relative()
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

    // 首行缩进上三角滑标（▼）与左缩进下三角滑标（▲）分置上下边缘避免遮挡刻度数字
    ruler_ticks = ruler_ticks
        .child(
            div()
                .absolute()
                .top(px(-2.0))
                .left(px(first_indent_px))
                .text_size(px(7.0))
                .text_color(theme.accent)
                .child("▼"),
        )
        .child(
            div()
                .absolute()
                .bottom(px(-2.0))
                .left(px(left_indent_px))
                .text_size(px(7.0))
                .text_color(rgb(0x64748B))
                .child("▲"),
        );

    div()
        .h(px(26.0))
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
                .h(px(20.0))
                .bg(rgb(0xE1E6EE))
                .border_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_row()
                .items_center()
                .child(div().w(px(left_m)).h_full())
                .child(ruler_ticks)
                .child(div().w(px(right_m)).h_full()),
        )
        .into_any_element()
}

/// 渲染四角 WPS 经典 L 形页边距裁剪标记（精确对齐当前 `PageMargins`）。
fn crop_mark_corner(top: bool, left: bool, margins: PageMargins, zoom: f32) -> impl IntoElement {
    let mark_color = rgb(0xBAC3CF);
    let arm = 14.0 * zoom;
    let mut c = div().absolute().w(px(arm)).h(px(arm));
    c = if top {
        c.top(px((margins.top_px * zoom - arm).max(4.0)))
    } else {
        c.bottom(px((margins.bottom_px * zoom - arm).max(4.0)))
    };
    c = if left {
        c.left(px((margins.left_px * zoom - arm).max(4.0)))
    } else {
        c.right(px((margins.right_px * zoom - arm).max(4.0)))
    };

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

/// 渲染文字模式多页 A4 按需懒分页画布（支持中文标点避头尾断行、段落缩进/行距、嵌入式表格与查找命中高亮）。
pub fn render_doc_canvas(
    doc: &WordDocument,
    theme: OfficeTheme,
    opts: DocCanvasOptions<'_>,
    on_action: impl Fn(DocCanvasAction, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let zoom = doc.zoom.clamp(0.6, 1.8);
    let margins = doc.page_margins;
    let layout = doc.layout_pages();
    let active_para = doc.active_paragraph;
    let active_table = doc.active_table;
    let total_pages = layout.estimated_total_pages;

    let focused_match_para = opts
        .find_matches
        .get(opts.active_match_index)
        .map(|m| m.para_index);

    let mut pages_stack = div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(20.0 * zoom));

    for page in &layout.pages {
        pages_stack = pages_stack.child(render_single_a4_page(
            page,
            total_pages,
            margins,
            zoom,
            active_para,
            active_table,
            theme,
            &opts,
            focused_match_para,
            on_action.clone(),
        ));
    }

    // 懒分页续载卡片（当存在尚未排版的后续页时展示）
    if layout.has_more_pages {
        let on_more = on_action.clone();
        pages_stack = pages_stack.child(
            div()
                .id("doc-lazy-load-more")
                .w(px(A4_WIDTH_PX * zoom))
                .py_3()
                .rounded(px(6.0))
                .bg(theme.surface_white)
                .border_1()
                .border_color(theme.accent)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.accent)
                .hover(move |s| s.bg(theme.accent_tint))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    on_more(DocCanvasAction::LoadMorePages, window, cx);
                })
                .child(format!(
                    "已按需懒分页渲染前 {} 页（文档总计约 {} 页） · 点击继续排版后续页",
                    layout.pages.len(),
                    total_pages
                )),
        );
    }

    let has_active_edit = opts.editing_para.is_some() || opts.editing_table_cell.is_some();
    let on_bg_commit = on_action.clone();

    div()
        .id("doc-workspace-scroll")
        .flex_1()
        .size_full()
        .bg(theme.doc_desk_bg)
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .items_center()
        .py(px(24.0))
        .px(px(24.0))
        .when(has_active_edit, |d| {
            d.on_mouse_down(MouseButton::Left, move |_, window, cx| {
                on_bg_commit(DocCanvasAction::CommitActiveEdit, window, cx);
            })
        })
        .child(pages_stack)
        .into_any_element()
}

/// 渲染单张 A4 白纸及其内部的段落与表格流。
#[allow(clippy::too_many_arguments)]
fn render_single_a4_page(
    page: &DocPage,
    total_pages: usize,
    margins: PageMargins,
    zoom: f32,
    active_para: usize,
    active_table: Option<usize>,
    theme: OfficeTheme,
    opts: &DocCanvasOptions<'_>,
    focused_match_para: Option<usize>,
    on_action: impl Fn(DocCanvasAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let paper_w = A4_WIDTH_PX * zoom;
    let paper_h = A4_HEIGHT_PX * zoom;
    let pad_l = margins.left_px * zoom;
    let pad_r = margins.right_px * zoom;
    let pad_t = margins.top_px * zoom;
    let pad_b = margins.bottom_px * zoom;

    let mut content_col = div().flex().flex_col().w_full();

    for block in &page.blocks {
        match block {
            PageBlock::Paragraph { para, lines, .. } => {
                let p_idx = para.index;
                let is_active = p_idx == active_para;
                let is_editing = opts.editing_para == Some(p_idx);
                let match_count = if opts.find_query.is_empty() {
                    0
                } else {
                    opts.find_matches
                        .iter()
                        .filter(|m| m.para_index == p_idx)
                        .count()
                };
                let is_focused_match = focused_match_para == Some(p_idx) && match_count > 0;
                let on_click = on_action.clone();

                let left_indent_px = para.indent_left_pt * 1.333 * zoom;
                let space_before_px = para.space_before_pt * 1.333 * zoom;
                let space_after_px = (para.space_after_pt * 1.333 * zoom).max(5.0 * zoom);

                let mut block_wrap = div()
                    .w_full()
                    .pl(px(left_indent_px))
                    .pt(px(space_before_px))
                    .pb(px(space_after_px));

                if para.page_break_before {
                    block_wrap = block_wrap.child(
                        div()
                            .w_full()
                            .mb(px(4.0))
                            .text_center()
                            .text_size(px(9.5))
                            .text_color(theme.text_muted)
                            .child("┈┈┈┈┈┈┈┈ 分页符 ┈┈┈┈┈┈┈┈"),
                    );
                }

                // 无边框、无底色跳变的 WPS / Word 纸面原位编辑：padding 与字体样式和静态渲染完全像素对齐
                let para_el = if is_editing {
                    div()
                        .id(("doc-para-edit", p_idx))
                        .w_full()
                        .px_1()
                        .py(px(1.5))
                        .font_family(para.font_family.clone())
                        .text_color(
                            para.text_color
                                .map(color_rgb_to_hsla)
                                .unwrap_or_else(|| theme.text_primary.into()),
                        )
                        .when(para.bold, |d| d.font_weight(FontWeight::BOLD))
                        .when(para.italic, |d| d.italic())
                        .when(para.underline, |d| d.underline())
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            cx.stop_propagation();
                            window.prevent_default();
                        })
                        .child(opts.editor.clone())
                        .into_any_element()
                } else {
                    render_wrapped_paragraph(
                        para,
                        lines,
                        is_active,
                        match_count,
                        is_focused_match,
                        zoom,
                        theme,
                    )
                    .id(("doc-para", p_idx))
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                        cx.stop_propagation();
                        window.prevent_default();
                        on_click(
                            DocCanvasAction::EditParagraph(p_idx, event.position),
                            window,
                            cx,
                        );
                    })
                    .into_any_element()
                };

                content_col = content_col.child(block_wrap.child(para_el));
            }
            PageBlock::Table { table, .. } => {
                content_col = content_col.child(render_embedded_table(
                    table,
                    active_table == Some(table.table_index),
                    opts.editing_table_cell,
                    opts.editor,
                    zoom,
                    theme,
                    on_action.clone(),
                ));
            }
        }
    }

    div()
        .id(("a4-page", page.page_number))
        .relative()
        .w(px(paper_w))
        .min_h(px(paper_h))
        .bg(theme.surface_white)
        .border_1()
        .border_color(rgb(0xD5DCE6))
        .shadow_md()
        .pl(px(pad_l))
        .pr(px(pad_r))
        .pt(px(pad_t))
        .pb(px(pad_b))
        .child(crop_mark_corner(true, true, margins, zoom))
        .child(crop_mark_corner(true, false, margins, zoom))
        .child(crop_mark_corner(false, true, margins, zoom))
        .child(crop_mark_corner(false, false, margins, zoom))
        .child(content_col)
        // 页脚页码
        .child(
            div()
                .absolute()
                .bottom(px((margins.bottom_px * zoom * 0.36).max(12.0)))
                .left_0()
                .w_full()
                .flex()
                .justify_center()
                .text_size(px((10.5 * zoom).clamp(9.0, 14.0)))
                .text_color(theme.text_muted)
                .child(format!("— 第 {} / {} 页 —", page.page_number, total_pages)),
        )
}

/// 渲染按中文避头尾规则断行后的静态段落视图（保留首行缩进、倍距行高、字体样式与查找高亮）。
fn render_wrapped_paragraph(
    para: &ParagraphView,
    lines: &[WrappedLine],
    is_active: bool,
    match_count: usize,
    is_focused_match: bool,
    zoom: f32,
    theme: OfficeTheme,
) -> gpui::Div {
    let (base_font_px, base_line_h) = paragraph_metrics_px(para);
    let font_px = (base_font_px * zoom).clamp(10.0, 56.0);
    let line_h = (base_line_h * zoom).max(font_px + 4.0);
    let first_indent_px = (para.first_line_indent_pt * 1.333 * zoom).max(0.0);

    let mut container = div()
        .relative()
        .w_full()
        .px_1()
        .py(px(1.5))
        .rounded(px(2.0))
        .flex()
        .flex_col()
        .font_family(para.font_family.clone())
        .text_size(px(font_px))
        .line_height(px(line_h))
        .text_color(
            para.text_color
                .map(color_rgb_to_hsla)
                .unwrap_or_else(|| theme.text_primary.into()),
        );

    if para.bold {
        container = container.font_weight(FontWeight::BOLD);
    }
    if para.italic {
        container = container.italic();
    }
    if para.underline {
        container = container.underline();
    }

    let _ = is_active;
    if is_focused_match {
        container = container
            .bg(rgb(0xFEF08A))
            .border_l_2()
            .border_color(rgb(0xD97706));
    } else if match_count > 0 {
        container = container.bg(rgb(0xFEF9C3));
    }

    if para.text.is_empty() {
        container = container.child(div().w_full().min_h(px(line_h)));
    } else {
        for line in lines {
            let mut line_div = div().w_full().min_h(px(line_h)).whitespace_nowrap();
            if line.is_first_line && first_indent_px > 0.5 {
                line_div = line_div.pl(px(first_indent_px));
            }
            line_div = match para.alignment {
                TextAlignKind::Center => line_div.text_center(),
                TextAlignKind::Right => line_div.text_right(),
                _ => line_div.text_left(),
            };
            container = container.child(line_div.child(line.text.clone()));
        }
    }

    if match_count > 0 {
        container = container.child(
            div()
                .absolute()
                .top(px(2.0))
                .right(px(4.0))
                .px(px(5.0))
                .rounded(px(8.0))
                .bg(if is_focused_match {
                    rgb(0xD97706)
                } else {
                    rgb(0xF59E0B)
                })
                .text_size(px(9.5))
                .text_color(gpui::white())
                .child(format!("命中 {match_count}")),
        );
    }

    let _ = FontStyle::Normal;
    container
}

/// 渲染嵌入式 Word 表格（含表头浅蓝底色、细边框、点击原位编辑单元格与表格微工具条）。
fn render_embedded_table(
    table: &TableView,
    is_active: bool,
    editing_cell: Option<(usize, usize, usize)>,
    editor: &Entity<PlumeTextInput>,
    zoom: f32,
    theme: OfficeTheme,
    on_action: impl Fn(DocCanvasAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let t_idx = table.table_index;
    let row_count = table.rows.len();
    let col_count = table.rows.first().map(Vec::len).unwrap_or(0);

    let on_add_row = on_action.clone();
    let on_del_row = on_action.clone();
    let on_add_col = on_action.clone();
    let on_del_tbl = on_action.clone();

    let micro_btn =
        |id: (&'static str, usize), icon: LucideIcon, label: &'static str, danger: bool| {
            let icon_color = if danger {
                rgb(0xC62828)
            } else {
                theme.text_secondary
            };
            div()
                .id(id)
                .h(px(20.0))
                .px(px(6.0))
                .rounded(px(3.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .cursor_pointer()
                .text_size(px(10.0))
                .text_color(icon_color)
                .hover(move |s| {
                    s.bg(if danger {
                        rgb(0xFDECEA)
                    } else {
                        theme.hover_bg
                    })
                })
                .child(lucide_icon(icon, 11.0, icon_color))
                .child(label)
        };

    let toolbar = div()
        .w_full()
        .mb(px(3.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .text_size(px(10.0))
                .text_color(if is_active {
                    theme.accent
                } else {
                    theme.text_muted
                })
                .child(lucide_icon(
                    LucideIcon::Table,
                    12.0,
                    if is_active {
                        theme.accent
                    } else {
                        theme.text_muted
                    },
                ))
                .child(format!("嵌入式表格 #{} ({row_count}×{col_count})", t_idx + 1)),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .child(
                    micro_btn(("tbl-add-row", t_idx), LucideIcon::Plus, "行", false)
                        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                            on_add_row(DocCanvasAction::AddTableRow(t_idx), w, cx)
                        }),
                )
                .child(
                    micro_btn(("tbl-del-row", t_idx), LucideIcon::Minus, "行", false)
                        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                            on_del_row(DocCanvasAction::RemoveTableRow(t_idx), w, cx)
                        }),
                )
                .child(
                    micro_btn(("tbl-add-col", t_idx), LucideIcon::Plus, "列", false)
                        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                            on_add_col(DocCanvasAction::AddTableCol(t_idx), w, cx)
                        }),
                )
                .child(
                    micro_btn(("tbl-del", t_idx), LucideIcon::Trash2, "删表", true)
                        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                            on_del_tbl(DocCanvasAction::DeleteTable(t_idx), w, cx)
                        }),
                ),
        );

    let mut grid = div()
        .w_full()
        .border_1()
        .border_color(if is_active {
            theme.accent
        } else {
            rgb(0xB8C2CE)
        })
        .rounded(px(2.0))
        .overflow_hidden()
        .flex()
        .flex_col();

    for (r_idx, row) in table.rows.iter().enumerate() {
        let is_header = r_idx == 0;
        let mut row_div = div()
            .w_full()
            .flex()
            .flex_row()
            .items_stretch()
            .when(r_idx > 0, |d| d.border_t_1().border_color(rgb(0xCBD5E1)))
            .when(is_header, |d| d.bg(rgb(0xEEF3FA)));

        for (c_idx, cell_text) in row.iter().enumerate() {
            let is_cell_editing = editing_cell == Some((t_idx, r_idx, c_idx));
            let on_cell_click = on_action.clone();
            let cell_id = t_idx * 100_000 + r_idx * 1000 + c_idx;

            let cell_box = div()
                .id(("doc-tbl-cell", cell_id))
                .flex_1()
                .min_w_0()
                .min_h(px(28.0 * zoom))
                .px(px(8.0 * zoom))
                .py(px(5.0 * zoom))
                .when(c_idx > 0, |d| d.border_l_1().border_color(rgb(0xCBD5E1)))
                .flex()
                .items_center()
                .text_size(px((12.5 * zoom).clamp(10.0, 22.0)))
                .when(is_header, |d| {
                    d.font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                })
                .when(!is_header, |d| d.text_color(theme.text_primary));

            let cell_el = if is_cell_editing {
                // 表格单元格原位编辑同样保持无额外蓝框，与 WPS / Word 表格体验一致
                cell_box
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        cx.stop_propagation();
                        window.prevent_default();
                    })
                    .child(editor.clone())
            } else {
                cell_box
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, move |event, w, cx| {
                        cx.stop_propagation();
                        w.prevent_default();
                        on_cell_click(
                            DocCanvasAction::EditTableCell(t_idx, r_idx, c_idx, event.position),
                            w,
                            cx,
                        );
                    })
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .child(if cell_text.is_empty() {
                                " ".to_string()
                            } else {
                                cell_text.clone()
                            }),
                    )
            };

            row_div = row_div.child(cell_el);
        }
        grid = grid.child(row_div);
    }

    div()
        .w_full()
        .my(px(8.0 * zoom))
        .flex()
        .flex_col()
        .child(toolbar)
        .child(grid)
}
