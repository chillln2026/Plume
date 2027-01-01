//! 区域 2（表格模式）：紧凑功能区 Ribbon 通用按钮控件与完整 7 页签 WPS 经典电子表格工具栏。
//!
//! 完整覆盖经典 WPS 表格 7 个一级功能页签（全部功能均接入真实底层逻辑）：
//! - `开始`：剪贴板、字体与字号/颜色、对齐与合并换行、数字格式、条件格式与表格样式、求和/排序/筛选/行和列/工作表/冻结/查找/符号
//! - `插入`：数据透视表、套用表格、插入行列、快捷公式/超链接/符号与批注
//! - `页面布局`：主题配色、页边距、纸张方向、纸张大小、打印区域、打印标题、分页符与页面缩放、选择窗格
//! - `公式`：插入函数、自动求和、分类函数库（财务/逻辑/文本/日期时间/查找引用/数学三角）、公式审核（追踪引用/错误检查）与立即重算
//! - `数据`：数据透视表、自动筛选/全部显示、升序降序排序、高亮/删除重复项、分列与分类汇总、导入数据与刷新
//! - `审阅`：简繁互转、批注（新建/编辑/删除/上一条/下一条/显示所有批注）、锁定与保护工作表
//! - `视图`：普通视图/分页预览/阅读模式（聚光灯）、编辑栏/任务窗格/网格线/行号列标开关、显示比例、护眼模式/夜间模式、冻结窗格

use gpui::{
    AnyElement, Context, FontWeight, MouseButton, MouseDownEvent, Window, div, prelude::*, px, rgb,
};
use plume_core::{ColorRgb, HorizontalAlign, VerticalAlign, format_font_size_label};
use plume_sheet::{
    PageMarginPreset, PageOrientation, PaperSizeKind, SheetViewMode, SheetVisualTheme,
    TableStylePreset,
};

use crate::icons::{LucideIcon, lucide_icon};
use crate::theme::{OfficeMode, OfficeTheme};

use super::{DocumentTab, PlumeWorkspace, RibbonTab, TaskPaneKind};

impl PlumeWorkspace {
    pub(super) fn render_ribbon(
        &self,
        mode: OfficeMode,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.ribbon_collapsed || mode == OfficeMode::Home {
            return div().into_any_element();
        }
        let body = match mode {
            OfficeMode::Home => return div().into_any_element(),
            OfficeMode::Sheet => self.render_sheet_ribbon(theme, cx),
            OfficeMode::Doc => self.render_doc_ribbon(theme, cx),
        };
        div()
            .h(px(78.0))
            .w_full()
            .bg(theme.ribbon_bg)
            .border_b_1()
            .border_color(theme.border_subtle)
            .px_2()
            .py(px(4.0))
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(4.0))
            .overflow_hidden()
            .child(body)
            .into_any_element()
    }

    pub(super) fn ribbon_group(title: &'static str, theme: OfficeTheme, content: AnyElement) -> AnyElement {
        div()
            .h_full()
            .flex_shrink_0()
            .px(px(6.0))
            .border_r_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .justify_between()
            .child(div().flex_1().flex().items_center().child(content))
            .child(
                div()
                    .w_full()
                    .text_center()
                    .text_size(px(10.0))
                    .text_color(theme.text_muted)
                    .child(title),
            )
            .into_any_element()
    }

    pub(super) fn ribbon_small_btn(
        id: &'static str,
        label: &'static str,
        active: bool,
        theme: OfficeTheme,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .h(px(23.0))
            .px(px(6.5))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .whitespace_nowrap()
            .text_size(px(11.0))
            .when(active, |d| {
                d.bg(theme.accent_tint)
                    .border_1()
                    .border_color(theme.accent)
                    .text_color(theme.accent)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |d| {
                d.text_color(theme.text_primary)
                    .hover(move |s| s.bg(theme.hover_bg))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, w, cx| on_click(this, w, cx)),
            )
            .child(label)
            .into_any_element()
    }

    pub(super) fn ribbon_icon_btn(
        id: &'static str,
        icon: LucideIcon,
        label: &'static str,
        active: bool,
        theme: OfficeTheme,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fg = if active {
            theme.accent
        } else {
            theme.text_primary
        };
        let mut btn = div()
            .id(id)
            .h(px(23.0))
            .px(px(5.5))
            .rounded(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(3.5))
            .cursor_pointer()
            .whitespace_nowrap()
            .text_size(px(11.0))
            .when(active, |d| {
                d.bg(theme.accent_tint)
                    .border_1()
                    .border_color(theme.accent)
                    .text_color(theme.accent)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |d| {
                d.text_color(theme.text_primary)
                    .hover(move |s| s.bg(theme.hover_bg))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, w, cx| on_click(this, w, cx)),
            )
            .child(lucide_icon(icon, 12.5, fg));

        if !label.is_empty() {
            btn = btn.child(label);
        }
        btn.into_any_element()
    }

    pub(super) fn ribbon_tall_btn(
        id: &'static str,
        icon: LucideIcon,
        label: &'static str,
        theme: OfficeTheme,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Self::ribbon_tall_toggle_btn(id, icon, label, false, theme, on_click, cx)
    }

    pub(super) fn ribbon_tall_toggle_btn(
        id: &'static str,
        icon: LucideIcon,
        label: &'static str,
        active: bool,
        theme: OfficeTheme,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .h(px(50.0))
            .min_w(px(42.0))
            .px(px(6.5))
            .rounded(px(4.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(3.5))
            .cursor_pointer()
            .whitespace_nowrap()
            .when(active, |d| {
                d.bg(theme.accent_tint)
                    .border_1()
                    .border_color(theme.accent)
                    .text_color(theme.accent)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |d| {
                d.text_color(theme.text_primary)
                    .hover(move |s| s.bg(theme.hover_bg))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, w, cx| on_click(this, w, cx)),
            )
            .child(lucide_icon(icon, 17.5, theme.accent))
            .child(div().text_size(px(10.5)).child(label))
            .into_any_element()
    }

    /// 电子表格模式完整 7 页签 WPS 经典功能区。
    pub(super) fn render_sheet_ribbon(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> AnyElement {
        let Some(DocumentTab::Sheet(sheet)) = self.current_tab() else {
            return div().into_any_element();
        };

        let style = sheet.active_cell_style();
        let frozen_rows = sheet.state.frozen_rows(sheet.active_sheet);
        let frozen_cols = sheet.state.frozen_cols(sheet.active_sheet);
        let show_grid = sheet.show_gridlines;
        let show_formula_bar = sheet.show_formula_bar;
        let show_headers = sheet.show_headers;
        let reading_mode = sheet.reading_mode;
        let show_comments = sheet.show_comments;
        let trace_precedents = sheet.trace_precedents;
        let view_mode = sheet.view_mode;
        let visual_theme = sheet.visual_theme;
        let is_merged = sheet.is_active_merged();
        let has_filter = sheet.auto_filter().is_some();
        let is_protected = sheet.state.is_sheet_protected(sheet.active_sheet);
        let has_active_comment = sheet
            .state
            .cell_comment(sheet.active_sheet, sheet.active_cell.row, sheet.active_cell.col)
            .is_some();
        let page_setup = sheet.state.page_setup(sheet.active_sheet);
        let has_print_area = sheet.state.print_area(sheet.active_sheet).is_some();
        let has_page_break = sheet
            .state
            .page_break_rows(sheet.active_sheet)
            .contains(&sheet.active_cell.row);
        let painter_active = self.format_painter.is_some();
        let painter_locked = self.format_painter_locked;
        let task_pane_open = self.task_pane.is_some();

        let row = match self.ribbon_tab {
            // ==================== 2. 插入 ====================
            RibbonTab::Insert => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "表格与透视",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "ins-pivot",
                            LucideIcon::LayoutPanelTop,
                            "数据透视表",
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    match s.create_pivot_summary_sheet() {
                                        Ok((_, groups)) => {
                                            this.status_hint = format!(
                                                "已生成数据透视汇总表（共汇总 {groups} 个分组）"
                                            );
                                        }
                                        Err(e) => this.status_hint = format!("透视失败: {e}"),
                                    }
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "ins-table-style",
                            LucideIcon::Table,
                            "套用表格",
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    let _ = s.apply_table_style(TableStylePreset::ClassicGreen);
                                    this.status_hint = "已为选中区域套用经典表格样式".to_string();
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "ins-new-sheet",
                            LucideIcon::FilePlus,
                            "插入工作表",
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    let idx = s.add_sheet();
                                    this.status_hint = format!("已新建工作表 Sheet{}", idx + 1);
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "行与列",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "ins-row",
                            LucideIcon::Rows3,
                            "插入行",
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    match s.insert_row_at_active() {
                                        Ok(()) => this.status_hint = "已在当前行上方插入新行".to_string(),
                                        Err(e) => this.status_hint = format!("插入行失败: {e}"),
                                    }
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "ins-col",
                            LucideIcon::Columns3,
                            "插入列",
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    match s.insert_col_at_active() {
                                        Ok(()) => this.status_hint = "已在当前列左侧插入新列".to_string(),
                                        Err(e) => this.status_hint = format!("插入列失败: {e}"),
                                    }
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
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
                                    "ins-del-row",
                                    LucideIcon::Trash2,
                                    "删除当前行",
                                    false,
                                    theme,
                                    |this, w, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            match s.delete_active_row() {
                                                Ok(()) => this.status_hint = "已删除当前行".to_string(),
                                                Err(e) => this.status_hint = format!("删除行失败: {e}"),
                                            }
                                        }
                                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_icon_btn(
                                    "ins-del-col",
                                    LucideIcon::Trash2,
                                    "删除当前列",
                                    false,
                                    theme,
                                    |this, w, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            match s.delete_active_col() {
                                                Ok(()) => this.status_hint = "已删除当前列".to_string(),
                                                Err(e) => this.status_hint = format!("删除列失败: {e}"),
                                            }
                                        }
                                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "图表与可视化",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "ins-bar-chart",
                            LucideIcon::BarChart2,
                            "数据条图",
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    s.add_cf_data_bar(ColorRgb::from_u32_rgb(0x1D6F42));
                                    this.status_hint = "已为选中数据添加内嵌数据条可视化".to_string();
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "ins-heatmap",
                            LucideIcon::Sparkles,
                            "色阶热图",
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    s.add_cf_color_scale();
                                    this.status_hint = "已为选中数据添加三色阶热力图".to_string();
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "链接、公式与符号",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "ins-hyperlink",
                            LucideIcon::Link2,
                            "超链接",
                            theme,
                            |this, w, cx| {
                                this.begin_cell_edit(
                                    Some("=HYPERLINK(\"https://\",\"链接文本\")".into()),
                                    w,
                                    cx,
                                )
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "ins-formula",
                            LucideIcon::SquareFunction,
                            "公式",
                            theme,
                            |this, w, cx| this.begin_cell_edit(Some("=".into()), w, cx),
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "ins-comment",
                            LucideIcon::MessageSquarePlus,
                            "批注",
                            theme,
                            |this, w, cx| this.open_sheet_comment_editor(w, cx),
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
                                            "ins-sym-yen",
                                            "¥",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                let cur = this.formula_input.read(cx).text().to_string();
                                                this.commit_active_cell_input(format!("{cur}¥"), 0, 0, w, cx);
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "ins-sym-check",
                                            "✓",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                let cur = this.formula_input.read(cx).text().to_string();
                                                this.commit_active_cell_input(format!("{cur}✓"), 0, 0, w, cx);
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "ins-sym-pm",
                                            "±",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                let cur = this.formula_input.read(cx).text().to_string();
                                                this.commit_active_cell_input(format!("{cur}±"), 0, 0, w, cx);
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
                                            "ins-sym-deg",
                                            "℃",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                let cur = this.formula_input.read(cx).text().to_string();
                                                this.commit_active_cell_input(format!("{cur}℃"), 0, 0, w, cx);
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "ins-sym-pct",
                                            "‰",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                let cur = this.formula_input.read(cx).text().to_string();
                                                this.commit_active_cell_input(format!("{cur}‰"), 0, 0, w, cx);
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "ins-sym-star",
                                            "★",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                let cur = this.formula_input.read(cx).text().to_string();
                                                this.commit_active_cell_input(format!("{cur}★"), 0, 0, w, cx);
                                            },
                                            cx,
                                        )),
                                ),
                        )
                        .into_any_element(),
                )),

            // ==================== 3. 页面布局 ====================
            RibbonTab::PageLayout => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "主题样式",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "pl-theme-green",
                            LucideIcon::Palette,
                            "经典绿",
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    let _ = s.apply_table_style(TableStylePreset::ClassicGreen);
                                    this.status_hint = "已对选区应用「经典表格绿」配色主题".to_string();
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
                                    "pl-theme-blue",
                                    "商务蓝主题",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            let _ = s.apply_table_style(TableStylePreset::BusinessBlue);
                                            this.status_hint = "已应用「商务办公蓝」配色主题".to_string();
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "pl-theme-gray",
                                    "极简灰主题",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            let _ = s.apply_table_style(TableStylePreset::SlateGray);
                                            this.status_hint = "已应用「极简雅致灰」配色主题".to_string();
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "页面设置",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "pl-margins",
                            LucideIcon::Ruler,
                            match page_setup.margins {
                                PageMarginPreset::Normal => "边距:常规",
                                PageMarginPreset::Narrow => "边距:窄",
                                PageMarginPreset::Wide => "边距:宽",
                            },
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    let next = match s.state.page_setup(s.active_sheet).margins {
                                        PageMarginPreset::Normal => PageMarginPreset::Narrow,
                                        PageMarginPreset::Narrow => PageMarginPreset::Wide,
                                        PageMarginPreset::Wide => PageMarginPreset::Normal,
                                    };
                                    s.state.mutate_page_setup(s.active_sheet, |p| p.margins = next);
                                    this.status_hint = format!("已切换页边距为「{}」", next.label());
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_toggle_btn(
                            "pl-orient",
                            LucideIcon::Maximize2,
                            match page_setup.orientation {
                                PageOrientation::Portrait => "纵向",
                                PageOrientation::Landscape => "横向",
                            },
                            page_setup.orientation == PageOrientation::Landscape,
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    let next = match s.state.page_setup(s.active_sheet).orientation {
                                        PageOrientation::Portrait => PageOrientation::Landscape,
                                        PageOrientation::Landscape => PageOrientation::Portrait,
                                    };
                                    s.state.mutate_page_setup(s.active_sheet, |p| p.orientation = next);
                                    this.status_hint = if next == PageOrientation::Landscape {
                                        "纸张方向已切换为横向打印".to_string()
                                    } else {
                                        "纸张方向已切换为纵向打印".to_string()
                                    };
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "pl-paper-size",
                            LucideIcon::FileText,
                            match page_setup.paper_size {
                                PaperSizeKind::A4 => "纸张:A4",
                                PaperSizeKind::A3 => "纸张:A3",
                                PaperSizeKind::Letter => "纸张:信纸",
                            },
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    let next = match s.state.page_setup(s.active_sheet).paper_size {
                                        PaperSizeKind::A4 => PaperSizeKind::A3,
                                        PaperSizeKind::A3 => PaperSizeKind::Letter,
                                        PaperSizeKind::Letter => PaperSizeKind::A4,
                                    };
                                    s.state.mutate_page_setup(s.active_sheet, |p| p.paper_size = next);
                                    this.status_hint = format!("纸张大小已设为 {}", next.label());
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "打印与分页",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_toggle_btn(
                            "pl-print-area",
                            LucideIcon::Printer,
                            if has_print_area { "清打印区" } else { "打印区域" },
                            has_print_area,
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    if s.state.print_area(s.active_sheet).is_some() {
                                        s.state.set_print_area(s.active_sheet, None);
                                        this.status_hint = "已清除打印区域".to_string();
                                    } else {
                                        let r = s.selection;
                                        s.state.set_print_area(s.active_sheet, Some(r));
                                        s.view_mode = SheetViewMode::PageBreakPreview;
                                        this.status_hint = format!(
                                            "已设置打印区域 {}（已切换至分页预览查看虚线框）",
                                            r.to_a1()
                                        );
                                    }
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
                                    "pl-page-break",
                                    LucideIcon::SeparatorHorizontal,
                                    if has_page_break { "移除分页符" } else { "插入分页符" },
                                    has_page_break,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            let row = s.active_cell.row;
                                            let added = s.state.toggle_page_break_row(s.active_sheet, row);
                                            s.view_mode = SheetViewMode::PageBreakPreview;
                                            this.status_hint = if added {
                                                format!("已在第 {} 行前插入分页符", row + 1)
                                            } else {
                                                format!("已移除第 {} 行前分页符", row + 1)
                                            };
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "pl-print-title",
                                    if page_setup.repeat_header_row {
                                        "打印标题:首行✓"
                                    } else {
                                        "打印标题行"
                                    },
                                    page_setup.repeat_header_row,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            let next = !s.state.page_setup(s.active_sheet).repeat_header_row;
                                            s.state.mutate_page_setup(s.active_sheet, |p| {
                                                p.repeat_header_row = next
                                            });
                                            this.status_hint = if next {
                                                "已将第 1 行设为每页重复打印标题行".to_string()
                                            } else {
                                                "已取消重复打印标题行".to_string()
                                            };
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
                                .child(Self::ribbon_small_btn(
                                    "pl-scale-fit",
                                    if page_setup.scale_percent == 0 {
                                        "适应一页宽 ✓"
                                    } else {
                                        "页面缩放:适应宽"
                                    },
                                    page_setup.scale_percent == 0,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            let cur = s.state.page_setup(s.active_sheet).scale_percent;
                                            let next = if cur == 0 { 100 } else { 0 };
                                            s.state.mutate_page_setup(s.active_sheet, |p| {
                                                p.scale_percent = next
                                            });
                                            this.status_hint = if next == 0 {
                                                "页面缩放已设为「将所有列调整为一页」".to_string()
                                            } else {
                                                "页面缩放已恢复为 100%".to_string()
                                            };
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_icon_btn(
                                    "pl-sel-pane",
                                    LucideIcon::ListTree,
                                    "选择窗格",
                                    self.task_pane == Some(TaskPaneKind::Selection),
                                    theme,
                                    |this, _, cx| {
                                        this.task_pane = if this.task_pane == Some(TaskPaneKind::Selection) {
                                            None
                                        } else {
                                            Some(TaskPaneKind::Selection)
                                        };
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                )),

            // ==================== 4. 公式 ====================
            RibbonTab::FormulasOrRefs => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "函数库",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "fx-insert",
                            LucideIcon::SquareFunction,
                            "插入函数",
                            theme,
                            |this, w, cx| this.begin_cell_edit(Some("=".into()), w, cx),
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "fx-autosum",
                            LucideIcon::Sigma,
                            "自动求和",
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut()
                                    && let Ok(f) = s.apply_auto_sum()
                                {
                                    this.status_hint = format!("已插入公式 {f}");
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
                                cx.notify();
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
                                            "fx-sum",
                                            "常用:SUM",
                                            false,
                                            theme,
                                            |this, w, cx| this.begin_cell_edit(Some("=SUM(".into()), w, cx),
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-fin",
                                            "财务:PMT",
                                            false,
                                            theme,
                                            |this, w, cx| this.begin_cell_edit(Some("=PMT(".into()), w, cx),
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-logic",
                                            "逻辑:IF",
                                            false,
                                            theme,
                                            |this, w, cx| this.begin_cell_edit(Some("=IF(".into()), w, cx),
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-text",
                                            "文本:MID",
                                            false,
                                            theme,
                                            |this, w, cx| this.begin_cell_edit(Some("=MID(".into()), w, cx),
                                            cx,
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .gap(px(2.0))
                                        .child(Self::ribbon_small_btn(
                                            "fx-date",
                                            "日期:TODAY",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.commit_active_cell_input("=TODAY()".into(), 0, 0, w, cx)
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-lookup",
                                            "查找:VLOOKUP",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=VLOOKUP(".into()), w, cx)
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-xlookup",
                                            "引用:XLOOKUP",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=XLOOKUP(".into()), w, cx)
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-math",
                                            "数学:ROUND",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=ROUND(".into()), w, cx)
                                            },
                                            cx,
                                        )),
                                ),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "公式审核",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_toggle_btn(
                            "fx-trace",
                            LucideIcon::Crosshair,
                            "追踪引用",
                            trace_precedents,
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    s.trace_precedents = !s.trace_precedents;
                                    this.status_hint = if s.trace_precedents {
                                        "已开启公式前驱引用追踪（选中含公式单元格即彩色框显引用区）".to_string()
                                    } else {
                                        "已移去公式引用追踪高亮".to_string()
                                    };
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "fx-err-check",
                            LucideIcon::AlertTriangle,
                            "错误检查",
                            theme,
                            |this, w, cx| {
                                let err_cell = match this.current_tab() {
                                    Some(DocumentTab::Sheet(s)) => {
                                        s.state.find_next_error_cell(s.active_sheet, s.active_cell)
                                    }
                                    _ => None,
                                };
                                if let Some(coord) = err_cell {
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        s.active_cell = coord;
                                        s.selection = plume_sheet::CellRange::single(coord);
                                    }
                                    this.sync_formula_bar_from_active_cell(Some(w), cx);
                                    this.status_hint = format!("定位到公式错误单元格 {}", coord.to_a1());
                                } else {
                                    this.status_hint = "错误检查完成：当前工作表未发现公式错误".to_string();
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "计算",
                    theme,
                    Self::ribbon_tall_btn(
                        "fx-recalc",
                        LucideIcon::RefreshCw,
                        "重算工作簿",
                        theme,
                        |this, w, cx| {
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                s.state.evaluate();
                                this.status_hint = "IronCalc 依赖图全量重算完成".to_string();
                            }
                            this.sync_formula_bar_from_active_cell(Some(w), cx);
                            cx.notify();
                        },
                        cx,
                    ),
                )),

            // ==================== 5. 数据 ====================
            RibbonTab::Data => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "透视与筛选",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "data-pivot",
                            LucideIcon::LayoutPanelTop,
                            "数据透视表",
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    match s.create_pivot_summary_sheet() {
                                        Ok((_, groups)) => {
                                            this.status_hint =
                                                format!("已生成分类汇总透视表（{groups} 个分组）");
                                        }
                                        Err(e) => this.status_hint = format!("透视失败: {e}"),
                                    }
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_toggle_btn(
                            "data-filter-toggle",
                            LucideIcon::Filter,
                            if has_filter { "关闭筛选" } else { "自动筛选" },
                            has_filter,
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    let on = s.toggle_auto_filter();
                                    this.filter_popup_col = None;
                                    this.status_hint = if on {
                                        "已开启自动筛选（点击表头 ▾ 过滤）".to_string()
                                    } else {
                                        "已关闭自动筛选".to_string()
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
                                .child(Self::ribbon_icon_btn(
                                    "data-filter-clear",
                                    LucideIcon::FilterX,
                                    "全部显示",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            s.state.clear_all_filters(s.active_sheet);
                                            let r = s.state.unhide_all_rows(s.active_sheet);
                                            let c = s.state.unhide_all_cols(s.active_sheet);
                                            this.filter_popup_col = None;
                                            this.status_hint = format!(
                                                "已恢复全部显示（清除筛选并取消隐藏 {r} 行 {c} 列）"
                                            );
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "data-filter-col",
                                    "筛选当前列",
                                    self.filter_popup_col.is_some(),
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            if s.auto_filter().is_none() {
                                                s.toggle_auto_filter();
                                            }
                                            this.filter_popup_col = Some(s.active_cell.col);
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "排序",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(Self::ribbon_tall_btn(
                            "data-sort-asc",
                            LucideIcon::ArrowDownAZ,
                            "升序排序",
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    match s.sort_active_column(true) {
                                        Ok(n) => this.status_hint = format!("已升序排序（变更 {n} 格）"),
                                        Err(e) => this.status_hint = format!("排序失败: {e}"),
                                    }
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "data-sort-desc",
                            LucideIcon::ArrowDownZA,
                            "降序排序",
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    match s.sort_active_column(false) {
                                        Ok(n) => this.status_hint = format!("已降序排序（变更 {n} 格）"),
                                        Err(e) => this.status_hint = format!("排序失败: {e}"),
                                    }
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "数据工具",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "data-highlight-dup",
                            LucideIcon::Sparkles,
                            "高亮重复项",
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    match s.highlight_duplicates_in_selection() {
                                        Ok(n) => {
                                            this.status_hint = if n > 0 {
                                                format!("已标红高亮 {n} 个重复单元格")
                                            } else {
                                                "当前选区未发现重复值".to_string()
                                            };
                                        }
                                        Err(e) => this.status_hint = format!("高亮失败: {e}"),
                                    }
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "data-dedup",
                            LucideIcon::Eraser,
                            "删除重复项",
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    match s.remove_duplicates_in_selection() {
                                        Ok(n) => {
                                            this.status_hint = if n > 0 {
                                                format!("已删除 {n} 行重复记录（支持 Ctrl+Z 撤销）")
                                            } else {
                                                "选区内没有可删除的重复行".to_string()
                                            };
                                        }
                                        Err(e) => this.status_hint = format!("去重失败: {e}"),
                                    }
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "data-split-cols",
                            LucideIcon::SplitSquareHorizontal,
                            "分列",
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    match s.split_selection_text_to_columns() {
                                        Ok(n) => {
                                            this.status_hint = if n > 0 {
                                                format!("已按逗号/空格/分号分列 {n} 行数据")
                                            } else {
                                                "未检测到可拆分的分隔符（支持逗号/空格/分号/Tab）".to_string()
                                            };
                                        }
                                        Err(e) => this.status_hint = format!("分列失败: {e}"),
                                    }
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "导入与刷新",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "data-import",
                            LucideIcon::FolderOpen,
                            "导入数据",
                            theme,
                            |this, w, cx| this.open_file_action(w, cx),
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "data-refresh",
                            LucideIcon::RefreshCw,
                            "全部刷新",
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    s.state.evaluate();
                                    this.status_hint = "已刷新全部公式与筛选视图".to_string();
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                )),

            // ==================== 6. 审阅 ====================
            RibbonTab::Review => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "校对与简繁",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "rev-t2s",
                            LucideIcon::FileCode2,
                            "繁转简",
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    match s.convert_selection_trad_simp(false) {
                                        Ok(n) => this.status_hint = format!("繁转简完成（转换 {n} 个单元格）"),
                                        Err(e) => this.status_hint = format!("转换失败: {e}"),
                                    }
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "rev-s2t",
                            LucideIcon::FileCode2,
                            "简转繁",
                            theme,
                            |this, w, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    match s.convert_selection_trad_simp(true) {
                                        Ok(n) => this.status_hint = format!("简转繁完成（转换 {n} 个单元格）"),
                                        Err(e) => this.status_hint = format!("转换失败: {e}"),
                                    }
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "批注",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_toggle_btn(
                            "rev-new-comment",
                            LucideIcon::MessageSquarePlus,
                            if has_active_comment { "编辑批注" } else { "新建批注" },
                            self.sheet_comment_open,
                            theme,
                            |this, w, cx| this.open_sheet_comment_editor(w, cx),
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
                                            "rev-prev-comment",
                                            LucideIcon::ArrowUp,
                                            "上一条",
                                            false,
                                            theme,
                                            |this, w, cx| this.step_sheet_comment(-1, w, cx),
                                            cx,
                                        ))
                                        .child(Self::ribbon_icon_btn(
                                            "rev-next-comment",
                                            LucideIcon::ArrowDown,
                                            "下一条",
                                            false,
                                            theme,
                                            |this, w, cx| this.step_sheet_comment(1, w, cx),
                                            cx,
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .gap(px(2.0))
                                        .child(Self::ribbon_icon_btn(
                                            "rev-del-comment",
                                            LucideIcon::Trash2,
                                            "删除批注",
                                            false,
                                            theme,
                                            |this, _, cx| {
                                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                    let c = s.active_cell;
                                                    if s.state.delete_cell_comment(s.active_sheet, c.row, c.col) {
                                                        this.status_hint = format!("已删除 {} 批注", c.to_a1());
                                                    } else {
                                                        this.status_hint = "当前单元格无批注".to_string();
                                                    }
                                                }
                                                cx.notify();
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_icon_btn(
                                            "rev-show-comments",
                                            LucideIcon::MessageSquare,
                                            "显示所有批注",
                                            show_comments,
                                            theme,
                                            |this, _, cx| {
                                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                    s.show_comments = !s.show_comments;
                                                    this.status_hint = if s.show_comments {
                                                        "已展开显示全部单元格批注便签".to_string()
                                                    } else {
                                                        "已收起批注便签（仍保留右上角红色角标）".to_string()
                                                    };
                                                }
                                                cx.notify();
                                            },
                                            cx,
                                        )),
                                ),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "保护与安全",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_toggle_btn(
                            "rev-protect-sheet",
                            if is_protected { LucideIcon::Lock } else { LucideIcon::Unlock },
                            if is_protected { "取消保护" } else { "保护工作表" },
                            is_protected,
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    let on = s.state.toggle_sheet_protected(s.active_sheet);
                                    this.status_hint = if on {
                                        "已开启工作表只读保护（禁止编辑/清空/删行）".to_string()
                                    } else {
                                        "已解除工作表保护".to_string()
                                    };
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                )),

            // ==================== 7. 视图 ====================
            RibbonTab::View => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "工作簿视图",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(Self::ribbon_tall_toggle_btn(
                            "view-mode-normal",
                            LucideIcon::Grid3x3,
                            "普通",
                            view_mode == SheetViewMode::Normal,
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    s.view_mode = SheetViewMode::Normal;
                                    this.status_hint = "已切换为普通网格视图".to_string();
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_toggle_btn(
                            "view-mode-pagebreak",
                            LucideIcon::FileText,
                            "分页预览",
                            view_mode == SheetViewMode::PageBreakPreview,
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    s.view_mode = SheetViewMode::PageBreakPreview;
                                    this.status_hint = "已切换为分页预览（蓝虚线标示打印分页边界）".to_string();
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_toggle_btn(
                            "view-reading-mode",
                            LucideIcon::Crosshair,
                            "阅读模式",
                            reading_mode,
                            theme,
                            |this, _, cx| {
                                if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                    s.reading_mode = !s.reading_mode;
                                    this.status_hint = if s.reading_mode {
                                        "已开启 WPS 经典阅读模式（十字聚光灯高亮当前行列）".to_string()
                                    } else {
                                        "已关闭阅读模式".to_string()
                                    };
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "显示",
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
                                    "view-formula-bar",
                                    if show_formula_bar { "☑ 编辑栏" } else { "☐ 编辑栏" },
                                    show_formula_bar,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            s.show_formula_bar = !s.show_formula_bar;
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "view-gridlines",
                                    if show_grid { "☑ 网格线" } else { "☐ 网格线" },
                                    show_grid,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            s.show_gridlines = !s.show_gridlines;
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
                                    "view-task-pane",
                                    if task_pane_open { "☑ 任务窗格" } else { "☐ 任务窗格" },
                                    task_pane_open,
                                    theme,
                                    |this, _, cx| {
                                        this.task_pane = if this.task_pane.is_some() {
                                            None
                                        } else {
                                            Some(TaskPaneKind::Properties)
                                        };
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "view-headers",
                                    if show_headers { "☑ 行号列标" } else { "☐ 行号列标" },
                                    show_headers,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            s.show_headers = !s.show_headers;
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "护眼与缩放",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(Self::ribbon_tall_btn(
                            "view-zoom-100",
                            LucideIcon::Search,
                            "100%比例",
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
                                    "view-eyecare",
                                    LucideIcon::Eye,
                                    "护眼模式",
                                    visual_theme == SheetVisualTheme::EyeCare,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            s.visual_theme = if s.visual_theme == SheetVisualTheme::EyeCare {
                                                SheetVisualTheme::Default
                                            } else {
                                                SheetVisualTheme::EyeCare
                                            };
                                            this.status_hint = if s.visual_theme == SheetVisualTheme::EyeCare {
                                                "已开启 WPS 经典豆沙绿护眼模式".to_string()
                                            } else {
                                                "已恢复标准白底主题".to_string()
                                            };
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_icon_btn(
                                    "view-night",
                                    LucideIcon::Moon,
                                    "夜间模式",
                                    visual_theme == SheetVisualTheme::Night,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            s.visual_theme = if s.visual_theme == SheetVisualTheme::Night {
                                                SheetVisualTheme::Default
                                            } else {
                                                SheetVisualTheme::Night
                                            };
                                            this.status_hint = if s.visual_theme == SheetVisualTheme::Night {
                                                "已开启低蓝光深色夜间模式".to_string()
                                            } else {
                                                "已恢复标准白底主题".to_string()
                                            };
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "冻结窗格",
                    theme,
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
                                    "view-freeze-row",
                                    "冻结首行",
                                    frozen_rows == 1 && frozen_cols == 0,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            s.state.set_frozen_panes(s.active_sheet, 1, 0);
                                            this.status_hint = "已冻结首行".to_string();
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "view-freeze-col",
                                    "冻结首列",
                                    frozen_rows == 0 && frozen_cols == 1,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            s.state.set_frozen_panes(s.active_sheet, 0, 1);
                                            this.status_hint = "已冻结首列".to_string();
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
                                .gap(px(2.0))
                                .child(Self::ribbon_small_btn(
                                    "view-freeze-cur",
                                    "冻结至当前格",
                                    frozen_rows > 0 && frozen_cols > 0,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            let r = s.active_cell.row;
                                            let c = s.active_cell.col;
                                            s.state.set_frozen_panes(s.active_sheet, r, c);
                                            this.status_hint =
                                                format!("已冻结前 {r} 行、前 {c} 列（4 象限裁剪）");
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "view-freeze-none",
                                    "取消冻结",
                                    frozen_rows == 0 && frozen_cols == 0,
                                    theme,
                                    |this, _, cx| {
                                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                            s.state.set_frozen_panes(s.active_sheet, 0, 0);
                                            this.status_hint = "已取消冻结窗格".to_string();
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                )),

            // ==================== 1. 开始（完整 WPS 高信息密度功能区） ====================
            _ => {
                let fmt = style.number_format.as_deref().unwrap_or("");
                let format_painter_btn = div()
                    .id("rb-format-painter")
                    .h(px(23.0))
                    .px(px(6.0))
                    .rounded(px(4.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(3.5))
                    .cursor_pointer()
                    .whitespace_nowrap()
                    .text_size(px(11.0))
                    .when(painter_active, |d| {
                        d.bg(theme.accent_tint)
                            .border_1()
                            .border_color(theme.accent)
                            .text_color(theme.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!painter_active, |d| {
                        d.text_color(theme.text_primary)
                            .hover(move |s| s.bg(theme.hover_bg))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            if this.format_painter.is_some() && event.click_count == 1 {
                                this.format_painter = None;
                                this.format_painter_locked = false;
                                this.status_hint = "已退出格式刷".to_string();
                            } else if let Some(DocumentTab::Sheet(s)) = this.current_tab() {
                                this.format_painter = Some(s.active_cell_style());
                                this.format_painter_locked = event.click_count >= 2;
                                this.status_hint = if this.format_painter_locked {
                                    "格式刷已锁定（连续刷取，Esc 退出）".to_string()
                                } else {
                                    "格式刷已激活（点选或拖选目标单元格应用样式）".to_string()
                                };
                            }
                            cx.notify();
                        }),
                    )
                    .child(lucide_icon(
                        LucideIcon::Paintbrush,
                        12.0,
                        if painter_active {
                            theme.accent
                        } else {
                            theme.text_primary
                        },
                    ))
                    .child(if painter_locked { "格式刷(锁)" } else { "格式刷" });

                let font_display = match style.font_family.as_str() {
                    "SimSun" => "宋体",
                    "Microsoft YaHei" => "微软雅黑",
                    "SimHei" => "黑体",
                    "KaiTi" => "楷体",
                    other => other,
                };

                div()
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .gap(px(2.0))
                    // 1. 剪贴板
                    .child(Self::ribbon_group(
                        "剪贴板",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(2.0))
                            .child(Self::ribbon_tall_btn(
                                "rb-paste",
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
                                                "rb-copy",
                                                LucideIcon::Copy,
                                                "复制",
                                                false,
                                                theme,
                                                |this, _, cx| this.copy_action(cx),
                                                cx,
                                            ))
                                            .child(Self::ribbon_icon_btn(
                                                "rb-cut",
                                                LucideIcon::Scissors,
                                                "剪切",
                                                false,
                                                theme,
                                                |this, w, cx| this.cut_action(w, cx),
                                                cx,
                                            )),
                                    )
                                    .child(format_painter_btn),
                            )
                            .into_any_element(),
                    ))
                    // 2. 字体（点击循环切换字体、A+ / A- 增减字号、B/I/U、填充色与字体色）
                    .child(Self::ribbon_group(
                        "字体",
                        theme,
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .id("rb-font-cycle")
                                            .h(px(22.0))
                                            .w(px(64.0))
                                            .px(px(5.0))
                                            .rounded(px(3.0))
                                            .bg(theme.surface_white)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .text_size(px(11.0))
                                            .text_color(theme.text_primary)
                                            .hover(move |s| s.border_color(theme.accent))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                        let next = match s.active_cell_style().font_family.as_str() {
                                                            "SimSun" => "Microsoft YaHei",
                                                            "Microsoft YaHei" => "SimHei",
                                                            "SimHei" => "KaiTi",
                                                            _ => "SimSun",
                                                        };
                                                        let _ = s.set_font_family(next);
                                                    }
                                                    cx.notify();
                                                }),
                                            )
                                            .child(font_display.to_string()),
                                    )
                                    .child(
                                        div()
                                            .h(px(22.0))
                                            .w(px(30.0))
                                            .rounded(px(3.0))
                                            .bg(theme.surface_white)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(11.0))
                                            .text_color(theme.text_primary)
                                            .child(format_font_size_label(
                                                style.font_size_tenth_pt,
                                                false,
                                            )),
                                    )
                                    .child(Self::ribbon_small_btn(
                                        "rb-font-inc",
                                        "A+",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                let _ = s.step_font_size(10);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-font-dec",
                                        "A-",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                let _ = s.step_font_size(-10);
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
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(Self::ribbon_icon_btn(
                                        "rb-bold",
                                        LucideIcon::Bold,
                                        "",
                                        style.bold,
                                        theme,
                                        |this, _, cx| {
                                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                let _ = s.toggle_bold();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "rb-italic",
                                        LucideIcon::Italic,
                                        "",
                                        style.italic,
                                        theme,
                                        |this, _, cx| {
                                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                let _ = s.toggle_italic();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "rb-underline",
                                        LucideIcon::Underline,
                                        "",
                                        style.underline,
                                        theme,
                                        |this, _, cx| {
                                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                let _ = s.toggle_underline();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "rb-fill-yellow",
                                        LucideIcon::PaintBucket,
                                        "",
                                        style.fill_color.is_some(),
                                        theme,
                                        |this, _, cx| {
                                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                let cur = s.active_cell_style().fill_color;
                                                let next = match cur {
                                                    None => Some(ColorRgb::from_u32_rgb(0xFFF7D6)),
                                                    Some(c) if c == ColorRgb::from_u32_rgb(0xFFF7D6) => {
                                                        Some(ColorRgb::from_u32_rgb(0xE8F3EC))
                                                    }
                                                    _ => None,
                                                };
                                                let _ = s.set_fill_color(next);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .id("rb-text-color")
                                            .h(px(23.0))
                                            .px(px(6.0))
                                            .rounded(px(4.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(0xC62828))
                                            .hover(move |s| s.bg(theme.hover_bg))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                        let cur = s.active_cell_style().text_color;
                                                        let next = match cur {
                                                            None => Some(ColorRgb::from_u32_rgb(0xC62828)),
                                                            Some(c) if c == ColorRgb::from_u32_rgb(0xC62828) => {
                                                                Some(ColorRgb::from_u32_rgb(0x1D6F42))
                                                            }
                                                            Some(c) if c == ColorRgb::from_u32_rgb(0x1D6F42) => {
                                                                Some(ColorRgb::from_u32_rgb(0x2B579A))
                                                            }
                                                            _ => None,
                                                        };
                                                        let _ = s.set_text_color(next);
                                                    }
                                                    cx.notify();
                                                }),
                                            )
                                            .child("A"),
                                    ),
                            )
                            .into_any_element(),
                    ))
                    // 3. 对齐方式（水平 + 垂直对齐 + 合并居中 + 自动换行）
                    .child(Self::ribbon_group(
                        "对齐方式",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(2.0))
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
                                                "rb-valign-top",
                                                "顶",
                                                style.v_align == VerticalAlign::Top,
                                                theme,
                                                |this, _, cx| {
                                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                        let _ = s.set_vertical_align(VerticalAlign::Top);
                                                    }
                                                    cx.notify();
                                                },
                                                cx,
                                            ))
                                            .child(Self::ribbon_small_btn(
                                                "rb-valign-mid",
                                                "中",
                                                style.v_align == VerticalAlign::Middle,
                                                theme,
                                                |this, _, cx| {
                                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                        let _ = s.set_vertical_align(VerticalAlign::Middle);
                                                    }
                                                    cx.notify();
                                                },
                                                cx,
                                            ))
                                            .child(Self::ribbon_small_btn(
                                                "rb-valign-bot",
                                                "底",
                                                style.v_align == VerticalAlign::Bottom,
                                                theme,
                                                |this, _, cx| {
                                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                        let _ = s.set_vertical_align(VerticalAlign::Bottom);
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
                                            .gap(px(2.0))
                                            .child(Self::ribbon_icon_btn(
                                                "rb-align-left",
                                                LucideIcon::AlignLeft,
                                                "",
                                                style.h_align == HorizontalAlign::Left,
                                                theme,
                                                |this, _, cx| {
                                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                        let _ = s.set_horizontal_align(HorizontalAlign::Left);
                                                    }
                                                    cx.notify();
                                                },
                                                cx,
                                            ))
                                            .child(Self::ribbon_icon_btn(
                                                "rb-align-center",
                                                LucideIcon::AlignCenter,
                                                "",
                                                style.h_align == HorizontalAlign::Center,
                                                theme,
                                                |this, _, cx| {
                                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                        let _ = s.set_horizontal_align(HorizontalAlign::Center);
                                                    }
                                                    cx.notify();
                                                },
                                                cx,
                                            ))
                                            .child(Self::ribbon_icon_btn(
                                                "rb-align-right",
                                                LucideIcon::AlignRight,
                                                "",
                                                style.h_align == HorizontalAlign::Right,
                                                theme,
                                                |this, _, cx| {
                                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                        let _ = s.set_horizontal_align(HorizontalAlign::Right);
                                                    }
                                                    cx.notify();
                                                },
                                                cx,
                                            )),
                                    ),
                            )
                            .child(Self::ribbon_tall_toggle_btn(
                                "rb-merge-center",
                                LucideIcon::TableCellsMerge,
                                "合并居中",
                                is_merged,
                                theme,
                                |this, w, cx| {
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        match s.toggle_merge_center() {
                                            Ok(true) => this.status_hint = "已合并居中选中区域".to_string(),
                                            Ok(false) => this.status_hint = "已取消合并单元格".to_string(),
                                            Err(e) => this.status_hint = format!("合并失败: {e}"),
                                        }
                                    }
                                    this.sync_formula_bar_from_active_cell(Some(w), cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_tall_toggle_btn(
                                "rb-wrap",
                                LucideIcon::WrapText,
                                "自动换行",
                                style.wrap_text,
                                theme,
                                |this, _, cx| {
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        let _ = s.toggle_wrap_text();
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .into_any_element(),
                    ))
                    // 4. 数字格式
                    .child(Self::ribbon_group(
                        "数字",
                        theme,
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
                                        "rb-fmt-general",
                                        "常规",
                                        fmt.is_empty(),
                                        theme,
                                        |this, _, cx| {
                                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                let _ = s.set_number_format(None);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-fmt-date",
                                        "日期",
                                        fmt.contains("yyyy"),
                                        theme,
                                        |this, _, cx| {
                                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                let _ = s.set_number_format(Some("yyyy-mm-dd".to_string()));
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
                                    .gap(px(2.0))
                                    .child(Self::ribbon_small_btn(
                                        "rb-fmt-currency",
                                        "¥",
                                        fmt.contains('¥'),
                                        theme,
                                        |this, _, cx| {
                                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                let _ = s.set_number_format(Some("\"¥\"#,##0.00".to_string()));
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-fmt-percent",
                                        "%",
                                        fmt.contains('%'),
                                        theme,
                                        |this, _, cx| {
                                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                let _ = s.set_number_format(Some("0.0%".to_string()));
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-fmt-comma",
                                        ",",
                                        fmt == "#,##0.00",
                                        theme,
                                        |this, _, cx| {
                                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                let _ = s.set_number_format(Some("#,##0.00".to_string()));
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-dec-inc",
                                        ".0+",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                let _ = s.adjust_decimals(true);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-dec-dec",
                                        ".0-",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                                let _ = s.adjust_decimals(false);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
                    // 5. 条件格式与表格样式（严格对齐 WPS 截图：条件格式 + 表格样式）
                    .child(Self::ribbon_group(
                        "样式",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(2.0))
                            .child(Self::ribbon_tall_btn(
                                "rb-cf-bar",
                                LucideIcon::BarChart2,
                                "条件格式",
                                theme,
                                |this, _, cx| {
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        s.add_cf_data_bar(ColorRgb::from_u32_rgb(0x1D6F42));
                                        this.status_hint = "已为选中数值区域添加数据条条件格式".to_string();
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_tall_btn(
                                "rb-table-style",
                                LucideIcon::Table,
                                "表格样式",
                                theme,
                                |this, _, cx| {
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        let _ = s.apply_table_style(TableStylePreset::ClassicGreen);
                                        this.status_hint = "已对选区套用斑马纹表格样式".to_string();
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .into_any_element(),
                    ))
                    // 6. WPS 经典高密度主区：求和 / 筛选 / 排序 / 格式(清除) / 行和列 / 工作表 / 冻结窗格 / 查找 / 符号
                    .child(Self::ribbon_group(
                        "编辑与工具",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(2.0))
                            .child(Self::ribbon_tall_btn(
                                "rb-autosum",
                                LucideIcon::Sigma,
                                "求和",
                                theme,
                                |this, w, cx| {
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut()
                                        && let Ok(f) = s.apply_auto_sum()
                                    {
                                        this.status_hint = format!("已自动求和 {f}");
                                    }
                                    this.sync_formula_bar_from_active_cell(Some(w), cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_tall_toggle_btn(
                                "rb-filter",
                                LucideIcon::Filter,
                                "筛选",
                                has_filter,
                                theme,
                                |this, _, cx| {
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        let on = s.toggle_auto_filter();
                                        this.filter_popup_col = None;
                                        this.status_hint = if on {
                                            "已开启自动筛选（点击表头 ▾ 过滤）".to_string()
                                        } else {
                                            "已关闭自动筛选".to_string()
                                        };
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_tall_btn(
                                "rb-sort-asc",
                                LucideIcon::ArrowDownAZ,
                                "排序",
                                theme,
                                |this, w, cx| {
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut()
                                        && let Ok(n) = s.sort_active_column(true)
                                    {
                                        this.status_hint = format!("已按当前列升序排序（变更 {n} 格）");
                                    }
                                    this.sync_formula_bar_from_active_cell(Some(w), cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_tall_btn(
                                "rb-rowcol-fit",
                                LucideIcon::Columns3,
                                "行和列",
                                theme,
                                |this, _, cx| {
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        let c = s.active_cell.col;
                                        let r = s.active_cell.row;
                                        let fw = s.state.auto_fit_col_width(s.active_sheet, c);
                                        let fh = s.state.auto_fit_row_height(s.active_sheet, r);
                                        this.status_hint =
                                            format!("已自适应当前列宽 ({fw:.0}px) 与行高 ({fh:.0}px)");
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_tall_btn(
                                "rb-sheet-add",
                                LucideIcon::Table2,
                                "工作表",
                                theme,
                                |this, w, cx| {
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        let idx = s.add_sheet();
                                        this.status_hint = format!("已新建工作表 Sheet{}", idx + 1);
                                    }
                                    this.sync_formula_bar_from_active_cell(Some(w), cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_tall_toggle_btn(
                                "rb-freeze",
                                LucideIcon::Snowflake,
                                "冻结窗格",
                                frozen_rows > 0 || frozen_cols > 0,
                                theme,
                                |this, _, cx| {
                                    if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                        if s.state.frozen_rows(s.active_sheet) > 0
                                            || s.state.frozen_cols(s.active_sheet) > 0
                                        {
                                            s.state.set_frozen_panes(s.active_sheet, 0, 0);
                                            this.status_hint = "已取消冻结窗格".to_string();
                                        } else {
                                            let r = s.active_cell.row.max(1);
                                            let c = s.active_cell.col;
                                            s.state.set_frozen_panes(s.active_sheet, r, c);
                                            this.status_hint = format!("已冻结前 {r} 行、前 {c} 列");
                                        }
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_tall_toggle_btn(
                                "rb-find",
                                LucideIcon::Search,
                                "查找",
                                self.doc_find_open,
                                theme,
                                |this, w, cx| this.open_doc_find_bar(false, w, cx),
                                cx,
                            ))
                            .child(Self::ribbon_tall_btn(
                                "rb-symbol",
                                LucideIcon::Omega,
                                "符号",
                                theme,
                                |this, w, cx| {
                                    let cur = this.formula_input.read(cx).text().to_string();
                                    this.commit_active_cell_input(format!("{cur}¥"), 0, 0, w, cx);
                                },
                                cx,
                            ))
                            .into_any_element(),
                    ))
            }
        };

        row.into_any_element()
    }
}
