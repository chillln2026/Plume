//! 区域 2（文字模式）：文字处理多页签功能区（中文字号、字体颜色、段落缩进行距、样式缩略卡、表格插入与查找替换）。

use gpui::{AnyElement, Context, FontWeight, MouseButton, div, prelude::*, px};
use plume_core::format_font_size_label;
use plume_doc::{PageMargins, ParagraphStyleKind, TextAlignKind};

use crate::icons::LucideIcon;
use crate::theme::{AppearanceTheme, OfficeTheme};

use super::{DocumentTab, PlumeWorkspace, RibbonTab, TaskPaneKind, display_font_name_cn};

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

        let sel_font = self.active_doc_font_at_selection(cx);
        let cur_style = active_para_view
            .as_ref()
            .map(|p| p.style)
            .unwrap_or(ParagraphStyleKind::Normal);
        let cur_align = active_para_view
            .as_ref()
            .map(|p| p.alignment)
            .unwrap_or(TextAlignKind::Left);
        let cur_font = sel_font.east_asia_font.as_str();
        let cur_size = sel_font.font_size_tenth_pt;
        let cur_bold = sel_font.bold;
        let cur_italic = sel_font.italic;
        let cur_underline = sel_font.underline_kind != plume_doc::DocUnderlineKind::None;
        let cur_strike = sel_font.strikethrough || sel_font.double_strikethrough;
        let cur_highlight = sel_font.highlight_color != plume_doc::DocHighlightColor::None;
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
            RibbonTab::Insert => {
                let sel_img = self.selected_doc_image;
                div()
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .gap(px(4.0))
                    .child(Self::ribbon_group(
                        "插图",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(3.0))
                            .child(Self::ribbon_tall_btn(
                                "doc-ins-image",
                                LucideIcon::Image,
                                "插入图片",
                                theme,
                                |this, w, cx| this.insert_doc_image_action(w, cx),
                                cx,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-img-grow",
                                        LucideIcon::Plus,
                                        "放大图",
                                        sel_img.is_some(),
                                        theme,
                                        move |this, w, cx| {
                                            if let Some((p, i)) = this.selected_doc_image {
                                                this.handle_doc_canvas_action(
                                                    crate::doc_canvas::DocCanvasAction::ResizeImageScale(p, i, 1.15),
                                                    w,
                                                    cx,
                                                );
                                            } else {
                                                this.status_hint = "请先点击选中文档中的图片".to_string();
                                                cx.notify();
                                            }
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-img-shrink",
                                        LucideIcon::Minus,
                                        "缩小图",
                                        sel_img.is_some(),
                                        theme,
                                        move |this, w, cx| {
                                            if let Some((p, i)) = this.selected_doc_image {
                                                this.handle_doc_canvas_action(
                                                    crate::doc_canvas::DocCanvasAction::ResizeImageScale(p, i, 0.85),
                                                    w,
                                                    cx,
                                                );
                                            } else {
                                                this.status_hint = "请先点击选中文档中的图片".to_string();
                                                cx.notify();
                                            }
                                        },
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-img-replace",
                                        LucideIcon::RefreshCw,
                                        "替换图",
                                        sel_img.is_some(),
                                        theme,
                                        move |this, w, cx| {
                                            if let Some((p, i)) = this.selected_doc_image {
                                                this.replace_doc_image_action(p, i, w, cx);
                                            } else {
                                                this.status_hint = "请先点击选中文档中的图片".to_string();
                                                cx.notify();
                                            }
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-img-delete",
                                        LucideIcon::Trash2,
                                        "删除图",
                                        sel_img.is_some(),
                                        theme,
                                        move |this, w, cx| {
                                            if let Some((p, i)) = this.selected_doc_image {
                                                this.delete_doc_image_action(p, i, w, cx);
                                            } else {
                                                this.status_hint = "请先点击选中文档中的图片".to_string();
                                                cx.notify();
                                            }
                                        },
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
                    .child(Self::ribbon_group(
                    "嵌入式表格",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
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
                                .child(Self::ribbon_icon_btn(
                                    "doc-ins-tbl-row",
                                    LucideIcon::Plus,
                                    "表增行",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            let target = d.active_table.unwrap_or(0);
                                            if d.state.table_count() > target {
                                                let _ = d.add_row_to_table(target);
                                                this.status_hint =
                                                    format!("已为表格 #{} 追加新行", target + 1);
                                            } else {
                                                this.status_hint = "当前文档尚无表格".to_string();
                                            }
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_icon_btn(
                                    "doc-ins-tbl-col",
                                    LucideIcon::Columns3,
                                    "表增列",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            let target = d.active_table.unwrap_or(0);
                                            if d.state.table_count() > target {
                                                let _ = d.add_col_to_table(target);
                                                this.status_hint =
                                                    format!("已为表格 #{} 追加新列", target + 1);
                                            } else {
                                                this.status_hint = "当前文档尚无表格".to_string();
                                            }
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(Self::ribbon_icon_btn(
                                    "doc-ins-tbl-del-row",
                                    LucideIcon::Minus,
                                    "删末行",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        this.doc_editing_table_cell = None;
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            let target = d.active_table.unwrap_or(0);
                                            if d.state.table_count() > target {
                                                let _ = d.remove_last_row_from_table(target);
                                                this.status_hint =
                                                    format!("已删除表格 #{} 末行", target + 1);
                                            }
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_icon_btn(
                                    "doc-ins-tbl-del",
                                    LucideIcon::Trash2,
                                    "删活动表",
                                    active_table.is_some(),
                                    theme,
                                    |this, w, cx| {
                                        this.doc_editing_table_cell = None;
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut()
                                            && let Some(t_idx) = d.active_table
                                        {
                                            d.delete_table(t_idx);
                                            this.status_hint =
                                                format!("已删除嵌入式表格 #{}", t_idx + 1);
                                        }
                                        this.focus_doc_editor(w, cx);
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
                        .gap(px(3.0))
                        .child(Self::ribbon_tall_toggle_btn(
                            "doc-ins-pagebreak",
                            LucideIcon::SeparatorHorizontal,
                            if has_page_break { "取消分页" } else { "分页符" },
                            has_page_break,
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    let on = d.toggle_active_page_break();
                                    this.status_hint = if on {
                                        "已在当前段前插入强制分页符".to_string()
                                    } else {
                                        "已取消当前段前分页符".to_string()
                                    };
                                }
                                this.focus_doc_editor(w, cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(Self::ribbon_icon_btn(
                                    "doc-ins-para",
                                    LucideIcon::Plus,
                                    "新增段落",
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
                                .child(Self::ribbon_icon_btn(
                                    "doc-del-para-ins",
                                    LucideIcon::Trash2,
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
                .child(Self::ribbon_group(
                    "日期与符号",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(Self::ribbon_tall_btn(
                            "doc-ins-date",
                            LucideIcon::FileText,
                            "当前日期",
                            theme,
                            |this, w, cx| {
                                let stamp = current_local_date_cn();
                                this.insert_text_into_doc(&stamp, w, cx);
                                this.status_hint = format!("已插入当前日期：{stamp}");
                            },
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
                                        .child(Self::ribbon_small_btn(
                                            "doc-sym-dash",
                                            "—",
                                            false,
                                            theme,
                                            |this, w, cx| this.insert_text_into_doc("——", w, cx),
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "doc-sym-sec",
                                            "§",
                                            false,
                                            theme,
                                            |this, w, cx| this.insert_text_into_doc("§", w, cx),
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "doc-sym-chk",
                                            "✓",
                                            false,
                                            theme,
                                            |this, w, cx| this.insert_text_into_doc("✓", w, cx),
                                            cx,
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .gap(px(2.0))
                                        .child(Self::ribbon_small_btn(
                                            "doc-sym-star",
                                            "★",
                                            false,
                                            theme,
                                            |this, w, cx| this.insert_text_into_doc("★", w, cx),
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "doc-sym-copy",
                                            "©",
                                            false,
                                            theme,
                                            |this, w, cx| this.insert_text_into_doc("©", w, cx),
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "doc-sym-deg",
                                            "℃",
                                            false,
                                            theme,
                                            |this, w, cx| this.insert_text_into_doc("℃", w, cx),
                                            cx,
                                        )),
                                ),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "快捷结构",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(Self::ribbon_tall_btn(
                            "doc-ins-toc-quick",
                            LucideIcon::ListTree,
                            "插入目录",
                            theme,
                            |this, w, cx| this.insert_doc_toc_summary(w, cx),
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "doc-ins-signoff",
                            LucideIcon::Pencil,
                            "落款签名",
                            theme,
                            |this, w, cx| {
                                let stamp = current_local_date_cn();
                                this.insert_text_into_doc(
                                    &format!("\n落款单位：____________\n日期：{stamp}"),
                                    w,
                                    cx,
                                );
                                this.status_hint = "已插入公文落款签名模板".to_string();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .into_any_element()
            }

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
                        .child(Self::ribbon_tall_toggle_btn(
                            "doc-margin-normal",
                            LucideIcon::FileText,
                            "常规边距",
                            margins.label == PageMargins::NORMAL.label,
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    d.set_page_margins(PageMargins::NORMAL);
                                    this.status_hint = "已切换为常规 A4 页边距（上下 2.54cm / 左右 3.18cm）".to_string();
                                }
                                this.focus_doc_editor(w, cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_toggle_btn(
                            "doc-margin-narrow",
                            LucideIcon::Maximize2,
                            "窄边距",
                            margins.label == PageMargins::NARROW.label,
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    d.set_page_margins(PageMargins::NARROW);
                                    this.status_hint = "已切换为窄页边距（四边 1.27cm）".to_string();
                                }
                                this.focus_doc_editor(w, cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_toggle_btn(
                            "doc-margin-wide",
                            LucideIcon::LayoutPanelTop,
                            "宽边距",
                            margins.label == PageMargins::WIDE.label,
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    d.set_page_margins(PageMargins::WIDE);
                                    this.status_hint = "已切换为宽页边距（适合阅读与公文）".to_string();
                                }
                                this.focus_doc_editor(w, cx);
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
                                .child(Self::ribbon_icon_btn(
                                    "doc-pl-first-ind",
                                    LucideIcon::Pilcrow,
                                    "首行缩进 2 字",
                                    has_first_indent,
                                    theme,
                                    |this, w, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            let on = d.toggle_active_first_line_indent();
                                            this.status_hint = if on {
                                                "已开启首行缩进 2 字符".to_string()
                                            } else {
                                                "已取消首行缩进".to_string()
                                            };
                                        }
                                        this.focus_doc_editor(w, cx);
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_icon_btn(
                                    "doc-pl-ind-inc",
                                    LucideIcon::IndentIncrease,
                                    "增加缩进",
                                    false,
                                    theme,
                                    |this, w, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            d.adjust_active_left_indent(true);
                                        }
                                        this.focus_doc_editor(w, cx);
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_icon_btn(
                                    "doc-pl-ind-dec",
                                    LucideIcon::IndentDecrease,
                                    "减少缩进",
                                    false,
                                    theme,
                                    |this, w, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            d.adjust_active_left_indent(false);
                                        }
                                        this.focus_doc_editor(w, cx);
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
                                    "单倍行距 (1.0x)",
                                    (cur_line_sp - 1.0).abs() < 0.1,
                                    theme,
                                    |this, w, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            d.set_active_line_spacing(1.0);
                                        }
                                        this.focus_doc_editor(w, cx);
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-pl-ls-15",
                                    "1.5 倍行距",
                                    (cur_line_sp - 1.5).abs() < 0.1,
                                    theme,
                                    |this, w, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            d.set_active_line_spacing(1.5);
                                        }
                                        this.focus_doc_editor(w, cx);
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-pl-ls-2",
                                    "2.0 倍行距",
                                    (cur_line_sp - 2.0).abs() < 0.1,
                                    theme,
                                    |this, w, cx| {
                                        if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                            d.set_active_line_spacing(2.0);
                                        }
                                        this.focus_doc_editor(w, cx);
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "页面与分页",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(Self::ribbon_tall_toggle_btn(
                            "doc-pl-ruler",
                            LucideIcon::Ruler,
                            "水平标尺",
                            show_ruler,
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    d.show_ruler = !d.show_ruler;
                                }
                                this.focus_doc_editor(w, cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_toggle_btn(
                            "doc-pl-pb",
                            LucideIcon::SeparatorHorizontal,
                            if has_page_break { "取消分页" } else { "分页符" },
                            has_page_break,
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    let on = d.toggle_active_page_break();
                                    this.status_hint = if on {
                                        "已在当前段前插入强制分页符".to_string()
                                    } else {
                                        "已取消当前段前分页符".to_string()
                                    };
                                }
                                this.focus_doc_editor(w, cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "doc-pl-expand-all",
                            LucideIcon::Maximize2,
                            "展开全部页",
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    d.expand_all_pages();
                                    this.status_hint = "已展开全部 A4 页面".to_string();
                                }
                                this.focus_doc_editor(w, cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .into_any_element(),

            RibbonTab::FormulasOrRefs => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "目录与大纲",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(Self::ribbon_tall_btn(
                            "doc-ref-toc",
                            LucideIcon::ListTree,
                            "插入目录",
                            theme,
                            |this, w, cx| this.insert_doc_toc_summary(w, cx),
                            cx,
                        ))
                        .child(Self::ribbon_tall_toggle_btn(
                            "doc-ref-outline",
                            LucideIcon::LayoutPanelTop,
                            "文档大纲",
                            self.task_pane == Some(TaskPaneKind::Selection),
                            theme,
                            |this, _, cx| {
                                this.task_pane = if this.task_pane == Some(TaskPaneKind::Selection)
                                {
                                    None
                                } else {
                                    Some(TaskPaneKind::Selection)
                                };
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "标题导航",
                    theme,
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(Self::ribbon_icon_btn(
                            "doc-ref-prev-h",
                            LucideIcon::ArrowUp,
                            "上一标题",
                            false,
                            theme,
                            |this, w, cx| this.jump_doc_heading(-1, w, cx),
                            cx,
                        ))
                        .child(Self::ribbon_icon_btn(
                            "doc-ref-next-h",
                            LucideIcon::ArrowDown,
                            "下一标题",
                            false,
                            theme,
                            |this, w, cx| this.jump_doc_heading(1, w, cx),
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "章节层级",
                    theme,
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(3.0))
                                .child(Self::ribbon_small_btn(
                                    "doc-ref-h1",
                                    "设为标题 1",
                                    cur_style == ParagraphStyleKind::Heading1,
                                    theme,
                                    |this, w, cx| {
                                        this.apply_doc_format_to_selection(
                                            |st, p| {
                                                st.set_paragraph_style(
                                                    p,
                                                    ParagraphStyleKind::Heading1,
                                                );
                                            },
                                            w,
                                            cx,
                                        );
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-ref-h2",
                                    "设为标题 2",
                                    cur_style == ParagraphStyleKind::Heading2,
                                    theme,
                                    |this, w, cx| {
                                        this.apply_doc_format_to_selection(
                                            |st, p| {
                                                st.set_paragraph_style(
                                                    p,
                                                    ParagraphStyleKind::Heading2,
                                                );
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
                                .gap(px(3.0))
                                .child(Self::ribbon_small_btn(
                                    "doc-ref-h3",
                                    "设为标题 3",
                                    cur_style == ParagraphStyleKind::Heading3,
                                    theme,
                                    |this, w, cx| {
                                        this.apply_doc_format_to_selection(
                                            |st, p| {
                                                st.set_paragraph_style(
                                                    p,
                                                    ParagraphStyleKind::Heading3,
                                                );
                                            },
                                            w,
                                            cx,
                                        );
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-ref-normal",
                                    "还原正文",
                                    cur_style == ParagraphStyleKind::Normal,
                                    theme,
                                    |this, w, cx| {
                                        this.apply_doc_format_to_selection(
                                            |st, p| {
                                                st.set_paragraph_style(
                                                    p,
                                                    ParagraphStyleKind::Normal,
                                                );
                                            },
                                            w,
                                            cx,
                                        );
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "分节与分页",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(Self::ribbon_tall_toggle_btn(
                            "doc-ref-pb",
                            LucideIcon::SeparatorHorizontal,
                            if has_page_break { "取消分页" } else { "段前分页" },
                            has_page_break,
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    d.toggle_active_page_break();
                                }
                                this.focus_doc_editor(w, cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "doc-ref-find",
                            LucideIcon::Search,
                            "定位查找",
                            theme,
                            |this, w, cx| this.open_doc_find_bar(false, w, cx),
                            cx,
                        ))
                        .into_any_element(),
                ))
                .into_any_element(),

            RibbonTab::Review => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "校对与统计",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(Self::ribbon_tall_btn(
                            "doc-rev-wordcount",
                            LucideIcon::Info,
                            "字数统计",
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab() {
                                    let st = d.stats();
                                    this.status_hint = format!(
                                        "文档统计：共 {} 字 · {} 段 · {} 个嵌入式表格",
                                        st.word_count, st.paragraph_count, st.table_count
                                    );
                                }
                                this.task_pane = Some(TaskPaneKind::Properties);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "doc-rev-find",
                            LucideIcon::Search,
                            "查找替换",
                            theme,
                            |this, w, cx| this.open_doc_find_bar(false, w, cx),
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "中文简繁互转",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(Self::ribbon_tall_btn(
                            "doc-rev-t2s",
                            LucideIcon::FileCode2,
                            "繁转简",
                            theme,
                            |this, w, cx| this.convert_doc_trad_simp(false, w, cx),
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "doc-rev-s2t",
                            LucideIcon::FileCode2,
                            "简转繁",
                            theme,
                            |this, w, cx| this.convert_doc_trad_simp(true, w, cx),
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "格式清理与保护",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(Self::ribbon_tall_btn(
                            "doc-rev-clear-fmt",
                            LucideIcon::Eraser,
                            "清除格式",
                            theme,
                            |this, w, cx| this.clear_doc_format_action(w, cx),
                            cx,
                        ))
                        .child(Self::ribbon_tall_toggle_btn(
                            "doc-rev-backup",
                            LucideIcon::HardDrive,
                            "WAL 备份",
                            self.task_pane == Some(TaskPaneKind::Backup),
                            theme,
                            |this, _, cx| {
                                this.task_pane = if this.task_pane == Some(TaskPaneKind::Backup) {
                                    None
                                } else {
                                    Some(TaskPaneKind::Backup)
                                };
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .into_any_element(),

            RibbonTab::View => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "显示",
                    theme,
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(Self::ribbon_checkbox_btn(
                            "doc-view-ruler",
                            "水平标尺",
                            show_ruler,
                            84.0,
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                                    d.show_ruler = !d.show_ruler;
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_checkbox_btn(
                            "doc-view-task-pane",
                            "任务窗格",
                            self.task_pane.is_some(),
                            84.0,
                            theme,
                            |this, _, cx| {
                                this.task_pane = if this.task_pane.is_some() {
                                    None
                                } else {
                                    Some(TaskPaneKind::Styles)
                                };
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "全局外观",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(Self::ribbon_tall_toggle_btn(
                            "doc-theme-light",
                            LucideIcon::Sun,
                            "标准浅色",
                            self.appearance == AppearanceTheme::Light,
                            theme,
                            |this, _, cx| this.set_appearance_theme(AppearanceTheme::Light, cx),
                            cx,
                        ))
                        .child(Self::ribbon_tall_toggle_btn(
                            "doc-theme-eyecare",
                            LucideIcon::Eye,
                            "护眼模式",
                            self.appearance == AppearanceTheme::EyeCare,
                            theme,
                            |this, _, cx| this.set_appearance_theme(AppearanceTheme::EyeCare, cx),
                            cx,
                        ))
                        .child(Self::ribbon_tall_toggle_btn(
                            "doc-theme-dark",
                            LucideIcon::Moon,
                            "夜间模式",
                            self.appearance == AppearanceTheme::Dark,
                            theme,
                            |this, _, cx| this.set_appearance_theme(AppearanceTheme::Dark, cx),
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "缩放与分页",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(Self::ribbon_tall_btn(
                            "doc-view-zoom-100",
                            LucideIcon::Search,
                            "100%",
                            theme,
                            |this, _, cx| {
                                if let Some(tab) = this.current_tab_mut() { tab.set_zoom(1.0); }
                                this.status_hint = "显示比例已重置为 100%".to_string();
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(Self::ribbon_icon_btn(
                                    "doc-view-zoom-in",
                                    LucideIcon::Plus,
                                    "放大",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(tab) = this.current_tab_mut() {
                                            let z = tab.zoom();
                                            tab.set_zoom(z + 0.1);
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_icon_btn(
                                    "doc-view-zoom-out",
                                    LucideIcon::Minus,
                                    "缩小",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(tab) = this.current_tab_mut() {
                                            let z = tab.zoom();
                                            tab.set_zoom(z - 0.1);
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .child(Self::ribbon_tall_btn(
                            "doc-view-expand-pages",
                            LucideIcon::Maximize2,
                            "展开全部页",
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
                        .w(px(52.0))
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
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .gap(px(2.0))
                                            .child(Self::ribbon_icon_btn(
                                                "doc-fmt-painter",
                                                LucideIcon::Paintbrush,
                                                "格式刷",
                                                self.doc_format_painter.is_some(),
                                                theme,
                                                |this, w, cx| this.toggle_doc_format_painter(w, cx),
                                                cx,
                                            ))
                                            .child(Self::ribbon_icon_btn(
                                                "doc-clear-fmt",
                                                LucideIcon::Eraser,
                                                "清格式",
                                                false,
                                                theme,
                                                |this, w, cx| this.clear_doc_format_action(w, cx),
                                                cx,
                                            )),
                                    ),
                            )
                            .into_any_element(),
                    ))
                    // 2. 字体（经典 WPS 下拉字体、中文字号组合框、A+ / A-、B/I/U 与分体式文字颜色选择器）
                    .child(Self::ribbon_group(
                        "字体",
                        theme,
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(3.0))
                                    .child(self.wps_font_combo(
                                        "doc-font-combo",
                                        display_font_name_cn(cur_font),
                                        theme,
                                        cx,
                                    ))
                                    .child(self.wps_size_combo(
                                        "doc-size-combo",
                                        format_font_size_label(cur_size, true),
                                        theme,
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-font-inc",
                                        "A+",
                                        false,
                                        theme,
                                        |this, w, cx| this.step_active_font_size(10, w, cx),
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-font-dec",
                                        "A-",
                                        false,
                                        theme,
                                        |this, w, cx| this.step_active_font_size(-10, w, cx),
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-bold",
                                        LucideIcon::Bold,
                                        "",
                                        cur_bold,
                                        theme,
                                        |this, w, cx| this.toggle_doc_bold_action(w, cx),
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-italic",
                                        LucideIcon::Italic,
                                        "",
                                        cur_italic,
                                        theme,
                                        |this, w, cx| this.toggle_doc_italic_action(w, cx),
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-underline",
                                        LucideIcon::Underline,
                                        "",
                                        cur_underline,
                                        theme,
                                        |this, w, cx| this.toggle_doc_underline_action(w, cx),
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-strike",
                                        LucideIcon::Strikethrough,
                                        "",
                                        cur_strike,
                                        theme,
                                        |this, w, cx| this.toggle_doc_strikethrough_action(w, cx),
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .w(px(1.0))
                                            .h(px(15.0))
                                            .mx(px(2.0))
                                            .bg(theme.border_subtle),
                                    )
                                    .child(Self::ribbon_icon_btn(
                                        "doc-highlight",
                                        LucideIcon::Highlighter,
                                        "",
                                        cur_highlight,
                                        theme,
                                        move |this, w, cx| {
                                            let next = if cur_highlight {
                                                plume_doc::DocHighlightColor::None
                                            } else {
                                                this.last_doc_highlight
                                            };
                                            this.apply_doc_char_format_to_selection(
                                                "设置突出显示",
                                                |f| f.highlight_color = next,
                                                w,
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                    .child(self.wps_color_split_btn(
                                        "doc-tc-apply",
                                        "doc-tc-drop",
                                        false,
                                        theme,
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-font-dlg-launch",
                                        "字体",
                                        self.doc_font_dialog.is_some(),
                                        theme,
                                        |this, w, cx| this.open_doc_font_dialog(w, cx),
                                        cx,
                                    )),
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
                                        "doc-bullet-list",
                                        LucideIcon::List,
                                        "",
                                        false,
                                        theme,
                                        |this, w, cx| this.toggle_doc_list_prefix(false, w, cx),
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-first-ind",
                                        LucideIcon::Pilcrow,
                                        "首行",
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
                                        "",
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
                                        "doc-para-dlg-launch",
                                        "段落",
                                        self.doc_paragraph_dialog.is_some(),
                                        theme,
                                        |this, w, cx| this.open_doc_paragraph_dialog(w, cx),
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
                            .gap(px(3.0))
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
                                "doc-quick-image",
                                LucideIcon::Image,
                                "插图片",
                                theme,
                                |this, w, cx| this.insert_doc_image_action(w, cx),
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

/// 生成中文公文标准格式当前日期字符串（如 `2026年04月18日`，纯标准库零额外依赖）。
fn current_local_date_cn() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + 8 * 3600;
    let days = secs.div_euclid(86_400);
    // Howard Hinnant civil-from-days 算法将 Unix 天数精确转为公历年月日
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year}年{m:02}月{d:02}日")
}
