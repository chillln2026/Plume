//! 区域 6：右侧 32px 垂直图标轨与可折叠 260px 任务窗格（新建 / 样式 / 选区大纲 / 文档属性 / WAL 备份）。

use gpui::{
    AnyElement, Context, ElementId, FontWeight, MouseButton, SharedString, Window, div, prelude::*,
    px,
};
use plume_core::{CHINESE_FONT_SIZES, ColorRgb, HorizontalAlign, WalRecord};
use plume_doc::{BodyBlockView, ParagraphStyleKind};

use crate::icons::{LucideIcon, lucide_icon};
use crate::native_dialog::current_process_memory_mb;
use crate::theme::OfficeTheme;

use super::ribbon_popups::render_popup_scrollbar_indicator;
use super::{DocumentTab, PlumeWorkspace, TaskPaneKind};

impl PlumeWorkspace {
    pub(super) fn render_right_dock(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rail = div()
            .flex_shrink_0()
            .w(px(32.0))
            .h_full()
            .bg(theme.header_bg)
            .border_l_1()
            .border_color(theme.border_subtle)
            .py_2()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.0));

        for &(kind, icon, name) in TaskPaneKind::all() {
            let active = self.task_pane == Some(kind);
            rail = rail.child(
                div()
                    .id(("rail-btn", kind as usize))
                    .relative()
                    .w(px(28.0))
                    .h(px(38.0))
                    .rounded(px(4.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(2.0))
                    .cursor_pointer()
                    .when(active, |d| {
                        d.bg(theme.accent_tint)
                            .text_color(theme.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(
                                div()
                                    .absolute()
                                    .left(px(0.0))
                                    .top(px(6.0))
                                    .bottom(px(6.0))
                                    .w(px(2.5))
                                    .rounded_r(px(2.0))
                                    .bg(theme.accent),
                            )
                    })
                    .when(!active, |d| {
                        d.text_color(theme.text_secondary)
                            .hover(move |s| s.bg(theme.hover_bg))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.task_pane = if this.task_pane == Some(kind) {
                                None
                            } else {
                                Some(kind)
                            };
                            cx.notify();
                        }),
                    )
                    .child(lucide_icon(
                        icon,
                        14.0,
                        if active {
                            theme.accent
                        } else {
                            theme.text_secondary
                        },
                    ))
                    .child(div().text_size(px(8.5)).child(name)),
            );
        }

        let mut dock = div().flex_shrink_0().h_full().flex().flex_row();
        if let Some(kind) = self.task_pane {
            dock = dock.child(self.render_task_pane_content(kind, theme, cx));
        }
        dock.child(rail)
    }

    pub(super) fn render_task_pane_content(
        &self,
        kind: TaskPaneKind,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let heading = match kind {
            TaskPaneKind::NewDoc => "新建与模板",
            TaskPaneKind::Styles => "快捷样式库",
            TaskPaneKind::Selection => "选区与文档大纲",
            TaskPaneKind::Properties => "文档属性与引擎",
            TaskPaneKind::Backup => "本地 WAL 自动备份",
        };

        let body: AnyElement = match kind {
            TaskPaneKind::NewDoc => div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(self.pane_action_card(
                    "pane-new-sheet",
                    "新建空白电子表格 (.xlsx)",
                    "基于 IronCalc 稀疏引擎",
                    theme,
                    |this, w, cx| this.create_new_sheet(false, w, cx),
                    cx,
                ))
                .child(self.pane_action_card(
                    "pane-new-sample-sheet",
                    "新建销售汇总示例表",
                    "包含 SUM / AVERAGE / IF 公式",
                    theme,
                    |this, w, cx| this.create_new_sheet(true, w, cx),
                    cx,
                ))
                .child(self.pane_action_card(
                    "pane-new-doc",
                    "新建空白文字文档 (.docx)",
                    "基于 rdocx 无损透传引擎",
                    theme,
                    |this, w, cx| this.create_new_doc(false, w, cx),
                    cx,
                ))
                .child(self.pane_action_card(
                    "pane-open-local",
                    "打开本地 Office 文件...",
                    "支持 .xlsx / .xls / .ods / .docx",
                    theme,
                    |this, w, cx| this.open_file_action(w, cx),
                    cx,
                ))
                .into_any_element(),

            TaskPaneKind::Styles => match self.current_tab() {
                None => div().into_any_element(),
                Some(DocumentTab::Sheet(_)) => div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(self.pane_action_card(
                        "pane-st-header",
                        "表头强调（绿底加粗居中）",
                        "适用于财务/汇总表首行",
                        theme,
                        |this, _, cx| {
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                let _ = s.modify_selection_style("应用表头样式", |st| {
                                    st.bold = true;
                                    st.fill_color = Some(ColorRgb::from_u32_rgb(0xE8F3EC));
                                    st.h_align = HorizontalAlign::Center;
                                });
                            }
                            cx.notify();
                        },
                        cx,
                    ))
                    .child(self.pane_action_card(
                        "pane-st-warn",
                        "警示标注（淡红底红字）",
                        "突出异常数据或超标项",
                        theme,
                        |this, _, cx| {
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                let _ = s.modify_selection_style("应用警示样式", |st| {
                                    st.bold = true;
                                    st.fill_color = Some(ColorRgb::from_u32_rgb(0xFDECEA));
                                    st.text_color = Some(ColorRgb::from_u32_rgb(0xC62828));
                                });
                            }
                            cx.notify();
                        },
                        cx,
                    ))
                    .child(self.pane_action_card(
                        "pane-st-reset",
                        "还原默认宋体 11pt",
                        "清除填充色与自定义格式",
                        theme,
                        |this, _, cx| {
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                let _ = s.modify_selection_style("还原默认样式", |st| {
                                    *st = plume_core::CellStyle::default();
                                });
                            }
                            cx.notify();
                        },
                        cx,
                    ))
                    .into_any_element(),
                Some(DocumentTab::Doc(d)) => {
                    let cur_para = d.paragraphs_view().into_iter().nth(d.active_paragraph);
                    let cur_style = cur_para
                        .as_ref()
                        .map(|p| p.style)
                        .unwrap_or(ParagraphStyleKind::Normal);
                    let cur_sz = self.active_doc_font_at_selection(cx).font_size_tenth_pt;

                    let style_presets: &[(ParagraphStyleKind, &str, &str, f32, bool)] = &[
                        (ParagraphStyleKind::Normal, "正文", "宋体 · 五号 10.5pt", 12.0, false),
                        (ParagraphStyleKind::Heading1, "标题 1", "加粗居中 · 小二 18pt", 14.0, true),
                        (ParagraphStyleKind::Heading2, "标题 2", "主题色加粗 · 四号 14pt", 13.0, true),
                        (ParagraphStyleKind::Heading3, "标题 3", "加粗 · 小四 12pt", 12.0, true),
                    ];

                    let mut preset_card = div()
                        .w_full()
                        .p(px(8.0))
                        .rounded(px(6.0))
                        .bg(theme.ribbon_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.accent)
                                .child("段落标题样式"),
                        );

                    for &(kind, title, desc, preview_px, bold) in style_presets {
                        let active = cur_style == kind;
                        preset_card = preset_card.child(
                            div()
                                .id(("pane-doc-style", kind as usize))
                                .w_full()
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .border_1()
                                .border_color(if active {
                                    theme.accent
                                } else {
                                    theme.border_subtle
                                })
                                .bg(if active {
                                    theme.accent_tint
                                } else {
                                    theme.surface_white
                                })
                                .hover(move |s| s.border_color(theme.accent))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, w, cx| {
                                        this.apply_doc_format_to_selection(
                                            move |st, p| st.set_paragraph_style(p, kind),
                                            w,
                                            cx,
                                        );
                                        this.status_hint = format!("已套用样式：{title}");
                                    }),
                                )
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(preview_px))
                                        .when(bold, |el| el.font_weight(FontWeight::BOLD))
                                        .text_color(if active || kind == ParagraphStyleKind::Heading2 {
                                            theme.accent
                                        } else {
                                            theme.text_primary
                                        })
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(theme.text_muted)
                                        .child(desc),
                                ),
                        );
                    }

                    let mut sz_grid = div()
                        .w_full()
                        .p(px(8.0))
                        .rounded(px(6.0))
                        .bg(theme.ribbon_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.accent)
                                .child("中文标准字号"),
                        );

                    for pair in CHINESE_FONT_SIZES.chunks(2) {
                        let mut row = div().w_full().flex().flex_row().gap(px(5.0));
                        for &(label, sz) in pair {
                            let active = cur_sz == sz;
                            let pt_text = if sz % 10 == 0 {
                                format!("{}pt", sz / 10)
                            } else {
                                format!("{:.1}pt", sz as f32 / 10.0)
                            };
                            row = row.child(
                                div()
                                    .id(("pane-doc-sz", sz as usize))
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(28.0))
                                    .px(px(7.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(if active {
                                        theme.accent
                                    } else {
                                        theme.border_subtle
                                    })
                                    .bg(if active {
                                        theme.accent_tint
                                    } else {
                                        theme.surface_white
                                    })
                                    .hover(move |s| s.border_color(theme.accent))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, w, cx| {
                                            this.apply_doc_char_format_to_selection(
                                                "设置字号",
                                                move |f| f.font_size_tenth_pt = sz,
                                                w,
                                                cx,
                                            );
                                            this.status_hint = format!("已应用字号：{label}");
                                        }),
                                    )
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(if active {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(if active {
                                                theme.accent
                                            } else {
                                                theme.text_primary
                                            })
                                            .child(label),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(9.5))
                                            .text_color(theme.text_muted)
                                            .child(pt_text),
                                    ),
                            );
                        }
                        sz_grid = sz_grid.child(row);
                    }

                    let mut list_col = div()
                        .id("pane-doc-sizes-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.task_pane_scroll)
                        .pr(px(6.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(preset_card)
                        .child(sz_grid);
                    let _ = &mut list_col;

                    let mut wrap = div().relative().size_full().child(list_col);
                    if let Some(sb) =
                        render_popup_scrollbar_indicator(&self.task_pane_scroll, 460.0)
                    {
                        wrap = wrap.child(sb);
                    }
                    wrap.into_any_element()
                }
            },

            TaskPaneKind::Selection => match self.current_tab() {
                None => div().into_any_element(),
                Some(DocumentTab::Sheet(s)) => {
                    let stats = s.selection_stats();
                    let raw = s.active_formula_bar_text();
                    let fr = s.state.frozen_rows(s.active_sheet);
                    let fc = s.state.frozen_cols(s.active_sheet);
                    let merges = s.merged_regions().len();
                    let kv_row = |label: &'static str, value: String| {
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_right()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_primary)
                                    .child(value),
                            )
                    };
                    let section_card = |title: &'static str| {
                        div()
                            .w_full()
                            .p(px(10.0))
                            .rounded(px(6.0))
                            .bg(theme.ribbon_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.accent)
                                    .child(title),
                            )
                    };
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            section_card("当前选区")
                                .child(kv_row("活动单元格", s.active_cell.to_a1()))
                                .child(kv_row("选中区域", s.selection.to_a1()))
                                .child(kv_row(
                                    "内容/公式",
                                    if raw.is_empty() {
                                        "（空）".to_string()
                                    } else {
                                        raw
                                    },
                                )),
                        )
                        .child(
                            section_card("实时汇总统计")
                                .child(kv_row("非空计数", stats.count.to_string()))
                                .child(kv_row("数值计数", stats.numeric_count.to_string()))
                                .child(kv_row("求和", format_grouped_f64(stats.sum)))
                                .child(kv_row(
                                    "平均值",
                                    stats
                                        .average
                                        .map(format_grouped_f64)
                                        .unwrap_or_else(|| "-".to_string()),
                                )),
                        )
                        .child(
                            section_card("工作表状态")
                                .child(kv_row("冻结窗格", format!("{fr} 行 × {fc} 列")))
                                .child(kv_row("合并区域", format!("{merges} 处")))
                                .child(kv_row(
                                    "格式刷",
                                    if self.format_painter.is_some() {
                                        "已激活".to_string()
                                    } else {
                                        "未开启".to_string()
                                    },
                                )),
                        )
                        .into_any_element()
                }
                Some(DocumentTab::Doc(d)) => {
                    let mut col = div()
                        .id("pane-doc-outline-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.task_pane_scroll)
                        .pr(px(4.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0));
                    for block in d.body_blocks_view() {
                        match block {
                            BodyBlockView::Paragraph(p) => {
                                let p_idx = p.index;
                                let is_cur = p_idx == d.active_paragraph;
                                let (badge, indent_px) = match p.style {
                                    ParagraphStyleKind::Heading1 => ("H1", 0.0f32),
                                    ParagraphStyleKind::Heading2 => ("H2", 8.0),
                                    ParagraphStyleKind::Heading3 => ("H3", 14.0),
                                    ParagraphStyleKind::Normal => ("正文", 14.0),
                                };
                                let preview = if p.text.trim().is_empty() {
                                    "（空段落）".to_string()
                                } else {
                                    p.text.trim().to_string()
                                };
                                col = col.child(
                                    div()
                                        .id(("outline-p", p_idx))
                                        .w_full()
                                        .pl(px(6.0 + indent_px))
                                        .pr(px(6.0))
                                        .py(px(5.0))
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .when(is_cur, |el| {
                                            el.bg(theme.accent_tint)
                                                .border_1()
                                                .border_color(theme.accent)
                                        })
                                        .when(!is_cur, |el| {
                                            el.hover(move |s| s.bg(theme.hover_bg))
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, w, cx| {
                                                this.begin_doc_paragraph_edit(p_idx, w, cx);
                                            }),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(4.0))
                                                .py(px(1.0))
                                                .rounded(px(3.0))
                                                .bg(if is_cur || matches!(p.style, ParagraphStyleKind::Heading1 | ParagraphStyleKind::Heading2) {
                                                    theme.accent_tint
                                                } else {
                                                    theme.subtle_panel_bg
                                                })
                                                .text_size(px(9.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if is_cur || matches!(p.style, ParagraphStyleKind::Heading1 | ParagraphStyleKind::Heading2) {
                                                    theme.accent
                                                } else {
                                                    theme.text_muted
                                                })
                                                .child(badge),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(px(11.5))
                                                .font_weight(if is_cur || p.style != ParagraphStyleKind::Normal {
                                                    FontWeight::MEDIUM
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(if is_cur {
                                                    theme.accent
                                                } else {
                                                    theme.text_primary
                                                })
                                                .child(preview),
                                        ),
                                );
                            }
                            BodyBlockView::Table(t) => {
                                let t_idx = t.table_index;
                                let r = t.rows.len();
                                let c = t.rows.first().map(Vec::len).unwrap_or(0);
                                col = col.child(
                                    div()
                                        .id(("outline-t", t_idx))
                                        .w_full()
                                        .px(px(8.0))
                                        .py(px(5.0))
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .bg(theme.subtle_panel_bg)
                                        .border_1()
                                        .border_color(theme.border_subtle)
                                        .hover(move |s| s.bg(theme.accent_tint).border_color(theme.accent))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, w, cx| {
                                                this.begin_doc_table_cell_edit(t_idx, 0, 0, w, cx);
                                            }),
                                        )
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(lucide_icon(LucideIcon::Table, 12.0, theme.accent))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.accent)
                                                .child(format!("嵌入式表格 #{} ({r} 行 × {c} 列)", t_idx + 1)),
                                        ),
                                );
                            }
                            BodyBlockView::TextBox { text } => {
                                let preview = text.lines().next().unwrap_or("文本框").trim();
                                col = col.child(
                                    div()
                                        .w_full()
                                        .px(px(8.0))
                                        .py(px(5.0))
                                        .rounded(px(4.0))
                                        .bg(theme.subtle_panel_bg)
                                        .border_1()
                                        .border_color(theme.border_subtle)
                                        .text_size(px(11.0))
                                        .text_color(theme.text_secondary)
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(format!("文本框: {preview}")),
                                );
                            }
                            BodyBlockView::ContentControl { paragraphs } => {
                                let preview = paragraphs
                                    .first()
                                    .map(|p| p.text.trim())
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("内容控件 / 目录");
                                col = col.child(
                                    div()
                                        .w_full()
                                        .px(px(8.0))
                                        .py(px(5.0))
                                        .rounded(px(4.0))
                                        .bg(theme.subtle_panel_bg)
                                        .border_1()
                                        .border_color(theme.border_subtle)
                                        .text_size(px(11.0))
                                        .text_color(theme.text_secondary)
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(format!("目录/控件: {preview}")),
                                );
                            }
                        }
                    }
                    let mut wrap = div().relative().size_full().child(col);
                    if let Some(sb) =
                        render_popup_scrollbar_indicator(&self.task_pane_scroll, 460.0)
                    {
                        wrap = wrap.child(sb);
                    }
                    wrap.into_any_element()
                }
            },

            TaskPaneKind::Properties => {
                let path_str = self
                    .current_tab()
                    .and_then(DocumentTab::file_path)
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "尚未保存到磁盘".to_string());
                let title_str = self
                    .current_tab()
                    .map(|t| t.title().to_string())
                    .unwrap_or_else(|| "首页".to_string());
                let engine_str = match self.current_tab() {
                    Some(DocumentTab::Sheet(s)) => format!(
                        "IronCalc 0.10 稀疏公式引擎 · {} 个工作表",
                        s.sheets_meta().len()
                    ),
                    Some(DocumentTab::Doc(d)) => {
                        let st = d.stats();
                        format!(
                            "rdocx 0.19 无损文档引擎 · {} 段 / {} 表",
                            st.paragraph_count, st.table_count
                        )
                    }
                    None => "Plume Office 多标签工作台".to_string(),
                };
                let mem_str = current_process_memory_mb()
                    .map(|mb| format!("{mb:.1} MB（工作集常驻）"))
                    .unwrap_or_else(|| "实时采集就绪".to_string());
                let boot_str = if self.startup_ms > 0 {
                    format!("{} ms", self.startup_ms)
                } else {
                    "< 300 ms".to_string()
                };
                let prop_row = |label: &'static str, value: String| {
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(label),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_right()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_primary)
                                .child(value),
                        )
                };
                let prop_card = |title: &'static str| {
                    div()
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(6.0))
                        .bg(theme.ribbon_bg)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.accent)
                                .child(title),
                        )
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        prop_card("当前文档信息")
                            .child(prop_row("文件名", title_str))
                            .child(prop_row("存储路径", path_str))
                            .child(
                                div()
                                    .pt(px(2.0))
                                    .text_size(px(11.0))
                                    .text_color(theme.text_secondary)
                                    .child(engine_str),
                            ),
                    )
                    .child(
                        prop_card("性能与运行基建")
                            .child(prop_row("常驻内存", mem_str))
                            .child(prop_row("冷启动耗时", boot_str))
                            .child(prop_row("渲染后端", "GPUI 0.3 D3D11".to_string()))
                            .child(prop_row("字体引擎", "DirectWrite".to_string()))
                            .child(prop_row("矢量图标", "Lucide Icons".to_string()))
                            .child(prop_row("内存分配", "mimalloc".to_string())),
                    )
                    .into_any_element()
            }

            TaskPaneKind::Backup => {
                let wal_path = self
                    .wal
                    .as_ref()
                    .map(|w| w.path().display().to_string())
                    .unwrap_or_else(|| "未初始化".to_string());
                let recent_records: Vec<WalRecord> = self
                    .wal
                    .as_ref()
                    .and_then(|w| w.read_all().ok())
                    .unwrap_or_default();

                let mut timeline_rows = div()
                    .w_full()
                    .pr(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0));

                if recent_records.is_empty() {
                    timeline_rows = timeline_rows.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child("暂无未归档 WAL 变更日志（文档已处于干净检查点）"),
                    );
                } else {
                    for rec in recent_records.iter().rev().take(20) {
                        timeline_rows = timeline_rows.child(
                            div()
                                .px_2()
                                .py(px(4.0))
                                .rounded(px(4.0))
                                .bg(theme.ribbon_bg)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .text_size(px(10.5))
                                .text_color(theme.text_secondary)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(format!("#{} [{}] {}", rec.seq, rec.op, rec.doc_id)),
                        );
                    }
                }

                let mut timeline_wrap = div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("pane-wal-timeline")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.task_pane_scroll)
                            .child(timeline_rows),
                    );
                if let Some(sb) = render_popup_scrollbar_indicator(&self.task_pane_scroll, 180.0) {
                    timeline_wrap = timeline_wrap.child(sb);
                }

                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w_full()
                            .p(px(9.0))
                            .rounded(px(6.0))
                            .bg(theme.ribbon_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.accent)
                                            .child("实时 WAL 保护已开启"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme.text_muted)
                                            .child(format!("{} 条待归档", self.wal_entry_count)),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(10.0))
                                    .text_color(theme.text_muted)
                                    .child(wal_path),
                            ),
                    )
                    .child(self.pane_action_card(
                        "pane-wal-replay",
                        "重放本地 WAL 恢复记录",
                        "将未保存的 WAL 编辑回放到当前工作区",
                        theme,
                        |this, w, cx| this.replay_wal_recovery(w, cx),
                        cx,
                    ))
                    .child(self.pane_action_card(
                        "pane-save-checkpoint",
                        "立即保存并归档检查点",
                        "持久化文档并截断清空 WAL 日志",
                        theme,
                        |this, _, cx| this.save_action(false, cx),
                        cx,
                    ))
                    .child(self.pane_action_card(
                        "pane-wal-clear",
                        "清空历史备份日志",
                        "丢弃未归档的旧 WAL 缓存记录",
                        theme,
                        |this, _, cx| this.clear_wal_journal(cx),
                        cx,
                    ))
                    .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child("最近预写日志记录"),
                    )
                    .child(timeline_wrap)
                    .into_any_element()
            }
        };

        div()
            .flex_shrink_0()
            .w(px(260.0))
            .h_full()
            .bg(theme.surface_white)
            .border_l_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(34.0))
                    .px_3()
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(heading),
                    )
                    .child(
                        div()
                            .id("close-task-pane")
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.task_pane = None;
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::X, 13.0, theme.text_muted)),
                    ),
            )
            .child(div().flex_1().p_3().overflow_hidden().child(body))
    }

    pub(super) fn pane_action_card(
        &self,
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        theme: OfficeTheme,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let title: SharedString = title.into();
        let subtitle: SharedString = subtitle.into();
        div()
            .id(id)
            .w_full()
            .p_2()
            .rounded(px(5.0))
            .bg(theme.ribbon_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .cursor_pointer()
            .hover(move |s| s.bg(theme.accent_tint).border_color(theme.accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, w, cx| on_click(this, w, cx)),
            )
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_primary)
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme.text_muted)
                    .child(subtitle),
            )
    }
}

/// 将浮点数格式化为带千分位分隔符的两位小数文本（与状态栏统计口径一致）。
fn format_grouped_f64(value: f64) -> String {
    let neg = value < 0.0;
    let abs = format!("{:.2}", value.abs());
    let (int_part, frac_part) = abs.split_once('.').unwrap_or((&abs, "00"));
    let mut grouped = String::with_capacity(int_part.len() + int_part.len() / 3 + 4);
    if neg {
        grouped.push('-');
    }
    let bytes = int_part.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(b as char);
    }
    grouped.push('.');
    grouped.push_str(frac_part);
    grouped
}
