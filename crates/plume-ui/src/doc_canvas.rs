//! 文字处理多页 A4 懒分页纸张画布：基于统一 [`DocParagraphElement`] 实现 WPS/Word 整篇无边框直接编辑、跨段拖选、嵌入式表格与水平厘米标尺。

use std::cell::RefCell;
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, FontStyle, FontWeight, Hsla, Image, ImageFormat, MouseButton,
    MouseDownEvent, MouseMoveEvent, ObjectFit, Pixels, Point, StrikethroughStyle, TextAlign,
    UnderlineStyle, Window, div, font, img, prelude::*, px, rgb, rgba,
};
use plume_core::{BorderLineStyle, ColorRgb};
use plume_doc::{
    DocFloatingBox, DocFontSettings, DocHeaderFooterView, DocHighlightColor, DocImageFormat,
    DocImageView, DocNoteItem, DocPage, DocUnderlineKind, FindMatch, PageBlock, PageMargins,
    PageSetup, ParagraphView, TableCellView, TableView, TextAlignKind, WordDocument,
    compute_word_line_height_px,
};
use rustc_hash::FxHashMap;

use crate::doc_editor::{DocParagraphElement, DocRenderRun, PlumeDocEditor};
use crate::icons::{LucideIcon, lucide_icon};
use crate::text_input::PlumeTextInput;
use crate::theme::{OfficeTheme, color_rgb_to_hsla};

thread_local! {
    /// 按图片指纹缓存 `Arc<gpui::Image>`，避免每帧重绘重复拷贝压缩字节流并充分命中 GPUI GPU 纹理缓存。
    static DOC_IMAGE_CACHE: RefCell<FxHashMap<u64, Arc<Image>>> = RefCell::new(FxHashMap::default());
}

/// 将领域层 [`DocImageView`] 转换为带缓存的 `Arc<gpui::Image>`（不支持的格式返回 `None`）。
fn resolve_gpui_image(im: &DocImageView) -> Option<Arc<Image>> {
    let fmt = match im.format {
        DocImageFormat::Png => ImageFormat::Png,
        DocImageFormat::Jpeg => ImageFormat::Jpeg,
        DocImageFormat::Gif => ImageFormat::Gif,
        DocImageFormat::Webp => ImageFormat::Webp,
        DocImageFormat::Bmp => ImageFormat::Bmp,
        DocImageFormat::Svg => ImageFormat::Svg,
        DocImageFormat::Unknown => return None,
    };
    DOC_IMAGE_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if let Some(existing) = map.get(&im.id) {
            return Some(existing.clone());
        }
        // 控制缓存容量上限，防止长期打开海量图集无限增长
        if map.len() > 256 {
            map.clear();
        }
        let arc = Arc::new(Image {
            format: fmt,
            bytes: (*im.bytes).clone(),
            id: im.id,
        });
        map.insert(im.id, arc.clone());
        Some(arc)
    })
}

/// A4 文档画布向主工作台回调的用户交互动作。
#[derive(Debug, Clone, PartialEq)]
pub enum DocCanvasAction {
    /// 左键点击 A4 纸张或段落任意位置（直接落点、双击选词、三击选段、跨段拖选起点）。
    BodyMouseDown {
        position: Point<Pixels>,
        click_count: usize,
        shift: bool,
    },
    /// 鼠标在 A4 纸张上拖拽以实时跨段落框选文本。
    BodyMouseMove {
        position: Point<Pixels>,
        dragging: bool,
    },
    /// 结束鼠标拖选。
    BodyMouseUp,
    /// 右键点击 Word 正文或纸张弹出上下文菜单。
    BodyContextMenu(Point<Pixels>),
    /// 左键点击嵌入式表格单元格启动无边框行内编辑 `(表格序号, 行, 列, 鼠标点击坐标)`。
    EditTableCell(usize, usize, usize, Point<Pixels>),
    /// 右键点击嵌入式表格单元格弹出表格上下文菜单 `(表格序号, 行, 列, 鼠标点击坐标)`。
    TableCellContextMenu(usize, usize, usize, Point<Pixels>),
    /// 向指定表格末尾追加一行。
    AddTableRow(usize),
    /// 删除指定表格末行。
    RemoveTableRow(usize),
    /// 向指定表格右侧追加一列。
    AddTableCol(usize),
    /// 删除指定表格。
    DeleteTable(usize),
    /// 左键点击选中段落内的图片 `(段落序号, 段内图片序号)`。
    SelectImage(usize, usize),
    /// 右键点击图片弹出图片上下文菜单 `(段落序号, 段内图片序号, 鼠标坐标)`。
    ImageContextMenu(usize, usize, Point<Pixels>),
    /// 按比例因子缩放图片 `(段落序号, 段内图片序号, 缩放因子)`。
    ResizeImageScale(usize, usize, f32),
    /// 按页面正文栏宽百分比调整图片宽度 `(段落序号, 段内图片序号, 栏宽比例 0.25..=1.0)`。
    ResizeImageWidthRatio(usize, usize, f32),
    /// 恢复图片原始像素尺寸 `(段落序号, 段内图片序号)`。
    ResetImageSize(usize, usize),
    /// 设置图片水平对齐方式 `(段落序号, 对齐方式)`。
    AlignImage(usize, TextAlignKind),
    /// 从本地选择新文件替换图片 `(段落序号, 段内图片序号)`。
    ReplaceImage(usize, usize),
    /// 删除指定图片 `(段落序号, 段内图片序号)`。
    DeleteImage(usize, usize),
    /// 按需向后展开更多懒分页页面。
    LoadMorePages,
}

/// A4 文档画布渲染参数上下文。
pub struct DocCanvasOptions<'a> {
    /// 整篇文档连续直接编辑器实体。
    pub doc_editor: &'a Entity<PlumeDocEditor>,
    /// 当前处于编辑态的嵌入式表格单元格 `(表格序号, 行, 列)`。
    pub editing_table_cell: Option<(usize, usize, usize)>,
    /// 当前在纸面上高亮选中的图片 `(段落序号, 段内图片序号)`。
    pub selected_image: Option<(usize, usize)>,
    /// 嵌入式表格单元格行内文本编辑器实体。
    pub table_cell_editor: &'a Entity<PlumeTextInput>,
    /// 当前查找关键字（非空时对命中段落高亮标注）。
    pub find_query: &'a str,
    /// 当前文档查找命中结果集。
    pub find_matches: &'a [FindMatch],
    /// 当前聚焦的命中条目索引。
    pub active_match_index: usize,
}

/// 渲染文字模式上下文栏：可开关的厘米刻度水平标尺（联动文档真实纸宽、页边距与段落缩进滑标）。
pub fn render_horizontal_ruler(
    theme: OfficeTheme,
    zoom: f32,
    paper_width_px: f32,
    margins: PageMargins,
    indent_left_pt: f32,
    first_line_indent_pt: f32,
) -> AnyElement {
    let paper_w = (paper_width_px * zoom).clamp(480.0, 1440.0);
    let left_m = margins.left_px * zoom;
    let right_m = margins.right_px * zoom;
    let body_w = (paper_w - left_m - right_m).max(200.0);
    // 物理厘米像素刻度（96 DPI 下 1cm = 96 / 2.54 ≈ 37.8px），与真实 A4 页边距和缩进像素 1:1 对齐
    let cm_px = (96.0 / 2.54) * zoom;
    let max_cm = ((body_w - 6.0) / cm_px).floor().max(1.0) as usize;

    let left_indent_px = (indent_left_pt * (96.0 / 72.0) * zoom).clamp(0.0, body_w * 0.45);
    let first_indent_px =
        ((indent_left_pt + first_line_indent_pt) * (96.0 / 72.0) * zoom).clamp(0.0, body_w * 0.55);

    let mut ruler_ticks = div()
        .relative()
        .w(px(body_w))
        .h_full()
        .bg(theme.surface_white)
        .overflow_hidden();

    for i in 1..=max_cm {
        let x = i as f32 * cm_px;
        ruler_ticks = ruler_ticks.child(
            div()
                .absolute()
                .top(px(0.0))
                .left(px(x - 8.0))
                .w(px(16.0))
                .h_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(8.5))
                        .line_height(px(10.0))
                        .text_color(theme.text_muted)
                        .child(format!("{i}")),
                )
                .child(div().w(px(1.0)).h(px(3.5)).bg(theme.border_subtle)),
        );
    }

    // 顶部首行缩进滑标与底部左缩进滑标（紧贴边缘精准对齐，避免裁切或遮挡数字刻度）
    ruler_ticks = ruler_ticks
        .child(
            div()
                .absolute()
                .top(px(0.0))
                .left(px(first_indent_px))
                .w(px(7.0))
                .h(px(4.0))
                .rounded_b(px(2.0))
                .bg(theme.accent),
        )
        .child(
            div()
                .absolute()
                .bottom(px(0.0))
                .left(px(left_indent_px))
                .w(px(7.0))
                .h(px(4.0))
                .rounded_t(px(2.0))
                .bg(theme.text_muted),
        );

    div()
        .h(px(24.0))
        .w_full()
        .bg(theme.header_bg)
        .border_b_1()
        .border_color(theme.border_subtle)
        .px(px(24.0))
        .overflow_hidden()
        .flex()
        .flex_row()
        .items_center()
        .child(
            div()
                .mx_auto()
                .flex_shrink_0()
                .w(px(paper_w))
                .h(px(18.0))
                .bg(theme.subtle_panel_bg)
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
fn crop_mark_corner(
    top: bool,
    left: bool,
    margins: PageMargins,
    zoom: f32,
    theme: OfficeTheme,
) -> impl IntoElement {
    let mark_color = theme.border_subtle;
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

/// 渲染文字模式多页 A4 按需懒分页画布（整篇连续直接编辑，无静态/编辑态割裂，支持跨段拖选与右键菜单）。
pub fn render_doc_canvas(
    doc: &WordDocument,
    theme: OfficeTheme,
    opts: DocCanvasOptions<'_>,
    on_action: impl Fn(DocCanvasAction, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let zoom = doc.zoom.clamp(0.6, 1.8);
    let setup = doc.effective_page_setup();
    let layout = doc.layout_pages();
    let active_table = doc.active_table;
    let total_pages = layout.estimated_total_pages;
    let header_view = doc.header_view();
    let footer_view = doc.footer_view();
    let doc_notes = doc.doc_notes();
    let floating_boxes = doc.floating_boxes();
    let rendered_page_count = layout.pages.len();

    let focused_match_para = opts
        .find_matches
        .get(opts.active_match_index)
        .map(|m| m.para_index);

    let mut pages_stack = div()
        .mx_auto()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(20.0 * zoom));

    for (page_idx, page) in layout.pages.iter().enumerate() {
        let show_notes = !doc_notes.is_empty() && page_idx + 1 == rendered_page_count;
        pages_stack = pages_stack.child(render_single_a4_page(
            page,
            total_pages,
            setup,
            zoom,
            active_table,
            theme,
            header_view,
            footer_view,
            if show_notes { doc_notes } else { &[] },
            if page.page_number == 1 {
                &floating_boxes
            } else {
                &[]
            },
            &opts,
            focused_match_para,
            on_action.clone(),
        ));
    }

    if layout.has_more_pages {
        let on_more = on_action.clone();
        pages_stack = pages_stack.child(
            div()
                .id("doc-lazy-load-more")
                .w(px(setup.width_px * zoom))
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
                    cx.stop_propagation();
                    window.prevent_default();
                    on_more(DocCanvasAction::LoadMorePages, window, cx);
                })
                .child(format!(
                    "已按需懒分页渲染前 {} 页（文档总计约 {} 页） · 点击继续排版后续页",
                    layout.pages.len(),
                    total_pages
                )),
        );
    }

    let on_down = on_action.clone();
    let on_move = on_action.clone();
    let on_up = on_action.clone();
    let on_up_out = on_action.clone();
    let on_rclick = on_action;

    div()
        .id("doc-workspace-scroll")
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(theme.doc_desk_bg)
        .overflow_scroll()
        .flex()
        .flex_col()
        .py(px(24.0))
        .px(px(24.0))
        .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            window.prevent_default();
            on_down(
                DocCanvasAction::BodyMouseDown {
                    position: event.position,
                    click_count: event.click_count,
                    shift: event.modifiers.shift,
                },
                window,
                cx,
            );
        })
        .on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            window.prevent_default();
            on_rclick(DocCanvasAction::BodyContextMenu(event.position), window, cx);
        })
        .on_mouse_move(move |event: &MouseMoveEvent, window, cx| {
            if event.dragging() {
                on_move(
                    DocCanvasAction::BodyMouseMove {
                        position: event.position,
                        dragging: true,
                    },
                    window,
                    cx,
                );
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, window, cx| {
            on_up(DocCanvasAction::BodyMouseUp, window, cx);
        })
        .on_mouse_up_out(MouseButton::Left, move |_, window, cx| {
            on_up_out(DocCanvasAction::BodyMouseUp, window, cx);
        })
        .child(pages_stack)
        .into_any_element()
}

/// 渲染单个正文块切片（单栏整页或双栏/多栏中的其中一栏）。
#[allow(clippy::too_many_arguments)]
fn render_blocks_column(
    blocks: &[PageBlock],
    col_avail_w: f32,
    setup: PageSetup,
    zoom: f32,
    active_table: Option<usize>,
    theme: OfficeTheme,
    opts: &DocCanvasOptions<'_>,
    focused_match_para: Option<usize>,
    on_action: impl Fn(DocCanvasAction, &mut Window, &mut App) + Clone + 'static,
) -> gpui::Div {
    let mut col = div().flex().flex_col().flex_1().min_w_0();
    let pt_to_px = (96.0 / 72.0) * zoom;

    for (idx_in_col, block) in blocks.iter().enumerate() {
        match block {
            PageBlock::Paragraph {
                para,
                start_line_in_doc,
                ..
            } => {
                let p_idx = para.index;
                let match_count = if opts.find_query.is_empty() {
                    0
                } else {
                    opts.find_matches
                        .iter()
                        .filter(|m| m.para_index == p_idx)
                        .count()
                };
                let is_focused_match = focused_match_para == Some(p_idx) && match_count > 0;

                let left_indent_px = (para.indent_left_pt + para.hanging_indent_pt) * pt_to_px;
                let right_indent_px = para.indent_right_pt * pt_to_px;
                // 页首/栏首段落折叠段前间距（与 Word / WPS 页面视图规则一致）
                let space_before_px = if idx_in_col == 0 {
                    0.0
                } else {
                    para.space_before_pt * pt_to_px
                };
                let space_after_px = para.space_after_pt * pt_to_px;

                let mut block_wrap = div()
                    .relative()
                    .w_full()
                    .pl(px(left_indent_px))
                    .pr(px(right_indent_px))
                    .pt(px(space_before_px))
                    .pb(px(space_after_px));

                // 段落底纹与四周边框（还原引用块左灰竖线、底边分隔线与底纹）
                if let Some(bg) = para.shading_fill {
                    let (adapted, _) = theme.adapt_cell_fill(bg);
                    block_wrap = block_wrap.bg(adapted);
                }
                if let Some((bw, bcol)) = para.border_left {
                    block_wrap = block_wrap
                        .border_l(px((bw * zoom).max(1.5)))
                        .border_color(color_rgb_to_hsla(bcol))
                        .pl(px(left_indent_px + 8.0 * zoom));
                }
                if let Some((bw, bcol)) = para.border_bottom {
                    block_wrap = block_wrap
                        .border_b(px((bw * zoom).max(1.0)))
                        .border_color(color_rgb_to_hsla(bcol));
                }
                if let Some((bw, bcol)) = para.border_top {
                    block_wrap = block_wrap
                        .border_t(px((bw * zoom).max(1.0)))
                        .border_color(color_rgb_to_hsla(bcol));
                }
                if let Some((bw, bcol)) = para.border_right {
                    block_wrap = block_wrap
                        .border_r(px((bw * zoom).max(1.0)))
                        .border_color(color_rgb_to_hsla(bcol));
                }

                // 若节开启了左侧行号（`<w:lnNumType>`），在段落行左缘外侧绘制柔和行号（外层容器不裁剪水平方向）
                if setup.show_line_numbers && setup.column_count == 1 && !para.text.is_empty() {
                    block_wrap = block_wrap.child(
                        div()
                            .absolute()
                            .left(px(-34.0 * zoom))
                            .top(px(space_before_px + 2.0 * zoom))
                            .w(px(24.0 * zoom))
                            .flex()
                            .justify_end()
                            .text_size(px((9.0 * zoom).clamp(7.5, 12.0)))
                            .text_color(theme.text_muted)
                            .child(format!("{start_line_in_doc}")),
                    );
                }

                let show_text = !para.text.is_empty() || para.images.is_empty();
                if show_text {
                    let para_el = render_live_paragraph(
                        para,
                        opts.doc_editor,
                        match_count,
                        is_focused_match,
                        zoom,
                        setup.doc_grid_line_pitch_pt,
                        theme,
                    );
                    if let Some(ref marker) = para.list_marker {
                        let base_pt = (para.font_size_tenth_pt as f32 / 10.0).clamp(5.0, 72.0);
                        let marker_px = (base_pt * (96.0 / 72.0) * zoom).clamp(9.0, 48.0);
                        let line_h = compute_word_line_height_px(
                            base_pt,
                            if para.line_spacing_multiple > 0.4 {
                                para.line_spacing_multiple
                            } else {
                                1.0
                            },
                            para.line_spacing_exact_pt,
                            para.line_spacing_at_least,
                            para.snap_to_grid,
                            setup.doc_grid_line_pitch_pt,
                        ) * zoom;
                        let ink = theme.adapt_ink_color(para.text_color, false);
                        let mut marker_div = div()
                            .flex_shrink_0()
                            .pr(px(4.0 * zoom))
                            .text_size(px(marker_px))
                            .line_height(px(line_h))
                            .text_color(ink)
                            .font_family(if para.list_marker_is_bullet {
                                "Microsoft YaHei".to_string()
                            } else {
                                para.font_family.clone()
                            })
                            .child(marker.clone());
                        if para.bold && !para.list_marker_is_bullet {
                            marker_div = marker_div.font_weight(FontWeight::BOLD);
                        }
                        block_wrap = block_wrap.child(
                            div()
                                .w_full()
                                .flex()
                                .flex_row()
                                .items_start()
                                .child(marker_div)
                                .child(div().flex_1().min_w_0().child(para_el)),
                        );
                    } else {
                        block_wrap = block_wrap.child(para_el);
                    }
                    // 若段落内含脚注/尾注引用标记（如 `i,ii` 或 `1`），在不破坏可编辑文本偏移的前提下于旁侧呈现清晰上标
                    if !para.note_ref_markers.is_empty() {
                        let ref_label = para.note_ref_markers.join(",");
                        let est_x = if para.text.is_empty() {
                            4.0 * zoom
                        } else {
                            let base_pt =
                                (para.font_size_tenth_pt as f32 / 10.0).clamp(5.0, 72.0);
                            let px_per_ch = base_pt * (96.0 / 72.0) * zoom * 0.56;
                            (para.text.chars().count() as f32 * px_per_ch + 2.0)
                                .min((col_avail_w - 24.0).max(0.0))
                        };
                        block_wrap = block_wrap.child(
                            div()
                                .absolute()
                                .top(px(space_before_px))
                                .left(px(left_indent_px + est_x))
                                .text_size(px((8.5 * zoom).clamp(7.0, 12.0)))
                                .line_height(px((10.0 * zoom).clamp(8.0, 14.0)))
                                .text_color(theme.text_primary)
                                .child(ref_label),
                        );
                    }
                }

                // 渲染段落内嵌或锚定的图片（支持单击选中、四角控制点、悬浮编辑工具条与右键菜单）
                if !para.images.is_empty() {
                    let max_w = (col_avail_w - left_indent_px - right_indent_px).max(80.0);
                    let max_h = (setup.height_px * zoom * 0.72).max(160.0);
                    let mut img_row = div()
                        .w_full()
                        .my(px(4.0 * zoom))
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(8.0 * zoom));
                    img_row = match para.alignment {
                        TextAlignKind::Center => img_row.justify_center(),
                        TextAlignKind::Right => img_row.justify_end(),
                        _ => img_row.justify_start(),
                    };
                    for (im_idx, im) in para.images.iter().enumerate() {
                        if let Some(arc_img) = resolve_gpui_image(im) {
                            let raw_w = im.width_px * zoom;
                            let raw_h = im.height_px * zoom;
                            let scale = (max_w / raw_w.max(1.0))
                                .min(max_h / raw_h.max(1.0))
                                .min(1.0);
                            let dw = (raw_w * scale).max(16.0);
                            let dh = (raw_h * scale).max(16.0);
                            let is_sel = opts.selected_image == Some((p_idx, im_idx));

                            let on_sel = on_action.clone();
                            let on_rclick = on_action.clone();
                            let mut pic_frame = div()
                                .id(("doc-inline-img", p_idx * 1024 + im_idx))
                                .relative()
                                .cursor_pointer()
                                .border_2()
                                .border_color(if is_sel {
                                    theme.accent
                                } else {
                                    gpui::transparent_black().into()
                                })
                                .hover(move |s| {
                                    if is_sel {
                                        s
                                    } else {
                                        s.border_color(theme.border_subtle)
                                    }
                                })
                                .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    on_sel(DocCanvasAction::SelectImage(p_idx, im_idx), w, cx);
                                })
                                .on_mouse_up(MouseButton::Left, |_, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                })
                                .on_mouse_down(MouseButton::Right, move |ev, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    on_rclick(
                                        DocCanvasAction::ImageContextMenu(
                                            p_idx,
                                            im_idx,
                                            ev.position,
                                        ),
                                        w,
                                        cx,
                                    );
                                })
                                .child(
                                    img(arc_img)
                                        .w(px(dw))
                                        .h(px(dh))
                                        .object_fit(ObjectFit::Contain),
                                );

                            if is_sel {
                                let handle = |top: bool, left: bool| {
                                    let mut h = div()
                                        .absolute()
                                        .w(px(7.0))
                                        .h(px(7.0))
                                        .bg(rgb(0xFFFFFF))
                                        .border_1()
                                        .border_color(theme.accent);
                                    h = if top {
                                        h.top(px(-4.0))
                                    } else {
                                        h.bottom(px(-4.0))
                                    };
                                    if left {
                                        h.left(px(-4.0))
                                    } else {
                                        h.right(px(-4.0))
                                    }
                                };
                                pic_frame = pic_frame
                                    .child(handle(true, true))
                                    .child(handle(true, false))
                                    .child(handle(false, true))
                                    .child(handle(false, false));

                                let toolbar = render_selected_image_toolbar(
                                    p_idx,
                                    im_idx,
                                    im.width_px,
                                    im.height_px,
                                    para.alignment,
                                    theme,
                                    on_action.clone(),
                                );
                                let mut wrap_col = div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(toolbar)
                                    .child(pic_frame);
                                wrap_col = match para.alignment {
                                    TextAlignKind::Center => wrap_col.items_center(),
                                    TextAlignKind::Right => wrap_col.items_end(),
                                    _ => wrap_col.items_start(),
                                };
                                img_row = img_row.child(wrap_col);
                            } else {
                                img_row = img_row.child(pic_frame);
                            }
                        }
                    }
                    block_wrap = block_wrap.child(img_row);
                }

                col = col.child(block_wrap);
            }
            PageBlock::Table {
                table, row_range, ..
            } => {
                col = col.child(render_embedded_table(
                    table,
                    row_range.clone(),
                    active_table == Some(table.table_index),
                    opts.editing_table_cell,
                    opts.table_cell_editor,
                    zoom,
                    theme,
                    on_action.clone(),
                ));
            }
            PageBlock::TextBox { text, .. } => {
                col = col.child(
                    div()
                        .w_full()
                        .my(px(6.0 * zoom))
                        .p(px(10.0 * zoom))
                        .rounded(px(3.0))
                        .border_1()
                        .border_color(theme.border_subtle)
                        .bg(theme.paper_bg)
                        .text_size(px((13.0 * zoom).clamp(10.0, 22.0)))
                        .line_height(px((20.0 * zoom).clamp(14.0, 32.0)))
                        .text_color(theme.text_primary)
                        .whitespace_normal()
                        .child(text.clone()),
                );
            }
            PageBlock::ContentControl { paragraphs, .. } => {
                let mut sdt_box = div().w_full().flex().flex_col();
                for sp in paragraphs {
                    let sp_before = sp.space_before_pt * pt_to_px;
                    let sp_after = sp.space_after_pt * pt_to_px;
                    let base_pt = (sp.font_size_tenth_pt as f32 / 10.0).clamp(8.0, 36.0);
                    let font_px = (base_pt * pt_to_px).clamp(9.0, 44.0);
                    let line_h = (font_px * 1.32).max(font_px + 2.0);
                    let ink = theme.adapt_ink_color(sp.text_color, false);

                    // 自动目录（TOC）含制表符的行按「左标题 + 点状引导线 + 右页码」排布，高度还原 WPS 目录样式
                    if let Some((left_part, right_part)) = sp.text.rsplit_once('\t') {
                        let left_str = left_part.replace('\t', " ").trim().to_string();
                        let right_str = right_part.trim().to_string();
                        let mut toc_row = div()
                            .w_full()
                            .pt(px(sp_before))
                            .pb(px(sp_after))
                            .flex()
                            .flex_row()
                            .items_baseline()
                            .gap(px(4.0 * zoom))
                            .font_family(sp.font_family.clone())
                            .text_size(px(font_px))
                            .line_height(px(line_h))
                            .text_color(ink)
                            .child(div().flex_shrink_0().child(left_str))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(16.0))
                                    .h(px(1.0))
                                    .mb(px(3.0 * zoom))
                                    .border_b_1()
                                    .border_color(theme.text_muted),
                            )
                            .child(div().flex_shrink_0().child(right_str));
                        if sp.bold {
                            toc_row = toc_row.font_weight(FontWeight::BOLD);
                        }
                        sdt_box = sdt_box.child(toc_row);
                    } else if !sp.text.trim().is_empty() {
                        let mut p_div = div()
                            .w_full()
                            .pt(px(sp_before))
                            .pb(px(sp_after))
                            .font_family(sp.font_family.clone())
                            .text_size(px(font_px))
                            .line_height(px(line_h))
                            .text_color(ink)
                            .child(sp.text.clone());
                        if sp.bold {
                            p_div = p_div.font_weight(FontWeight::BOLD);
                        }
                        if sp.italic {
                            p_div = p_div.italic();
                        }
                        sdt_box = sdt_box.child(p_div);
                    }
                }
                col = col.child(sdt_box);
            }
        }
    }

    col
}

/// 渲染选中图片上方的紧凑悬浮编辑工具条（等比缩放、栏宽百分比、原尺寸、对齐、替换与删除）。
fn render_selected_image_toolbar(
    p_idx: usize,
    im_idx: usize,
    width_px: f32,
    height_px: f32,
    align: TextAlignKind,
    theme: OfficeTheme,
    on_action: impl Fn(DocCanvasAction, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let key_base = p_idx * 1024 + im_idx;
    let danger_fg = if theme.appearance.is_dark() {
        rgb(0xF87171)
    } else {
        rgb(0xC62828)
    };
    let danger_hover = if theme.appearance.is_dark() {
        rgba(0xEF444428)
    } else {
        rgb(0xFDECEA)
    };

    let text_btn = |tag: &'static str, label: &'static str, active: bool, action: DocCanvasAction| {
        let cb = on_action.clone();
        div()
            .id((tag, key_base))
            .h(px(21.0))
            .px(px(6.0))
            .rounded(px(3.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_size(px(10.5))
            .text_color(if active { theme.accent } else { theme.text_primary })
            .when(active, |d| d.bg(theme.accent_tint))
            .hover(move |s| s.bg(theme.hover_bg))
            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                cx.stop_propagation();
                w.prevent_default();
                cb(action.clone(), w, cx);
            })
            .child(label)
    };

    let icon_btn = |tag: &'static str,
                    icon: LucideIcon,
                    label: &'static str,
                    active: bool,
                    danger: bool,
                    action: DocCanvasAction| {
        let cb = on_action.clone();
        let fg = if danger {
            danger_fg
        } else if active {
            theme.accent
        } else {
            theme.text_secondary
        };
        div()
            .id((tag, key_base))
            .h(px(21.0))
            .px(px(5.0))
            .rounded(px(3.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(3.0))
            .cursor_pointer()
            .text_size(px(10.5))
            .text_color(fg)
            .when(active, |d| d.bg(theme.accent_tint))
            .hover(move |s| s.bg(if danger { danger_hover } else { theme.hover_bg }))
            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                cx.stop_propagation();
                w.prevent_default();
                cb(action.clone(), w, cx);
            })
            .child(lucide_icon(icon, 11.5, fg))
            .when(!label.is_empty(), |d| d.child(label))
    };

    let sep = || div().w(px(1.0)).h(px(13.0)).mx(px(2.0)).bg(theme.border_subtle);

    div()
        .px(px(6.0))
        .py(px(3.0))
        .rounded(px(5.0))
        .bg(theme.surface_white)
        .border_1()
        .border_color(theme.accent)
        .shadow_sm()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(2.0))
        .on_mouse_down(MouseButton::Left, |_, w, cx| {
            cx.stop_propagation();
            w.prevent_default();
        })
        .on_mouse_up(MouseButton::Left, |_, w, cx| {
            cx.stop_propagation();
            w.prevent_default();
        })
        .child(
            div()
                .text_size(px(10.0))
                .text_color(theme.text_muted)
                .pr(px(4.0))
                .child(format!("{:.0}×{:.0}px", width_px, height_px)),
        )
        .child(icon_btn(
            "img-tb-dec",
            LucideIcon::Minus,
            "",
            false,
            false,
            DocCanvasAction::ResizeImageScale(p_idx, im_idx, 0.85),
        ))
        .child(icon_btn(
            "img-tb-inc",
            LucideIcon::Plus,
            "",
            false,
            false,
            DocCanvasAction::ResizeImageScale(p_idx, im_idx, 1.15),
        ))
        .child(text_btn(
            "img-tb-25",
            "25%",
            false,
            DocCanvasAction::ResizeImageWidthRatio(p_idx, im_idx, 0.25),
        ))
        .child(text_btn(
            "img-tb-50",
            "50%",
            false,
            DocCanvasAction::ResizeImageWidthRatio(p_idx, im_idx, 0.50),
        ))
        .child(text_btn(
            "img-tb-75",
            "75%",
            false,
            DocCanvasAction::ResizeImageWidthRatio(p_idx, im_idx, 0.75),
        ))
        .child(text_btn(
            "img-tb-100",
            "100%",
            false,
            DocCanvasAction::ResizeImageWidthRatio(p_idx, im_idx, 1.0),
        ))
        .child(text_btn(
            "img-tb-orig",
            "原尺寸",
            false,
            DocCanvasAction::ResetImageSize(p_idx, im_idx),
        ))
        .child(sep())
        .child(icon_btn(
            "img-tb-al",
            LucideIcon::AlignLeft,
            "",
            align == TextAlignKind::Left,
            false,
            DocCanvasAction::AlignImage(p_idx, TextAlignKind::Left),
        ))
        .child(icon_btn(
            "img-tb-ac",
            LucideIcon::AlignCenter,
            "",
            align == TextAlignKind::Center,
            false,
            DocCanvasAction::AlignImage(p_idx, TextAlignKind::Center),
        ))
        .child(icon_btn(
            "img-tb-ar",
            LucideIcon::AlignRight,
            "",
            align == TextAlignKind::Right,
            false,
            DocCanvasAction::AlignImage(p_idx, TextAlignKind::Right),
        ))
        .child(sep())
        .child(icon_btn(
            "img-tb-rep",
            LucideIcon::Image,
            "替换",
            false,
            false,
            DocCanvasAction::ReplaceImage(p_idx, im_idx),
        ))
        .child(icon_btn(
            "img-tb-del",
            LucideIcon::Trash2,
            "删除",
            false,
            true,
            DocCanvasAction::DeleteImage(p_idx, im_idx),
        ))
        .into_any_element()
}

/// 将 macOS / 跨平台稀有字体名映射到 Windows 视觉风格最接近的系统字体，并标记是否应启用手写斜体风格。
fn map_floating_font_family(name: &str, is_cjk: bool) -> (&str, bool) {
    let lower = name.trim().to_ascii_lowercase();
    if is_cjk {
        match lower.as_str() {
            "didot" | "arial unicode ms" | "" | "simsun" | "宋体" => ("SimSun", false),
            "snell roundhand" | "kaiti" | "楷体" => ("KaiTi", false),
            "copperplate" | "simhei" | "黑体" => ("Microsoft YaHei", false),
            _ => (name, false),
        }
    } else {
        match lower.as_str() {
            "snell roundhand" => ("Segoe Script", true),
            "didot" => ("Georgia", false),
            "copperplate" => ("Georgia", true),
            "arial unicode ms" | "" => ("Microsoft YaHei", false),
            _ => (name, false),
        }
    }
}

/// 渲染单个页面级绝对定位浮动对象（全页背景图、装饰边框形状或 `<w:txbxContent>` 富文本文本框）。
fn render_floating_box(fb: &DocFloatingBox, zoom: f32, theme: OfficeTheme) -> AnyElement {
    let pt_to_px = (96.0 / 72.0) * zoom;
    let mut box_div = div()
        .absolute()
        .left(px(fb.x_px * zoom))
        .top(px(fb.y_px * zoom))
        .w(px((fb.width_px * zoom).max(2.0)))
        .h(px((fb.height_px * zoom).max(2.0)))
        .overflow_hidden()
        .flex()
        .flex_col();

    box_div = match fb.v_align {
        1 => box_div.justify_center(),
        2 => box_div.justify_end(),
        _ => box_div.justify_start(),
    };

    if let Some(bg) = fb.fill_color {
        box_div = box_div.bg(color_rgb_to_hsla(bg));
    }
    if let Some((sw, sc)) = fb.stroke {
        box_div = box_div
            .border(px((sw * zoom).max(1.0)))
            .border_color(color_rgb_to_hsla(sc));
    }

    if let Some(ref im) = fb.image
        && let Some(arc_img) = resolve_gpui_image(im)
    {
        box_div = box_div.child(
            img(arc_img)
                .size_full()
                .object_fit(ObjectFit::Fill),
        );
    }

    if !fb.paragraphs.is_empty() {
        let (il, it, ir, ib) = fb.insets_px;
        let mut content = div()
            .w_full()
            .flex_1()
            .min_h_0()
            .pl(px(il * zoom))
            .pt(px(it * zoom))
            .pr(px(ir * zoom))
            .pb(px(ib * zoom))
            .flex()
            .flex_col();
        content = match fb.v_align {
            1 => content.justify_center(),
            2 => content.justify_end(),
            _ => content.justify_start(),
        };

        for (p_idx, para) in fb.paragraphs.iter().enumerate() {
            let space_before = if p_idx == 0 {
                0.0
            } else {
                para.space_before_pt * pt_to_px
            };
            let space_after = para.space_after_pt * pt_to_px;
            let mut p_wrap = div()
                .w_full()
                .pt(px(space_before))
                .pb(px(space_after))
                .flex()
                .flex_col();

            if let Some((bw, bcol)) = para.border_top {
                p_wrap = p_wrap
                    .border_t(px((bw * zoom).max(1.0)))
                    .border_color(color_rgb_to_hsla(bcol))
                    .pt(px(space_before + 2.0 * zoom));
            }
            if let Some((bw, bcol)) = para.border_bottom {
                p_wrap = p_wrap
                    .border_b(px((bw * zoom).max(1.0)))
                    .border_color(color_rgb_to_hsla(bcol));
            }
            if let Some((bw, bcol)) = para.border_left {
                p_wrap = p_wrap
                    .border_l(px((bw * zoom).max(1.0)))
                    .border_color(color_rgb_to_hsla(bcol));
            }
            if let Some((bw, bcol)) = para.border_right {
                p_wrap = p_wrap
                    .border_r(px((bw * zoom).max(1.0)))
                    .border_color(color_rgb_to_hsla(bcol));
            }

            if !para.text.is_empty() {
                let mut line_row = div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_baseline();
                line_row = match para.alignment {
                    TextAlignKind::Center => line_row.justify_center(),
                    TextAlignKind::Right => line_row.justify_end(),
                    _ => line_row.justify_start(),
                };
                for run in &para.runs {
                    let f = &run.font;
                    let base_pt = (f.font_size_tenth_pt as f32 / 10.0).clamp(5.0, 96.0);
                    let font_px = (base_pt * pt_to_px).clamp(7.0, 128.0);
                    let line_mult = if para.line_spacing_multiple > 0.4 {
                        para.line_spacing_multiple
                    } else {
                        1.0
                    };
                    let line_h = (font_px * 1.24 * line_mult).max(font_px * 1.05);
                    let has_cjk = run.text.chars().any(|c| !c.is_ascii());
                    let raw_fam = if has_cjk {
                        f.east_asia_font.as_str()
                    } else {
                        f.ascii_font.as_str()
                    };
                    let (fam, force_italic) = map_floating_font_family(raw_fam, has_cjk);
                    let ink: Hsla = f
                        .text_color
                        .map(color_rgb_to_hsla)
                        .unwrap_or_else(|| theme.text_primary.into());
                    let display_txt = if f.all_caps {
                        run.text.to_uppercase()
                    } else {
                        run.text.clone()
                    };

                    // 若声明了较大字符间距（如证书标题 `w:spacing val="228"`），逐字按精确间距排布以复刻典雅字距
                    if f.char_spacing_pt > 1.5 && display_txt.chars().count() <= 32 {
                        let gap_px = (f.char_spacing_pt * pt_to_px).clamp(1.0, 40.0);
                        let chars: Vec<char> = display_txt.chars().collect();
                        for (ci, ch) in chars.iter().enumerate() {
                            let mut sp = div()
                                .font_family(fam.to_string())
                                .text_size(px(font_px))
                                .line_height(px(line_h))
                                .text_color(ink)
                                .child(ch.to_string());
                            if ci + 1 < chars.len() {
                                sp = sp.mr(px(gap_px));
                            }
                            if f.bold {
                                sp = sp.font_weight(FontWeight::BOLD);
                            }
                            if f.italic || force_italic {
                                sp = sp.italic();
                            }
                            line_row = line_row.child(sp);
                        }
                    } else {
                        let mut sp = div()
                            .font_family(fam.to_string())
                            .text_size(px(font_px))
                            .line_height(px(line_h))
                            .text_color(ink)
                            .child(display_txt);
                        if f.bold {
                            sp = sp.font_weight(FontWeight::BOLD);
                        }
                        if f.italic || force_italic {
                            sp = sp.italic();
                        }
                        line_row = line_row.child(sp);
                    }
                }
                p_wrap = p_wrap.child(line_row);
            }

            if !para.images.is_empty() {
                let mut img_row = div()
                    .w_full()
                    .my(px(4.0 * zoom))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(6.0 * zoom));
                img_row = match para.alignment {
                    TextAlignKind::Center => img_row.justify_center(),
                    TextAlignKind::Right => img_row.justify_end(),
                    _ => img_row.justify_start(),
                };
                for im in &para.images {
                    if let Some(arc_img) = resolve_gpui_image(im) {
                        let dw = (im.width_px * zoom).min((fb.width_px * zoom).max(16.0));
                        let dh = (im.height_px * zoom).min((fb.height_px * zoom).max(16.0));
                        img_row = img_row.child(
                            div()
                                .p(px(2.0 * zoom))
                                .bg(rgb(0xFFFFFF))
                                .border_1()
                                .border_color(rgb(0xCBD5E1))
                                .shadow_sm()
                                .child(
                                    img(arc_img)
                                        .w(px(dw))
                                        .h(px(dh))
                                        .object_fit(ObjectFit::Contain),
                                ),
                        );
                    }
                }
                p_wrap = p_wrap.child(img_row);
            }

            content = content.child(p_wrap);
        }

        box_div = box_div.child(content);
    }

    box_div.into_any_element()
}

/// 渲染单张纸张及其内部的连续段落、多栏流、页眉页脚、脚注与嵌入式表格（严格采用 `.docx` 真实纸张尺寸、页边距与中文文档网格）。
#[allow(clippy::too_many_arguments)]
fn render_single_a4_page(
    page: &DocPage,
    total_pages: usize,
    setup: PageSetup,
    zoom: f32,
    active_table: Option<usize>,
    theme: OfficeTheme,
    header_view: Option<&DocHeaderFooterView>,
    footer_view: Option<&DocHeaderFooterView>,
    doc_notes: &[DocNoteItem],
    floating_boxes: &[DocFloatingBox],
    opts: &DocCanvasOptions<'_>,
    focused_match_para: Option<usize>,
    on_action: impl Fn(DocCanvasAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let margins = setup.margins;
    let paper_w = setup.width_px * zoom;
    let paper_h = setup.height_px * zoom;
    let pad_l = margins.left_px * zoom;
    let pad_r = margins.right_px * zoom;
    let pad_t = margins.top_px * zoom;
    let pad_b = margins.bottom_px * zoom;
    let body_w = (paper_w - pad_l - pad_r).max(160.0);

    let body_content: AnyElement = if setup.column_count > 1 && !page.column_breaks.is_empty() {
        let col_gap = setup.column_space_px * zoom;
        let col_n = (page.column_breaks.len() + 1).min(setup.column_count as usize);
        let col_w = ((body_w - col_gap * (col_n - 1) as f32) / col_n as f32).max(100.0);
        let mut row_cols = div()
            .w_full()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(col_gap));
        let mut start = 0usize;
        for &brk in &page.column_breaks {
            let end = brk.min(page.blocks.len());
            row_cols = row_cols.child(render_blocks_column(
                &page.blocks[start..end],
                col_w,
                setup,
                zoom,
                active_table,
                theme,
                opts,
                focused_match_para,
                on_action.clone(),
            ));
            start = end;
        }
        if start < page.blocks.len() {
            row_cols = row_cols.child(render_blocks_column(
                &page.blocks[start..],
                col_w,
                setup,
                zoom,
                active_table,
                theme,
                opts,
                focused_match_para,
                on_action,
            ));
        }
        row_cols.into_any_element()
    } else {
        render_blocks_column(
            &page.blocks,
            body_w,
            setup,
            zoom,
            active_table,
            theme,
            opts,
            focused_match_para,
            on_action,
        )
        .flex_none()
        .w_full()
        .into_any_element()
    };

    let has_full_page_bg = floating_boxes.iter().any(|b| {
        b.image.is_some()
            && b.width_px >= setup.width_px * 0.85
            && b.height_px >= setup.height_px * 0.85
    });

    let footer_text = footer_view.and_then(|f| f.text.as_deref());
    let footer_display = footer_text.map(str::to_string).or_else(|| {
        (!has_full_page_bg).then(|| format!("— 第 {} / {} 页 —", page.page_number, total_pages))
    });

    let mut page_div = div()
        .id(("a4-page", page.page_number))
        .relative()
        .w(px(paper_w))
        .min_h(px(paper_h))
        .bg(theme.paper_bg)
        .border_1()
        .border_color(theme.border_subtle)
        .shadow_md()
        .cursor_text()
        .pl(px(pad_l))
        .pr(px(pad_r))
        .pt(px(pad_t))
        .pb(px(pad_b))
        .flex()
        .flex_col();

    // 底层浮动对象（全页背景图或 behindDoc="1" 锚点）先于正文与裁剪标记绘制
    for fb in floating_boxes.iter().filter(|b| {
        b.behind_doc
            || (b.image.is_some()
                && b.width_px >= setup.width_px * 0.85
                && b.height_px >= setup.height_px * 0.85)
    }) {
        page_div = page_div.child(render_floating_box(fb, zoom, theme));
    }

    if !has_full_page_bg {
        page_div = page_div
            .child(crop_mark_corner(true, true, margins, zoom, theme))
            .child(crop_mark_corner(true, false, margins, zoom, theme))
            .child(crop_mark_corner(false, true, margins, zoom, theme))
            .child(crop_mark_corner(false, false, margins, zoom, theme));
    }

    // 页眉：含图片时在流式顶栏按真实对齐与尺寸横排（避免遮挡正文），纯文本时绝对定位于上页边距区并遵循左/中/右对齐
    if let Some(hdr) = header_view {
        if !hdr.images.is_empty() {
            let mut hdr_flow = div()
                .w_full()
                .mt(px(-(pad_t * 0.55).min(42.0 * zoom)))
                .mb(px(6.0 * zoom))
                .flex()
                .flex_col()
                .gap(px(4.0 * zoom));
            let mut img_row = div()
                .w_full()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(10.0 * zoom));
            img_row = match hdr.alignment {
                TextAlignKind::Center => img_row.justify_center(),
                TextAlignKind::Right => img_row.justify_end(),
                _ => img_row.justify_start(),
            };
            let per_img_max_w = (body_w / hdr.images.len().min(3) as f32 - 8.0).max(48.0);
            for im in &hdr.images {
                if let Some(arc_img) = resolve_gpui_image(im) {
                    let raw_w = im.width_px * zoom;
                    let raw_h = im.height_px * zoom;
                    let scale = (per_img_max_w / raw_w.max(1.0))
                        .min((120.0 * zoom) / raw_h.max(1.0))
                        .min(1.0);
                    img_row = img_row.child(
                        img(arc_img)
                            .w(px((raw_w * scale).max(16.0)))
                            .h(px((raw_h * scale).max(12.0)))
                            .object_fit(ObjectFit::Contain),
                    );
                }
            }
            hdr_flow = hdr_flow.child(img_row);
            if let Some(ref txt) = hdr.text {
                let mut t_row = div()
                    .w_full()
                    .flex()
                    .text_size(px((9.5 * zoom).clamp(8.0, 12.5)))
                    .text_color(theme.text_muted)
                    .child(txt.clone());
                t_row = match hdr.alignment {
                    TextAlignKind::Center => t_row.justify_center(),
                    TextAlignKind::Right => t_row.justify_end(),
                    _ => t_row.justify_start(),
                };
                hdr_flow = hdr_flow.child(t_row);
            }
            page_div = page_div.child(hdr_flow);
        } else if let Some(ref txt) = hdr.text {
            let mut hdr_abs = div()
                .absolute()
                .top(px((pad_t * 0.32).clamp(6.0, 28.0)))
                .left(px(pad_l))
                .right(px(pad_r))
                .pb(px(3.0 * zoom))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex()
                .overflow_hidden()
                .text_size(px((9.5 * zoom).clamp(8.0, 12.5)))
                .text_color(theme.text_muted)
                .child(txt.clone());
            hdr_abs = match hdr.alignment {
                TextAlignKind::Center => hdr_abs.justify_center(),
                TextAlignKind::Right => hdr_abs.justify_end(),
                _ => hdr_abs.justify_start(),
            };
            page_div = page_div.child(hdr_abs);
        }
    }

    let endnotes: Vec<&DocNoteItem> = doc_notes.iter().filter(|n| n.is_endnote).collect();
    let footnotes: Vec<&DocNoteItem> = doc_notes.iter().filter(|n| !n.is_endnote).collect();

    let mut body_wrap = div().w_full().flex_1().flex().flex_col().child(body_content);
    // 尾注紧随正文末尾展示（复刻 Word/WPS 短横线 + 罗马标号样式，如 01_tiny_endnotes.docx）
    if !endnotes.is_empty() {
        let mut en_box = div()
            .w_full()
            .mt(px(10.0 * zoom))
            .flex()
            .flex_col()
            .gap(px(2.0 * zoom))
            .child(
                div()
                    .w(px((190.0 * zoom).min(body_w * 0.42)))
                    .h(px(1.0))
                    .mb(px(4.0 * zoom))
                    .bg(theme.text_secondary),
            );
        for n in endnotes.iter().take(12) {
            en_box = en_box.child(
                div()
                    .flex()
                    .flex_row()
                    .items_baseline()
                    .gap(px(3.0 * zoom))
                    .text_size(px((10.0 * zoom).clamp(8.5, 13.0)))
                    .line_height(px((15.0 * zoom).clamp(12.0, 20.0)))
                    .text_color(theme.text_primary)
                    .child(
                        div()
                            .text_size(px((8.5 * zoom).clamp(7.0, 11.0)))
                            .child(n.marker.clone()),
                    )
                    .child(div().flex_1().whitespace_normal().child(n.text.clone())),
            );
        }
        body_wrap = body_wrap.child(en_box);
    }

    page_div = page_div.child(body_wrap);

    // 脚注固定锚定在页面底部正文区下缘（复刻 Word/WPS 短分隔线 + 上标编号 + 超链接蓝字下划线）
    if !footnotes.is_empty() {
        let link_color = theme.adapt_ink_color(Some(ColorRgb::from_u32_rgb(0x1D4ED8)), false);
        let mut fn_box = div()
            .w_full()
            .mt(px(8.0 * zoom))
            .flex()
            .flex_col()
            .gap(px(2.0 * zoom))
            .child(
                div()
                    .w(px((190.0 * zoom).min(body_w * 0.42)))
                    .h(px(1.0))
                    .mb(px(4.0 * zoom))
                    .bg(theme.text_secondary),
            );
        for n in footnotes.iter().take(12) {
            let mut txt_div = div()
                .flex_1()
                .whitespace_normal()
                .text_color(if n.has_hyperlink {
                    link_color
                } else {
                    theme.text_secondary.into()
                })
                .child(n.text.clone());
            if n.has_hyperlink {
                txt_div = txt_div.underline();
            }
            fn_box = fn_box.child(
                div()
                    .flex()
                    .flex_row()
                    .items_baseline()
                    .gap(px(3.0 * zoom))
                    .text_size(px((10.0 * zoom).clamp(8.5, 13.0)))
                    .line_height(px((15.0 * zoom).clamp(12.0, 20.0)))
                    .child(
                        div()
                            .text_size(px((8.5 * zoom).clamp(7.0, 11.0)))
                            .text_color(theme.text_secondary)
                            .child(n.marker.clone()),
                    )
                    .child(txt_div),
            );
        }
        page_div = page_div.child(fn_box);
    }

    // 前景浮动对象（装饰边框形状与绝对定位富文本文本框）按 OOXML `relativeHeight` Z 轴顺序叠置于页面之上
    for fb in floating_boxes.iter().filter(|b| {
        !(b.behind_doc
            || (b.image.is_some()
                && b.width_px >= setup.width_px * 0.85
                && b.height_px >= setup.height_px * 0.85))
    }) {
        page_div = page_div.child(render_floating_box(fb, zoom, theme));
    }

    if let Some(footer_str) = footer_display {
        let mut ftr_abs = div()
            .absolute()
            .bottom(px((margins.bottom_px * zoom * 0.32).clamp(6.0, 26.0)))
            .left(px(pad_l))
            .right(px(pad_r))
            .flex()
            .overflow_hidden()
            .text_size(px((10.0 * zoom).clamp(8.5, 13.0)))
            .text_color(theme.text_muted)
            .child(footer_str);
        ftr_abs = match footer_view.map(|f| f.alignment).unwrap_or(TextAlignKind::Center) {
            TextAlignKind::Left => ftr_abs.justify_start(),
            TextAlignKind::Right => ftr_abs.justify_end(),
            _ => ftr_abs.justify_center(),
        };
        page_div = page_div.child(ftr_abs);
    }

    page_div
}

/// 判断字符是否更适合走西文字体槽位（ASCII 字母/数字/西文标点，如 `Times New Roman`）。
#[inline]
fn is_latin_script_char(ch: char) -> bool {
    ch.is_ascii() || matches!(ch as u32, 0x00A0..=0x024F)
}

/// 将单个字符级 [`DocFontSettings`] 转换为 DirectWrite 渲染片段 [`DocRenderRun`]（支持显式指定中西文字体槽位与超链接蓝字下划线）。
fn build_doc_render_run_with_family(
    byte_start: usize,
    byte_end: usize,
    f: &DocFontSettings,
    family_override: &str,
    is_hyperlink: bool,
    zoom: f32,
    theme: OfficeTheme,
) -> DocRenderRun {
    let base_pt = (f.font_size_tenth_pt as f32 / 10.0).clamp(5.0, 72.0);
    let base_px = (base_pt * (96.0 / 72.0)).clamp(10.0, 96.0);
    let script_scale = if f.superscript || f.subscript {
        0.72
    } else {
        1.0
    };
    let font_px = (base_px * zoom * script_scale).clamp(8.0, 96.0);

    // 垂直偏移：上标上浮、下标下沉、字符位置提升/降低（正值提升对应负向 Y 偏移）
    let mut y_shift = -f.char_position_pt * (96.0 / 72.0) * zoom;
    if f.superscript {
        y_shift -= base_px * zoom * 0.28;
    } else if f.subscript {
        y_shift += base_px * zoom * 0.16;
    }

    let mut ink = if is_hyperlink && f.text_color.is_none() {
        theme.adapt_ink_color(Some(ColorRgb::from_u32_rgb(0x1D4ED8)), false)
    } else {
        theme.adapt_ink_color(f.text_color, false)
    };
    if f.hidden {
        ink.a = 0.35;
    }

    let background_color: Option<Hsla> = f.highlight_color.to_rgb().map(|c| {
        if theme.appearance.is_dark() {
            gpui::Rgba {
                r: c.r as f32 / 255.0 * 0.55,
                g: c.g as f32 / 255.0 * 0.55,
                b: c.b as f32 / 255.0 * 0.55,
                a: 0.48,
            }
            .into()
        } else {
            gpui::Rgba {
                r: c.r as f32 / 255.0,
                g: c.g as f32 / 255.0,
                b: c.b as f32 / 255.0,
                a: 0.85,
            }
            .into()
        }
    });

    let eff_underline = if is_hyperlink && f.underline_kind == DocUnderlineKind::None {
        DocUnderlineKind::Single
    } else {
        f.underline_kind
    };
    let underline = match eff_underline {
        DocUnderlineKind::None => None,
        DocUnderlineKind::Wave => Some(UnderlineStyle {
            color: Some(ink),
            thickness: px(1.2),
            wavy: true,
        }),
        DocUnderlineKind::Thick | DocUnderlineKind::Double => Some(UnderlineStyle {
            color: Some(ink),
            thickness: px(1.9),
            wavy: false,
        }),
        _ => Some(UnderlineStyle {
            color: Some(ink),
            thickness: px(1.0),
            wavy: false,
        }),
    };

    let strikethrough = if f.double_strikethrough {
        Some(StrikethroughStyle {
            color: Some(ink),
            thickness: px(2.0),
        })
    } else if f.strikethrough {
        Some(StrikethroughStyle {
            color: Some(ink),
            thickness: px(1.1),
        })
    } else {
        None
    };

    let family = if family_override.trim().is_empty() {
        "SimSun".to_string()
    } else {
        family_override.to_string()
    };
    let mut gpui_font = font(family);
    if f.bold {
        gpui_font.weight = FontWeight::BOLD;
    }
    if f.italic {
        gpui_font.style = FontStyle::Italic;
    }

    DocRenderRun {
        byte_start,
        byte_end,
        font: gpui_font,
        font_size: px(font_px),
        color: ink,
        background_color,
        underline,
        strikethrough,
        y_shift: px(y_shift),
    }
}

/// 将一段连续文本按中西文文字体系与超链接边界拆分为独立的 DirectWrite 渲染片段（中文走 `east_asia_font`，西文走 `ascii_font`）。
fn push_script_routed_runs(
    out: &mut Vec<DocRenderRun>,
    full_text: &str,
    byte_start: usize,
    byte_end: usize,
    f: &DocFontSettings,
    hyperlinks: &[(usize, usize)],
    zoom: f32,
    theme: OfficeTheme,
) {
    if byte_start >= byte_end || byte_end > full_text.len() {
        return;
    }
    let slice = &full_text[byte_start..byte_end];
    let ea = if f.east_asia_font.trim().is_empty() {
        "SimSun"
    } else {
        f.east_asia_font.as_str()
    };
    let asc = if f.ascii_font.trim().is_empty() {
        ea
    } else {
        f.ascii_font.as_str()
    };
    let split_scripts = !ea.eq_ignore_ascii_case(asc);
    let in_link = |pos: usize| hyperlinks.iter().any(|&(s, e)| pos >= s && pos < e);

    let mut seg_start = 0usize;
    let mut seg_is_latin: Option<bool> = None;
    let mut seg_is_link: Option<bool> = None;

    for (rel, ch) in slice.char_indices() {
        let abs = byte_start + rel;
        let is_lat = split_scripts && is_latin_script_char(ch);
        let is_lnk = in_link(abs);
        if let (Some(prev_lat), Some(prev_lnk)) = (seg_is_latin, seg_is_link) {
            if prev_lat != is_lat || prev_lnk != is_lnk {
                let fam = if prev_lat { asc } else { ea };
                out.push(build_doc_render_run_with_family(
                    byte_start + seg_start,
                    abs,
                    f,
                    fam,
                    prev_lnk,
                    zoom,
                    theme,
                ));
                seg_start = rel;
            }
        }
        seg_is_latin = Some(is_lat);
        seg_is_link = Some(is_lnk);
    }
    if seg_start < slice.len() {
        let fam = if seg_is_latin.unwrap_or(false) { asc } else { ea };
        out.push(build_doc_render_run_with_family(
            byte_start + seg_start,
            byte_end,
            f,
            fam,
            seg_is_link.unwrap_or(false),
            zoom,
            theme,
        ));
    }
}

/// 渲染统一实时可编辑段落（所有段落同源 DirectWrite 多 Run 排版：支持段内局部粗斜/字号/颜色/荧光笔/上下标混排、中文两端对齐、文档网格行距、首行缩进、跨段选区与实时光标）。
fn render_live_paragraph(
    para: &ParagraphView,
    doc_editor: &Entity<PlumeDocEditor>,
    match_count: usize,
    is_focused_match: bool,
    zoom: f32,
    doc_grid_line_pitch_pt: Option<f32>,
    theme: OfficeTheme,
) -> gpui::Div {
    let base_pt = (para.font_size_tenth_pt as f32 / 10.0).clamp(5.0, 72.0);
    let base_font_px = (base_pt * (96.0 / 72.0) * zoom).clamp(9.0, 96.0);
    let line_spacing_mult = if para.line_spacing_multiple > 0.4 {
        para.line_spacing_multiple
    } else {
        1.0
    };
    let line_h = compute_word_line_height_px(
        base_pt,
        line_spacing_mult,
        para.line_spacing_exact_pt,
        para.line_spacing_at_least,
        para.snap_to_grid,
        doc_grid_line_pitch_pt,
    ) * zoom;
    let exact_line_height = para
        .line_spacing_exact_pt
        .filter(|_| !para.line_spacing_at_least)
        .map(|pt| px((pt * (96.0 / 72.0) * zoom).clamp(base_font_px * 0.9, 240.0)));
    // 带列表前缀（项目符号/多级编号）时，前缀已占首行引导位，不再对正文叠加首行缩进以免出现大段空白
    let first_indent_px = if para.list_marker.is_some() {
        0.0
    } else {
        (para.first_line_indent_pt * (96.0 / 72.0) * zoom).max(0.0)
    };
    let justify = para.alignment == TextAlignKind::Justify;
    let text_align = match para.alignment {
        TextAlignKind::Center => TextAlign::Center,
        TextAlignKind::Right => TextAlign::Right,
        _ => TextAlign::Left,
    };

    let mut final_ink = theme.adapt_ink_color(para.text_color, false);
    if para.hidden {
        final_ink.a = 0.35;
    }

    let mut render_runs: Vec<DocRenderRun> = Vec::with_capacity(para.runs.len().max(1) * 2);
    if !para.runs.is_empty() {
        for r in &para.runs {
            push_script_routed_runs(
                &mut render_runs,
                &para.text,
                r.byte_start,
                r.byte_end,
                &r.font,
                &para.hyperlink_ranges,
                zoom,
                theme,
            );
        }
    } else if !para.text.is_empty() {
        let f = para.to_font_settings();
        push_script_routed_runs(
            &mut render_runs,
            &para.text,
            0,
            para.text.len(),
            &f,
            &para.hyperlink_ranges,
            zoom,
            theme,
        );
    }

    let mut container = div()
        .relative()
        .w_full()
        .rounded(px(2.0))
        .cursor_text()
        .font_family(para.font_family.clone())
        .text_size(px(base_font_px))
        .line_height(px(line_h))
        .text_color(final_ink);

    if para.bold {
        container = container.font_weight(FontWeight::BOLD);
    }
    if para.italic {
        container = container.italic();
    }

    if is_focused_match {
        container = container
            .bg(if theme.appearance.is_dark() {
                rgba(0xF59E0B38)
            } else {
                rgb(0xFEF08A)
            })
            .border_l_2()
            .border_color(rgb(0xD97706));
    } else if match_count > 0 {
        container = container.bg(if theme.appearance.is_dark() {
            rgba(0xF59E0B20)
        } else {
            rgb(0xFEF9C3)
        });
    }

    let _ = DocHighlightColor::None;
    container = container.child(DocParagraphElement {
        editor: doc_editor.clone(),
        para_index: para.index,
        text: para.text.clone().into(),
        font_size: px(base_font_px),
        line_height: px(line_h),
        line_spacing_mult: line_spacing_mult * 1.24,
        exact_line_height,
        text_align,
        justify,
        kinsoku: para.kinsoku,
        first_indent_px: px(first_indent_px),
        runs: render_runs,
    });

    if match_count > 0 {
        container = container.child(
            div()
                .absolute()
                .top(px(2.0))
                .right(px(-42.0))
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(8.0))
                .bg(if is_focused_match {
                    rgb(0xD97706)
                } else {
                    rgb(0xF59E0B)
                })
                .whitespace_nowrap()
                .text_size(px(9.5))
                .line_height(px(13.0))
                .text_color(gpui::white())
                .child(format!("命中 {match_count}")),
        );
    }

    container
}

/// 渲染嵌入式 Word 表格（支持跨页行区间拆分、真实列宽与 `gridSpan` 合并、原文档底纹与边框、单元格内嵌图片及无边框行内编辑）。
#[allow(clippy::too_many_arguments)]
fn render_embedded_table(
    table: &TableView,
    row_range: Range<usize>,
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
    let r_start = row_range.start.min(row_count);
    let r_end = row_range.end.min(row_count);
    let total_grid_pt: f32 = table.col_widths_pt.iter().copied().sum();

    let on_add_row = on_action.clone();
    let on_del_row = on_action.clone();
    let on_add_col = on_action.clone();
    let on_del_tbl = on_action.clone();

    let micro_btn =
        |id: (&'static str, usize), icon: LucideIcon, label: &'static str, danger: bool| {
            let icon_color = if danger {
                if theme.appearance.is_dark() {
                    rgb(0xF87171)
                } else {
                    rgb(0xC62828)
                }
            } else {
                theme.text_secondary
            };
            let danger_hover = if theme.appearance.is_dark() {
                gpui::rgba(0xEF444428)
            } else {
                rgb(0xFDECEA)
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
                        danger_hover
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
                            cx.stop_propagation();
                            w.prevent_default();
                            on_add_row(DocCanvasAction::AddTableRow(t_idx), w, cx);
                        }),
                )
                .child(
                    micro_btn(("tbl-del-row", t_idx), LucideIcon::Minus, "行", false)
                        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            on_del_row(DocCanvasAction::RemoveTableRow(t_idx), w, cx);
                        }),
                )
                .child(
                    micro_btn(("tbl-add-col", t_idx), LucideIcon::Plus, "列", false)
                        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            on_add_col(DocCanvasAction::AddTableCol(t_idx), w, cx);
                        }),
                )
                .child(
                    micro_btn(("tbl-del", t_idx), LucideIcon::Trash2, "删表", true)
                        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            on_del_tbl(DocCanvasAction::DeleteTable(t_idx), w, cx);
                        }),
                ),
        );

    let default_cell_style = TableCellView::default();
    let outer_border_color: Hsla = table
        .cell_styles
        .first()
        .and_then(|r| r.first())
        .and_then(|c| {
            c.borders
                .top
                .color
                .or(c.borders.left.color)
                .or(c.borders.bottom.color)
                .or(c.borders.right.color)
        })
        .map(color_rgb_to_hsla)
        .unwrap_or_else(|| theme.border_subtle.into());
    let mut grid = div()
        .w_full()
        .when(is_active, |d| d.border_1().border_color(theme.accent))
        .when(!is_active && table.has_explicit_borders, |d| {
            d.border_1().border_color(outer_border_color)
        })
        .overflow_hidden()
        .flex()
        .flex_col();

    for r_idx in r_start..r_end {
        let Some(row) = table.rows.get(r_idx) else {
            continue;
        };
        let row_styles = table.cell_styles.get(r_idx);
        let mut row_div = div().w_full().flex().flex_row().items_stretch();
        let mut grid_cursor = 0usize;

        for (c_idx, cell_text) in row.iter().enumerate() {
            let cell_st = row_styles
                .and_then(|rs| rs.get(c_idx))
                .unwrap_or(&default_cell_style);
            let span = cell_st.grid_span.max(1) as usize;
            let weight = if total_grid_pt > 10.0 && grid_cursor < table.col_widths_pt.len() {
                let s: f32 = table
                    .col_widths_pt
                    .iter()
                    .skip(grid_cursor)
                    .take(span)
                    .copied()
                    .sum();
                s.max(18.0)
            } else if let Some(wpt) = cell_st.width_pt {
                wpt.max(18.0)
            } else {
                (span as f32) * 100.0
            };
            grid_cursor += span;

            let is_cell_editing = editing_cell == Some((t_idx, r_idx, c_idx));
            let on_cell_click = on_action.clone();
            let on_cell_rclick = on_action.clone();
            let cell_id = t_idx * 100_000 + r_idx * 1000 + c_idx;
            let font_px = (cell_st.font_size_pt * (96.0 / 72.0) * zoom).clamp(9.0, 26.0);
            let text_color = theme.adapt_ink_color(cell_st.text_color, false);

            let mut cell_box = div()
                .id(("doc-tbl-cell", cell_id))
                .flex_grow(weight)
                .flex_shrink(1.0)
                .flex_basis(px(0.0))
                .min_w_0()
                .min_h(px(14.0 * zoom))
                .px(px(3.5 * zoom))
                .py(px(1.0 * zoom))
                .flex()
                .flex_col()
                .justify_center()
                .text_size(px(font_px))
                .line_height(px(font_px * 1.18))
                .text_color(text_color);

            if cell_st.bold {
                cell_box = cell_box.font_weight(FontWeight::BOLD);
            }
            if let Some(bg) = cell_st.shading_fill {
                let (adapted, _) = theme.adapt_cell_fill(bg);
                cell_box = cell_box.bg(adapted);
            }
            // 按单元格真实边框（不强行画无边框表的黑线；纵向合并延续格隐藏顶边框以形成视觉合并）
            let has_top =
                !cell_st.v_merge_continue && cell_st.borders.top.style != BorderLineStyle::None;
            let has_left = cell_st.borders.left.style != BorderLineStyle::None;
            let has_right = cell_st.borders.right.style != BorderLineStyle::None;
            let has_bottom = cell_st.borders.bottom.style != BorderLineStyle::None;
            if has_top && r_idx > r_start {
                let c = cell_st
                    .borders
                    .top
                    .color
                    .map(color_rgb_to_hsla)
                    .unwrap_or(theme.border_subtle.into());
                cell_box = cell_box.border_t_1().border_color(c);
            }
            if has_left && c_idx > 0 {
                let c = cell_st
                    .borders
                    .left
                    .color
                    .map(color_rgb_to_hsla)
                    .unwrap_or(theme.border_subtle.into());
                cell_box = cell_box.border_l_1().border_color(c);
            }
            if !table.has_explicit_borders && is_active {
                if r_idx > r_start && !cell_st.v_merge_continue {
                    cell_box = cell_box.border_t_1().border_color(theme.border_subtle);
                }
                if c_idx > 0 {
                    cell_box = cell_box.border_l_1().border_color(theme.border_subtle);
                }
            }
            let _ = (has_right, has_bottom);

            cell_box = cell_box.on_mouse_down(
                MouseButton::Right,
                move |event: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    w.prevent_default();
                    on_cell_rclick(
                        DocCanvasAction::TableCellContextMenu(t_idx, r_idx, c_idx, event.position),
                        w,
                        cx,
                    );
                },
            );

            let cell_el = if is_cell_editing {
                cell_box
                    .bg(theme.accent_tint)
                    .border_1()
                    .border_color(theme.accent)
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        cx.stop_propagation();
                        window.prevent_default();
                    })
                    .child(editor.clone())
            } else {
                let mut content = div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0 * zoom));
                content = match cell_st.alignment {
                    TextAlignKind::Center => content.items_center().text_center(),
                    TextAlignKind::Right => content.items_end().text_right(),
                    _ => content.items_start().text_left(),
                };
                for im in &cell_st.images {
                    if let Some(arc_img) = resolve_gpui_image(im) {
                        let dw = (im.width_px * zoom).clamp(16.0, 220.0);
                        let dh = (im.height_px * zoom).clamp(16.0, 220.0);
                        content = content.child(
                            img(arc_img)
                                .w(px(dw))
                                .h(px(dh))
                                .object_fit(ObjectFit::Contain),
                        );
                    }
                }
                if !cell_text.is_empty() || cell_st.images.is_empty() {
                    content = content.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .child(if cell_text.is_empty() {
                                " ".to_string()
                            } else {
                                cell_text.clone()
                            }),
                    );
                }
                cell_box
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        w.prevent_default();
                        on_cell_click(
                            DocCanvasAction::EditTableCell(t_idx, r_idx, c_idx, event.position),
                            w,
                            cx,
                        );
                    })
                    .child(content)
            };

            row_div = row_div.child(cell_el);
        }
        grid = grid.child(row_div);
    }

    // 仅当用户激活或正在编辑该表格（且位于表格首分片）时显示紧凑微工具条，浏览/编辑正文时保持纯白纸面所见即所得
    let show_toolbar = r_start == 0
        && (is_active || editing_cell.is_some_and(|(et, _, _)| et == t_idx));

    div()
        .w_full()
        .my(px(4.0 * zoom))
        .flex()
        .flex_col()
        .when(show_toolbar, |d| d.child(toolbar))
        .child(grid)
}
