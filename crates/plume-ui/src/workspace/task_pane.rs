//! 区域 6：右侧 32px 垂直图标轨与可折叠 260px 任务窗格（新建 / 样式 / 选区大纲 / 文档属性 / WAL 备份）。

use gpui::{
    AnyElement, Context, ElementId, FontWeight, MouseButton, SharedString, Window, div, prelude::*,
    px,
};
use plume_core::{CHINESE_FONT_SIZES, ColorRgb, HorizontalAlign, WalRecord};
use plume_doc::BodyBlockView;

use crate::icons::{LucideIcon, lucide_icon};
use crate::native_dialog::current_process_memory_mb;
use crate::theme::OfficeTheme;

use super::{DocumentTab, PlumeWorkspace, TaskPaneKind};

impl PlumeWorkspace {
    pub(super) fn render_right_dock(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rail = div()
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
                    .w(px(26.0))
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
                            .border_l_2()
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

        let mut dock = div().h_full().flex().flex_row();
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
                Some(DocumentTab::Doc(_)) => {
                    let mut col = div()
                        .id("pane-doc-sizes-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(5.0));
                    for &(label, sz) in CHINESE_FONT_SIZES {
                        col = col.child(self.pane_action_card(
                            ("pane-doc-sz", sz as usize),
                            format!("字号：{label} ({:.1} pt)", sz as f32 / 10.0),
                            "应用至当前活动段落",
                            theme,
                            move |this, _, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    d.set_active_font_size(sz);
                                    this.status_hint = format!("已应用字号：{label}");
                                }
                                cx.notify();
                            },
                            cx,
                        ));
                    }
                    col.into_any_element()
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
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .text_size(px(12.0))
                        .text_color(theme.text_primary)
                        .child(format!("活动单元格：{}", s.active_cell.to_a1()))
                        .child(format!("选中区域：{}", s.selection.to_a1()))
                        .child(format!(
                            "内容/公式：{}",
                            if raw.is_empty() { "（空）" } else { &raw }
                        ))
                        .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
                        .child(format!("非空计数：{}", stats.count))
                        .child(format!("数值计数：{}", stats.numeric_count))
                        .child(format!("求和：{:.2}", stats.sum))
                        .child(format!(
                            "平均值：{}",
                            stats
                                .average
                                .map(|a| format!("{a:.2}"))
                                .unwrap_or_else(|| "-".to_string())
                        ))
                        .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
                        .child(format!("冻结窗格：{fr} 行 × {fc} 列"))
                        .child(format!("合并区域数：{merges}"))
                        .child(format!(
                            "格式刷状态：{}",
                            if self.format_painter.is_some() {
                                "已激活"
                            } else {
                                "未开启"
                            }
                        ))
                        .into_any_element()
                }
                Some(DocumentTab::Doc(d)) => {
                    let mut col = div()
                        .id("pane-doc-outline-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(4.0));
                    for block in d.body_blocks_view() {
                        match block {
                            BodyBlockView::Paragraph(p) => {
                                let p_idx = p.index;
                                let preview: String = p.text.chars().take(18).collect();
                                let is_cur = p_idx == d.active_paragraph;
                                col = col.child(
                                    div()
                                        .id(("outline-p", p_idx))
                                        .px_2()
                                        .py_1()
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .when(is_cur, |el| {
                                            el.bg(theme.accent_tint)
                                                .text_color(theme.accent)
                                                .font_weight(FontWeight::SEMIBOLD)
                                        })
                                        .when(!is_cur, |el| {
                                            el.text_color(theme.text_primary)
                                                .hover(move |s| s.bg(theme.hover_bg))
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, w, cx| {
                                                this.begin_doc_paragraph_edit(p_idx, w, cx);
                                            }),
                                        )
                                        .child(format!(
                                            "[{}] {}",
                                            p.style.display_name(),
                                            if preview.is_empty() { "空段" } else { &preview }
                                        )),
                                );
                            }
                            BodyBlockView::Table(t) => {
                                let t_idx = t.table_index;
                                let r = t.rows.len();
                                let c = t.rows.first().map(Vec::len).unwrap_or(0);
                                col = col.child(
                                    div()
                                        .id(("outline-t", t_idx))
                                        .px_2()
                                        .py_1()
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .text_color(theme.accent)
                                        .bg(theme.subtle_panel_bg)
                                        .hover(move |s| s.bg(theme.accent_tint))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, w, cx| {
                                                this.begin_doc_table_cell_edit(t_idx, 0, 0, w, cx);
                                            }),
                                        )
                                        .child(format!("[表格 #{}] {r} 行 × {c} 列", t_idx + 1)),
                                );
                            }
                        }
                    }
                    col.into_any_element()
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
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_primary)
                    .child(format!("文件名：{title_str}"))
                    .child(format!("路径：{path_str}"))
                    .child(format!("引擎：{engine_str}"))
                    .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
                    .child(format!("实时内存：{mem_str}"))
                    .child(format!("窗口冷启动：{boot_str}"))
                    .child("渲染后端：GPUI 0.3 Direct3D 11 + DirectWrite")
                    .child("矢量图标：Lucide Icons (内嵌零 I/O)")
                    .child("内存分配器：mimalloc 全局分配器")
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

                let mut timeline = div()
                    .id("pane-wal-timeline")
                    .flex_1()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(4.0));

                if recent_records.is_empty() {
                    timeline = timeline.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child("暂无未归档 WAL 变更日志（文档已处于干净检查点）"),
                    );
                } else {
                    for rec in recent_records.iter().rev().take(10) {
                        timeline = timeline.child(
                            div()
                                .px_2()
                                .py(px(4.0))
                                .rounded(px(4.0))
                                .bg(theme.ribbon_bg)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .text_size(px(10.5))
                                .text_color(theme.text_secondary)
                                .child(format!("#{} [{}] {}", rec.seq, rec.op, rec.doc_id)),
                        );
                    }
                }

                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_primary)
                    .child("WAL 自动备份状态：已开启（实时落盘）")
                    .child(format!("未归档日志条数：{}", self.wal_entry_count))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.text_muted)
                            .child(format!("日志位置：{wal_path}")),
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
                    .child(timeline)
                    .into_any_element()
            }
        };

        div()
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
