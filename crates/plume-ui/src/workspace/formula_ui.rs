//! 经典 WPS 风格 Excel 公式交互系统：自动求和下拉、全部分类函数下拉、「其他函数」二级级联菜单、「插入函数」搜索向导、实时参数高亮提示条与编辑栏彩色引用预览。

use gpui::{
    AnyElement, Context, Focusable, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent,
    Window, div, point, prelude::*, px, rgb, rgba,
};
use plume_sheet::{
    COMMON_FUNCTION_NAMES, CellCoord, CellRange, FormulaSuggestion, FunctionCategory,
    active_formula_call_at_cursor, all_formula_functions_sorted, extract_formula_references,
    formula_can_insert_cell_ref, functions_in_category, lookup_formula_function,
    search_formula_functions,
};

use crate::icons::{LucideIcon, lucide_icon};
use crate::sheet_canvas::FORMULA_REF_PALETTE;
use crate::theme::OfficeTheme;

use super::{DocumentTab, PlumeWorkspace, render_popup_scrollbar_indicator};

/// 当前展开的 WPS「公式」功能区下拉菜单类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FormulaMenuKind {
    /// 自动求和下拉（求和 / 平均值 / 计数 / 最大值 / 最小值 / 其他函数）。
    AutoSum,
    /// 函数分类下拉（`None` 表示「全部」，`Some(cat)` 表示对应分类）。
    Category(Option<FunctionCategory>),
    /// 「其他函数」二级级联下拉（统计 / 工程 / 信息）。
    MoreFunctions { active_sub: FunctionCategory },
}

/// 公式功能区下拉菜单状态与定位锚点。
#[derive(Debug, Clone, Copy)]
pub(super) struct FormulaMenuState {
    pub kind: FormulaMenuKind,
    pub anchor_x: f32,
    pub anchor_y: f32,
}

impl PlumeWorkspace {
    /// 打开或切换 WPS「公式」功能区分类下拉菜单。
    pub(super) fn toggle_formula_menu(
        &mut self,
        kind: FormulaMenuKind,
        anchor_x: f32,
        anchor_y: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.file_menu_open = false;
        self.ribbon_popup = None;
        self.context_menu = None;
        self.filter_popup_col = None;

        let same_kind = self.formula_menu.is_some_and(|m| match (m.kind, kind) {
            (FormulaMenuKind::AutoSum, FormulaMenuKind::AutoSum) => true,
            (FormulaMenuKind::Category(a), FormulaMenuKind::Category(b)) => a == b,
            (FormulaMenuKind::MoreFunctions { .. }, FormulaMenuKind::MoreFunctions { .. }) => true,
            _ => false,
        });
        if same_kind {
            self.formula_menu = None;
            self.restore_primary_focus(window, cx);
            cx.notify();
            return;
        }

        self.formula_menu_scroll.set_offset(point(px(0.0), px(0.0)));
        self.formula_menu = Some(FormulaMenuState {
            kind,
            anchor_x,
            anchor_y,
        });
        cx.notify();
    }

    /// 打开 WPS「插入函数」搜索与分类向导弹窗。
    pub(super) fn open_insert_function_dialog(
        &mut self,
        initial_category: Option<FunctionCategory>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.formula_menu = None;
        self.file_menu_open = false;
        self.ribbon_popup = None;
        self.context_menu = None;
        self.formula_dialog_open = true;
        self.formula_dialog_category = initial_category;
        self.formula_dialog_scroll
            .set_offset(point(px(0.0), px(0.0)));
        self.formula_dialog_search
            .update(cx, |inp, cx| inp.set_text("", Some(window), cx));
        let list = search_formula_functions("", initial_category);
        if let Some(first) = list.first() {
            self.formula_dialog_selected = first.name;
        }
        let h = self.formula_dialog_search.focus_handle(cx);
        window.focus(&h, cx);
        window.prevent_default();
        cx.notify();
    }

    /// 记录最近使用过的函数名（置顶显示于「常用函数 ▾」下拉菜单）。
    pub(super) fn record_recent_function(&mut self, name: &'static str) {
        self.recent_functions.retain(|&n| n != name);
        self.recent_functions.insert(0, name);
        self.recent_functions.truncate(8);
    }

    /// 智能自动汇总（求和 / 平均值 / 计数 / 最大值 / 最小值），交互体验与 Excel / WPS 完全一致：
    /// 1. 若多格数值选区被框选且下方/右侧为空，直接写入汇总公式到紧邻空单元格；
    /// 2. 若已在编辑同一个汇总公式，再次点击直接确认提交；
    /// 3. 若活动格为空，自动探测上方/左侧连续数值区并进入交互高亮态（自动选中区域参数，可直接 Enter 确认或拖选改写区域）。
    pub(super) fn start_interactive_auto_func(
        &mut self,
        func_name: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.formula_menu = None;
        self.record_recent_function(func_name);

        let cur_text = self.formula_input.read(cx).text().to_string();
        let prefix = format!("={func_name}(");
        if self.cell_editing && cur_text.to_ascii_uppercase().starts_with(&prefix) {
            self.commit_active_cell_input(cur_text, 1, 0, window, cx);
            return;
        }

        // 若用户已框选多格数据区（且均为非空数值），自动在下方或右侧相邻空格写入并立即求值
        let multi_target: Option<(CellCoord, String)> = match self.current_tab() {
            Some(DocumentTab::Sheet(sheet)) if !sheet.selection.is_single() => {
                let (tl, br) = sheet.selection.normalized();
                let stats = sheet.selection_stats();
                if stats.numeric_count > 0 {
                    let target = if br.row > tl.row && tl.col == br.col {
                        CellCoord::new(br.row + 1, tl.col)
                    } else if br.col > tl.col && tl.row == br.row {
                        CellCoord::new(tl.row, br.col + 1)
                    } else {
                        CellCoord::new(br.row + 1, br.col)
                    };
                    let rng = CellRange::new(tl, br).to_a1();
                    Some((target, format!("={func_name}({rng})")))
                } else {
                    None
                }
            }
            _ => None,
        };

        if let Some((target, formula)) = multi_target {
            if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
                sheet.active_cell = target;
                sheet.selection = CellRange::single(target);
                if sheet.commit_cell_edit(target, formula.clone()).is_ok() {
                    self.status_hint = format!("已在 {} 插入公式 {formula}", target.to_a1());
                }
            }
            self.record_wal(
                "auto_func",
                serde_json::json!({ "cell": target.to_a1(), "formula": formula }),
            );
            self.sync_formula_bar_from_active_cell(Some(window), cx);
            window.focus(&self.workspace_focus, cx);
            cx.notify();
            return;
        }

        // 单格触发：推导相邻数值区域并进入可交互彩框编辑态（Enter 确认，鼠标拖选可即时更改区域）
        let (coord, suggested) = match self.current_tab() {
            Some(DocumentTab::Sheet(sheet)) => {
                (sheet.active_cell, sheet.suggest_auto_func(func_name))
            }
            _ => return,
        };
        self.editing_coord = coord;
        self.set_cell_editing(true, cx);
        self.formula_ac_index = 0;

        let open_pos = suggested.find('(').map(|p| p + 1).unwrap_or(suggested.len());
        let close_pos = suggested.rfind(')').unwrap_or(suggested.len());
        self.formula_input.update(cx, |input, cx| {
            if close_pos > open_pos {
                // 自动选中参数区域（如 E3:E7），用户可直接回车确认或拖拽任意新区域替换
                input.set_text_with_selection(suggested.clone(), open_pos..close_pos, Some(window), cx);
            } else {
                // 无相邻数值时将光标落在括号内（如 =SUM(|)），便于直接点击或拖选单元格
                input.set_text_with_cursor(suggested.clone(), open_pos, Some(window), cx);
            }
        });
        let handle = self.formula_input.focus_handle(cx);
        window.focus(&handle, cx);
        window.prevent_default();
        self.status_hint = format!("已生成 {suggested}（按 Enter 确认，或直接点选/框选单元格修改范围）");
        cx.notify();
    }

    /// 插入指定函数到当前公式编辑框（支持嵌套插入如 `=IF(SUM(`，并在单元格与编辑栏同步高亮提示参数）。
    pub(super) fn insert_formula_function_call(
        &mut self,
        func_name: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.formula_menu = None;
        self.formula_dialog_open = false;
        self.formula_ac_index = 0;
        self.record_recent_function(func_name);

        let zero_arg = lookup_formula_function(func_name).is_some_and(|f| f.params.is_empty());
        let insert_snippet = if zero_arg {
            format!("{func_name}()")
        } else {
            format!("{func_name}(")
        };

        let in_formula = (self.cell_editing
            || self.formula_input.focus_handle(cx).is_focused(window))
            && self.formula_input.read(cx).text().trim_start().starts_with('=');

        if in_formula {
            let cur = self.formula_input.read(cx).text().to_string();
            let cursor = self.formula_input.read(cx).cursor_offset();
            let insert_at = formula_can_insert_cell_ref(&cur, cursor)
                .map(|r| r.start..r.end)
                .unwrap_or(cursor..cursor);
            let next = format!(
                "{}{insert_snippet}{}",
                &cur[..insert_at.start],
                &cur[insert_at.end..]
            );
            let next_cursor = insert_at.start + insert_snippet.len();
            self.formula_input.update(cx, |inp, cx| {
                inp.set_text_with_cursor(next, next_cursor, Some(window), cx);
            });
            let handle = self.formula_input.focus_handle(cx);
            window.focus(&handle, cx);
            window.prevent_default();
        } else {
            let initial = format!("={insert_snippet}");
            self.begin_cell_edit(Some(initial), window, cx);
        }

        self.status_hint = format!("已插入函数 {func_name}（可直接点选/拖选单元格输入参数，按 Enter 计算）");
        cx.notify();
    }

    // ==================== 区域 2：「公式」页签 WPS 专用按钮控件 ====================

    /// WPS 经典分体式「自动求和 ▾」大按钮（上半点击立即智能求和，下半点击展开 5 大汇总函数菜单）。
    pub(super) fn wps_autosum_split_btn(
        &self,
        id_apply: &'static str,
        id_drop: &'static str,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_open = self
            .formula_menu
            .is_some_and(|m| matches!(m.kind, FormulaMenuKind::AutoSum));
        div()
            .h(px(48.0))
            .min_w(px(54.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(if is_open {
                theme.accent
            } else {
                rgba(0x00000000)
            })
            .bg(if is_open {
                theme.accent_tint
            } else {
                rgba(0x00000000)
            })
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .overflow_hidden()
            .child(
                div()
                    .id(id_apply)
                    .w_full()
                    .h(px(27.0))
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
                            this.start_interactive_auto_func("SUM", w, cx);
                        }),
                    )
                    .child(lucide_icon(LucideIcon::Sigma, 18.0, rgb(0x2B6CB0))),
            )
            .child(
                div()
                    .id(id_drop)
                    .w_full()
                    .h(px(19.0))
                    .px(px(4.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(2.0))
                    .cursor_pointer()
                    .text_size(px(10.5))
                    .text_color(if is_open {
                        theme.accent
                    } else {
                        theme.text_primary
                    })
                    .hover(move |s| s.bg(theme.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            let ax = (f32::from(ev.position.x) - 24.0).max(8.0);
                            this.toggle_formula_menu(FormulaMenuKind::AutoSum, ax, 108.0, w, cx);
                        }),
                    )
                    .child("自动求和")
                    .child(lucide_icon(LucideIcon::ChevronDown, 9.0, theme.text_secondary)),
            )
    }

    /// WPS 经典彩色书本徽标函数分类下拉大按钮（常用函数 / 全部 / 财务 / 逻辑 / 文本 / 日期和时间 / 查找与引用 / 数学和三角 / 其他函数）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn wps_formula_cat_btn(
        &self,
        id: &'static str,
        badge_bg: u32,
        badge_glyph: &'static str,
        label: &'static str,
        menu_kind: FormulaMenuKind,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_open = self.formula_menu.is_some_and(|m| match (m.kind, menu_kind) {
            (FormulaMenuKind::Category(a), FormulaMenuKind::Category(b)) => a == b,
            (FormulaMenuKind::MoreFunctions { .. }, FormulaMenuKind::MoreFunctions { .. }) => true,
            _ => false,
        });
        div()
            .id(id)
            .h(px(48.0))
            .px(px(6.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(if is_open {
                theme.accent
            } else {
                rgba(0x00000000)
            })
            .bg(if is_open {
                theme.accent_tint
            } else {
                rgba(0x00000000)
            })
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(3.0))
            .cursor_pointer()
            .hover(move |s| s.bg(theme.hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    w.prevent_default();
                    let ax = (f32::from(ev.position.x) - 28.0).max(8.0);
                    this.toggle_formula_menu(menu_kind, ax, 108.0, w, cx);
                }),
            )
            // 仿 WPS 彩色函数书本图标
            .child(
                div()
                    .w(px(21.0))
                    .h(px(22.0))
                    .rounded(px(3.0))
                    .bg(rgb(badge_bg))
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .child(div().w(px(3.5)).h_full().bg(rgba(0x00000024)))
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(gpui::white())
                            .child(badge_glyph),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(1.5))
                    .text_size(px(10.5))
                    .text_color(if is_open {
                        theme.accent
                    } else {
                        theme.text_primary
                    })
                    .child(label)
                    .child(lucide_icon(LucideIcon::ChevronDown, 9.0, theme.text_secondary)),
            )
    }

    // ==================== 编辑栏彩色引用同步预览（与网格彩框颜色一致） ====================

    /// 渲染带单元格引用彩色高亮的公式栏同步文本（原位编辑时在顶部公式栏呈现与截图一致的蓝色/橙色引用底块）。
    pub(super) fn render_colored_formula_preview(
        &self,
        formula: &str,
        theme: OfficeTheme,
    ) -> AnyElement {
        if !formula.trim_start().starts_with('=') {
            return div()
                .size_full()
                .flex()
                .items_center()
                .text_size(px(12.5))
                .text_color(theme.text_primary)
                .child(formula.to_string())
                .into_any_element();
        }
        let refs = extract_formula_references(formula);
        if refs.is_empty() {
            return div()
                .size_full()
                .flex()
                .items_center()
                .text_size(px(12.5))
                .text_color(theme.text_primary)
                .child(formula.to_string())
                .into_any_element();
        }

        let mut row = div()
            .size_full()
            .flex()
            .flex_row()
            .items_center()
            .overflow_hidden()
            .text_size(px(12.5));
        let mut pos = 0usize;
        for href in refs {
            let rs = href.span.start.min(formula.len());
            let re = href.span.end.min(formula.len());
            if rs < pos || re <= rs {
                continue;
            }
            if rs > pos {
                row = row.child(
                    div()
                        .text_color(theme.text_primary)
                        .child(formula[pos..rs].to_string()),
                );
            }
            let (fg_hex, bg_hex) =
                FORMULA_REF_PALETTE[href.color_index % FORMULA_REF_PALETTE.len()];
            row = row.child(
                div()
                    .px(px(1.5))
                    .rounded(px(2.0))
                    .bg(rgba(bg_hex))
                    .text_color(rgb(fg_hex))
                    .font_weight(FontWeight::MEDIUM)
                    .child(formula[rs..re].to_string()),
            );
            pos = re;
        }
        if pos < formula.len() {
            row = row.child(
                div()
                    .text_color(theme.text_primary)
                    .child(formula[pos..].to_string()),
            );
        }
        row.into_any_element()
    }

    // ==================== 浮层 1：WPS「公式」功能区下拉菜单（含三级联） ====================

    /// 渲染当前展开的 WPS 公式功能区下拉菜单（点击空白区域自动关闭）。
    pub(super) fn render_formula_menu_overlay(
        &self,
        menu: FormulaMenuState,
        theme: OfficeTheme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let vp_w = f32::from(window.viewport_size().width).max(640.0);
        let panel_w = match menu.kind {
            FormulaMenuKind::AutoSum => 162.0,
            FormulaMenuKind::Category(_) => 264.0,
            FormulaMenuKind::MoreFunctions { .. } => 378.0,
        };
        let left = menu.anchor_x.clamp(8.0, (vp_w - panel_w - 8.0).max(8.0));
        let top = menu.anchor_y;

        let panel = match menu.kind {
            FormulaMenuKind::AutoSum => self.build_autosum_menu(theme, cx),
            FormulaMenuKind::Category(cat_opt) => self.build_category_menu(cat_opt, theme, cx),
            FormulaMenuKind::MoreFunctions { active_sub } => {
                self.build_more_functions_cascade_menu(active_sub, theme, cx)
            }
        };

        div()
            .id("formula-menu-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_scroll(|_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.formula_menu = None;
                    this.restore_primary_focus(w, cx);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, w, cx| {
                    this.formula_menu = None;
                    this.restore_primary_focus(w, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, w, cx| {
                        cx.stop_propagation();
                        w.prevent_default();
                    })
                    .child(panel),
            )
            .into_any_element()
    }

    /// 构造 WPS 截图 1「自动求和 ▾」下拉菜单（求和 / 平均值 / 计数 / 最大值 / 最小值 / 其他函数）。
    fn build_autosum_menu(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> AnyElement {
        let is_dark = theme.appearance.is_dark();
        let items: &[(&str, &str, &str, u32)] = if is_dark {
            &[
                ("Σ", "求和(S)", "SUM", 0x60A5FA),
                ("Avg", "平均值(A)", "AVERAGE", 0x4ADE80),
                ("cnt", "计数(C)", "COUNT", 0x94A3B8),
                ("Max", "最大值(M)", "MAX", 0xFB923C),
                ("Min", "最小值(I)", "MIN", 0xC084FC),
            ]
        } else {
            &[
                ("Σ", "求和(S)", "SUM", 0x2B6CB0),
                ("Avg", "平均值(A)", "AVERAGE", 0x1D6F42),
                ("cnt", "计数(C)", "COUNT", 0x475569),
                ("Max", "最大值(M)", "MAX", 0xB45309),
                ("Min", "最小值(I)", "MIN", 0x6D28D9),
            ]
        };

        let mut list = div()
            .id("autosum-dropdown")
            .w(px(168.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(5.0))
            .shadow_lg()
            .py(px(4.0))
            .flex()
            .flex_col();

        for (i, &(badge, label, fn_name, badge_color)) in items.iter().enumerate() {
            list = list.child(
                div()
                    .id(("autosum-item", i))
                    .h(px(28.0))
                    .px(px(10.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(9.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.accent_tint))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            this.start_interactive_auto_func(fn_name, w, cx);
                        }),
                    )
                    .child(
                        div()
                            .w(px(30.0))
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(badge_color))
                            .child(badge),
                    )
                    .child(
                        div()
                            .whitespace_nowrap()
                            .text_size(px(12.0))
                            .text_color(theme.text_primary)
                            .child(label),
                    ),
            );
        }

        list = list
            .child(div().h(px(1.0)).w_full().bg(theme.border_subtle).my(px(3.0)))
            .child(
                div()
                    .id("autosum-more-fn")
                    .h(px(28.0))
                    .px(px(10.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(9.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.accent_tint))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            this.open_insert_function_dialog(Some(FunctionCategory::Common), w, cx);
                        }),
                    )
                    .child(
                        div()
                            .w(px(30.0))
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_secondary)
                            .child("fx"),
                    )
                    .child(
                        div()
                            .whitespace_nowrap()
                            .text_size(px(12.0))
                            .text_color(theme.text_primary)
                            .child("其他函数(F)..."),
                    ),
            );

        list.into_any_element()
    }

    /// 构造 WPS 截图 2 分类函数下拉列表（常用函数 / 全部 / 财务 / 逻辑 / 文本 / 日期和时间 / 查找与引用 / 数学和三角）。
    fn build_category_menu(
        &self,
        category: Option<FunctionCategory>,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut funcs: Vec<FormulaSuggestion> = match category {
            Some(FunctionCategory::Common) => {
                // 优先置顶最近使用的函数，再补齐默认高频常用函数
                let mut seen: Vec<&'static str> = Vec::new();
                let mut out = Vec::new();
                for &name in &self.recent_functions {
                    if !seen.contains(&name)
                        && let Some(f) = lookup_formula_function(name)
                    {
                        seen.push(f.name);
                        out.push(f);
                    }
                }
                for &name in COMMON_FUNCTION_NAMES {
                    if !seen.contains(&name)
                        && let Some(f) = lookup_formula_function(name)
                    {
                        seen.push(f.name);
                        out.push(f);
                    }
                }
                out
            }
            Some(cat) => functions_in_category(cat),
            None => all_formula_functions_sorted(),
        };
        if funcs.is_empty() {
            funcs = all_formula_functions_sorted();
        }

        let mut rows_col = div().flex().flex_col().w_full().py(px(3.0));
        let item_count = funcs.len();

        for (i, item) in funcs.into_iter().enumerate() {
            let fn_name = item.name;
            rows_col = rows_col.child(
                div()
                    .id(("fx-cat-opt", i))
                    .h(px(27.0))
                    .flex_shrink_0()
                    .pl(px(12.0))
                    .pr(px(18.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.accent_tint))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            this.insert_formula_function_call(fn_name, w, cx);
                        }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .whitespace_nowrap()
                            .child(item.name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.5))
                            .text_color(theme.text_muted)
                            .child(item.description),
                    ),
            );
        }

        let list_h = ((item_count as f32) * 27.0 + 6.0).clamp(110.0, 330.0);
        let mut scroll_wrap = div()
            .relative()
            .w_full()
            .h(px(list_h))
            .overflow_hidden()
            .child(
                div()
                    .id("fx-cat-scroll-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.formula_menu_scroll)
                    .child(rows_col),
            );
        if let Some(sb) = render_popup_scrollbar_indicator(&self.formula_menu_scroll, list_h) {
            scroll_wrap = scroll_wrap.child(sb);
        }

        div()
            .w(px(264.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(5.0))
            .shadow_lg()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(scroll_wrap)
            .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
            .child(
                div()
                    .id("fx-cat-open-wizard")
                    .h(px(30.0))
                    .px(px(12.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            this.open_insert_function_dialog(category, w, cx);
                        }),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_secondary)
                            .child("fx"),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_primary)
                            .child("插入函数(F)..."),
                    ),
            )
            .into_any_element()
    }

    /// 构造 WPS 截图 3「其他函数 ▾」二级级联菜单（左侧：统计/工程/信息；右侧：滚动函数列表 + 插入函数）。
    fn build_more_functions_cascade_menu(
        &self,
        active_sub: FunctionCategory,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut left_col = div()
            .w(px(110.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(5.0))
            .shadow_lg()
            .py(px(4.0))
            .flex()
            .flex_col();

        for (i, &(sub_cat, label)) in FunctionCategory::more_subcategories().iter().enumerate() {
            let active = sub_cat == active_sub;
            let icon = match sub_cat {
                FunctionCategory::Statistical => LucideIcon::BarChart2,
                FunctionCategory::Engineering => LucideIcon::FileCode2,
                _ => LucideIcon::Info,
            };
            let icon_color = match sub_cat {
                FunctionCategory::Statistical => rgb(0x2563EB),
                FunctionCategory::Engineering => rgb(0xD97706),
                _ => rgb(0x0D9488),
            };
            left_col = left_col.child(
                div()
                    .id(("fx-more-sub", i))
                    .h(px(30.0))
                    .px(px(10.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .when(active, |d| d.bg(theme.accent_tint))
                    .when(!active, |d| d.hover(move |s| s.bg(theme.hover_bg)))
                    .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                        if let Some(m) = this.formula_menu.as_mut()
                            && m.kind
                                != (FormulaMenuKind::MoreFunctions {
                                    active_sub: sub_cat,
                                })
                        {
                            m.kind = FormulaMenuKind::MoreFunctions {
                                active_sub: sub_cat,
                            };
                            this.formula_menu_scroll.set_offset(point(px(0.0), px(0.0)));
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            if let Some(m) = this.formula_menu.as_mut() {
                                m.kind = FormulaMenuKind::MoreFunctions {
                                    active_sub: sub_cat,
                                };
                            }
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(12.0))
                            .text_color(if active {
                                theme.accent
                            } else {
                                theme.text_primary
                            })
                            .child(lucide_icon(icon, 13.0, icon_color))
                            .child(label),
                    )
                    .child(lucide_icon(
                        LucideIcon::ChevronRight,
                        11.0,
                        theme.text_muted,
                    )),
            );
        }

        let funcs = functions_in_category(active_sub);
        let item_count = funcs.len();
        let mut right_rows = div().flex().flex_col().w_full().py(px(3.0));

        for (i, item) in funcs.into_iter().enumerate() {
            let fn_name = item.name;
            right_rows = right_rows.child(
                div()
                    .id(("fx-more-item", i))
                    .h(px(27.0))
                    .flex_shrink_0()
                    .pl(px(12.0))
                    .pr(px(18.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.accent_tint))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            this.insert_formula_function_call(fn_name, w, cx);
                        }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .whitespace_nowrap()
                            .child(item.name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(10.5))
                            .text_color(theme.text_muted)
                            .child(item.description),
                    ),
            );
        }

        let right_h = ((item_count as f32) * 27.0 + 6.0).clamp(110.0, 340.0);
        let mut right_wrap = div()
            .relative()
            .w_full()
            .h(px(right_h))
            .overflow_hidden()
            .child(
                div()
                    .id("fx-more-right-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.formula_menu_scroll)
                    .child(right_rows),
            );
        if let Some(sb) = render_popup_scrollbar_indicator(&self.formula_menu_scroll, right_h) {
            right_wrap = right_wrap.child(sb);
        }

        let right_col = div()
            .w(px(264.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(5.0))
            .shadow_lg()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(right_wrap)
            .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
            .child(
                div()
                    .id("fx-more-open-wizard")
                    .h(px(30.0))
                    .px(px(12.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            this.open_insert_function_dialog(Some(active_sub), w, cx);
                        }),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_secondary)
                            .child("fx"),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_primary)
                            .child("插入函数(F)..."),
                    ),
            );

        div()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(2.0))
            .child(left_col)
            .child(right_col)
            .into_any_element()
    }

    // ==================== 浮层 2：WPS 截图 4 实时公式参数悬浮提示条 ====================

    /// 渲染公式编辑态的实时函数参数高亮提示条（精准加粗当前光标所在参数，样式贴合经典 WPS 暖黄提示框）。
    pub(super) fn render_formula_param_tooltip(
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
        let active_call = active_formula_call_at_cursor(text, cursor)?;

        let func = active_call.func;
        let top_offset = 32.0 + if self.ribbon_collapsed { 0.0 } else { 78.0 } + 28.0 + 30.0;

        let (tip_bg, tip_border, tip_fg, tip_desc_fg, active_pill_fg) =
            if theme.appearance.is_dark() {
                (
                    rgb(0x282E3A),
                    theme.border_subtle,
                    theme.text_primary,
                    theme.text_secondary,
                    gpui::white().into(),
                )
            } else {
                (
                    rgb(0xFFFDF2),
                    rgb(0x9A9A86),
                    rgb(0x1F2329),
                    rgb(0x5B6068),
                    rgb(0x0F172A),
                )
            };

        let mut sig_row = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_wrap()
            .text_size(px(12.0))
            .text_color(tip_fg)
            .child(
                div()
                    .when(active_call.active_param_index.is_none(), |d| {
                        d.font_weight(FontWeight::BOLD).text_color(theme.accent)
                    })
                    .when(active_call.active_param_index.is_some(), |d| {
                        d.font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(func.name),
            )
            .child(" (");

        for (idx, &param) in func.params.iter().enumerate() {
            if idx > 0 {
                sig_row = sig_row.child(", ");
            }
            let is_active = active_call.active_param_index.is_some_and(|p_idx| {
                if p_idx < func.params.len() {
                    p_idx == idx
                } else {
                    // 变长参数函数（如 SUM(数值1, [数值2], ...)）超出声明个数时高亮最后一项
                    idx + 1 == func.params.len()
                }
            });
            sig_row = sig_row.child(
                div()
                    .when(is_active, |d| {
                        d.font_weight(FontWeight::BOLD)
                            .text_color(active_pill_fg)
                            .px(px(2.0))
                            .rounded(px(2.0))
                            .bg(theme.accent_tint)
                    })
                    .child(param),
            );
        }
        sig_row = sig_row.child(")");

        Some(
            div()
                .id("formula-param-tooltip")
                .absolute()
                .top(px(top_offset))
                .left(px(164.0))
                .max_w(px(620.0))
                .occlude()
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .px(px(10.0))
                .py(px(5.0))
                .bg(tip_bg)
                .border_1()
                .border_color(tip_border)
                .rounded(px(4.0))
                .shadow_md()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .on_mouse_down(MouseButton::Left, |_, w, cx| {
                    cx.stop_propagation();
                    w.prevent_default();
                })
                .child(sig_row)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .text_size(px(10.5))
                        .text_color(tip_desc_fg)
                        .child(func.description)
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme.accent)
                                .child("点选/拖选单元格插入引用 · F4 切换$"),
                        ),
                )
                .into_any_element(),
        )
    }

    // ==================== 浮层 3：WPS「插入函数」搜索与分类向导弹窗 ====================

    /// 渲染 WPS 风格「插入函数」弹窗（支持中英文关键字检索、10 大分类切换、签名预览与双击/回车一键插入）。
    pub(super) fn render_insert_function_dialog(
        &self,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = self.formula_dialog_search.read(cx).text().to_string();
        let results = search_formula_functions(&query, self.formula_dialog_category);
        let selected_fn = results
            .iter()
            .copied()
            .find(|f| f.name == self.formula_dialog_selected)
            .or_else(|| results.first().copied());

        // 分类筛选标签条（全部 + 10 大 WPS 分类）
        let mut cat_bar = div().flex().flex_row().flex_wrap().gap(px(4.0));
        let pill_active_bg = if theme.appearance.is_dark() {
            rgb(0x238652)
        } else {
            theme.accent
        };
        let pill_active_hover = if theme.appearance.is_dark() {
            rgb(0x2BA062)
        } else {
            theme.accent_hover
        };
        let all_active = self.formula_dialog_category.is_none();
        cat_bar = cat_bar.child(
            div()
                .id("fxdlg-cat-all")
                .h(px(22.0))
                .px(px(8.0))
                .rounded(px(11.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(11.0))
                .when(all_active, |d| {
                    d.bg(pill_active_bg)
                        .text_color(gpui::white())
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!all_active, |d| {
                    d.bg(theme.header_bg)
                        .text_color(theme.text_secondary)
                        .hover(move |s| s.bg(theme.hover_bg))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, w, cx| {
                        cx.stop_propagation();
                        w.prevent_default();
                        this.formula_dialog_category = None;
                        cx.notify();
                    }),
                )
                .child("全部"),
        );
        for (i, &cat) in FunctionCategory::all().iter().enumerate() {
            let active = self.formula_dialog_category == Some(cat);
            cat_bar = cat_bar.child(
                div()
                    .id(("fxdlg-cat", i))
                    .h(px(22.0))
                    .px(px(8.0))
                    .rounded(px(11.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .when(active, |d| {
                        d.bg(pill_active_bg)
                            .text_color(gpui::white())
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!active, |d| {
                        d.bg(theme.header_bg)
                            .text_color(theme.text_secondary)
                            .hover(move |s| s.bg(theme.hover_bg))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            this.formula_dialog_category = Some(cat);
                            let q = this.formula_dialog_search.read(cx).text().to_string();
                            if let Some(first) = search_formula_functions(&q, Some(cat)).first() {
                                this.formula_dialog_selected = first.name;
                            }
                            cx.notify();
                        }),
                    )
                    .child(cat.display_name()),
            );
        }

        // 函数结果列表
        let mut fn_rows = div().flex().flex_col().w_full().py(px(3.0));

        if results.is_empty() {
            fn_rows = fn_rows.child(
                div()
                    .p_4()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child("未匹配到符合条件的函数，可清空关键词或切换至「全部」分类"),
            );
        } else {
            for (i, item) in results.iter().copied().enumerate() {
                let is_sel = selected_fn.is_some_and(|s| s.name == item.name);
                let fn_name = item.name;
                fn_rows = fn_rows.child(
                    div()
                        .id(("fxdlg-row", i))
                        .h(px(28.0))
                        .flex_shrink_0()
                        .pl(px(10.0))
                        .pr(px(18.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .cursor_pointer()
                        .when(is_sel, |d| d.bg(theme.accent_tint))
                        .when(!is_sel, |d| d.hover(move |s| s.bg(theme.hover_bg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                                cx.stop_propagation();
                                w.prevent_default();
                                this.formula_dialog_selected = fn_name;
                                if ev.click_count >= 2 {
                                    this.insert_formula_function_call(fn_name, w, cx);
                                } else {
                                    cx.notify();
                                }
                            }),
                        )
                        .child(
                            div()
                                .w(px(112.0))
                                .flex_shrink_0()
                                .text_size(px(12.0))
                                .font_weight(if is_sel {
                                    FontWeight::BOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if is_sel {
                                    theme.accent
                                } else {
                                    theme.text_primary
                                })
                                .child(item.name),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(11.0))
                                .text_color(theme.text_secondary)
                                .child(item.description),
                        ),
                );
            }
        }

        let mut fn_list = div()
            .relative()
            .h(px(192.0))
            .w_full()
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(5.0))
            .overflow_hidden()
            .child(
                div()
                    .id("fxdlg-fn-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.formula_dialog_scroll)
                    .child(fn_rows),
            );
        if let Some(sb) = render_popup_scrollbar_indicator(&self.formula_dialog_scroll, 192.0) {
            fn_list = fn_list.child(sb);
        }

        let confirm_target = selected_fn.map(|f| f.name);

        div()
            .id("insert-fn-dialog-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .bg(rgba(0x0F172A48))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.formula_dialog_open = false;
                    this.restore_primary_focus(w, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("insert-fn-dialog-card")
                    .w(px(480.0))
                    .bg(theme.surface_white)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .rounded(px(10.0))
                    .shadow_lg()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .on_mouse_down(MouseButton::Left, |_, w, cx| {
                        cx.stop_propagation();
                        w.prevent_default();
                    })
                    // 标题栏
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
                                    .gap(px(6.0))
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(lucide_icon(
                                        LucideIcon::SquareFunction,
                                        16.0,
                                        theme.accent,
                                    ))
                                    .child("插入函数"),
                            )
                            .child(
                                div()
                                    .id("fxdlg-close")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            this.formula_dialog_open = false;
                                            this.restore_primary_focus(w, cx);
                                            cx.notify();
                                        }),
                                    )
                                    .child(lucide_icon(LucideIcon::X, 14.0, theme.text_muted)),
                            ),
                    )
                    // 搜索栏
                    .child(
                        div()
                            .h(px(30.0))
                            .px(px(8.0))
                            .rounded(px(5.0))
                            .bg(theme.ribbon_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(lucide_icon(LucideIcon::Search, 13.5, theme.text_muted))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(self.formula_dialog_search.clone()),
                            ),
                    )
                    // 分类胶囊栏
                    .child(cat_bar)
                    // 候选列表
                    .child(fn_list)
                    // 当前选中函数签名与说明区
                    .child(
                        div()
                            .w_full()
                            .p(px(10.0))
                            .rounded(px(6.0))
                            .bg(theme.header_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.accent)
                                    .child(
                                        selected_fn
                                            .map(|f| f.signature)
                                            .unwrap_or("请选择一个函数"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(
                                        selected_fn
                                            .map(|f| f.description)
                                            .unwrap_or("双击函数或点击「确定」即可插入并进入交互式引用模式"),
                                    ),
                            ),
                    )
                    // 底部确认按钮
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .child(format!("共匹配 {} 个内置函数（双击即可插入）", results.len())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .id("fxdlg-cancel")
                                            .h(px(28.0))
                                            .px(px(14.0))
                                            .rounded(px(5.0))
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .text_size(px(12.0))
                                            .text_color(theme.text_primary)
                                            .hover(move |s| s.bg(theme.hover_bg))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, w, cx| {
                                                    this.formula_dialog_open = false;
                                                    this.restore_primary_focus(w, cx);
                                                    cx.notify();
                                                }),
                                            )
                                            .child("取消"),
                                    )
                                    .child(
                                        div()
                                            .id("fxdlg-confirm")
                                            .h(px(28.0))
                                            .px(px(16.0))
                                            .rounded(px(5.0))
                                            .bg(pill_active_bg)
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(gpui::white())
                                            .hover(move |s| s.bg(pill_active_hover))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, w, cx| {
                                                    cx.stop_propagation();
                                                    w.prevent_default();
                                                    if let Some(fn_name) = confirm_target {
                                                        this.insert_formula_function_call(
                                                            fn_name, w, cx,
                                                        );
                                                    }
                                                }),
                                            )
                                            .child("确定"),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }
}
