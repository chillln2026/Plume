//! 区域 3 / 4 / 7：快捷工具栏、下置文档标签栏、上下文栏（公式栏 / 水平标尺）、工作表切换栏与底部状态栏。

use gpui::{
    AnyElement, Context, Focusable, FontWeight, MouseButton, MouseDownEvent, ScrollDelta,
    ScrollEvent, div, point, prelude::*, px, rgb,
};

use crate::doc_canvas::render_horizontal_ruler;
use crate::icons::{LucideIcon, lucide_icon};
use crate::native_dialog::current_process_memory_mb;
use crate::theme::{OfficeMode, OfficeTheme};

use super::{ContextMenuKind, DocumentTab, PlumeWorkspace};

impl PlumeWorkspace {
    pub(super) fn render_quick_and_doc_tabs(
        &self,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let can_undo = self.current_tab().is_some_and(DocumentTab::can_undo);
        let can_redo = self.current_tab().is_some_and(DocumentTab::can_redo);
        let home_active = self.active_tab.is_none();
        let tab_count = self.tabs.len();

        // 固定在左侧的「首页」标签（不可关闭，永不随多文档标签滚动移出视口）
        let home_tab = div()
            .id("doc-tab-home")
            .flex_shrink_0()
            .h(px(24.0))
            .px(px(10.0))
            .rounded_t(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .cursor_pointer()
            .whitespace_nowrap()
            .when(home_active, |d| {
                d.bg(theme.surface_white)
                    .border_t_2()
                    .border_l_1()
                    .border_r_1()
                    .border_color(theme.accent)
                    .text_color(theme.text_primary)
                    .font_weight(FontWeight::MEDIUM)
            })
            .when(!home_active, |d| {
                d.bg(theme.subtle_panel_bg)
                    .text_color(theme.text_secondary)
                    .hover(move |s| s.bg(theme.hover_bg))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    w.prevent_default();
                    this.switch_to_home(w, cx);
                }),
            )
            .child(lucide_icon(
                LucideIcon::Home,
                12.5,
                if home_active {
                    theme.accent
                } else {
                    theme.text_secondary
                },
            ))
            .child(div().text_size(px(11.5)).whitespace_nowrap().child("首页"));

        // 中部可水平滚动的文档标签轨道（支持鼠标垂直滚轮自动转横向滚动、左右箭头与打开自动定位）
        let mut doc_tabs_strip = div()
            .id("doc-tabs-scroll-strip")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_x_scroll()
            .track_scroll(&self.doc_tabs_scroll)
            .flex()
            .flex_row()
            .items_end()
            .gap(px(3.0))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let (dx, dy) = match event.delta {
                    ScrollDelta::Pixels(pt) => (f32::from(pt.x), f32::from(pt.y)),
                    ScrollDelta::Lines(pt) => (pt.x * 56.0, pt.y * 56.0),
                };
                let step = if dx.abs() > 0.1 { dx } else { dy };
                if step.abs() > 0.01 {
                    let cur = this.doc_tabs_scroll.offset();
                    let max_x = f32::from(this.doc_tabs_scroll.max_offset().x).max(0.0);
                    let next_x = (f32::from(cur.x) + step).clamp(-max_x, 0.0);
                    this.doc_tabs_scroll.set_offset(point(px(next_x), px(0.0)));
                    cx.stop_propagation();
                    cx.notify();
                }
            }));

        for (idx, tab) in self.tabs.iter().enumerate() {
            let active = self.active_tab == Some(idx);
            let tab_mode = tab.mode();
            let badge_color = match tab_mode {
                OfficeMode::Sheet => {
                    if theme.appearance.is_dark() {
                        rgb(0x38B872)
                    } else {
                        rgb(0x1D6F42)
                    }
                }
                OfficeMode::Doc => {
                    if theme.appearance.is_dark() {
                        rgb(0x5B9BF0)
                    } else {
                        rgb(0x2B579A)
                    }
                }
                OfficeMode::Home => theme.accent,
            };
            let badge_icon = match tab_mode {
                OfficeMode::Sheet => LucideIcon::FileSpreadsheet,
                OfficeMode::Doc => LucideIcon::FileText,
                OfficeMode::Home => LucideIcon::Home,
            };
            let label = if tab.is_dirty() {
                format!("{} *", tab.title())
            } else {
                tab.title().to_string()
            };

            let tab_el = div()
                .id(("doc-tab", idx))
                .flex_shrink_0()
                .h(px(24.0))
                .min_w(px(96.0))
                .max_w(px(196.0))
                .px(px(8.0))
                .rounded_t(px(4.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .overflow_hidden()
                .when(active, |d| {
                    d.bg(theme.surface_white)
                        .border_t_2()
                        .border_l_1()
                        .border_r_1()
                        .border_color(badge_color)
                        .text_color(theme.text_primary)
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!active, |d| {
                    d.bg(theme.subtle_panel_bg)
                        .text_color(theme.text_secondary)
                        .hover(move |s| s.bg(theme.hover_bg))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, w, cx| this.switch_tab(idx, w, cx)),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        w.prevent_default();
                        this.open_context_menu(
                            ContextMenuKind::DocTab { tab_idx: idx },
                            event.position,
                            cx,
                        );
                    }),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        w.prevent_default();
                        this.request_close_tab(idx, w, cx);
                    }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .child(lucide_icon(badge_icon, 13.0, badge_color)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(11.5))
                        .line_height(px(16.0))
                        .child(label),
                )
                .child(
                    div()
                        .id(("doc-tab-close", idx))
                        .flex_shrink_0()
                        .w(px(16.0))
                        .h(px(16.0))
                        .rounded(px(3.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(move |s| s.bg(theme.hover_bg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.request_close_tab(idx, w, cx);
                            }),
                        )
                        .child(lucide_icon(LucideIcon::X, 11.0, theme.text_muted)),
                );
            doc_tabs_strip = doc_tabs_strip.child(tab_el);
        }

        // 右侧固定区：多标签左右滚动按钮（打开 2+ 文档时显示）+ 固定 `+ 表格` / `+ 文档` 按钮（绝不被挤出视口）
        let tabs_right_controls = div()
            .flex_shrink_0()
            .h_full()
            .pl(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .when(tab_count > 1, |d| {
                d.child(
                    div()
                        .id("doc-tabs-scroll-left")
                        .w(px(20.0))
                        .h(px(20.0))
                        .rounded(px(3.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.hover_bg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, w, cx| {
                                w.prevent_default();
                                let cur = this.doc_tabs_scroll.offset();
                                let max_x = f32::from(this.doc_tabs_scroll.max_offset().x).max(0.0);
                                let next_x = (f32::from(cur.x) + 200.0).clamp(-max_x, 0.0);
                                this.doc_tabs_scroll.set_offset(point(px(next_x), px(0.0)));
                                cx.notify();
                            }),
                        )
                        .child(lucide_icon(LucideIcon::ChevronLeft, 13.0, theme.text_secondary)),
                )
                .child(
                    div()
                        .id("doc-tabs-scroll-right")
                        .w(px(20.0))
                        .h(px(20.0))
                        .rounded(px(3.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.hover_bg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, w, cx| {
                                w.prevent_default();
                                let cur = this.doc_tabs_scroll.offset();
                                let max_x = f32::from(this.doc_tabs_scroll.max_offset().x).max(0.0);
                                let next_x = (f32::from(cur.x) - 200.0).clamp(-max_x, 0.0);
                                this.doc_tabs_scroll.set_offset(point(px(next_x), px(0.0)));
                                cx.notify();
                            }),
                        )
                        .child(lucide_icon(
                            LucideIcon::ChevronRight,
                            13.0,
                            theme.text_secondary,
                        )),
                )
                .child(div().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(theme.border_subtle))
            })
            .child(
                div()
                    .id("new-sheet-tab-btn")
                    .h(px(22.0))
                    .px(px(7.0))
                    .rounded(px(4.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .text_size(px(11.0))
                    .text_color(if theme.appearance.is_dark() {
                        rgb(0x38B872)
                    } else {
                        rgb(0x1D6F42)
                    })
                    .hover(move |s| s.bg(theme.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| this.create_new_sheet(false, w, cx)),
                    )
                    .child(lucide_icon(
                        LucideIcon::Plus,
                        11.5,
                        if theme.appearance.is_dark() {
                            rgb(0x38B872)
                        } else {
                            rgb(0x1D6F42)
                        },
                    ))
                    .child("表格"),
            )
            .child(
                div()
                    .id("new-doc-tab-btn")
                    .h(px(22.0))
                    .px(px(7.0))
                    .rounded(px(4.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .text_size(px(11.0))
                    .text_color(if theme.appearance.is_dark() {
                        rgb(0x5B9BF0)
                    } else {
                        rgb(0x2B579A)
                    })
                    .hover(move |s| s.bg(theme.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| this.create_new_doc(false, w, cx)),
                    )
                    .child(lucide_icon(
                        LucideIcon::Plus,
                        11.5,
                        if theme.appearance.is_dark() {
                            rgb(0x5B9BF0)
                        } else {
                            rgb(0x2B579A)
                        },
                    ))
                    .child("文档"),
            );

        let tabs_row = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_row()
            .items_end()
            .gap(px(3.0))
            .when(!home_active, |d| d.pl_2())
            .child(home_tab)
            .child(doc_tabs_strip)
            .child(tabs_right_controls);

        div()
            .h(px(28.0))
            .w_full()
            .bg(theme.app_bg)
            .border_b_1()
            .border_color(theme.border_subtle)
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            // 仅在编辑具体表格或文档标签时显示左侧快捷工具栏（首页工作台隐藏保存/撤销/重做）
            .when(!home_active, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .pr_2()
                        .border_r_1()
                        .border_color(theme.border_subtle)
                        .child(
                            div()
                                .id("qat-save")
                                .h(px(22.0))
                                .px(px(6.0))
                                .rounded(px(3.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .text_color(theme.text_primary)
                                .hover(move |s| s.bg(theme.hover_bg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, w, cx| {
                                        w.prevent_default();
                                        this.flush_pending_inline_edits(w, cx);
                                        this.save_action(false, cx);
                                        this.restore_primary_focus(w, cx);
                                    }),
                                )
                                .child(lucide_icon(LucideIcon::Save, 13.0, theme.accent))
                                .child("保存"),
                        )
                        .child(
                            div()
                                .id("qat-undo")
                                .h(px(22.0))
                                .px(px(6.0))
                                .rounded(px(3.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .text_size(px(11.5))
                                .when(can_undo, |d| {
                                    d.cursor_pointer()
                                        .text_color(theme.text_primary)
                                        .hover(move |s| s.bg(theme.hover_bg))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, w, cx| {
                                                w.prevent_default();
                                                this.undo_action(w, cx);
                                            }),
                                        )
                                })
                                .when(!can_undo, |d| d.text_color(theme.text_muted))
                                .child(lucide_icon(
                                    LucideIcon::Undo2,
                                    13.0,
                                    if can_undo {
                                        theme.text_primary
                                    } else {
                                        theme.text_muted
                                    },
                                ))
                                .child("撤销"),
                        )
                        .child(
                            div()
                                .id("qat-redo")
                                .h(px(22.0))
                                .px(px(6.0))
                                .rounded(px(3.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .text_size(px(11.5))
                                .when(can_redo, |d| {
                                    d.cursor_pointer()
                                        .text_color(theme.text_primary)
                                        .hover(move |s| s.bg(theme.hover_bg))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, w, cx| {
                                                w.prevent_default();
                                                this.redo_action(w, cx);
                                            }),
                                        )
                                })
                                .when(!can_redo, |d| d.text_color(theme.text_muted))
                                .child(lucide_icon(
                                    LucideIcon::Redo2,
                                    13.0,
                                    if can_redo {
                                        theme.text_primary
                                    } else {
                                        theme.text_muted
                                    },
                                ))
                                .child("重做"),
                        ),
                )
            })
            .child(tabs_row)
    }

    // ==================== 区域 4：上下文栏（公式栏 / 水平标尺） ====================

    pub(super) fn render_context_bar(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> AnyElement {
        match self.current_tab() {
            None => div().into_any_element(),
            Some(DocumentTab::Sheet(sheet)) => {
                if !sheet.show_formula_bar {
                    return div().into_any_element();
                }
                let name_box = if sheet.selection.is_single() {
                    sheet.active_cell.to_a1()
                } else {
                    sheet.selection.to_a1()
                };
                let live_preview = self.formula_input.read(cx).text().to_string();

                div()
                    .h(px(28.0))
                    .w_full()
                    .bg(theme.surface_white)
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .px_2()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    // 名称框
                    .child(
                        div()
                            .w(px(76.0))
                            .h(px(22.0))
                            .px_2()
                            .rounded(px(3.0))
                            .bg(theme.header_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .child(name_box),
                    )
                    // 取消 / 确认 / fx 函数按钮
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .border_r_1()
                            .border_color(theme.border_subtle)
                            .pr_2()
                            .child(
                                div()
                                    .id("fb-cancel")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded(px(3.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .text_color(rgb(0xC62828))
                                    .hover(move |s| s.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            this.set_cell_editing(false, cx);
                                            this.sync_formula_bar_from_active_cell(Some(w), cx);
                                            w.focus(&this.workspace_focus, cx);
                                            cx.notify();
                                        }),
                                    )
                                    .child(lucide_icon(LucideIcon::X, 13.0, rgb(0xC62828))),
                            )
                            .child(
                                div()
                                    .id("fb-commit")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded(px(3.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            let val =
                                                this.formula_input.read(cx).text().to_string();
                                            this.commit_active_cell_input(val, 0, 0, w, cx);
                                        }),
                                    )
                                    .child(lucide_icon(LucideIcon::Check, 13.5, theme.accent)),
                            )
                            .child(
                                div()
                                    .id("fb-fx")
                                    .w(px(26.0))
                                    .h(px(22.0))
                                    .rounded(px(3.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            this.open_insert_function_dialog(
                                                Some(plume_sheet::FunctionCategory::Common),
                                                w,
                                                cx,
                                            );
                                        }),
                                    )
                                    .child(lucide_icon(LucideIcon::SquareFunction, 15.0, theme.accent)),
                            ),
                    )
                    // 公式输入区（原位编辑时带彩色引用底块同步回显，点击公式栏可直接转入公式栏光标精修）
                    .child(
                        div()
                            .flex_1()
                            .h(px(22.0))
                            .px_1()
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .text_size(px(12.5))
                            .text_color(theme.text_primary)
                            .child(if self.cell_editing {
                                div()
                                    .id("fb-live-preview")
                                    .size_full()
                                    .cursor_text()
                                    .flex()
                                    .items_center()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            this.set_cell_editing(false, cx);
                                            let h = this.formula_input.focus_handle(cx);
                                            w.focus(&h, cx);
                                            cx.notify();
                                        }),
                                    )
                                    .child(self.render_colored_formula_preview(&live_preview, theme))
                                    .into_any_element()
                            } else {
                                self.formula_input.clone().into_any_element()
                            }),
                    )
                    .into_any_element()
            }
            Some(DocumentTab::Doc(doc)) => {
                if doc.show_ruler {
                    let active_p = doc.state.paragraph_view(doc.active_paragraph);
                    let left_ind = active_p.as_ref().map(|p| p.indent_left_pt).unwrap_or(0.0);
                    let first_ind = active_p
                        .as_ref()
                        .map(|p| p.first_line_indent_pt)
                        .unwrap_or(0.0);
                    render_horizontal_ruler(
                        theme,
                        doc.zoom,
                        doc.page_width_px,
                        doc.page_margins,
                        left_ind,
                        first_ind,
                    )
                } else {
                    div().into_any_element()
                }
            }
        }
    }

    pub(super) fn render_sheet_tab_bar(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> AnyElement {
        let Some(DocumentTab::Sheet(sheet)) = self.current_tab() else {
            return div().into_any_element();
        };
        let active_idx = sheet.active_sheet;
        let metas = sheet.sheets_meta();
        let can_delete_sheet = metas.len() > 1;
        let active_filter_count = sheet
            .auto_filter()
            .map(|af| af.column_filters.len())
            .unwrap_or(0);

        let mut tabs = div()
            .id("sheet-tabs-scroll-strip")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_x_scroll()
            .track_scroll(&self.sheet_tabs_scroll)
            .flex()
            .flex_row()
            .items_end()
            .gap(px(2.0))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let (dx, dy) = match event.delta {
                    ScrollDelta::Pixels(pt) => (f32::from(pt.x), f32::from(pt.y)),
                    ScrollDelta::Lines(pt) => (pt.x * 48.0, pt.y * 48.0),
                };
                let step = if dx.abs() > 0.1 { dx } else { dy };
                if step.abs() > 0.01 {
                    let cur = this.sheet_tabs_scroll.offset();
                    let max_x = f32::from(this.sheet_tabs_scroll.max_offset().x).max(0.0);
                    let next_x = (f32::from(cur.x) + step).clamp(-max_x, 0.0);
                    this.sheet_tabs_scroll.set_offset(point(px(next_x), px(0.0)));
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        for meta in metas {
            let idx = meta.index;
            let active = idx == active_idx;
            if self.renaming_sheet_idx == Some(idx) {
                tabs = tabs.child(
                    div()
                        .id(("sheet-tab-renaming", idx))
                        .flex_shrink_0()
                        .h(px(22.0))
                        .w(px(96.0))
                        .px(px(6.0))
                        .rounded_t(px(3.0))
                        .bg(theme.surface_white)
                        .border_1()
                        .border_color(theme.accent)
                        .flex()
                        .items_center()
                        .child(self.sheet_rename_input.clone()),
                );
                continue;
            }
            tabs = tabs.child(
                div()
                    .id(("sheet-tab", idx))
                    .flex_shrink_0()
                    .max_w(px(160.0))
                    .h(px(22.0))
                    .px(px(12.0))
                    .rounded_t(px(3.0))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .when(active, |d| {
                        d.bg(theme.surface_white)
                            .border_b_2()
                            .border_color(theme.accent)
                            .text_color(theme.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!active, |d| {
                        d.text_color(theme.text_secondary)
                            .hover(move |s| s.bg(theme.hover_bg))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                            if active && event.click_count >= 2 {
                                this.begin_sheet_rename(w, cx);
                                return;
                            }
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                s.select_sheet(idx);
                            }
                            this.sheet_tabs_scroll.scroll_to_item(idx);
                            this.set_cell_editing(false, cx);
                            this.filter_popup_col = None;
                            this.renaming_sheet_idx = None;
                            this.sync_formula_bar_from_active_cell(Some(w), cx);
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                s.select_sheet(idx);
                            }
                            this.sync_formula_bar_from_active_cell(Some(w), cx);
                            this.open_context_menu(
                                ContextMenuKind::SheetTab { sheet_idx: idx },
                                event.position,
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(meta.name),
                    ),
            );
        }

        // 动态计算真实可拖拽水平滚动条行程（按当前已用列宽 + 缓冲列自适应扩展）
        let (_, used_c) = sheet.state.used_bounds(sheet.active_sheet);
        let max_scroll_x = ((used_c + 24) as f32 * plume_sheet::DEFAULT_COL_WIDTH_PX * sheet.zoom)
            .max(sheet.scroll_x + 900.0)
            .max(2200.0);
        let track_w = 320.0f32;
        let thumb_w = ((900.0 / (max_scroll_x + 900.0)) * track_w).clamp(42.0, track_w * 0.65);
        let travel_x = (track_w - thumb_w).max(1.0);
        let thumb_left = ((sheet.scroll_x / max_scroll_x).clamp(0.0, 1.0)) * travel_x;
        let h_dragging = self.h_scroll_drag.is_some();

        div()
            .h(px(26.0))
            .w_full()
            .bg(theme.header_bg)
            .border_t_1()
            .border_color(theme.border_subtle)
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .h_full()
                    .gap(px(4.0))
                    .child(
                        div()
                            .id("sheet-scroll-left")
                            .flex_shrink_0()
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(10.0))
                            .text_color(theme.text_secondary)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    let cur = this.sheet_tabs_scroll.offset();
                                    let max_x =
                                        f32::from(this.sheet_tabs_scroll.max_offset().x).max(0.0);
                                    let next_x = (f32::from(cur.x) + 160.0).clamp(-max_x, 0.0);
                                    this.sheet_tabs_scroll
                                        .set_offset(point(px(next_x), px(0.0)));
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::ChevronLeft, 13.0, theme.text_secondary)),
                    )
                    .child(
                        div()
                            .id("sheet-scroll-right")
                            .flex_shrink_0()
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    let cur = this.sheet_tabs_scroll.offset();
                                    let max_x =
                                        f32::from(this.sheet_tabs_scroll.max_offset().x).max(0.0);
                                    let next_x = (f32::from(cur.x) - 160.0).clamp(-max_x, 0.0);
                                    this.sheet_tabs_scroll
                                        .set_offset(point(px(next_x), px(0.0)));
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::ChevronRight, 13.0, theme.text_secondary)),
                    )
                    .child(tabs)
                    .child(
                        div()
                            .id("sheet-add-btn")
                            .flex_shrink_0()
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        s.add_sheet();
                                        this.status_hint = "已新建工作表".to_string();
                                    }
                                    this.sync_formula_bar_from_active_cell(Some(w), cx);
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::Plus, 13.0, theme.text_secondary)),
                    )
                    .child(
                        div()
                            .id("sheet-rename-btn")
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .h(px(20.0))
                            .px(px(5.0))
                            .rounded(px(3.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(3.0))
                            .cursor_pointer()
                            .text_size(px(10.5))
                            .text_color(theme.text_muted)
                            .hover(move |s| s.bg(theme.hover_bg).text_color(theme.text_primary))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    this.begin_sheet_rename(w, cx);
                                }),
                            )
                            .child(lucide_icon(LucideIcon::Pencil, 11.0, theme.text_muted))
                            .child("重命名"),
                    )
                    .when(can_delete_sheet, |d| {
                        d.child(
                            div()
                                .id("sheet-delete-btn")
                                .flex_shrink_0()
                                .whitespace_nowrap()
                                .h(px(20.0))
                                .px(px(5.0))
                                .rounded(px(3.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(3.0))
                                .cursor_pointer()
                                .text_size(px(10.5))
                                .text_color(theme.text_muted)
                                .hover(move |s| {
                                    if theme.appearance.is_dark() {
                                        s.bg(gpui::rgba(0xEF444428)).text_color(rgb(0xFCA5A5))
                                    } else {
                                        s.bg(rgb(0xFDECEA)).text_color(rgb(0xC62828))
                                    }
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, w, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            match s.delete_active_sheet() {
                                                Ok(()) => {
                                                    this.status_hint =
                                                        "已删除当前工作表".to_string();
                                                }
                                                Err(e) => {
                                                    this.status_hint = format!("删除失败: {e}");
                                                }
                                            }
                                        }
                                        this.filter_popup_col = None;
                                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                                        cx.notify();
                                    }),
                                )
                                .child(lucide_icon(LucideIcon::Trash2, 11.0, theme.text_muted))
                                .child("删表"),
                        )
                    })
                    .when(active_filter_count > 0, |d| {
                        d.child(
                            div()
                                .h(px(18.0))
                                .px(px(6.0))
                                .rounded(px(9.0))
                                .bg(theme.accent_tint)
                                .text_size(px(10.0))
                                .text_color(theme.accent)
                                .flex()
                                .items_center()
                                .child(format!("已筛选 {active_filter_count} 列")),
                        )
                    }),
            )
            // 右侧真实可交互 WPS 风格水平滚动条（支持箭头步进、点轨跳转与拇指流畅拖拽）
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .child(
                        div()
                            .id("hscroll-step-left")
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded(px(3.0))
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
                                        s.scroll_x = (s.scroll_x - 160.0).max(0.0);
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::ChevronLeft, 11.5, theme.text_secondary)),
                    )
                    .child(
                        div()
                            .id("hscroll-track")
                            .w(px(track_w))
                            .h(px(12.0))
                            .rounded(px(6.0))
                            .bg(theme.scrollbar_track)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .relative()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                                    w.prevent_default();
                                    let vp_w = f32::from(w.viewport_size().width);
                                    let track_right = vp_w - 28.0;
                                    let track_left = track_right - track_w;
                                    let rel = (f32::from(ev.position.x) - track_left - thumb_w * 0.5)
                                        .clamp(0.0, travel_x);
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        s.scroll_x = (rel / travel_x) * max_scroll_x;
                                        this.h_scroll_drag = Some((
                                            f32::from(ev.position.x),
                                            s.scroll_x,
                                            travel_x,
                                            max_scroll_x,
                                        ));
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .id("hscroll-thumb")
                                    .absolute()
                                    .left(px(thumb_left))
                                    .top(px(1.0))
                                    .w(px(thumb_w))
                                    .h(px(8.0))
                                    .rounded(px(4.0))
                                    .bg(if h_dragging {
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
                                                this.h_scroll_drag = Some((
                                                    f32::from(ev.position.x),
                                                    s.scroll_x,
                                                    travel_x,
                                                    max_scroll_x,
                                                ));
                                            }
                                            cx.notify();
                                        }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("hscroll-step-right")
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded(px(3.0))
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
                                        s.scroll_x += 160.0;
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::ChevronRight, 11.5, theme.text_secondary)),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_status_bar(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(active_doc) = self.current_tab() else {
            let mem_txt = current_process_memory_mb()
                .map(|m| format!("常驻内存 {m:.1} MB"))
                .unwrap_or_else(|| "纯本地运行".to_string());
            let left = format!(
                "{}   |   冷启动 {} ms   ·   已打开 {} 个文档",
                self.status_hint,
                self.startup_ms,
                self.tabs.len()
            );
            return div()
                .h(px(24.0))
                .w_full()
                .bg(theme.app_bg)
                .border_t_1()
                .border_color(theme.border_subtle)
                .px_3()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .text_size(px(11.0))
                .text_color(theme.text_secondary)
                .child(left)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .text_color(theme.text_muted)
                        .child("首页工作台")
                        .child(mem_txt),
                );
        };

        let zoom = active_doc.zoom();
        let zoom_pct = (zoom * 100.0).round() as i32;
        let zoom_ratio = ((zoom - 0.5) / 1.5).clamp(0.0, 1.0);
        let slider_w = 88.0f32;
        let slider_thumb_x = (zoom_ratio * (slider_w - 10.0)).clamp(0.0, slider_w - 10.0);

        let left_info = match active_doc {
            DocumentTab::Sheet(sheet) => {
                let stats = sheet.selection_stats();
                let mut text = self.status_hint.clone();
                if let Some(cmt) = sheet.state.cell_comment(
                    sheet.active_sheet,
                    sheet.active_cell.row,
                    sheet.active_cell.col,
                ) {
                    let clean: String = cmt
                        .replace(['\r', '\n'], " ")
                        .chars()
                        .take(48)
                        .collect();
                    text.push_str(&format!("   |   批注: {clean}"));
                }
                if stats.numeric_count > 0 {
                    text.push_str(&format!(
                        "   |   平均值: {}   计数: {}   求和: {}",
                        format_number_commas(stats.average.unwrap_or(0.0)),
                        stats.count,
                        format_number_commas(stats.sum)
                    ));
                } else if stats.count > 1 {
                    text.push_str(&format!("   |   计数: {}", stats.count));
                }
                text
            }
            DocumentTab::Doc(doc) => {
                let st = doc.stats();
                let char_col = self.doc_editor.read(cx).active_char_col();
                let loc = doc.cursor_location(char_col);
                format!(
                    "第 {}/{} 页   第 {} 节   第 {} 行 第 {} 列   共 {} 字（{} 段 / {} 表）   |   {}",
                    loc.page,
                    loc.total_pages,
                    loc.section,
                    loc.line,
                    loc.col,
                    st.word_count,
                    st.paragraph_count,
                    st.table_count,
                    self.status_hint
                )
            }
        };

        let view_label = match active_doc {
            DocumentTab::Sheet(_) => "普通视图",
            DocumentTab::Doc(_) => "页面视图",
        };

        div()
            .h(px(24.0))
            .w_full()
            .bg(theme.app_bg)
            .border_t_1()
            .border_color(theme.border_subtle)
            .px_3()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .text_size(px(11.0))
            .text_color(theme.text_secondary)
            .child(left_info)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().text_color(theme.text_muted).pr_1().child(view_label))
                    .child(
                        div()
                            .id("zoom-out-btn")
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
                                    w.prevent_default();
                                    if let Some(tab) = this.current_tab_mut() {
                                        let z = tab.zoom();
                                        tab.set_zoom(z - 0.1);
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::Minus, 11.5, theme.text_secondary)),
                    )
                    // WPS 风格可点击缩放滑块（50% ~ 200%）
                    .child(
                        div()
                            .id("zoom-slider-track")
                            .w(px(slider_w))
                            .h(px(14.0))
                            .flex()
                            .items_center()
                            .relative()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                                    w.prevent_default();
                                    let vp_w = f32::from(w.viewport_size().width);
                                    // 右侧距视口右边距约 76px（+ 按钮 + 100% 文本 + padding）
                                    let slider_right = vp_w - 76.0;
                                    let slider_left = slider_right - slider_w;
                                    let ratio = ((f32::from(ev.position.x) - slider_left) / slider_w)
                                        .clamp(0.0, 1.0);
                                    let next_z = (0.5 + ratio * 1.5 * 10.0).round() / 10.0;
                                    if let Some(tab) = this.current_tab_mut() {
                                        tab.set_zoom(next_z);
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(3.0))
                                    .rounded(px(2.0))
                                    .bg(theme.border_subtle)
                                    .child(
                                        div()
                                            .w(px(slider_thumb_x + 5.0))
                                            .h_full()
                                            .rounded(px(2.0))
                                            .bg(theme.accent),
                                    ),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(px(slider_thumb_x))
                                    .top(px(2.0))
                                    .w(px(10.0))
                                    .h(px(10.0))
                                    .rounded(px(5.0))
                                    .bg(theme.surface_white)
                                    .border_2()
                                    .border_color(theme.accent),
                            ),
                    )
                    .child(
                        div()
                            .id("zoom-in-btn")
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
                                    w.prevent_default();
                                    if let Some(tab) = this.current_tab_mut() {
                                        let z = tab.zoom();
                                        tab.set_zoom(z + 0.1);
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::Plus, 11.5, theme.text_secondary)),
                    )
                    .child(
                        div()
                            .id("zoom-reset-btn")
                            .w(px(40.0))
                            .text_center()
                            .cursor_pointer()
                            .rounded(px(3.0))
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    w.prevent_default();
                                    if let Some(tab) = this.current_tab_mut() {
                                        tab.set_zoom(1.0);
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(format!("{zoom_pct}%")),
                    ),
            )
    }
}

/// 将浮点数格式化为带千分位逗号的两位小数（如 `302220.0` -> `"302,220.00"`），贴合 WPS/Excel 状态栏规范。
fn format_number_commas(val: f64) -> String {
    let neg = val < 0.0;
    let abs_s = format!("{:.2}", val.abs());
    let (int_part, frac_part) = abs_s.split_once('.').unwrap_or((&abs_s, "00"));
    let mut rev_chunks = Vec::new();
    let bytes = int_part.as_bytes();
    let mut idx = bytes.len();
    while idx > 0 {
        let start = idx.saturating_sub(3);
        rev_chunks.push(&int_part[start..idx]);
        idx = start;
    }
    rev_chunks.reverse();
    if neg {
        format!("-{}.{}", rev_chunks.join(","), frac_part)
    } else {
        format!("{}.{}", rev_chunks.join(","), frac_part)
    }
}
