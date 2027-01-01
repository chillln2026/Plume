//! 区域 1：顶部 32px 融合标题栏（品牌文件下拉菜单、Ribbon 一级导航、DWM 窗口拖拽与原生控制按钮）。

use gpui::{
    AnyElement, Context, FontWeight, MouseButton, Window, WindowControlArea, div, prelude::*, px,
    rgba, rgb,
};

use crate::icons::{LucideIcon, lucide_icon};
use crate::theme::{AppearanceTheme, OfficeMode, OfficeTheme};

use super::{PlumeWorkspace, RibbonTab};

impl PlumeWorkspace {
    pub(super) fn render_titlebar(
        &self,
        mode: OfficeMode,
        theme: OfficeTheme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (doc_title, dirty_mark) = match self.current_tab() {
            Some(t) => (
                t.title().to_string(),
                if t.is_dirty() { " *" } else { "" },
            ),
            None => ("首页".to_string(), ""),
        };
        let is_max = window.is_maximized();
        let menu_open = self.file_menu_open;

        let mut ribbon_nav = div().flex().flex_row().items_end().h_full().gap(px(2.0)).pl_2();
        for &(tab, label) in RibbonTab::tabs_for_mode(mode) {
            let active = self.ribbon_tab == tab && !self.ribbon_collapsed;
            let btn = div()
                .id(("ribbon-nav", tab as usize))
                .h(px(28.0))
                .px(px(10.0))
                .rounded_t(px(4.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(12.0))
                .when(active, |d| {
                    d.bg(theme.ribbon_bg)
                        .text_color(theme.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!active, |d| {
                    d.text_color(rgba(0xFFFFFFE8))
                        .hover(|s| s.bg(rgba(0xFFFFFF22)))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, w, cx| {
                        if this.ribbon_tab == tab && !this.ribbon_collapsed {
                            // 保持当前展开
                        } else {
                            this.ribbon_tab = tab;
                            this.ribbon_collapsed = false;
                        }
                        this.file_menu_open = false;
                        this.ribbon_popup = None;
                        this.formula_menu = None;
                        this.restore_primary_focus(w, cx);
                        cx.notify();
                    }),
                )
                .child(label);
            ribbon_nav = ribbon_nav.child(btn);
        }

        div()
            .h(px(32.0))
            .w_full()
            .bg(theme.titlebar_bg)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            // 左侧：品牌下拉菜单 + Ribbon 一级导航
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .h_full()
                    .child(
                        div()
                            .id("brand-file-menu-btn")
                            .h_full()
                            .when(mode != OfficeMode::Home, |d| d.pt(px(4.0)))
                            .px(px(12.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .bg(if menu_open {
                                theme.titlebar_hover
                            } else {
                                theme.titlebar_bg
                            })
                            .hover(|s| s.bg(theme.titlebar_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.ribbon_popup = None;
                                    this.formula_menu = None;
                                    this.file_menu_open = !this.file_menu_open;
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded(px(5.0))
                                    .bg(rgba(0xFFFFFF28))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(lucide_icon(LucideIcon::Feather, 13.0, gpui::white())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(3.0))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(gpui::white())
                                    .child("文件")
                                    .child(lucide_icon(
                                        LucideIcon::ChevronDown,
                                        12.0,
                                        rgba(0xFFFFFFD8),
                                    )),
                            ),
                    )
                    .child(ribbon_nav),
            )
            // 居中：可拖拽窗口标题区（原生 Win11 DWM Drag）
            .child(
                div()
                    .id("window-drag-title")
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag)
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .overflow_hidden()
                    .px_3()
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(gpui::white())
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(format!("{doc_title}{dirty_mark}")),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(rgba(0xFFFFFFA8))
                            .whitespace_nowrap()
                            .child("— Plume Office"),
                    ),
            )
            // 右侧：全局外观快速切换（浅色/护眼/夜间）+ Ribbon 折叠按钮 + 原生窗口控制按钮
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .h_full()
                    .child({
                        let (app_icon, app_label) = match self.appearance {
                            AppearanceTheme::Light => (LucideIcon::Sun, "浅色"),
                            AppearanceTheme::EyeCare => (LucideIcon::Eye, "护眼"),
                            AppearanceTheme::Dark => (LucideIcon::Moon, "夜间"),
                        };
                        div()
                            .id("titlebar-appearance-cycle")
                            .h(px(22.0))
                            .px(px(8.0))
                            .mr(px(4.0))
                            .rounded(px(11.0))
                            .bg(rgba(0xFFFFFF1C))
                            .border_1()
                            .border_color(rgba(0xFFFFFF2E))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(rgba(0xFFFFFFF0))
                            .hover(|s| s.bg(rgba(0xFFFFFF32)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    let next = this.appearance.next();
                                    this.set_appearance_theme(next, cx);
                                }),
                            )
                            .child(lucide_icon(app_icon, 12.0, rgba(0xFFFFFFF0)))
                            .child(app_label)
                    })
                    .when(mode != OfficeMode::Home, |d| {
                        d.child(
                            div()
                                .id("ribbon-collapse-btn")
                                .w(px(34.0))
                                .h_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0xFFFFFF22)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.ribbon_popup = None;
                                        this.formula_menu = None;
                                        this.ribbon_collapsed = !this.ribbon_collapsed;
                                        cx.notify();
                                    }),
                                )
                                .child(lucide_icon(
                                    if self.ribbon_collapsed {
                                        LucideIcon::ChevronDown
                                    } else {
                                        LucideIcon::ChevronUp
                                    },
                                    14.0,
                                    rgba(0xFFFFFFE0),
                                )),
                        )
                    })
                    .child(
                        div()
                            .id("win-min-btn")
                            .w(px(42.0))
                            .h_full()
                            .window_control_area(WindowControlArea::Min)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(0xFFFFFF22)))
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.minimize_window();
                            })
                            .child(lucide_icon(LucideIcon::Minus, 14.0, gpui::white())),
                    )
                    .child(
                        div()
                            .id("win-max-btn")
                            .w(px(42.0))
                            .h_full()
                            .window_control_area(WindowControlArea::Max)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(0xFFFFFF22)))
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.zoom_window();
                            })
                            .child(lucide_icon(
                                if is_max {
                                    LucideIcon::Copy
                                } else {
                                    LucideIcon::Square
                                },
                                12.0,
                                gpui::white(),
                            )),
                    )
                    .child(
                        div()
                            .id("win-close-btn")
                            .w(px(44.0))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.close_red))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.request_app_close(window, cx);
                                }),
                            )
                            .child(lucide_icon(LucideIcon::X, 14.0, gpui::white())),
                    ),
            )
    }

    /// 品牌“文件”下拉浮层菜单（配备 Lucide Icons 矢量图标）。
    pub(super) fn render_file_menu_overlay(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> AnyElement {
        let menu_item = |id: &'static str,
                         icon: LucideIcon,
                         icon_color: gpui::Rgba,
                         title: &'static str,
                         shortcut: &'static str,
                         handler: Box<dyn Fn(&mut Self, &mut Window, &mut Context<Self>)>| {
            div()
                .id(id)
                .h(px(30.0))
                .px_3()
                .rounded(px(4.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(14.0))
                .cursor_pointer()
                .text_size(px(12.0))
                .text_color(theme.text_primary)
                .hover(move |s| s.bg(theme.hover_bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        handler(this, window, cx);
                    }),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .whitespace_nowrap()
                        .child(lucide_icon(icon, 14.0, icon_color))
                        .child(title),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(shortcut),
                )
        };

        let has_active_doc = self.current_tab().is_some();
        let menu_card = div()
            .absolute()
            .top(px(32.0))
            .left(px(4.0))
            .w(px(272.0))
            .occlude()
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(6.0))
            .shadow_lg()
            .p(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                cx.stop_propagation();
                w.prevent_default();
            })
            .when(has_active_doc, |d| {
                d.child(menu_item(
                    "menu-go-home",
                    LucideIcon::Home,
                    theme.accent,
                    "返回首页工作台",
                    "",
                    Box::new(|this, w, cx| this.switch_to_home(w, cx)),
                ))
                .child(div().h(px(1.0)).w_full().bg(theme.border_subtle).my(px(2.0)))
            })
            .child(menu_item(
                "menu-new-sheet",
                LucideIcon::FileSpreadsheet,
                if theme.appearance.is_dark() {
                    rgb(0x38B872)
                } else {
                    rgb(0x1D6F42)
                },
                "新建空白表格 (.xlsx)",
                "Ctrl+N",
                Box::new(|this, w, cx| this.create_new_sheet(false, w, cx)),
            ))
            .child(menu_item(
                "menu-new-doc",
                LucideIcon::FileText,
                if theme.appearance.is_dark() {
                    rgb(0x5B9BF0)
                } else {
                    rgb(0x2B579A)
                },
                "新建空白文档 (.docx)",
                "Ctrl+Shift+N",
                Box::new(|this, w, cx| this.create_new_doc(false, w, cx)),
            ))
            .child(div().h(px(1.0)).w_full().bg(theme.border_subtle).my(px(2.0)))
            .child(menu_item(
                "menu-open",
                LucideIcon::FolderOpen,
                theme.text_secondary,
                "打开本地文件...",
                "Ctrl+O",
                Box::new(|this, w, cx| this.open_file_action(w, cx)),
            ))
            .when(has_active_doc, |d| {
                d.child(menu_item(
                    "menu-save",
                    LucideIcon::Save,
                    theme.text_secondary,
                    "保存",
                    "Ctrl+S",
                    Box::new(|this, _, cx| this.save_action(false, cx)),
                ))
                .child(menu_item(
                    "menu-save-as",
                    LucideIcon::SaveAll,
                    theme.text_secondary,
                    "另存为...",
                    "Ctrl+Shift+S",
                    Box::new(|this, _, cx| this.save_action(true, cx)),
                ))
            })
            .child(div().h(px(1.0)).w_full().bg(theme.border_subtle).my(px(2.0)))
            .child(menu_item(
                "menu-exit",
                LucideIcon::X,
                if theme.appearance.is_dark() {
                    rgb(0xF87171)
                } else {
                    rgb(0xC62828)
                },
                "退出 Plume Office",
                "Alt+F4",
                Box::new(|this, w, cx| this.request_app_close(w, cx)),
            ));

        div()
            .id("brand-file-menu-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.file_menu_open = false;
                    this.restore_primary_focus(w, cx);
                    cx.notify();
                }),
            )
            .child(menu_card)
            .into_any_element()
    }
}
