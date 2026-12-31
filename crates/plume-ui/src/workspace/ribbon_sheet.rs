//! 区域 2（表格模式）：紧凑功能区 Ribbon 通用按钮控件与电子表格多页签工具栏。

use gpui::{
    AnyElement, Context, FontWeight, MouseButton, MouseDownEvent, Window, div, prelude::*, px,
};
use plume_core::{ColorRgb, HorizontalAlign, format_font_size_label};

use crate::icons::{LucideIcon, lucide_icon};
use crate::theme::{OfficeMode, OfficeTheme};

use super::{DocumentTab, PlumeWorkspace, RibbonTab};

impl PlumeWorkspace {
    pub(super) fn render_ribbon(
        &self,
        mode: OfficeMode,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.ribbon_collapsed {
            return div().into_any_element();
        }
        let body = match mode {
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
            .child(body)
            .into_any_element()
    }

    pub(super) fn ribbon_group(title: &'static str, theme: OfficeTheme, content: AnyElement) -> AnyElement {
        div()
            .h_full()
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
            .px(px(7.0))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_size(px(11.5))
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
            .px(px(6.0))
            .rounded(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(3.5))
            .cursor_pointer()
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
        div()
            .id(id)
            .h(px(50.0))
            .min_w(px(44.0))
            .px(px(8.0))
            .rounded(px(4.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .cursor_pointer()
            .text_color(theme.text_primary)
            .hover(move |s| s.bg(theme.hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, w, cx| on_click(this, w, cx)),
            )
            .child(lucide_icon(icon, 18.0, theme.accent))
            .child(div().text_size(px(10.5)).child(label))
            .into_any_element()
    }

    /// 电子表格模式 Ribbon 工具栏。
    pub(super) fn render_sheet_ribbon(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> AnyElement {
        let (style, frozen_rows, frozen_cols, show_grid, is_merged, has_filter) =
            match self.current_tab() {
                DocumentTab::Sheet(s) => (
                    s.active_cell_style(),
                    s.state.frozen_rows(s.active_sheet),
                    s.state.frozen_cols(s.active_sheet),
                    s.show_gridlines,
                    s.is_active_merged(),
                    s.auto_filter().is_some(),
                ),
                DocumentTab::Doc(_) => return div().into_any_element(),
            };
        let painter_active = self.format_painter.is_some();
        let painter_locked = self.format_painter_locked;

        let row = match self.ribbon_tab {
            RibbonTab::FormulasOrRefs => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "一键函数",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "fx-autosum",
                            LucideIcon::Sigma,
                            "自动求和",
                            theme,
                            |this, w, cx| {
                                if let DocumentTab::Sheet(s) = this.current_tab_mut()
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
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .gap(px(3.0))
                                        .child(Self::ribbon_small_btn(
                                            "fx-sum",
                                            "SUM",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=SUM(".into()), w, cx)
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-sumifs",
                                            "SUMIFS",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=SUMIFS(".into()), w, cx)
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-avg",
                                            "AVERAGE",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=AVERAGE(".into()), w, cx)
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-if",
                                            "IF",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=IF(".into()), w, cx)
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
                                            "fx-countif",
                                            "COUNTIF",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=COUNTIF(".into()), w, cx)
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-vlookup",
                                            "VLOOKUP",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=VLOOKUP(".into()), w, cx)
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-xlookup",
                                            "XLOOKUP",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=XLOOKUP(".into()), w, cx)
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-today",
                                            "TODAY()",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.commit_active_cell_input(
                                                    "=TODAY()".into(),
                                                    0,
                                                    0,
                                                    w,
                                                    cx,
                                                )
                                            },
                                            cx,
                                        )),
                                ),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "计算引擎",
                    theme,
                    Self::ribbon_tall_btn(
                        "fx-recalc",
                        LucideIcon::RefreshCw,
                        "立即重算",
                        theme,
                        |this, _, cx| {
                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                s.state.evaluate();
                                this.status_hint = "IronCalc 依赖图重算完成".to_string();
                            }
                            cx.notify();
                        },
                        cx,
                    ),
                )),
            RibbonTab::Data => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "排序",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "data-sort-asc",
                            LucideIcon::ArrowDownAZ,
                            "升序排序",
                            theme,
                            |this, w, cx| {
                                if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                    match s.sort_active_column(true) {
                                        Ok(n) => {
                                            this.status_hint =
                                                format!("已按当前列升序排序（变更 {n} 格）");
                                        }
                                        Err(e) => {
                                            this.status_hint = format!("排序失败: {e}");
                                        }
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
                                if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                    match s.sort_active_column(false) {
                                        Ok(n) => {
                                            this.status_hint =
                                                format!("已按当前列降序排序（变更 {n} 格）");
                                        }
                                        Err(e) => {
                                            this.status_hint = format!("排序失败: {e}");
                                        }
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
                    "筛选",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "data-filter-toggle",
                            LucideIcon::Filter,
                            if has_filter { "关闭筛选" } else { "自动筛选" },
                            theme,
                            |this, _, cx| {
                                if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                    let on = s.toggle_auto_filter();
                                    this.filter_popup_col = None;
                                    this.status_hint = if on {
                                        "已开启自动筛选（点击表头 ▾ 选择过滤值）".to_string()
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
                                .gap(px(3.0))
                                .child(Self::ribbon_small_btn(
                                    "data-filter-col",
                                    "筛选当前列",
                                    self.filter_popup_col.is_some(),
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            if s.auto_filter().is_none() {
                                                s.toggle_auto_filter();
                                            }
                                            this.filter_popup_col = Some(s.active_cell.col);
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_icon_btn(
                                    "data-filter-clear",
                                    LucideIcon::FilterX,
                                    "清除筛选",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            s.state.clear_all_filters(s.active_sheet);
                                            this.filter_popup_col = None;
                                            this.status_hint = "已清除全部列筛选条件".to_string();
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "数据可视化",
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
                                    "data-cf-bar",
                                    "数据条",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            s.add_cf_data_bar(ColorRgb::from_u32_rgb(0x1D6F42));
                                            this.status_hint = "已添加绿色数据条条件格式".to_string();
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "data-cf-scale",
                                    "三色阶",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            s.add_cf_color_scale();
                                            this.status_hint = "已添加三色阶热力图条件格式".to_string();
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
                                    "data-cf-avg",
                                    "高于均值",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            s.add_cf_highlight_above_average();
                                            this.status_hint = "已高亮选区高于平均值的数值".to_string();
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "data-cf-clear",
                                    "清除规则",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            s.clear_cf_in_selection();
                                            this.status_hint = "已清除选区条件格式规则".to_string();
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                )),
            RibbonTab::View => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "显示选项",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_icon_btn(
                            "view-gridlines",
                            LucideIcon::Grid3x3,
                            "网格线",
                            show_grid,
                            theme,
                            |this, _, cx| {
                                if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                    s.show_gridlines = !s.show_gridlines;
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_small_btn(
                            "view-zoom-100",
                            "100% 缩放",
                            false,
                            theme,
                            |this, _, cx| {
                                this.current_tab_mut().set_zoom(1.0);
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "4 象限冻结窗格",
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
                                    "view-freeze-row",
                                    "冻结首行",
                                    frozen_rows == 1 && frozen_cols == 0,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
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
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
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
                                .gap(px(3.0))
                                .child(Self::ribbon_small_btn(
                                    "view-freeze-cur",
                                    "冻结至当前格",
                                    frozen_rows > 0 && frozen_cols > 0,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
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
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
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
            _ => {
                // 默认渲染高信息密度“开始”核心功能区
                let fmt = style.number_format.as_deref().unwrap_or("");
                let format_painter_btn = div()
                    .id("rb-format-painter")
                    .h(px(23.0))
                    .px(px(7.0))
                    .rounded(px(4.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .cursor_pointer()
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
                            } else if let DocumentTab::Sheet(s) = this.current_tab() {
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
                        12.5,
                        if painter_active {
                            theme.accent
                        } else {
                            theme.text_primary
                        },
                    ))
                    .child(if painter_locked { "格式刷(锁)" } else { "格式刷" });

                div()
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .gap(px(2.0))
                    // 1. 剪贴板与格式刷
                    .child(Self::ribbon_group(
                        "剪贴板",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(3.0))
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
                    // 2. 字体与填充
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
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .h(px(22.0))
                                            .w(px(74.0))
                                            .px(px(6.0))
                                            .rounded(px(3.0))
                                            .bg(theme.surface_white)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .flex()
                                            .items_center()
                                            .text_size(px(11.0))
                                            .text_color(theme.text_primary)
                                            .child(
                                                if style.font_family == "SimSun" {
                                                    "宋体"
                                                } else {
                                                    &style.font_family
                                                }
                                                .to_string(),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .h(px(22.0))
                                            .w(px(36.0))
                                            .px(px(5.0))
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
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(3.0))
                                    .child(Self::ribbon_icon_btn(
                                        "rb-bold",
                                        LucideIcon::Bold,
                                        "",
                                        style.bold,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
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
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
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
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.toggle_underline();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "rb-fill-green",
                                        LucideIcon::PaintBucket,
                                        "绿",
                                        style.fill_color == Some(ColorRgb::from_u32_rgb(0xE8F3EC)),
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let cur = s.active_cell_style().fill_color;
                                                let target = ColorRgb::from_u32_rgb(0xE8F3EC);
                                                let _ = s.set_fill_color(if cur == Some(target) {
                                                    None
                                                } else {
                                                    Some(target)
                                                });
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-fill-yellow",
                                        "黄底",
                                        style.fill_color == Some(ColorRgb::from_u32_rgb(0xFFF7D6)),
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let cur = s.active_cell_style().fill_color;
                                                let target = ColorRgb::from_u32_rgb(0xFFF7D6);
                                                let _ = s.set_fill_color(if cur == Some(target) {
                                                    None
                                                } else {
                                                    Some(target)
                                                });
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
                    // 3. 对齐与合并居中
                    .child(Self::ribbon_group(
                        "对齐方式",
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
                                        "rb-align-left",
                                        LucideIcon::AlignLeft,
                                        "",
                                        style.h_align == HorizontalAlign::Left,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ =
                                                    s.set_horizontal_align(HorizontalAlign::Left);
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
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ =
                                                    s.set_horizontal_align(HorizontalAlign::Center);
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
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ =
                                                    s.set_horizontal_align(HorizontalAlign::Right);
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
                                    .child(Self::ribbon_icon_btn(
                                        "rb-merge-center",
                                        LucideIcon::TableCellsMerge,
                                        "合并",
                                        is_merged,
                                        theme,
                                        |this, w, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                match s.toggle_merge_center() {
                                                    Ok(true) => {
                                                        this.status_hint =
                                                            "已合并居中选中区域".to_string();
                                                    }
                                                    Ok(false) => {
                                                        this.status_hint =
                                                            "已取消合并单元格".to_string();
                                                    }
                                                    Err(e) => {
                                                        this.status_hint = format!("合并失败: {e}");
                                                    }
                                                }
                                            }
                                            this.sync_formula_bar_from_active_cell(Some(w), cx);
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "rb-wrap",
                                        LucideIcon::WrapText,
                                        "换行",
                                        style.wrap_text,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.toggle_wrap_text();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
                    // 4. 数字格式（含日期与增减小数位）
                    .child(Self::ribbon_group(
                        "数字",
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
                                        "rb-fmt-general",
                                        "常规",
                                        fmt.is_empty(),
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.set_number_format(None);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-fmt-currency",
                                        "¥",
                                        fmt.contains('¥'),
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.set_number_format(Some(
                                                    "\"¥\"#,##0.00".to_string(),
                                                ));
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
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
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
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ =
                                                    s.set_number_format(Some("#,##0.00".to_string()));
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
                                        "rb-fmt-date",
                                        "日期",
                                        fmt.contains("yyyy"),
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.set_number_format(Some(
                                                    "yyyy-mm-dd".to_string(),
                                                ));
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
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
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
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.adjust_decimals(false);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
                    // 5. 条件格式
                    .child(Self::ribbon_group(
                        "条件格式",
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
                                        "rb-cf-bar",
                                        LucideIcon::BarChart2,
                                        "数据条",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                s.add_cf_data_bar(ColorRgb::from_u32_rgb(0x1D6F42));
                                                this.status_hint = "已添加数据条条件格式".to_string();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-cf-scale",
                                        "色阶",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                s.add_cf_color_scale();
                                                this.status_hint = "已添加三色阶条件格式".to_string();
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
                                        "rb-cf-avg",
                                        "高于均值",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                s.add_cf_highlight_above_average();
                                                this.status_hint = "已高亮高于均值单元格".to_string();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-cf-clear",
                                        "清除",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                s.clear_cf_in_selection();
                                                this.status_hint = "已清除条件格式".to_string();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
                    // 6. 求和、排序、筛选与冻结
                    .child(Self::ribbon_group(
                        "分析与编辑",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(3.0))
                            .child(Self::ribbon_tall_btn(
                                "rb-autosum",
                                LucideIcon::Sigma,
                                "求和",
                                theme,
                                |this, w, cx| {
                                    if let DocumentTab::Sheet(s) = this.current_tab_mut()
                                        && let Ok(f) = s.apply_auto_sum()
                                    {
                                        this.status_hint = format!("已自动求和 {f}");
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
                                            .child(Self::ribbon_icon_btn(
                                                "rb-sort-asc",
                                                LucideIcon::ArrowDownAZ,
                                                "升序",
                                                false,
                                                theme,
                                                |this, w, cx| {
                                                    if let DocumentTab::Sheet(s) =
                                                        this.current_tab_mut()
                                                        && let Ok(n) = s.sort_active_column(true)
                                                    {
                                                        this.status_hint =
                                                            format!("已升序排序（变更 {n} 格）");
                                                    }
                                                    this.sync_formula_bar_from_active_cell(
                                                        Some(w),
                                                        cx,
                                                    );
                                                    cx.notify();
                                                },
                                                cx,
                                            ))
                                            .child(Self::ribbon_icon_btn(
                                                "rb-sort-desc",
                                                LucideIcon::ArrowDownZA,
                                                "降序",
                                                false,
                                                theme,
                                                |this, w, cx| {
                                                    if let DocumentTab::Sheet(s) =
                                                        this.current_tab_mut()
                                                        && let Ok(n) = s.sort_active_column(false)
                                                    {
                                                        this.status_hint =
                                                            format!("已降序排序（变更 {n} 格）");
                                                    }
                                                    this.sync_formula_bar_from_active_cell(
                                                        Some(w),
                                                        cx,
                                                    );
                                                    cx.notify();
                                                },
                                                cx,
                                            ))
                                            .child(Self::ribbon_icon_btn(
                                                "rb-filter",
                                                LucideIcon::Filter,
                                                "筛选",
                                                has_filter,
                                                theme,
                                                |this, _, cx| {
                                                    if let DocumentTab::Sheet(s) =
                                                        this.current_tab_mut()
                                                    {
                                                        let on = s.toggle_auto_filter();
                                                        this.filter_popup_col = None;
                                                        this.status_hint = if on {
                                                            "已开启自动筛选（点击表头 ▾ 过滤）"
                                                                .to_string()
                                                        } else {
                                                            "已关闭自动筛选".to_string()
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
                                            .flex_row()
                                            .gap(px(2.0))
                                            .child(Self::ribbon_icon_btn(
                                                "rb-freeze",
                                                LucideIcon::Snowflake,
                                                if frozen_rows > 0 || frozen_cols > 0 {
                                                    "取消冻结"
                                                } else {
                                                    "冻结"
                                                },
                                                frozen_rows > 0 || frozen_cols > 0,
                                                theme,
                                                |this, _, cx| {
                                                    if let DocumentTab::Sheet(s) =
                                                        this.current_tab_mut()
                                                    {
                                                        if s.state.frozen_rows(s.active_sheet) > 0
                                                            || s.state.frozen_cols(s.active_sheet) > 0
                                                        {
                                                            s.state.set_frozen_panes(
                                                                s.active_sheet,
                                                                0,
                                                                0,
                                                            );
                                                            this.status_hint =
                                                                "已取消冻结窗格".to_string();
                                                        } else {
                                                            let r = s.active_cell.row.max(1);
                                                            let c = s.active_cell.col;
                                                            s.state.set_frozen_panes(
                                                                s.active_sheet,
                                                                r,
                                                                c,
                                                            );
                                                            this.status_hint = format!(
                                                                "已冻结前 {r} 行、前 {c} 列"
                                                            );
                                                        }
                                                    }
                                                    cx.notify();
                                                },
                                                cx,
                                            ))
                                            .child(Self::ribbon_icon_btn(
                                                "rb-clear",
                                                LucideIcon::Eraser,
                                                "清除",
                                                false,
                                                theme,
                                                |this, w, cx| {
                                                    if let DocumentTab::Sheet(s) =
                                                        this.current_tab_mut()
                                                    {
                                                        let _ = s.clear_selection();
                                                    }
                                                    this.sync_formula_bar_from_active_cell(
                                                        Some(w),
                                                        cx,
                                                    );
                                                    cx.notify();
                                                },
                                                cx,
                                            )),
                                    ),
                            )
                            .into_any_element(),
                    ))
            }
        };

        row.into_any_element()
    }
}
