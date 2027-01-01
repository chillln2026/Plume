//! 区域 2（文字模式）：文字处理多页签功能区（中文字号、字体颜色、段落缩进行距、样式缩略卡、表格插入与查找替换）。

use gpui::{AnyElement, Context, FontWeight, MouseButton, div, prelude::*, px, rgb};
use plume_core::{ColorRgb, format_font_size_label};
use plume_doc::{PageMargins, ParagraphStyleKind, TextAlignKind};

use crate::icons::LucideIcon;
use crate::theme::OfficeTheme;

use super::{DocumentTab, PlumeWorkspace, RibbonTab};

impl PlumeWorkspace {
    /// 文字处理模式 Ribbon 工具栏（覆盖开始 / 插入 / 页面布局 / 视图多页签、中文字号、缩进行距、表格插入与查找替换）。
    pub(super) fn render_doc_ribbon(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> AnyElement {
        let (active_para_view, show_ruler, margins, active_table) = match self.current_tab() {
            Some(DocumentTab::Doc(d)) => (
                d.state.paragraph_view(d.active_paragraph),
                d.show_ruler,
                d.page_margins,
                d.active_table,
            ),
            _ => return div().into_any_element(),
        };

        let cur_style = active_para_view
            .as_ref()
            .map(|p| p.style)
            .unwrap_or(ParagraphStyleKind::Normal);
        let cur_align = active_para_view
            .as_ref()
            .map(|p| p.alignment)
            .unwrap_or(TextAlignKind::Left);
        let cur_font = active_para_view
            .as_ref()
            .map(|p| p.font_family.as_str())
            .unwrap_or("SimSun");
        let cur_size = active_para_view
            .as_ref()
            .map(|p| p.font_size_tenth_pt)
            .unwrap_or(105);
        let cur_bold = active_para_view.as_ref().is_some_and(|p| p.bold);
        let cur_italic = active_para_view.as_ref().is_some_and(|p| p.italic);
        let cur_underline = active_para_view.as_ref().is_some_and(|p| p.underline);
        let cur_color = active_para_view.as_ref().and_then(|p| p.text_color);
        let cur_line_sp = active_para_view
            .as_ref()
            .map(|p| p.line_spacing_multiple)
            .unwrap_or(1.5);
        let has_first_indent = active_para_view
            .as_ref()
            .is_some_and(|p| p.first_line_indent_pt > 0.5);
        let has_page_break = active_para_view
            .as_ref()
            .is_some_and(|p| p.page_break_before);

        match self.ribbon_tab {
            RibbonTab::Insert => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "嵌入式表格",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "doc-ins-tbl-3x3",
                            LucideIcon::Table,
                            "表格 3×3",
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    let idx = d.insert_table_after_active(3, 3);
                                    this.status_hint =
                                        format!("已插入 3×3 表格 #{}（点击单元格可直接编辑）", idx + 1);
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "doc-ins-tbl-4x4",
                            LucideIcon::Table2,
                            "表格 4×4",
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    let idx = d.insert_table_after_active(4, 4);
                                    this.status_hint =
                                        format!("已插入 4×4 表格 #{}（点击单元格可直接编辑）", idx + 1);
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(Self::ribbon_small_btn(
                                    "doc-ins-tbl-row",
                                    "活动表 +行",
                                    active_table.is_some(),
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            let target = d.active_table.unwrap_or(0);
                                            if d.state.table_count() > target {
                                                let _ = d.add_row_to_table(target);
                                                this.status_hint =
                                                    format!("已为表格 #{} 追加新行", target + 1);
                                            }
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-ins-tbl-col",
                                    "活动表 +列",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            let target = d.active_table.unwrap_or(0);
                                            if d.state.table_count() > target {
                                                let _ = d.add_col_to_table(target);
                                                this.status_hint =
                                                    format!("已为表格 #{} 追加新列", target + 1);
                                            }
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "分页与段落",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "doc-ins-pagebreak",
                            LucideIcon::SeparatorHorizontal,
                            if has_page_break { "取消分页" } else { "分页符" },
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    let on = d.toggle_active_page_break();
                                    this.status_hint = if on {
                                        "已在当前段前插入强制分页符".to_string()
                                    } else {
                                        "已取消当前段前分页符".to_string()
                                    };
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(Self::ribbon_small_btn(
                                    "doc-ins-para",
                                    "+ 插入段落",
                                    false,
                                    theme,
                                    |this, w, cx| {
                                        let next_idx =
                                            if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                                d.add_paragraph_after_active("");
                                                Some(d.active_paragraph)
                                            } else {
                                                None
                                            };
                                        if let Some(idx) = next_idx {
                                            this.begin_doc_paragraph_edit(idx, w, cx);
                                        }
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-del-para-ins",
                                    "删除当前段",
                                    false,
                                    theme,
                                    |this, w, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut()
                                            && d.delete_active_paragraph().unwrap_or(false)
                                        {
                                            this.status_hint = "已删除当前段落（Ctrl+Z 可恢复）".to_string();
                                        }
                                        this.sync_doc_editor_from_active_doc(None, Some(w), cx);
                                        this.focus_doc_editor(w, cx);
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                ))
                .into_any_element(),

            RibbonTab::PageLayout => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "页边距（A4）",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(Self::ribbon_small_btn(
                            "doc-margin-normal",
                            "常规边距",
                            margins.label == PageMargins::NORMAL.label,
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    d.page_margins = PageMargins::NORMAL;
                                    this.status_hint = "已切换为常规 A4 页边距".to_string();
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_small_btn(
                            "doc-margin-narrow",
                            "窄边距",
                            margins.label == PageMargins::NARROW.label,
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    d.page_margins = PageMargins::NARROW;
                                    this.status_hint = "已切换为窄页边距（增大正文版心）".to_string();
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_small_btn(
                            "doc-margin-wide",
                            "宽边距",
                            margins.label == PageMargins::WIDE.label,
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    d.page_margins = PageMargins::WIDE;
                                    this.status_hint = "已切换为宽页边距（适合阅读与公文）".to_string();
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "缩进与行距",
                    theme,
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(3.0))
                                .child(Self::ribbon_small_btn(
                                    "doc-pl-first-ind",
                                    "首行缩进 2 字",
                                    has_first_indent,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            let on = d.toggle_active_first_line_indent();
                                            this.status_hint = if on {
                                                "已开启首行缩进 2 字符".to_string()
                                            } else {
                                                "已取消首行缩进".to_string()
                                            };
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-pl-ind-inc",
                                    "缩进+",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            d.adjust_active_left_indent(true);
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-pl-ind-dec",
                                    "缩进-",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            d.adjust_active_left_indent(false);
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(3.0))
                                .child(Self::ribbon_small_btn(
                                    "doc-pl-ls-1",
                                    "单倍行距",
                                    (cur_line_sp - 1.0).abs() < 0.1,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            d.set_active_line_spacing(1.0);
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-pl-ls-15",
                                    "1.5 倍行距",
                                    (cur_line_sp - 1.5).abs() < 0.1,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            d.set_active_line_spacing(1.5);
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-pl-ls-2",
                                    "2.0 倍行距",
                                    (cur_line_sp - 2.0).abs() < 0.1,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            d.set_active_line_spacing(2.0);
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                ))
                .into_any_element(),

            RibbonTab::View => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "页面视图选项",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_icon_btn(
                            "doc-view-ruler",
                            LucideIcon::Ruler,
                            "水平标尺",
                            show_ruler,
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    d.show_ruler = !d.show_ruler;
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_small_btn(
                            "doc-view-zoom-100",
                            "100% 缩放",
                            false,
                            theme,
                            |this, _, cx| {
                                if let Some(tab) = this.current_tab_mut() { tab.set_zoom(1.0); }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_icon_btn(
                            "doc-view-expand-pages",
                            LucideIcon::Maximize2,
                            "展开全部懒分页",
                            false,
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    d.expand_all_pages();
                                    this.status_hint = "已展开全部 A4 页面".to_string();
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .into_any_element(),

            _ => {
                // 默认渲染经典 WPS 高信息密度“开始”文字排版功能区
                let style_card = |id: &'static str,
                                  kind: ParagraphStyleKind,
                                  sample_sz: f32,
                                  sample_bold: bool,
                                  cx: &mut Context<Self>| {
                    let selected = cur_style == kind;
                    div()
                        .id(id)
                        .w(px(58.0))
                        .h(px(48.0))
                        .rounded(px(4.0))
                        .bg(if selected {
                            theme.accent_tint
                        } else {
                            theme.surface_white
                        })
                        .border_1()
                        .border_color(if selected {
                            theme.accent
                        } else {
                            theme.border_subtle
                        })
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(2.0))
                        .cursor_pointer()
                        .hover(move |s| s.border_color(theme.accent))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, w, cx| {
                                this.apply_doc_format_to_selection(
                                    |st, p| st.set_paragraph_style(p, kind),
                                    w,
                                    cx,
                                );
                                this.status_hint =
                                    format!("已应用样式: {}", kind.display_name());
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .text_size(px(sample_sz))
                                .when(sample_bold, |d| d.font_weight(FontWeight::BOLD))
                                .text_color(if selected {
                                    theme.accent
                                } else {
                                    theme.text_primary
                                })
                                .child("AaBb"),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme.text_secondary)
                                .child(kind.display_name()),
                        )
                };

                let color_dot = |id: &'static str,
                                 swatch: u32,
                                 target: Option<ColorRgb>,
                                 cx: &mut Context<Self>| {
                    let selected = cur_color == target;
                    div()
                        .id(id)
                        .w(px(18.0))
                        .h(px(18.0))
                        .rounded(px(3.0))
                        .bg(rgb(swatch))
                        .border_1()
                        .border_color(if selected {
                            theme.accent
                        } else {
                            rgb(0xCBD5E1)
                        })
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, w, cx| {
                                this.apply_doc_format_to_selection(
                                    |st, p| st.set_paragraph_text_color(p, target),
                                    w,
                                    cx,
                                );
                            }),
                        )
                };

                div()
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .gap(px(2.0))
                    // 1. 剪贴板与格式清理（现代 WPS 布局：粘贴 / 复制 / 剪切 / 清除格式）
                    .child(Self::ribbon_group(
                        "剪贴板",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(3.0))
                            .child(Self::ribbon_tall_btn(
                                "doc-paste",
                                LucideIcon::ClipboardPaste,
                                "粘贴",
                                theme,
                                |this, w, cx| this.paste_action(w, cx),
                                cx,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .gap(px(2.0))
                                            .child(Self::ribbon_icon_btn(
                                                "doc-copy",
                                                LucideIcon::Copy,
                                                "复制",
                                                false,
                                                theme,
                                                |this, _, cx| this.copy_action(cx),
                                                cx,
                                            ))
                                            .child(Self::ribbon_icon_btn(
                                                "doc-cut",
                                                LucideIcon::Scissors,
                                                "剪切",
                                                false,
                                                theme,
                                                |this, w, cx| this.cut_action(w, cx),
                                                cx,
                                            )),
                                    )
                                    .child(Self::ribbon_icon_btn(
                                        "doc-clear-fmt",
                                        LucideIcon::Eraser,
                                        "清除格式",
                                        false,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.clear_paragraph_format(p),
                                                w,
                                                cx,
                                            );
                                            this.status_hint = "已恢复默认正文格式（Ctrl+Z 可撤销）".to_string();
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
                    // 2. 字体、中文字号与文字颜色
                    .child(Self::ribbon_group(
                        "字体与中文字号",
                        theme,
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(2.0))
                                    .child(Self::ribbon_small_btn(
                                        "doc-fn-song",
                                        "宋体",
                                        cur_font.eq_ignore_ascii_case("SimSun")
                                            || cur_font == "宋体",
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.set_paragraph_font_family(p, "SimSun"),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-fn-yahei",
                                        "雅黑",
                                        cur_font.contains("YaHei"),
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| {
                                                    st.set_paragraph_font_family(
                                                        p,
                                                        "Microsoft YaHei",
                                                    );
                                                },
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-fn-hei",
                                        "黑体",
                                        cur_font.eq_ignore_ascii_case("SimHei"),
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.set_paragraph_font_family(p, "SimHei"),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-fn-kai",
                                        "楷体",
                                        cur_font.eq_ignore_ascii_case("KaiTi"),
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.set_paragraph_font_family(p, "KaiTi"),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-sz-wuhao",
                                        "五号",
                                        cur_size == 105,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.set_paragraph_font_size(p, 105),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-sz-xiaosi",
                                        "小四",
                                        cur_size == 120,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.set_paragraph_font_size(p, 120),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-sz-sihao",
                                        "四号",
                                        cur_size == 140,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.set_paragraph_font_size(p, 140),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-sz-sanhao",
                                        "三号",
                                        cur_size == 160,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.set_paragraph_font_size(p, 160),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-sz-erhao",
                                        "二号",
                                        cur_size == 220,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.set_paragraph_font_size(p, 220),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(3.0))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-bold",
                                        LucideIcon::Bold,
                                        "",
                                        cur_bold,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.toggle_paragraph_bold(p),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-italic",
                                        LucideIcon::Italic,
                                        "",
                                        cur_italic,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.toggle_paragraph_italic(p),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-underline",
                                        LucideIcon::Underline,
                                        "",
                                        cur_underline,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.toggle_paragraph_underline(p),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(div().w(px(4.0)))
                                    .child(color_dot("doc-col-black", 0x1F2329, None, cx))
                                    .child(color_dot(
                                        "doc-col-blue",
                                        0x2B579A,
                                        Some(ColorRgb::from_u32_rgb(0x2B579A)),
                                        cx,
                                    ))
                                    .child(color_dot(
                                        "doc-col-red",
                                        0xC62828,
                                        Some(ColorRgb::from_u32_rgb(0xC62828)),
                                        cx,
                                    ))
                                    .child(color_dot(
                                        "doc-col-green",
                                        0x1D6F42,
                                        Some(ColorRgb::from_u32_rgb(0x1D6F42)),
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .pl_1()
                                            .text_size(px(10.5))
                                            .text_color(theme.text_muted)
                                            .child(format_font_size_label(cur_size, true)),
                                    ),
                            )
                            .into_any_element(),
                    ))
                    // 3. 段落对齐、行距与缩进
                    .child(Self::ribbon_group(
                        "段落与行距",
                        theme,
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(2.0))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-al-left",
                                        LucideIcon::AlignLeft,
                                        "",
                                        cur_align == TextAlignKind::Left,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| {
                                                    st.set_paragraph_alignment(
                                                        p,
                                                        TextAlignKind::Left,
                                                    );
                                                },
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-al-center",
                                        LucideIcon::AlignCenter,
                                        "",
                                        cur_align == TextAlignKind::Center,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| {
                                                    st.set_paragraph_alignment(
                                                        p,
                                                        TextAlignKind::Center,
                                                    );
                                                },
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-al-right",
                                        LucideIcon::AlignRight,
                                        "",
                                        cur_align == TextAlignKind::Right,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| {
                                                    st.set_paragraph_alignment(
                                                        p,
                                                        TextAlignKind::Right,
                                                    );
                                                },
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-al-justify",
                                        LucideIcon::AlignJustify,
                                        "",
                                        cur_align == TextAlignKind::Justify,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| {
                                                    st.set_paragraph_alignment(
                                                        p,
                                                        TextAlignKind::Justify,
                                                    );
                                                },
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-first-ind",
                                        LucideIcon::Pilcrow,
                                        "首行缩进",
                                        has_first_indent,
                                        theme,
                                        move |this, w, cx| {
                                            let next_val = if has_first_indent { 0.0 } else { 21.0 };
                                            this.apply_doc_format_to_selection(
                                                |st, p| {
                                                    st.set_paragraph_first_line_indent(p, next_val);
                                                },
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(2.0))
                                    .child(Self::ribbon_small_btn(
                                        "doc-ls-1",
                                        "1.0x",
                                        (cur_line_sp - 1.0).abs() < 0.1,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.set_paragraph_line_spacing(p, 1.0),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-ls-15",
                                        "1.5x",
                                        (cur_line_sp - 1.5).abs() < 0.1,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.set_paragraph_line_spacing(p, 1.5),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-ls-2",
                                        "2.0x",
                                        (cur_line_sp - 2.0).abs() < 0.1,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.set_paragraph_line_spacing(p, 2.0),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-ind-inc",
                                        LucideIcon::IndentIncrease,
                                        "",
                                        false,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.adjust_paragraph_left_indent(p, 18.0),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-ind-dec",
                                        LucideIcon::IndentDecrease,
                                        "",
                                        false,
                                        theme,
                                        |this, w, cx| {
                                            this.apply_doc_format_to_selection(
                                                |st, p| st.adjust_paragraph_left_indent(p, -18.0),
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-ruler-toggle",
                                        LucideIcon::Ruler,
                                        "标尺",
                                        show_ruler,
                                        theme,
                                        |this, _, cx| {
                                            if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                                d.show_ruler = !d.show_ruler;
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
                    // 4. 样式缩略卡
                    .child(Self::ribbon_group(
                        "样式",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(4.0))
                            .child(style_card(
                                "doc-style-normal",
                                ParagraphStyleKind::Normal,
                                12.0,
                                false,
                                cx,
                            ))
                            .child(style_card(
                                "doc-style-h1",
                                ParagraphStyleKind::Heading1,
                                15.0,
                                true,
                                cx,
                            ))
                            .child(style_card(
                                "doc-style-h2",
                                ParagraphStyleKind::Heading2,
                                13.5,
                                true,
                                cx,
                            ))
                            .child(style_card(
                                "doc-style-h3",
                                ParagraphStyleKind::Heading3,
                                12.0,
                                true,
                                cx,
                            ))
                            .into_any_element(),
                    ))
                    // 5. 查找替换与快捷插入
                    .child(Self::ribbon_group(
                        "工具与插入",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(3.0))
                            .child(Self::ribbon_tall_btn(
                                "doc-open-find",
                                LucideIcon::Search,
                                "查找替换",
                                theme,
                                |this, w, cx| this.open_doc_find_bar(false, w, cx),
                                cx,
                            ))
                            .child(Self::ribbon_tall_btn(
                                "doc-quick-table",
                                LucideIcon::Table,
                                "插表格",
                                theme,
                                |this, _, cx| {
                                    if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                        let idx = d.insert_table_after_active(3, 3);
                                        this.status_hint =
                                            format!("已插入 3×3 表格 #{}", idx + 1);
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_tall_btn(
                                "doc-quick-pb",
                                LucideIcon::SeparatorHorizontal,
                                if has_page_break { "取消分页" } else { "分页符" },
                                theme,
                                |this, w, cx| {
                                    if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                        let on = d.toggle_active_page_break();
                                        this.status_hint = if on {
                                            "已在当前段前插入强制分页符（Ctrl+Z 可撤销）".to_string()
                                        } else {
                                            "已取消当前段前分页符".to_string()
                                        };
                                    }
                                    this.focus_doc_editor(w, cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .into_any_element(),
                    ))
                    .into_any_element()
            }
        }
    }
}
