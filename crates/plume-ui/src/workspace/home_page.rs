//! 经典 WPS 风格零广告「首页」工作台：快速新建空白表格/文档、打开本地文件、最近文档列表与按需示例入口。

use gpui::{AnyElement, Context, FontWeight, MouseButton, Rgba, div, prelude::*, px, rgb, rgba};

use crate::icons::{LucideIcon, lucide_icon};
use crate::native_dialog::{format_relative_time_cn, save_recent_files};
use crate::theme::OfficeTheme;

use super::PlumeWorkspace;

/// 首页「最近使用」列表的文档类型筛选。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RecentFilter {
    All,
    Sheet,
    Doc,
}

impl PlumeWorkspace {
    /// 渲染简洁现代、零广告的 WPS 风格「首页」主视图。
    pub(super) fn render_home_page(
        &self,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let filter = self.home_recent_filter;
        let filtered_recent: Vec<(usize, &_)> = self
            .recent_files
            .iter()
            .enumerate()
            .filter(|(_, e)| match filter {
                RecentFilter::All => true,
                RecentFilter::Sheet => e.is_sheet,
                RecentFilter::Doc => !e.is_sheet,
            })
            .collect();

        let is_dark = theme.appearance.is_dark();
        let sheet_fg = if is_dark { rgb(0x38B872) } else { rgb(0x1D6F42) };
        let sheet_bg = if is_dark { rgba(0x38B87226) } else { rgb(0xE6F4EC) };
        let doc_fg = if is_dark { rgb(0x5B9BF0) } else { rgb(0x2B579A) };
        let doc_bg = if is_dark { rgba(0x5B9BF026) } else { rgb(0xE8F0FA) };
        let open_fg = if is_dark { rgb(0xFBBF24) } else { rgb(0xB45309) };
        let open_bg = if is_dark { rgba(0xF59E0B26) } else { rgb(0xFEF3C7) };
        let miss_bg = if is_dark { rgba(0xEF444428) } else { rgb(0xFDECEA) };
        let miss_fg = if is_dark { rgb(0xFCA5A5) } else { rgb(0xC62828) };

        let action_card = |id: &'static str,
                           icon: LucideIcon,
                           icon_fg: Rgba,
                           icon_bg: Rgba,
                           title: &'static str,
                           subtitle: &'static str,
                           hover_border: Rgba,
                           on_click: fn(&mut Self, &mut gpui::Window, &mut Context<Self>),
                           cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .p(px(16.0))
                .rounded(px(10.0))
                .bg(theme.surface_white)
                .border_1()
                .border_color(theme.border_subtle)
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(13.0))
                .hover(move |s| s.border_color(hover_border).bg(theme.hover_bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, w, cx| {
                        w.prevent_default();
                        on_click(this, w, cx);
                    }),
                )
                .child(
                    div()
                        .w(px(44.0))
                        .h(px(44.0))
                        .rounded(px(10.0))
                        .bg(icon_bg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(lucide_icon(icon, 21.0, icon_fg)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_muted)
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(subtitle),
                        ),
                )
        };

        let filter_pill = |id: &'static str, label: &'static str, kind: RecentFilter, cx: &mut Context<Self>| {
            let active = filter == kind;
            div()
                .id(id)
                .h(px(24.0))
                .px(px(10.0))
                .rounded(px(12.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(11.5))
                .when(active, |d| {
                    d.bg(theme.accent_tint)
                        .text_color(theme.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!active, |d| {
                    d.text_color(theme.text_secondary)
                        .hover(move |s| s.bg(theme.hover_bg))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, w, cx| {
                        w.prevent_default();
                        this.home_recent_filter = kind;
                        cx.notify();
                    }),
                )
                .child(label)
        };

        // 最近使用列表主体
        let mut recent_list = div().flex().flex_col().w_full();
        if filtered_recent.is_empty() {
            recent_list = recent_list.child(
                div()
                    .w_full()
                    .py(px(44.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(44.0))
                            .h(px(44.0))
                            .rounded(px(22.0))
                            .bg(theme.subtle_panel_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(lucide_icon(LucideIcon::Clock, 20.0, theme.text_muted)),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .child("暂无最近打开的文档"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_muted)
                            .child("点击上方「新建空白表格 / 文档」或「打开本地文件」即可开始办公"),
                    ),
            );
        } else {
            for (row_idx, (orig_idx, entry)) in filtered_recent.into_iter().enumerate() {
                let path_for_open = entry.path.clone();
                let path_for_remove = entry.path.clone();
                let is_sheet = entry.is_sheet;
                let badge_icon = if is_sheet {
                    LucideIcon::FileSpreadsheet
                } else {
                    LucideIcon::FileText
                };
                let badge_fg = if is_sheet { sheet_fg } else { doc_fg };
                let badge_bg = if is_sheet { sheet_bg } else { doc_bg };
                let parent_dir = entry
                    .path
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                let time_label = format_relative_time_cn(entry.opened_at_secs);
                let exists = entry.path.is_file();

                recent_list = recent_list.child(
                    div()
                        .id(("home-recent-row", orig_idx))
                        .w_full()
                        .h(px(48.0))
                        .px(px(14.0))
                        .when(row_idx > 0, |d| d.border_t_1().border_color(theme.border_subtle))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.hover_bg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, w, cx| {
                                w.prevent_default();
                                this.open_file_from_path(path_for_open.clone(), w, cx);
                            }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .w(px(30.0))
                                        .h(px(30.0))
                                        .rounded(px(7.0))
                                        .bg(badge_bg)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .flex_shrink_0()
                                        .child(lucide_icon(badge_icon, 15.0, badge_fg)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(
                                                    div()
                                                        .text_size(px(12.5))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(if exists {
                                                            theme.text_primary
                                                        } else {
                                                            theme.text_muted
                                                        })
                                                        .overflow_hidden()
                                                        .child(entry.title.clone()),
                                                )
                                                .when(!exists, |d| {
                                                    d.child(
                                                        div()
                                                            .px(px(6.0))
                                                            .py(px(1.0))
                                                            .rounded(px(4.0))
                                                            .bg(miss_bg)
                                                            .text_size(px(10.0))
                                                            .text_color(miss_fg)
                                                            .child("文件已移动或删除"),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(theme.text_muted)
                                                .overflow_hidden()
                                                .child(parent_dir),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child(time_label),
                                )
                                .child(
                                    div()
                                        .id(("home-recent-del", orig_idx))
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
                                            cx.listener(move |this, _, w, cx| {
                                                cx.stop_propagation();
                                                w.prevent_default();
                                                let norm = path_for_remove.display().to_string();
                                                this.recent_files.retain(|e| {
                                                    !e.path
                                                        .display()
                                                        .to_string()
                                                        .eq_ignore_ascii_case(&norm)
                                                });
                                                save_recent_files(&this.recent_files);
                                                cx.notify();
                                            }),
                                        )
                                        .child(lucide_icon(LucideIcon::X, 12.0, theme.text_muted)),
                                ),
                        ),
                );
            }
        }

        // 内置演示模板按需体验条（独立紧凑横条，不挤压主新建卡片宽度，完整适配浅色/护眼/夜间）
        let sample_strip = div()
            .w_full()
            .px(px(16.0))
            .py(px(10.0))
            .rounded(px(10.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(lucide_icon(LucideIcon::Sparkles, 15.0, theme.accent))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .child("内置示例模板"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_muted)
                            .child("按需一键打开，零广告纯净体验"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("home-sample-sheet")
                            .h(px(28.0))
                            .px(px(12.0))
                            .rounded(px(6.0))
                            .bg(sheet_bg)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(5.0))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(sheet_fg)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    w.prevent_default();
                                    this.create_new_sheet(true, w, cx);
                                }),
                            )
                            .child(lucide_icon(LucideIcon::FileSpreadsheet, 13.0, sheet_fg))
                            .child("季度销售示例表 (.xlsx)"),
                    )
                    .child(
                        div()
                            .id("home-sample-doc")
                            .h(px(28.0))
                            .px(px(12.0))
                            .rounded(px(6.0))
                            .bg(doc_bg)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(5.0))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(doc_fg)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    w.prevent_default();
                                    this.create_new_doc(true, w, cx);
                                }),
                            )
                            .child(lucide_icon(LucideIcon::FileText, 13.0, doc_fg))
                            .child("技术架构白皮书 (.docx)"),
                    ),
            );

        div()
            .id("plume-home-scroll")
            .flex_1()
            .size_full()
            .bg(theme.doc_desk_bg)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .py(px(28.0))
            .px(px(32.0))
            .child(
                div()
                    .w_full()
                    .max_w(px(960.0))
                    .flex()
                    .flex_col()
                    .gap(px(20.0))
                    // 1. 顶部品牌欢迎栏
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(12.0))
                                    .child(
                                        div()
                                            .w(px(44.0))
                                            .h(px(44.0))
                                            .rounded(px(12.0))
                                            .bg(if is_dark {
                                                rgb(0x1E6B7D)
                                            } else {
                                                theme.accent
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(lucide_icon(
                                                LucideIcon::Feather,
                                                22.0,
                                                gpui::white(),
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .text_size(px(20.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(theme.text_primary)
                                                    .child("Plume Office"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .text_color(theme.text_secondary)
                                                    .child("Windows 原生高性能办公套件 · 零广告 · 纯本地运行"),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .id("home-hero-open-btn")
                                    .h(px(34.0))
                                    .px(px(14.0))
                                    .rounded(px(7.0))
                                    .bg(if is_dark {
                                        rgb(0x1E6B7D)
                                    } else {
                                        theme.accent
                                    })
                                    .cursor_pointer()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui::white())
                                    .hover(move |s| {
                                        s.bg(if is_dark {
                                            rgb(0x278399)
                                        } else {
                                            theme.accent_hover
                                        })
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            w.prevent_default();
                                            this.open_file_action(w, cx);
                                        }),
                                    )
                                    .child(lucide_icon(LucideIcon::FolderOpen, 14.5, gpui::white()))
                                    .child("打开本地文件"),
                            ),
                    )
                    // 2. 宽敞三列核心操作卡片行（单行清晰副标题，零换行断裂）
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_stretch()
                            .gap(px(14.0))
                            .child(action_card(
                                "home-new-sheet",
                                LucideIcon::FileSpreadsheet,
                                sheet_fg,
                                sheet_bg,
                                "新建空白表格",
                                "电子表格 (.xlsx) · IronCalc 引擎",
                                sheet_fg,
                                |this, w, cx| this.create_new_sheet(false, w, cx),
                                cx,
                            ))
                            .child(action_card(
                                "home-new-doc",
                                LucideIcon::FileText,
                                doc_fg,
                                doc_bg,
                                "新建空白文档",
                                "文字处理 (.docx) · rdocx 无损引擎",
                                doc_fg,
                                |this, w, cx| this.create_new_doc(false, w, cx),
                                cx,
                            ))
                            .child(action_card(
                                "home-open-file",
                                LucideIcon::FolderOpen,
                                open_fg,
                                open_bg,
                                "打开本地文件",
                                "支持 .xlsx / .xls / .ods / .docx",
                                open_fg,
                                |this, w, cx| this.open_file_action(w, cx),
                                cx,
                            )),
                    )
                    // 2b. 按需示例模板紧凑横条
                    .child(sample_strip)
                    // 3. 最近使用文档卡片
                    .child(
                        div()
                            .w_full()
                            .rounded(px(10.0))
                            .bg(theme.surface_white)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .h(px(42.0))
                                    .px(px(14.0))
                                    .border_b_1()
                                    .border_color(theme.border_subtle)
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(12.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .text_size(px(13.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.text_primary)
                                                    .child(lucide_icon(
                                                        LucideIcon::Clock,
                                                        14.5,
                                                        theme.accent,
                                                    ))
                                                    .child("最近打开"),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .child(filter_pill(
                                                        "recent-flt-all",
                                                        "全部",
                                                        RecentFilter::All,
                                                        cx,
                                                    ))
                                                    .child(filter_pill(
                                                        "recent-flt-sheet",
                                                        "表格",
                                                        RecentFilter::Sheet,
                                                        cx,
                                                    ))
                                                    .child(filter_pill(
                                                        "recent-flt-doc",
                                                        "文字",
                                                        RecentFilter::Doc,
                                                        cx,
                                                    )),
                                            ),
                                    )
                                    .when(!self.recent_files.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .id("home-recent-clear-all")
                                                .h(px(24.0))
                                                .px(px(8.0))
                                                .rounded(px(4.0))
                                                .flex()
                                                .items_center()
                                                .cursor_pointer()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .hover(move |s| {
                                                    if is_dark {
                                                        s.bg(rgba(0xEF444428))
                                                            .text_color(rgb(0xFCA5A5))
                                                    } else {
                                                        s.bg(rgb(0xFDECEA))
                                                            .text_color(rgb(0xC62828))
                                                    }
                                                })
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, w, cx| {
                                                        w.prevent_default();
                                                        this.recent_files.clear();
                                                        save_recent_files(&this.recent_files);
                                                        this.status_hint =
                                                            "已清空最近打开记录".to_string();
                                                        cx.notify();
                                                    }),
                                                )
                                                .child("清空记录"),
                                        )
                                    }),
                            )
                            .child(recent_list),
                    )
                    // 4. 底部常用快捷键提示条
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(16.0))
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child("Ctrl+N 新建表格")
                            .child("·")
                            .child("Ctrl+Shift+N 新建文档")
                            .child("·")
                            .child("Ctrl+O 打开文件")
                            .child("·")
                            .child("Ctrl+S 保存")
                            .child("·")
                            .child("Ctrl+Z 撤销")
                            .child("·")
                            .child("Ctrl+F 查找替换"),
                    ),
            )
            .into_any_element()
    }
}

