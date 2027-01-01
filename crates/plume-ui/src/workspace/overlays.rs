//! 区域 5：核心 GPU 画布容器以及 Word 查找替换、表格自动筛选与公式函数自动补全浮层。

use std::cell::RefCell;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, CursorStyle, Focusable, FontWeight, Image, ImageFormat, MouseButton,
    MouseDownEvent, ObjectFit, ScrollDelta, ScrollEvent, Window, div, img, prelude::*, px, rgb,
};
use plume_io::col_to_name;
use plume_sheet::{
    SheetDocument, SheetDrawingItem, SheetImageFormat, SortKey, extract_formula_references,
    suggest_formula_functions_at,
};
use rustc_hash::FxHashMap;

use crate::doc_canvas::{DocCanvasOptions, render_doc_canvas};
use crate::icons::{LucideIcon, lucide_icon};
use crate::sheet_canvas::{
    COL_HEADER_HEIGHT, ROW_HEADER_WIDTH, SheetPaintPayload, build_sheet_canvas,
};
use crate::theme::OfficeTheme;

use super::ribbon_popups::render_popup_scrollbar_indicator;
use super::{DocumentTab, PlumeWorkspace};

thread_local! {
    /// 按指纹缓存电子表格浮动图片与矢量图表 `Arc<gpui::Image>`，避免每帧重绘重复拷贝字节流。
    static SHEET_DRAWING_CACHE: RefCell<FxHashMap<u64, Arc<Image>>> = RefCell::new(FxHashMap::default());
}

fn resolve_sheet_gpui_image(item: &SheetDrawingItem) -> Arc<Image> {
    let format = match item.format {
        SheetImageFormat::Png => ImageFormat::Png,
        SheetImageFormat::Jpeg => ImageFormat::Jpeg,
        SheetImageFormat::Gif => ImageFormat::Gif,
        SheetImageFormat::Webp => ImageFormat::Webp,
        SheetImageFormat::Bmp => ImageFormat::Bmp,
        SheetImageFormat::Svg => ImageFormat::Svg,
    };
    SHEET_DRAWING_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if let Some(existing) = map.get(&item.id) {
            return existing.clone();
        }
        if map.len() > 256 {
            map.clear();
        }
        let arc = Arc::new(Image {
            format,
            bytes: (*item.bytes).clone(),
            id: item.id,
        });
        map.insert(item.id, arc.clone());
        arc
    })
}

/// 计算指定工作表第 `col` 列左边缘相对网格原点的累计逻辑像素 X（未乘 `zoom`）。
fn sheet_cumulative_col_x(sheet: &SheetDocument, col: u32) -> f32 {
    let s = sheet.active_sheet;
    let mut x = 0.0f32;
    for c in 0..col.min(2048) {
        x += sheet.state.col_width_px(s, c);
    }
    x
}

/// 计算指定工作表第 `row` 行上边缘相对网格原点的累计逻辑像素 Y（未乘 `zoom`）。
fn sheet_cumulative_row_y(sheet: &SheetDocument, row: u32) -> f32 {
    let s = sheet.active_sheet;
    let mut y = 0.0f32;
    for r in 0..row.min(50_000) {
        y += sheet.state.row_height_px(s, r);
    }
    y
}

impl PlumeWorkspace {
    pub(super) fn render_main_canvas(
        &self,
        theme: OfficeTheme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.current_tab() {
            None => self.render_home_page(theme, cx),
            Some(DocumentTab::Sheet(sheet)) => {
                let vp = window.viewport_size();
                let editing_formula = self.cell_editing
                    || self.formula_input.focus_handle(cx).is_focused(window);
                let formula_refs = if editing_formula {
                    extract_formula_references(self.formula_input.read(cx).text())
                } else if sheet.trace_precedents {
                    extract_formula_references(&sheet.active_formula_bar_text())
                } else {
                    Vec::new()
                };

                let sheet_find_matches: Vec<(u32, u32)> = if self.doc_find_open {
                    let q = self.doc_find_input.read(cx).text().to_string();
                    sheet
                        .state
                        .find_all_matching_cells(sheet.active_sheet, &q, self.doc_find_case_sensitive)
                        .into_iter()
                        .map(|c| (c.row, c.col))
                        .collect()
                } else {
                    Vec::new()
                };
                let sheet_find_total = sheet_find_matches.len();
                let active_find_match = if sheet_find_matches.is_empty() {
                    None
                } else {
                    sheet_find_matches
                        .get(self.doc_find_active_match.min(sheet_find_matches.len() - 1))
                        .copied()
                };

                let mut payload = SheetPaintPayload::capture_with_overlays_and_guide(
                    sheet,
                    theme,
                    f32::from(vp.width),
                    f32::from(vp.height),
                    formula_refs,
                    self.fill_preview,
                    self.resize_guide,
                );
                payload.find_matches = sheet_find_matches;
                payload.active_find_match = active_find_match;
                payload.is_cell_editing = self.cell_editing;
                if self.sheet_comment_open {
                    payload.suppress_comment_cell =
                        Some((sheet.active_cell.row, sheet.active_cell.col));
                }
                let grid_canvas = build_sheet_canvas(payload, self.grid_layout.clone());
                let grid_cursor = if let Some(c) = self.grid_hover_cursor {
                    c
                } else if self.format_painter.is_some() {
                    CursorStyle::PointingHand
                } else {
                    CursorStyle::Crosshair
                };

                let mut container = div()
                    .id("sheet-gpu-canvas-host")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .cursor(grid_cursor)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_grid_mouse_down))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(Self::on_grid_right_mouse_down),
                    )
                    .on_mouse_move(cx.listener(Self::on_grid_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_grid_mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_grid_mouse_up))
                    .on_scroll(cx.listener(Self::on_grid_scroll))
                    .child(grid_canvas);

                // 电子表格浮动图片与矢量 SVG 图表图层（按视口裁剪在数据格区域内，绝不遮挡行列标题栏与交互浮层）
                let drawings = sheet.state.sheet_drawings(sheet.active_sheet);
                let mut max_drawing_bottom_y = 0.0f32;
                if !drawings.is_empty() {
                    let row_hdr_w = if sheet.show_headers { ROW_HEADER_WIDTH } else { 0.0 };
                    let col_hdr_h = if sheet.show_headers { COL_HEADER_HEIGHT } else { 0.0 };
                    let zoom = sheet.zoom;
                    let view_w = (f32::from(vp.width) - row_hdr_w).max(200.0);
                    let view_h = (f32::from(vp.height) - col_hdr_h).max(200.0);

                    let mut drawing_layer = div()
                        .absolute()
                        .left(px(row_hdr_w))
                        .top(px(col_hdr_h))
                        .right_0()
                        .bottom_0()
                        .overflow_hidden();

                    for item in drawings {
                        let x0_doc = (sheet_cumulative_col_x(sheet, item.from_col)
                            + item.from_col_off_px)
                            * zoom;
                        let y0_doc = (sheet_cumulative_row_y(sheet, item.from_row)
                            + item.from_row_off_px)
                            * zoom;
                        let (w, h) = if let (Some(tc), Some(tr)) = (item.to_col, item.to_row) {
                            let x1_doc =
                                (sheet_cumulative_col_x(sheet, tc) + item.to_col_off_px) * zoom;
                            let y1_doc =
                                (sheet_cumulative_row_y(sheet, tr) + item.to_row_off_px) * zoom;
                            ((x1_doc - x0_doc).max(24.0), (y1_doc - y0_doc).max(20.0))
                        } else {
                            (
                                (item.fallback_width_px * zoom).max(24.0),
                                (item.fallback_height_px * zoom).max(20.0),
                            )
                        };
                        max_drawing_bottom_y = max_drawing_bottom_y.max(y0_doc + h);

                        let lx = x0_doc - sheet.scroll_x;
                        let ly = y0_doc - sheet.scroll_y;
                        // 视口裁剪：完全在可视区之外的图表/图片直接跳过，确保 40+ 图表文档 120 FPS 流畅滚动
                        if lx + w < -32.0 || ly + h < -32.0 || lx > view_w + 32.0 || ly > view_h + 32.0
                        {
                            continue;
                        }
                        let gpui_img = resolve_sheet_gpui_image(item);
                        let fit = if item.is_chart {
                            ObjectFit::Fill
                        } else {
                            ObjectFit::Contain
                        };
                        let is_in_cell_pic = !item.is_chart
                            && item.to_col == Some(item.from_col + 1)
                            && item.to_row == Some(item.from_row + 1);
                        drawing_layer = drawing_layer.child(
                            div()
                                .absolute()
                                .left(px(lx))
                                .top(px(ly))
                                .w(px(w))
                                .h(px(h))
                                .overflow_hidden()
                                .when(is_in_cell_pic, |d| d.bg(theme.paper_bg))
                                .when(item.is_chart, |d| {
                                    d.bg(rgb(0xFFFFFF))
                                        .rounded(px(2.0))
                                        .border_1()
                                        .border_color(rgb(0xD9E1EC))
                                })
                                .child(img(gpui_img).w_full().h_full().object_fit(fit)),
                        );
                    }
                    container = container.child(drawing_layer);
                }

                // 单元格原位浮层编辑器（空态/短文本严格贴合当前单元格宽高，仅超长文本/公式才按需向右自然展宽）
                if self.cell_editing
                    && let Some((ax, ay, aw, ah)) = self.grid_layout.borrow().active_cell_rect
                {
                    let live_text = self.formula_input.read(cx).text();
                    let cell_style = sheet.state.get_cell_style(
                        sheet.active_sheet,
                        self.editing_coord.row,
                        self.editing_coord.col,
                    );
                    let cell_font_px =
                        (cell_style.font_size_pt() * 1.18 * sheet.zoom).clamp(9.0, 48.0);
                    let pad_x = (4.0 * sheet.zoom).clamp(2.0, 8.0);
                    let est_text_w: f32 = live_text
                        .chars()
                        .map(|c| {
                            if c.is_ascii() {
                                cell_font_px * 0.62
                            } else {
                                cell_font_px * 1.04
                            }
                        })
                        .sum();
                    let max_expand_w = (f32::from(vp.width) - ax - 24.0).max(aw);
                    let dyn_w = if live_text.is_empty() {
                        aw
                    } else {
                        let required = est_text_w + pad_x * 2.0 + 12.0;
                        if required > aw {
                            required.min(max_expand_w)
                        } else {
                            aw
                        }
                    };
                    let (cell_bg, has_light_explicit_bg) = cell_style
                        .fill_color
                        .map(|c| {
                            let (bg, dark_adapted) = theme.adapt_cell_fill(c);
                            (bg, !dark_adapted)
                        })
                        .unwrap_or((theme.paper_bg.into(), false));
                    let cell_ink =
                        theme.adapt_ink_color(cell_style.text_color, has_light_explicit_bg);
                    let family = if cell_style.font_family.trim().is_empty() {
                        "SimSun".to_string()
                    } else {
                        cell_style.font_family.clone()
                    };

                    container = container.child(
                        div()
                            .absolute()
                            .left(px(ax))
                            .top(px(ay))
                            .w(px(dyn_w))
                            .h(px(ah.max(18.0)))
                            .bg(cell_bg)
                            .border_2()
                            .border_color(theme.accent)
                            .px(px(pad_x))
                            .font_family(family)
                            .when(cell_style.bold, |d| d.font_weight(FontWeight::BOLD))
                            .when(cell_style.italic, |d| d.italic())
                            .text_color(cell_ink)
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                cx.stop_propagation();
                                window.prevent_default();
                            })
                            .child(self.formula_input.clone()),
                    );
                }

                // 自动筛选列下拉浮层（精确定位于表头 ▾ 下方）
                if let Some(filter_col) = self.filter_popup_col {
                    container =
                        container.child(self.render_filter_popup_overlay(filter_col, theme, cx));
                }

                // 电子表格查找与替换浮动面板（Ctrl+F / 开始->查找）
                if self.doc_find_open {
                    container =
                        container.child(self.render_doc_find_overlay(sheet_find_total, theme, cx));
                }

                // 单元格批注编辑器浮层（审阅->新建/编辑批注）
                if self.sheet_comment_open {
                    let a1 = sheet.active_cell.to_a1();
                    container = container.child(self.render_sheet_comment_overlay(&a1, theme, cx));
                }

                // 右侧 WPS 风格真实可拖拽垂直滚动条
                let (used_r, _) = sheet.state.used_bounds(sheet.active_sheet);
                let max_scroll_y = ((used_r + 60) as f32
                    * plume_sheet::DEFAULT_ROW_HEIGHT_PX
                    * sheet.zoom)
                    .max(max_drawing_bottom_y + 240.0)
                    .max(sheet.scroll_y + 1000.0)
                    .max(2000.0);
                let est_track_h = (f32::from(vp.height) - 246.0).max(160.0);
                let v_thumb_h =
                    ((640.0 / (max_scroll_y + 640.0)) * est_track_h).clamp(36.0, est_track_h * 0.65);
                let v_travel = (est_track_h - v_thumb_h).max(1.0);
                let v_thumb_top = ((sheet.scroll_y / max_scroll_y).clamp(0.0, 1.0)) * v_travel;
                let v_dragging = self.v_scroll_drag.is_some();

                let v_scrollbar = div()
                    .flex_shrink_0()
                    .w(px(14.0))
                    .h_full()
                    .bg(theme.header_bg)
                    .border_l_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .items_center()
                    .py(px(2.0))
                    .gap(px(2.0))
                    .child(
                        div()
                            .id("vscroll-step-up")
                            .w(px(12.0))
                            .h(px(14.0))
                            .rounded(px(2.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    w.prevent_default();
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        s.scroll_y = (s.scroll_y - 120.0).max(0.0);
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::ChevronUp, 10.5, theme.text_secondary)),
                    )
                    .child(
                        div()
                            .id("vscroll-track")
                            .flex_1()
                            .w(px(10.0))
                            .rounded(px(5.0))
                            .bg(theme.scrollbar_track)
                            .relative()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                                    w.prevent_default();
                                    let track_top = 186.0f32;
                                    let rel = (f32::from(ev.position.y) - track_top - v_thumb_h * 0.5)
                                        .clamp(0.0, v_travel);
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        s.scroll_y = (rel / v_travel) * max_scroll_y;
                                        this.v_scroll_drag = Some((
                                            f32::from(ev.position.y),
                                            s.scroll_y,
                                            v_travel,
                                            max_scroll_y,
                                        ));
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .id("vscroll-thumb")
                                    .absolute()
                                    .left(px(1.0))
                                    .top(px(v_thumb_top))
                                    .w(px(8.0))
                                    .h(px(v_thumb_h))
                                    .rounded(px(4.0))
                                    .bg(if v_dragging {
                                        theme.accent
                                    } else {
                                        theme.scrollbar_thumb
                                    })
                                    .hover(|s| s.bg(rgb(0x8896A8)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(DocumentTab::Sheet(s)) = this.current_tab() {
                                                this.v_scroll_drag = Some((
                                                    f32::from(ev.position.y),
                                                    s.scroll_y,
                                                    v_travel,
                                                    max_scroll_y,
                                                ));
                                            }
                                            cx.notify();
                                        }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("vscroll-step-down")
                            .w(px(12.0))
                            .h(px(14.0))
                            .rounded(px(2.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    w.prevent_default();
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        s.scroll_y += 120.0;
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(
                                LucideIcon::ChevronDown,
                                10.5,
                                theme.text_secondary,
                            )),
                    );

                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .child(container)
                    .child(v_scrollbar)
                    .into_any_element()
            }
            Some(DocumentTab::Doc(doc)) => {
                // 每帧重绘前重置段落屏幕坐标缓存，确保跨段拖选与中文 IME 锚框实时精确
                self.doc_editor.read(cx).clear_frame_layouts();

                let ws_entity = cx.entity().downgrade();
                let find_query = if self.doc_find_open {
                    self.doc_find_input.read(cx).text().to_string()
                } else {
                    String::new()
                };
                let find_matches = if !find_query.is_empty() {
                    doc.find_matches(&find_query, self.doc_find_case_sensitive)
                } else {
                    Vec::new()
                };
                let match_total = find_matches.len();
                let opts = DocCanvasOptions {
                    doc_editor: &self.doc_editor,
                    editing_table_cell: self.doc_editing_table_cell,
                    selected_image: self.selected_doc_image,
                    table_cell_editor: &self.doc_input,
                    find_query: &find_query,
                    find_matches: &find_matches,
                    active_match_index: self.doc_find_active_match,
                };
                let doc_body = render_doc_canvas(doc, theme, opts, move |action, window, cx| {
                    let _ = ws_entity.update(cx, |this, cx| {
                        this.handle_doc_canvas_action(action, window, cx);
                    });
                });

                let mut host = div()
                    .id("doc-canvas-host")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                        this.context_menu = None;
                        this.doc_mini_toolbar = None;
                        if event.modifiers.control {
                            let dy = match event.delta {
                                ScrollDelta::Pixels(pt) => f32::from(pt.y),
                                ScrollDelta::Lines(pt) => pt.y * 48.0,
                            };
                            if let Some(tab) = this.current_tab_mut() {
                                let z = tab.zoom();
                                let step = if dy > 0.0 { 0.1 } else { -0.1 };
                                tab.set_zoom(z + step);
                            }
                            cx.notify();
                        }
                    }))
                    .child(self.doc_editor.clone())
                    .child(doc_body);

                if self.doc_find_open {
                    host = host.child(self.render_doc_find_overlay(match_total, theme, cx));
                }

                host.into_any_element()
            }
        }
    }

    /// 渲染 Word 右上角浮动查找与替换工具面板（支持上下跳转、单处替换、全部替换与区分大小写）。
    pub(super) fn render_doc_find_overlay(
        &self,
        match_total: usize,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let counter_label = if match_total == 0 {
            "0 / 0".to_string()
        } else {
            format!(
                "{} / {}",
                self.doc_find_active_match.min(match_total - 1) + 1,
                match_total
            )
        };
        let cs_active = self.doc_find_case_sensitive;

        div()
            .id("doc-find-replace-bar")
            .absolute()
            .top(px(12.0))
            .right(px(20.0))
            .w(px(388.0))
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.accent)
            .rounded(px(6.0))
            .shadow_lg()
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            // 标题行
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.accent)
                            .child(lucide_icon(LucideIcon::Search, 13.0, theme.accent))
                            .child("查找与替换（Ctrl+F / Ctrl+H）"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme.text_muted)
                                    .child(counter_label),
                            )
                            .child(
                                div()
                                    .id("doc-find-close")
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded(px(3.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(10.5))
                                    .text_color(theme.text_muted)
                                    .hover(move |s| s.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            this.doc_find_open = false;
                                            if matches!(this.current_tab(), Some(DocumentTab::Doc(_))) {
                                                this.focus_doc_editor(w, cx);
                                            } else {
                                                w.focus(&this.workspace_focus, cx);
                                            }
                                            cx.notify();
                                        }),
                                    )
                                    .child(lucide_icon(LucideIcon::X, 12.0, theme.text_muted)),
                            ),
                    ),
            )
            // 查找行
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(25.0))
                            .px(px(6.0))
                            .rounded(px(4.0))
                            .bg(theme.ribbon_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .child(self.doc_find_input.clone()),
                    )
                    .child(div().flex_shrink_0().child(Self::ribbon_icon_btn(
                        "doc-find-prev",
                        LucideIcon::ArrowUp,
                        "",
                        false,
                        theme,
                        |this, w, cx| {
                            if matches!(this.current_tab(), Some(DocumentTab::Sheet(_))) {
                                this.sheet_find_step(-1, w, cx);
                            } else {
                                this.doc_find_step(-1, cx);
                            }
                        },
                        cx,
                    )))
                    .child(div().flex_shrink_0().child(Self::ribbon_icon_btn(
                        "doc-find-next",
                        LucideIcon::ArrowDown,
                        "",
                        false,
                        theme,
                        |this, w, cx| {
                            if matches!(this.current_tab(), Some(DocumentTab::Sheet(_))) {
                                this.sheet_find_step(1, w, cx);
                            } else {
                                this.doc_find_step(1, cx);
                            }
                        },
                        cx,
                    )))
                    .child(div().flex_shrink_0().child(Self::ribbon_small_btn(
                        "doc-find-cs",
                        "Aa",
                        cs_active,
                        theme,
                        |this, w, cx| {
                            this.doc_find_case_sensitive = !this.doc_find_case_sensitive;
                            this.doc_find_active_match = 0;
                            if matches!(this.current_tab(), Some(DocumentTab::Sheet(_))) {
                                this.sheet_find_step(0, w, cx);
                            } else {
                                this.sync_doc_find_focus_paragraph(cx);
                                cx.notify();
                            }
                        },
                        cx,
                    ))),
            )
            // 替换行
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(25.0))
                            .px(px(6.0))
                            .rounded(px(4.0))
                            .bg(theme.ribbon_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .child(self.doc_replace_input.clone()),
                    )
                    .child(div().flex_shrink_0().child(Self::ribbon_small_btn(
                        "doc-replace-one",
                        "替换",
                        false,
                        theme,
                        |this, w, cx| {
                            if matches!(this.current_tab(), Some(DocumentTab::Sheet(_))) {
                                this.sheet_replace_current(w, cx);
                            } else {
                                this.doc_replace_current(cx);
                            }
                        },
                        cx,
                    )))
                    .child(div().flex_shrink_0().child(Self::ribbon_small_btn(
                        "doc-replace-all",
                        "全替换",
                        false,
                        theme,
                        |this, w, cx| {
                            if matches!(this.current_tab(), Some(DocumentTab::Sheet(_))) {
                                this.sheet_replace_all(w, cx);
                            } else {
                                this.doc_replace_all(cx);
                            }
                        },
                        cx,
                    ))),
            )
            .into_any_element()
    }

    /// 渲染电子表格单元格批注浮动编辑气泡。
    pub(super) fn render_sheet_comment_overlay(
        &self,
        cell_a1: &str,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (note_bg, note_border, note_title_fg) = if theme.appearance.is_dark() {
            (rgb(0x2D281D), rgb(0xB45309), rgb(0xFCD34D))
        } else {
            (rgb(0xFEFCE8), rgb(0xD97706), rgb(0x92400E))
        };
        div()
            .id("sheet-comment-editor")
            .absolute()
            .top(px(40.0))
            .right(px(24.0))
            .w(px(280.0))
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .bg(note_bg)
            .border_1()
            .border_color(note_border)
            .rounded(px(6.0))
            .shadow_lg()
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                cx.stop_propagation();
                window.prevent_default();
            })
            .child(
                div()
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
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(note_title_fg)
                            .child(lucide_icon(
                                LucideIcon::MessageSquarePlus,
                                13.0,
                                gpui::rgb(0xD97706),
                            ))
                            .child(format!("单元格 {cell_a1} 批注")),
                    )
                    .child(
                        div()
                            .id("sheet-comment-close")
                            .w(px(18.0))
                            .h(px(18.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    this.sheet_comment_open = false;
                                    w.focus(&this.workspace_focus, cx);
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::X, 12.0, theme.text_muted)),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .min_h(px(52.0))
                    .p(px(6.0))
                    .rounded(px(4.0))
                    .bg(theme.surface_white)
                    .border_1()
                    .border_color(note_border)
                    .child(self.sheet_comment_input.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(4.0))
                    .child(Self::ribbon_small_btn(
                        "sheet-comment-delete",
                        "清空删除",
                        false,
                        theme,
                        |this, w, cx| this.commit_sheet_comment(String::new(), w, cx),
                        cx,
                    ))
                    .child(Self::ribbon_small_btn(
                        "sheet-comment-save",
                        "保存批注",
                        true,
                        theme,
                        |this, w, cx| {
                            let txt = this.sheet_comment_input.read(cx).text().to_string();
                            this.commit_sheet_comment(txt, w, cx);
                        },
                        cx,
                    )),
            )
            .into_any_element()
    }

    /// 渲染自动筛选列的下拉过滤与快捷排序浮层面板。
    pub(super) fn render_filter_popup_overlay(
        &self,
        col: u32,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(DocumentTab::Sheet(sheet)) = self.current_tab() else {
            return div().into_any_element();
        };
        let active_kw = sheet
            .auto_filter()
            .and_then(|af| af.column_filters.get(&col))
            .cloned();
        let values = sheet.state.distinct_column_values(sheet.active_sheet, col);
        let col_label = col_to_name(col);

        let (px_left, px_top) = self
            .grid_layout
            .borrow()
            .filter_buttons
            .iter()
            .find(|(c, _, _, _, _)| *c == col)
            .map(|(_, bx, by, _, bh)| ((bx - 160.0).max(52.0), by + bh + 4.0))
            .unwrap_or((80.0, 52.0));

        let make_checkbox = |checked: bool| {
            div()
                .w(px(13.0))
                .h(px(13.0))
                .rounded(px(3.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .when(checked, |d| {
                    d.bg(theme.accent)
                        .border_1()
                        .border_color(theme.accent)
                        .child(lucide_icon(LucideIcon::Check, 9.5, gpui::white()))
                })
                .when(!checked, |d| {
                    d.bg(theme.surface_white)
                        .border_1()
                        .border_color(if theme.appearance.is_dark() {
                            rgb(0x5B667A)
                        } else {
                            rgb(0x94A3B8)
                        })
                })
        };

        let val_count = values.len().min(500);
        let mut list = div()
            .w_full()
            .pr(px(10.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .id("filter-opt-all")
                    .h(px(26.0))
                    .flex_shrink_0()
                    .px(px(6.0))
                    .rounded(px(4.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .when(active_kw.is_none(), |d| {
                        d.bg(theme.accent_tint)
                            .text_color(theme.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(active_kw.is_some(), |d| {
                        d.text_color(theme.text_primary)
                            .hover(move |s| s.bg(theme.hover_bg))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                s.state.set_column_filter(s.active_sheet, col, None);
                                this.status_hint =
                                    format!("已清除 {} 列筛选条件", col_to_name(col));
                            }
                            this.filter_popup_col = None;
                            cx.notify();
                        }),
                    )
                    .child(make_checkbox(active_kw.is_none()))
                    .child("全部显示（清除本列筛选）"),
            );

        for (i, val) in values.into_iter().take(500).enumerate() {
            let selected = active_kw.as_deref().is_some_and(|kw| {
                val.eq_ignore_ascii_case(kw)
                    || val.to_lowercase().contains(&kw.to_lowercase())
            });
            let val_for_click = val.clone();
            list = list.child(
                div()
                    .id(("filter-opt-val", i))
                    .h(px(25.0))
                    .flex_shrink_0()
                    .px(px(6.0))
                    .rounded(px(4.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .when(selected, |d| {
                        d.bg(theme.accent_tint)
                            .text_color(theme.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!selected, |d| {
                        d.text_color(theme.text_primary)
                            .hover(move |s| s.bg(theme.hover_bg))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                s.state.set_column_filter(
                                    s.active_sheet,
                                    col,
                                    Some(val_for_click.clone()),
                                );
                                this.status_hint = format!(
                                    "已按 {} 列筛选「{}」",
                                    col_to_name(col),
                                    val_for_click
                                );
                            }
                            this.filter_popup_col = None;
                            cx.notify();
                        }),
                    )
                    .child(make_checkbox(selected))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(val),
                    ),
            );
        }

        let list_h = ((val_count as f32 + 1.0) * 27.0 + 4.0).clamp(56.0, 236.0);
        let mut list_wrap = div()
            .relative()
            .w_full()
            .h(px(list_h))
            .overflow_hidden()
            .child(
                div()
                    .id("auto-filter-values-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.filter_popup_scroll)
                    .child(list),
            );
        if let Some(sb) = render_popup_scrollbar_indicator(&self.filter_popup_scroll, list_h) {
            list_wrap = list_wrap.child(sb);
        }

        div()
            .id("auto-filter-popover")
            .absolute()
            .left(px(px_left))
            .top(px(px_top))
            .w(px(236.0))
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(6.0))
            .shadow_lg()
            .p_2()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .pb_1()
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(lucide_icon(LucideIcon::Filter, 12.5, theme.accent))
                            .child(format!("筛选与排序：{col_label} 列")),
                    )
                    .child(
                        div()
                            .id("filter-popover-close")
                            .w(px(18.0))
                            .h(px(18.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(10.0))
                            .text_color(theme.text_muted)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.filter_popup_col = None;
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::X, 12.0, theme.text_muted)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(5.0))
                    .child(
                        div()
                            .id("filter-sort-asc")
                            .flex_1()
                            .h(px(25.0))
                            .rounded(px(4.0))
                            .bg(theme.ribbon_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(theme.text_primary)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        let _ = s.sort_by_columns(&[SortKey {
                                            col,
                                            ascending: true,
                                        }]);
                                        this.status_hint =
                                            format!("已按 {} 列升序排序", col_to_name(col));
                                    }
                                    this.filter_popup_col = None;
                                    this.sync_formula_bar_from_active_cell(Some(w), cx);
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::ArrowDownAZ, 12.5, theme.accent))
                            .child("升序 A-Z"),
                    )
                    .child(
                        div()
                            .id("filter-sort-desc")
                            .flex_1()
                            .h(px(25.0))
                            .rounded(px(4.0))
                            .bg(theme.ribbon_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(theme.text_primary)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        let _ = s.sort_by_columns(&[SortKey {
                                            col,
                                            ascending: false,
                                        }]);
                                        this.status_hint =
                                            format!("已按 {} 列降序排序", col_to_name(col));
                                    }
                                    this.filter_popup_col = None;
                                    this.sync_formula_bar_from_active_cell(Some(w), cx);
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::ArrowDownZA, 12.5, theme.accent))
                            .child("降序 Z-A"),
                    ),
            )
            .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
            .child(list_wrap)
            .into_any_element()
    }

    /// 渲染公式函数名自动补全提示浮层（输入 `=SUM...`、`=VL...`、`=IF(SU...` 等实时联想，支持 `↑↓` 选择与 `Tab`/单击补全）。
    pub(super) fn render_formula_autocomplete_overlay(
        &self,
        theme: OfficeTheme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !matches!(self.current_tab(), Some(DocumentTab::Sheet(_))) {
            return None;
        }
        let editing = self.cell_editing || self.formula_input.focus_handle(cx).is_focused(window);
        if !editing {
            return None;
        }
        let inp = self.formula_input.read(cx);
        let text = inp.text();
        let cursor = inp.cursor_offset();
        let (prefix_start, prefix_end, suggestions) = suggest_formula_functions_at(text, cursor)?;
        let active_idx = self.formula_ac_index.min(suggestions.len().saturating_sub(1));

        let ribbon_h = if self.ribbon_collapsed { 0.0 } else { 78.0 };
        let show_fb = matches!(
            self.current_tab(),
            Some(DocumentTab::Sheet(s)) if s.show_formula_bar
        );
        let fb_h = if show_fb { 28.0 } else { 0.0 };
        let canvas_top = 32.0 + ribbon_h + 28.0 + fb_h;
        let vp = window.viewport_size();
        let vp_w = f32::from(vp.width).max(640.0);
        let vp_h = f32::from(vp.height).max(400.0);
        let est_h = 34.0 + (suggestions.len() as f32) * 44.0;
        let (left_offset, top_offset) = if self.cell_editing
            && let Some((ax, ay, _, ah)) = self.grid_layout.borrow().active_cell_rect
        {
            let below = canvas_top + ay + ah.max(24.0) + 4.0;
            let top = if below + est_h <= vp_h - 32.0 {
                below
            } else {
                (canvas_top + ay - est_h - 4.0).max(canvas_top + 4.0)
            };
            let left = ax.clamp(12.0, (vp_w - 442.0).max(12.0));
            (left, top)
        } else {
            (164.0, canvas_top + 2.0)
        };

        let mut panel = div()
            .id("formula-autocomplete-popup")
            .absolute()
            .top(px(top_offset))
            .left(px(left_offset))
            .w(px(430.0))
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.accent)
            .rounded(px(6.0))
            .shadow_lg()
            .p(px(5.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                cx.stop_propagation();
                w.prevent_default();
            })
            .child(
                div()
                    .px_2()
                    .pb(px(4.0))
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_size(px(10.5))
                    .text_color(theme.text_muted)
                    .child("函数自动补全")
                    .child("↑↓ 选择 · Tab / 单击补全 · Esc 关闭"),
            );

        for (i, item) in suggestions.into_iter().enumerate() {
            let fn_name = item.name;
            let selected = i == active_idx;
            panel = panel.child(
                div()
                    .id(("fx-sug", i))
                    .px_2()
                    .py(px(4.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .when(selected, |d| {
                        d.bg(theme.accent_tint)
                            .border_l_2()
                            .border_color(theme.accent)
                    })
                    .when(!selected, |d| d.hover(move |s| s.bg(theme.hover_bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            this.apply_formula_suggestion_at(
                                prefix_start,
                                prefix_end,
                                fn_name,
                                w,
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.accent)
                                    .child(item.name),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_secondary)
                                    .child(item.signature),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.text_muted)
                            .child(item.description),
                    ),
            );
        }

        Some(panel.into_any_element())
    }
}
