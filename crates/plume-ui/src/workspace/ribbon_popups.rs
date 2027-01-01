//! 经典 WPS 风格功能区下拉选择器：字体下拉（最近使用/主题字体/全部系统字体）、中英字号下拉与 10×6 主题色/标准色/自定义调色板。

use gpui::{
    AnyElement, Context, Focusable, FontWeight, MouseButton, MouseDownEvent, ScrollHandle, Window,
    div, point, prelude::*, px, rgb, rgba,
};
use plume_core::{CHINESE_FONT_SIZES, ColorRgb, format_font_size_label};

use crate::icons::{LucideIcon, lucide_icon};
use crate::theme::{OfficeTheme, color_rgb_to_hsla};

use super::{DocumentTab, PlumeWorkspace};

/// 当前展开的功能区下拉弹窗类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RibbonPopupKind {
    /// 字体族下拉选择器。
    FontFamily,
    /// 字号下拉选择器（Word 优先展示中文标准字号，表格展示数值字号 + 中文提示）。
    FontSize,
    /// 单元格填充颜色调色板（含「无填充颜色」）。
    FillColor,
    /// 字体颜色调色板（含「自动颜色」）。
    TextColor,
}

/// 功能区下拉弹窗状态与屏幕定位锚点。
#[derive(Debug, Clone, Copy)]
pub(super) struct RibbonPopupState {
    pub kind: RibbonPopupKind,
    pub anchor_x: f32,
    pub anchor_y: f32,
    pub show_more_colors: bool,
}

/// 内置优先置顶的经典中文办公字体映射 `(DirectWrite 字体族名, 中文显示名, 类型徽标)`。
const CURATED_CJK_FONTS: &[(&str, &str, &str)] = &[
    ("FangSong", "仿宋", "TT"),
    ("SimSun", "宋体", "TT"),
    ("Microsoft YaHei", "微软雅黑", "O"),
    ("Microsoft YaHei Light", "微软雅黑 Light", "O"),
    ("NSimSun", "新宋体", "TT"),
    ("KaiTi", "楷体", "TT"),
    ("DengXian", "等线", "O"),
    ("DengXian Light", "等线 Light", "O"),
    ("SimHei", "黑体", "TT"),
    ("LiSu", "隶书", "TT"),
    ("YouYuan", "幼圆", "TT"),
];

/// Office / WPS 经典 10 列 × 6 行主题颜色矩阵（首行基色 + 5 行阶梯明暗变体）。
const THEME_COLOR_ROWS: [[u32; 10]; 6] = [
    // 第 1 行：10 个主题基色
    [
        0xFFFFFF, 0x000000, 0xE7E6E6, 0x44546A, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5,
        0x70AD47,
    ],
    // 第 2 行：浅色变体 1
    [
        0xF2F2F2, 0x7F7F7F, 0xD0CECE, 0xD6DCE4, 0xD9E1F2, 0xFCE4D6, 0xEDEDED, 0xFFF2CC, 0xDDEBF7,
        0xE2EFDA,
    ],
    // 第 3 行：浅色变体 2
    [
        0xD9D9D9, 0x595959, 0xAEAAAA, 0xACB9CA, 0xB4C6E7, 0xF8CBAD, 0xDBDBDB, 0xFFE699, 0xBDD7EE,
        0xC6E0B4,
    ],
    // 第 4 行：中色调
    [
        0xBFBFBF, 0x3F3F3F, 0x757171, 0x8497B0, 0x8EA9DB, 0xF4B084, 0xC9C9C9, 0xFFD966, 0x9BC2E6,
        0xA9D08E,
    ],
    // 第 5 行：深色调 1
    [
        0xA6A6A6, 0x262626, 0x3A3838, 0x333F4F, 0x305496, 0xC65911, 0x7B7B7B, 0xBF8F00, 0x2F75B5,
        0x548235,
    ],
    // 第 6 行：深色调 2
    [
        0x808080, 0x0C0C0C, 0x171616, 0x222B35, 0x203764, 0x833C0C, 0x525252, 0x806000, 0x1F4E78,
        0x375623,
    ],
];

/// Office / WPS 经典 10 色标准色行。
const STANDARD_COLORS: [u32; 10] = [
    0xC00000, 0xFF0000, 0xFFC000, 0xFFFF00, 0x92D050, 0x00B050, 0x00B0F0, 0x0070C0, 0x002060,
    0x7030A0,
];

/// 点击「其他颜色(M)...」展开的 20 个精选现代办公扩展色。
const EXTENDED_COLORS: [u32; 20] = [
    0x1D6F42, 0x2B579A, 0x0F766E, 0x0369A1, 0x4338CA, 0x7E22CE, 0xBE185D, 0xB91C1C, 0xC2410C,
    0xA16207, 0xE6F4EC, 0xE8F0FA, 0xCCFBF1, 0xE0F2FE, 0xE0E7FF, 0xF3E8FF, 0xFCE7F3, 0xFEE2E2,
    0xFFEDD5, 0xFEF9C3,
];

/// 经典 WPS 电子表格与文字常用数值字号（以 0.1 磅为单位）。
const NUMERIC_FONT_SIZES: &[u16] = &[
    80, 90, 100, 105, 110, 120, 140, 160, 180, 200, 220, 240, 260, 280, 360, 480, 720,
];

/// 将底层字体族名映射为中文办公界面习惯显示名（如 `"SimSun"` -> `"宋体"`）。
pub(super) fn display_font_name_cn(family: &str) -> String {
    match family {
        "SimSun" | "宋体" => "宋体".to_string(),
        "NSimSun" | "新宋体" => "新宋体".to_string(),
        "Microsoft YaHei" | "微软雅黑" => "微软雅黑".to_string(),
        "Microsoft YaHei Light" => "微软雅黑 Light".to_string(),
        "SimHei" | "黑体" => "黑体".to_string(),
        "KaiTi" | "楷体" => "楷体".to_string(),
        "FangSong" | "仿宋" => "仿宋".to_string(),
        "DengXian" | "等线" => "等线".to_string(),
        "DengXian Light" => "等线 Light".to_string(),
        "LiSu" | "隶书" => "隶书".to_string(),
        "YouYuan" | "幼圆" => "幼圆".to_string(),
        other => other.to_string(),
    }
}

/// 根据 `ScrollHandle` 当前滚动位置与最大可滚距离，在下拉浮层右侧绘制 WPS 风格细长圆角滚动条指示器。
pub(super) fn render_popup_scrollbar_indicator(
    handle: &ScrollHandle,
    fallback_view_h: f32,
) -> Option<AnyElement> {
    let max_y = f32::from(handle.max_offset().y);
    if max_y <= 1.0 {
        return None;
    }
    let view_h = f32::from(handle.bounds().size.height);
    let effective_h = if view_h > 20.0 { view_h } else { fallback_view_h };
    let track_h = (effective_h - 8.0).max(24.0);
    let thumb_h = ((effective_h / (effective_h + max_y)) * track_h).clamp(24.0, track_h * 0.82);
    let cur = (-f32::from(handle.offset().y)).clamp(0.0, max_y);
    let ratio = (cur / max_y).clamp(0.0, 1.0);
    let thumb_top = 4.0 + ratio * (track_h - thumb_h);

    Some(
        div()
            .absolute()
            .top(px(thumb_top))
            .right(px(2.5))
            .w(px(5.0))
            .h(px(thumb_h))
            .rounded(px(3.0))
            .bg(rgba(0x94A3B8B8))
            .into_any_element(),
    )
}

impl PlumeWorkspace {
    /// 打开或切换指定功能区下拉浮层（首次打开字体下拉时惰性枚举本机 Windows 已安装字体）。
    pub(super) fn toggle_ribbon_popup(
        &mut self,
        kind: RibbonPopupKind,
        anchor_x: f32,
        anchor_y: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.file_menu_open = false;
        self.formula_menu = None;
        self.context_menu = None;
        self.filter_popup_col = None;

        if self.ribbon_popup.is_some_and(|p| p.kind == kind) {
            self.ribbon_popup = None;
            self.restore_primary_focus(window, cx);
            cx.notify();
            return;
        }

        if kind == RibbonPopupKind::FontFamily && self.system_fonts.is_empty() {
            self.system_fonts = window.text_system().all_font_names();
        }

        // 每次打开新下拉浮层时将内部滚动位置归零
        self.ribbon_popup_scroll.set_offset(point(px(0.0), px(0.0)));
        self.ribbon_popup = Some(RibbonPopupState {
            kind,
            anchor_x,
            anchor_y,
            show_more_colors: false,
        });
        cx.notify();
    }

    /// 应用选中的字体族（同时适配表格选区与 Word 跨段选区，支持 Ctrl+Z 撤销并记录最近使用字体）。
    pub(super) fn apply_font_family_choice(
        &mut self,
        family: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ribbon_popup = None;
        self.recent_fonts.retain(|f| !f.eq_ignore_ascii_case(&family));
        self.recent_fonts.insert(0, family.clone());
        self.recent_fonts.truncate(6);

        let disp = display_font_name_cn(&family);
        match self.current_tab() {
            Some(DocumentTab::Sheet(_)) => {
                if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
                    let _ = s.set_font_family(&family);
                }
                self.status_hint = format!("已切换字体为「{disp}」");
                window.focus(&self.workspace_focus, cx);
            }
            Some(DocumentTab::Doc(_)) => {
                let fam_clone = family.clone();
                self.apply_doc_char_format_to_selection(
                    "切换字体",
                    move |f| {
                        f.east_asia_font = fam_clone.clone();
                    },
                    window,
                    cx,
                );
                self.status_hint = format!("已切换字体为「{disp}」");
            }
            None => {}
        }
        cx.notify();
    }

    /// 应用选中的字号（以 0.1 磅为单位，支持表格与 Word 跨段选区并写入撤销栈）。
    pub(super) fn apply_font_size_choice(
        &mut self,
        tenth_pt: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ribbon_popup = None;
        match self.current_tab() {
            Some(DocumentTab::Sheet(_)) => {
                if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
                    let _ = s.modify_selection_style("设置字号", |st| {
                        st.font_size_tenth_pt = tenth_pt;
                    });
                }
                self.status_hint = format!("已设置字号为 {}", format_font_size_label(tenth_pt, false));
                window.focus(&self.workspace_focus, cx);
            }
            Some(DocumentTab::Doc(_)) => {
                self.apply_doc_char_format_to_selection(
                    "设置字号",
                    move |f| {
                        f.font_size_tenth_pt = tenth_pt;
                    },
                    window,
                    cx,
                );
                self.status_hint = format!("已设置字号为 {}", format_font_size_label(tenth_pt, true));
            }
            None => {}
        }
        cx.notify();
    }

    /// 步进增大或减小当前字号（支持表格与 Word，同时支持撤销）。
    pub(super) fn step_active_font_size(
        &mut self,
        delta_tenth_pt: i16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.current_tab() {
            Some(DocumentTab::Sheet(_)) => {
                if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
                    let _ = s.step_font_size(delta_tenth_pt);
                }
                window.focus(&self.workspace_focus, cx);
            }
            Some(DocumentTab::Doc(_)) => {
                self.apply_doc_char_format_to_selection(
                    "调整字号",
                    move |f| {
                        let next = (f.font_size_tenth_pt as i16 + delta_tenth_pt).clamp(50, 720) as u16;
                        f.font_size_tenth_pt = next;
                    },
                    window,
                    cx,
                );
            }
            None => {}
        }
        cx.notify();
    }

    /// 应用单元格填充颜色（`None` 表示「无填充颜色」）。
    pub(super) fn apply_fill_color_choice(
        &mut self,
        color: Option<ColorRgb>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ribbon_popup = None;
        if let Some(c) = color {
            self.last_fill_color = c;
        }
        if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
            let _ = s.set_fill_color(color);
        }
        self.status_hint = match color {
            Some(c) => format!("已设置填充颜色 {}", c.to_hex_rgb()),
            None => "已清除单元格填充颜色".to_string(),
        };
        window.focus(&self.workspace_focus, cx);
        cx.notify();
    }

    /// 应用文字颜色（`None` 表示「自动颜色 / 默认黑」，同时支持表格与 Word 跨段选区）。
    pub(super) fn apply_text_color_choice(
        &mut self,
        color: Option<ColorRgb>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ribbon_popup = None;
        if let Some(c) = color {
            self.last_text_color = c;
        }
        match self.current_tab() {
            Some(DocumentTab::Sheet(_)) => {
                if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
                    let _ = s.set_text_color(color);
                }
                window.focus(&self.workspace_focus, cx);
            }
            Some(DocumentTab::Doc(_)) => {
                self.apply_doc_char_format_to_selection(
                    "设置文字颜色",
                    move |f| {
                        f.text_color = color;
                    },
                    window,
                    cx,
                );
            }
            None => return,
        }
        self.status_hint = match color {
            Some(c) => format!("已设置字体颜色 {}", c.to_hex_rgb()),
            None => "已恢复默认字体颜色".to_string(),
        };
        cx.notify();
    }

    /// 提交「其他颜色」里的自定义 HEX 色值输入（如 `#1D6F42` 或 `2B579A`）。
    pub(super) fn apply_custom_hex_color(
        &mut self,
        raw: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(popup) = self.ribbon_popup else {
            return;
        };
        let Some(color) = ColorRgb::from_hex(raw.trim()) else {
            self.status_hint = "无效颜色值，请输入 6 位十六进制色值（如 #1D6F42）".to_string();
            cx.notify();
            return;
        };
        match popup.kind {
            RibbonPopupKind::FillColor => self.apply_fill_color_choice(Some(color), window, cx),
            RibbonPopupKind::TextColor => self.apply_text_color_choice(Some(color), window, cx),
            _ => {}
        }
    }

    // ==================== 通用 WPS 风格下拉组合框与分体颜色按钮控件 ====================

    /// WPS 经典字体下拉组合框：`[ 宋体          | ▾ ]`。
    pub(super) fn wps_font_combo(
        &self,
        id: &'static str,
        display_name: String,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_open = self
            .ribbon_popup
            .is_some_and(|p| p.kind == RibbonPopupKind::FontFamily);
        div()
            .id(id)
            .h(px(23.0))
            .w(px(108.0))
            .rounded(px(3.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(if is_open {
                theme.accent
            } else {
                theme.border_subtle
            })
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .overflow_hidden()
            .hover(move |s| s.border_color(theme.accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    w.prevent_default();
                    let ax = (f32::from(ev.position.x) - 48.0).max(8.0);
                    this.toggle_ribbon_popup(RibbonPopupKind::FontFamily, ax, 62.0, w, cx);
                }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl(px(6.0))
                    .pr(px(3.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(11.5))
                    .line_height(px(16.0))
                    .text_color(theme.text_primary)
                    .child(display_name),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(16.0))
                    .h_full()
                    .border_l_1()
                    .border_color(if is_open {
                        theme.accent
                    } else {
                        theme.border_subtle
                    })
                    .bg(if is_open {
                        theme.accent_tint
                    } else {
                        theme.header_bg
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(lucide_icon(
                        LucideIcon::ChevronDown,
                        10.5,
                        if is_open {
                            theme.accent
                        } else {
                            theme.text_secondary
                        },
                    )),
            )
    }

    /// WPS 经典字号下拉组合框：`[ 11 | ▾ ]` / `[ 五号 | ▾ ]`。
    pub(super) fn wps_size_combo(
        &self,
        id: &'static str,
        display_label: String,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_open = self
            .ribbon_popup
            .is_some_and(|p| p.kind == RibbonPopupKind::FontSize);
        div()
            .id(id)
            .h(px(23.0))
            .w(px(54.0))
            .rounded(px(3.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(if is_open {
                theme.accent
            } else {
                theme.border_subtle
            })
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .overflow_hidden()
            .hover(move |s| s.border_color(theme.accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    w.prevent_default();
                    let ax = (f32::from(ev.position.x) - 24.0).max(8.0);
                    this.toggle_ribbon_popup(RibbonPopupKind::FontSize, ax, 62.0, w, cx);
                }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl(px(5.0))
                    .pr(px(2.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(11.5))
                    .line_height(px(16.0))
                    .text_color(theme.text_primary)
                    .child(display_label),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(15.0))
                    .h_full()
                    .border_l_1()
                    .border_color(if is_open {
                        theme.accent
                    } else {
                        theme.border_subtle
                    })
                    .bg(if is_open {
                        theme.accent_tint
                    } else {
                        theme.header_bg
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(lucide_icon(
                        LucideIcon::ChevronDown,
                        10.5,
                        if is_open {
                            theme.accent
                        } else {
                            theme.text_secondary
                        },
                    )),
            )
    }

    /// WPS 经典分体式颜色选择按钮（左半快速套用上次颜色并带底部实色指示条，右半 `▾` 展开 10×6 主题色/标准色调色板）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn wps_color_split_btn(
        &self,
        id_apply: &'static str,
        id_drop: &'static str,
        is_fill: bool,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let popup_kind = if is_fill {
            RibbonPopupKind::FillColor
        } else {
            RibbonPopupKind::TextColor
        };
        let is_open = self.ribbon_popup.is_some_and(|p| p.kind == popup_kind);
        let swatch = if is_fill {
            self.last_fill_color
        } else {
            self.last_text_color
        };
        let bar_hsla = color_rgb_to_hsla(swatch);

        let left_face = if is_fill {
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(1.0))
                .child(lucide_icon(LucideIcon::PaintBucket, 12.5, theme.text_primary))
                .child(
                    div()
                        .w(px(14.0))
                        .h(px(3.0))
                        .rounded(px(1.0))
                        .bg(bar_hsla)
                        .border_1()
                        .border_color(theme.border_subtle),
                )
        } else {
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_size(px(12.0))
                        .line_height(px(13.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text_primary)
                        .child("A"),
                )
                .child(div().w(px(14.0)).h(px(3.0)).rounded(px(1.0)).bg(bar_hsla))
        };

        div()
            .h(px(23.0))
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
            .flex_row()
            .items_center()
            .overflow_hidden()
            .child(
                div()
                    .id(id_apply)
                    .w(px(22.0))
                    .h_full()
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
                            if is_fill {
                                let c = this.last_fill_color;
                                this.apply_fill_color_choice(Some(c), w, cx);
                            } else {
                                let c = this.last_text_color;
                                this.apply_text_color_choice(Some(c), w, cx);
                            }
                        }),
                    )
                    .child(left_face),
            )
            .child(
                div()
                    .id(id_drop)
                    .w(px(13.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            let ax = (f32::from(ev.position.x) - 24.0).max(8.0);
                            this.toggle_ribbon_popup(popup_kind, ax, 88.0, w, cx);
                        }),
                    )
                    .child(lucide_icon(
                        LucideIcon::ChevronDown,
                        9.5,
                        if is_open {
                            theme.accent
                        } else {
                            theme.text_secondary
                        },
                    )),
            )
    }

    // ==================== 浮层渲染入口（挂载于 root 顶层，点击空白自动关闭） ====================

    /// 渲染当前展开的 WPS 下拉浮层（字体 / 字号 / 填充色 / 字体色）。
    pub(super) fn render_ribbon_popup_overlay(
        &self,
        popup: RibbonPopupState,
        theme: OfficeTheme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let vp = window.viewport_size();
        let vp_w = f32::from(vp.width).max(640.0);

        let panel_w = match popup.kind {
            RibbonPopupKind::FontFamily => 248.0,
            RibbonPopupKind::FontSize => 128.0,
            RibbonPopupKind::FillColor | RibbonPopupKind::TextColor => 240.0,
        };
        let left = popup.anchor_x.clamp(8.0, (vp_w - panel_w - 8.0).max(8.0));
        let top = popup.anchor_y;

        let panel = match popup.kind {
            RibbonPopupKind::FontFamily => self.build_font_family_popup(panel_w, theme, cx),
            RibbonPopupKind::FontSize => self.build_font_size_popup(panel_w, theme, cx),
            RibbonPopupKind::FillColor => {
                self.build_color_palette_popup(true, popup.show_more_colors, panel_w, theme, cx)
            }
            RibbonPopupKind::TextColor => {
                self.build_color_palette_popup(false, popup.show_more_colors, panel_w, theme, cx)
            }
        };

        div()
            .id("ribbon-popup-backdrop")
            .absolute()
            .inset_0()
            // 阻断底层表格/文档画布命中测试，防止在下拉列表滚轮滚动时穿透带动整个页面滚动
            .occlude()
            .on_scroll(|_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.ribbon_popup = None;
                    this.restore_primary_focus(w, cx);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, w, cx| {
                    this.ribbon_popup = None;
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

    /// 构造 WPS 经典字体下拉列表（最近使用字体 + 主题字体 + 可滚动全部系统字体，各行按自身字体实时渲染）。
    fn build_font_family_popup(
        &self,
        panel_w: f32,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current_font = match self.current_tab() {
            Some(DocumentTab::Sheet(s)) => s.active_cell_style().font_family,
            Some(DocumentTab::Doc(_)) => self.active_doc_font_at_selection(cx).east_asia_font,
            None => "SimSun".to_string(),
        };

        let section_hdr = |title: &'static str, first: bool| {
            div()
                .w_full()
                .h(px(24.0))
                .flex_shrink_0()
                .px(px(10.0))
                .bg(theme.subtle_panel_bg)
                .border_b_1()
                .when(!first, |d| d.border_t_1())
                .border_color(theme.border_subtle)
                .flex()
                .items_center()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_secondary)
                .child(title)
        };

        let font_row = |id: (&'static str, usize),
                        family: String,
                        display: String,
                        glyph_tag: &'static str,
                        hint_right: &'static str,
                        cx: &mut Context<Self>| {
            let selected = current_font.eq_ignore_ascii_case(&family)
                || display_font_name_cn(&current_font) == display;
            let fam_click = family.clone();
            div()
                .id(id)
                .w_full()
                .h(px(28.0))
                .flex_shrink_0()
                .pl(px(10.0))
                .pr(px(14.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .when(selected, |d| d.bg(theme.accent_tint))
                .when(!selected, |d| d.hover(move |s| s.bg(theme.hover_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        w.prevent_default();
                        this.apply_font_family_choice(fam_click.clone(), w, cx);
                    }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .w(px(16.0))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_muted)
                                .child(glyph_tag),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .font_family(family)
                                .text_size(px(13.0))
                                .text_color(if selected {
                                    theme.accent
                                } else {
                                    theme.text_primary
                                })
                                .child(display),
                        ),
                )
                .when(!hint_right.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.text_muted)
                            .child(hint_right),
                    )
                })
        };

        let mut list = div().flex().flex_col().w_full();

        // 1. 最近使用字体
        let mut is_first_sec = true;
        if !self.recent_fonts.is_empty() {
            list = list.child(section_hdr("最近使用字体", is_first_sec));
            is_first_sec = false;
            for (i, fam) in self.recent_fonts.iter().take(4).enumerate() {
                let disp = display_font_name_cn(fam);
                list = list.child(font_row(
                    ("fp-recent", i),
                    fam.clone(),
                    disp,
                    "TT",
                    "",
                    cx,
                ));
            }
        }

        // 2. 主题字体（对齐 WPS 截图）
        list = list
            .child(section_hdr("主题字体", is_first_sec))
            .child(font_row(
                ("fp-theme", 0),
                "DengXian Light".to_string(),
                "等线 Light".to_string(),
                "TT",
                "(标题)",
                cx,
            ))
            .child(font_row(
                ("fp-theme", 1),
                "DengXian".to_string(),
                "等线".to_string(),
                "TT",
                "(正文)",
                cx,
            ));

        // 3. 所有字体（置顶经典中文办公字体 + 动态枚举 Windows 本机全部已安装字体）
        list = list.child(section_hdr("所有字体", false));
        let mut seen_lower: Vec<String> = Vec::new();
        let mut all_idx = 0usize;
        for &(fam, disp, badge) in CURATED_CJK_FONTS {
            seen_lower.push(fam.to_ascii_lowercase());
            list = list.child(font_row(
                ("fp-all", all_idx),
                fam.to_string(),
                disp.to_string(),
                badge,
                "",
                cx,
            ));
            all_idx += 1;
        }
        for sys_fam in &self.system_fonts {
            if sys_fam.starts_with('@') || sys_fam.trim().is_empty() {
                continue;
            }
            let lower = sys_fam.to_ascii_lowercase();
            if seen_lower.contains(&lower) {
                continue;
            }
            seen_lower.push(lower);
            let disp = display_font_name_cn(sys_fam);
            list = list.child(font_row(
                ("fp-all", all_idx),
                sys_fam.clone(),
                disp,
                "O",
                "",
                cx,
            ));
            all_idx += 1;
            if all_idx >= 120 {
                break;
            }
        }

        let mut wrapper = div()
            .relative()
            .w(px(panel_w))
            .h(px(400.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(6.0))
            .shadow_lg()
            .overflow_hidden()
            .child(
                div()
                    .id("font-family-dropdown")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.ribbon_popup_scroll)
                    .child(list),
            );
        if let Some(sb) = render_popup_scrollbar_indicator(&self.ribbon_popup_scroll, 400.0) {
            wrapper = wrapper.child(sb);
        }
        wrapper.into_any_element()
    }

    /// 构造 WPS 经典字号下拉列表（Word 模式置顶中文标准初号~八号，表格模式展示数值字号 + 中文参考）。
    fn build_font_size_popup(
        &self,
        panel_w: f32,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_doc = matches!(self.current_tab(), Some(DocumentTab::Doc(_)));
        let cur_size = match self.current_tab() {
            Some(DocumentTab::Sheet(s)) => s.active_cell_style().font_size_tenth_pt,
            Some(DocumentTab::Doc(_)) => self.active_doc_font_at_selection(cx).font_size_tenth_pt,
            None => 110,
        };

        let mut list = div().flex().flex_col().w_full().py(px(3.0));
        let mut idx = 0usize;

        let push_item = |list: gpui::Div,
                             item_id: usize,
                             tenth_pt: u16,
                             primary: String,
                             secondary: String,
                             cx: &mut Context<Self>| {
            let selected = cur_size == tenth_pt;
            list.child(
                div()
                    .id(("fs-opt", item_id))
                    .w_full()
                    .h(px(25.0))
                    .flex_shrink_0()
                    .pl(px(10.0))
                    .pr(px(16.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .when(selected, |d| {
                        d.bg(theme.accent_tint)
                            .text_color(theme.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!selected, |d| {
                        d.text_color(theme.text_primary)
                            .hover(move |s| s.bg(theme.hover_bg))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            this.apply_font_size_choice(tenth_pt, w, cx);
                        }),
                    )
                    .child(primary)
                    .when(!secondary.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme.text_muted)
                                .child(secondary),
                        )
                    }),
            )
        };

        if is_doc {
            // Word 模式优先显示中文标准字号（初号 ~ 八号）
            for &(name, tenth_pt) in CHINESE_FONT_SIZES {
                let pt_hint = if tenth_pt % 10 == 0 {
                    format!("{}pt", tenth_pt / 10)
                } else {
                    format!("{:.1}pt", tenth_pt as f32 / 10.0)
                };
                list = push_item(list, idx, tenth_pt, name.to_string(), pt_hint, cx);
                idx += 1;
            }
            list = list.child(div().h(px(1.0)).w_full().bg(theme.border_subtle).my(px(3.0)));
        }

        for &tenth_pt in NUMERIC_FONT_SIZES {
            let num_label = if tenth_pt % 10 == 0 {
                format!("{}", tenth_pt / 10)
            } else {
                format!("{:.1}", tenth_pt as f32 / 10.0)
            };
            let cn_hint = if !is_doc {
                CHINESE_FONT_SIZES
                    .iter()
                    .find(|(_, v)| *v == tenth_pt)
                    .map(|(n, _)| (*n).to_string())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            list = push_item(list, idx, tenth_pt, num_label, cn_hint, cx);
            idx += 1;
        }

        let mut wrapper = div()
            .relative()
            .w(px(panel_w))
            .h(px(340.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(6.0))
            .shadow_lg()
            .overflow_hidden()
            .child(
                div()
                    .id("font-size-dropdown")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.ribbon_popup_scroll)
                    .child(list),
            );
        if let Some(sb) = render_popup_scrollbar_indicator(&self.ribbon_popup_scroll, 340.0) {
            wrapper = wrapper.child(sb);
        }
        wrapper.into_any_element()
    }

    /// 构造 100% 贴合 WPS 截图的颜色下拉面板（无填充/自动颜色 + 10×6 主题颜色 + 10 色标准色 + 可展开「其他颜色」）。
    fn build_color_palette_popup(
        &self,
        is_fill: bool,
        show_more: bool,
        panel_w: f32,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active_color: Option<ColorRgb> = match self.current_tab() {
            Some(DocumentTab::Sheet(s)) => {
                if is_fill {
                    s.active_cell_style().fill_color
                } else {
                    s.active_cell_style().text_color
                }
            }
            Some(DocumentTab::Doc(d)) => d
                .state
                .paragraph_view(d.active_paragraph)
                .and_then(|p| p.text_color),
            None => None,
        };

        let swatch_idle_border = if theme.appearance.is_dark() {
            rgba(0xFFFFFF26)
        } else {
            rgba(0x0000001C)
        };
        let make_swatch = |id: (&'static str, usize), hex: u32, cx: &mut Context<Self>| {
            let target = ColorRgb::from_u32_rgb(hex);
            let is_cur = active_color == Some(target);
            div()
                .id(id)
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(2.5))
                .bg(rgb(hex))
                .border_1()
                .border_color(if is_cur {
                    theme.accent
                } else if hex == 0xFFFFFF && !theme.appearance.is_dark() {
                    rgb(0xCBD5E1)
                } else {
                    swatch_idle_border
                })
                .cursor_pointer()
                .hover(move |s| s.border_color(theme.accent))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        w.prevent_default();
                        if is_fill {
                            this.apply_fill_color_choice(Some(target), w, cx);
                        } else {
                            this.apply_text_color_choice(Some(target), w, cx);
                        }
                    }),
                )
        };

        let sec_hdr = |label: &'static str| {
            div()
                .w_full()
                .h(px(22.0))
                .px(px(8.0))
                .bg(theme.subtle_panel_bg)
                .flex()
                .items_center()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_secondary)
                .child(label)
        };

        // 顶部清除/自动色行
        let reset_label = if is_fill {
            "无填充颜色"
        } else {
            "自动颜色"
        };
        let reset_swatch = if is_fill {
            div()
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(2.0))
                .bg(theme.surface_white)
                .border_1()
                .border_color(theme.border_subtle)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.0))
                .font_weight(FontWeight::BOLD)
                .text_color(if theme.appearance.is_dark() {
                    rgb(0xF87171)
                } else {
                    rgb(0xDC2626)
                })
                .child("/")
        } else {
            div()
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(2.0))
                .bg(theme.text_primary)
                .border_1()
                .border_color(theme.border_subtle)
        };

        // 主题颜色 10 列 × 6 行（首行基色与下方 5 行渐变色微隔 4px，与 WPS 完全一致）
        let mut base_row = div().flex().flex_row().gap(px(5.0)).px(px(8.0)).pt(px(6.0)).pb(px(4.0));
        for (c_idx, &hex) in THEME_COLOR_ROWS[0].iter().enumerate() {
            base_row = base_row.child(make_swatch(("cp-t0", c_idx), hex, cx));
        }

        let mut shade_rows = div().flex().flex_col().gap(px(2.0)).px(px(8.0)).pb(px(7.0));
        for (r_idx, row) in THEME_COLOR_ROWS.iter().enumerate().skip(1) {
            let mut r_div = div().flex().flex_row().gap(px(5.0));
            for (c_idx, &hex) in row.iter().enumerate() {
                r_div = r_div.child(make_swatch(("cp-ts", r_idx * 16 + c_idx), hex, cx));
            }
            shade_rows = shade_rows.child(r_div);
        }

        // 标准色 10 色行
        let mut std_row = div().flex().flex_row().gap(px(5.0)).px(px(8.0)).py(px(7.0));
        for (c_idx, &hex) in STANDARD_COLORS.iter().enumerate() {
            std_row = std_row.child(make_swatch(("cp-std", c_idx), hex, cx));
        }

        let mut panel = div()
            .id("wps-color-palette-popup")
            .w(px(panel_w))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(6.0))
            .shadow_lg()
            .overflow_hidden()
            .flex()
            .flex_col()
            // 1. 无填充 / 自动颜色
            .child(
                div()
                    .id("cp-reset-color")
                    .h(px(30.0))
                    .px(px(8.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(theme.text_primary)
                    .when(active_color.is_none(), |d| d.bg(theme.accent_tint))
                    .hover(move |s| s.bg(theme.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            if is_fill {
                                this.apply_fill_color_choice(None, w, cx);
                            } else {
                                this.apply_text_color_choice(None, w, cx);
                            }
                        }),
                    )
                    .child(reset_swatch)
                    .child(reset_label),
            )
            // 2. 主题颜色
            .child(sec_hdr("主题颜色"))
            .child(base_row)
            .child(shade_rows)
            // 3. 标准色
            .child(sec_hdr("标准色"))
            .child(std_row)
            .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
            // 4. 其他颜色(M)...
            .child(
                div()
                    .id("cp-more-colors-btn")
                    .h(px(30.0))
                    .px(px(8.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .text_color(theme.text_primary)
                    .hover(move |s| s.bg(theme.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            if let Some(p) = this.ribbon_popup.as_mut() {
                                p.show_more_colors = !p.show_more_colors;
                                if p.show_more_colors {
                                    let seed = active_color
                                        .unwrap_or(if is_fill {
                                            this.last_fill_color
                                        } else {
                                            this.last_text_color
                                        })
                                        .to_hex_rgb();
                                    this.custom_color_input
                                        .update(cx, |inp, cx| inp.set_text(seed, Some(w), cx));
                                    let h = this.custom_color_input.focus_handle(cx);
                                    w.focus(&h, cx);
                                }
                            }
                            cx.notify();
                        }),
                    )
                    .child(lucide_icon(LucideIcon::Palette, 14.0, theme.accent))
                    .child("其他颜色(M)..."),
            );

        if show_more {
            let mut ext1 = div().flex().flex_row().gap(px(5.0));
            let mut ext2 = div().flex().flex_row().gap(px(5.0));
            for (i, &hex) in EXTENDED_COLORS.iter().enumerate() {
                let sw = make_swatch(("cp-ext", i), hex, cx);
                if i < 10 {
                    ext1 = ext1.child(sw);
                } else {
                    ext2 = ext2.child(sw);
                }
            }
            panel = panel.child(
                div()
                    .w_full()
                    .px(px(8.0))
                    .py(px(7.0))
                    .bg(theme.header_bg)
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(ext1)
                    .child(ext2)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(10.5))
                                    .text_color(theme.text_secondary)
                                    .child("HEX"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(24.0))
                                    .px(px(6.0))
                                    .rounded(px(4.0))
                                    .bg(theme.surface_white)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .child(self.custom_color_input.clone()),
                            )
                            .child({
                                let is_doc = matches!(self.current_tab(), Some(DocumentTab::Doc(_)));
                                let btn_bg = if theme.appearance.is_dark() {
                                    if is_doc { rgb(0x2B6CB0) } else { rgb(0x238652) }
                                } else {
                                    theme.accent
                                };
                                let btn_hover = if theme.appearance.is_dark() {
                                    if is_doc { rgb(0x3681CE) } else { rgb(0x2BA062) }
                                } else {
                                    theme.accent_hover
                                };
                                div()
                                    .id("cp-hex-apply")
                                    .flex_shrink_0()
                                    .h(px(24.0))
                                    .px(px(10.0))
                                    .rounded(px(4.0))
                                    .bg(btn_bg)
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui::white())
                                    .hover(move |s| s.bg(btn_hover))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            let raw =
                                                this.custom_color_input.read(cx).text().to_string();
                                            this.apply_custom_hex_color(&raw, w, cx);
                                        }),
                                    )
                                    .child("确定")
                            }),
                    ),
            );
        }

        panel.into_any_element()
    }
}
