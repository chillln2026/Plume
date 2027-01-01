//! 复刻经典 WPS Word 选中浮动迷你工具栏、「字体」双页签设置对话框（`Ctrl+D`）与「段落」双页签设置对话框。
//!
//! - 文本拖选 / 双击 / 三击松开后在选区正上方智能弹出双行迷你工具栏（支持字体/字号/增减字号/粗斜下划线/荧光笔高亮/字体色/对齐/项目符号/格式刷/剪贴板）
//! - 右键正文时与 WPS 上下文菜单联动展示迷你工具栏
//! - 「字体」对话框完整覆盖「字体(N)」与「字符间距(R)」双页签及带基线参考线的实时字体预览框
//! - 「段落」对话框完整覆盖「缩进和间距(I)」与「换行和分页(P)」双页签及上下段对比实时排版预览框

use gpui::{
    AnyElement, Context, FontStyle, FontWeight, MouseButton, MouseDownEvent, Pixels, Point, Rgba,
    Window, div, prelude::*, px, rgb, rgba,
};
use plume_core::{CHINESE_FONT_SIZES, ColorRgb, format_font_size_label};
use plume_doc::{
    DocFontSettings, DocHighlightColor, DocLineSpacingKind, DocParagraphSettings, DocSpecialIndent,
    DocUnderlineKind, TextAlignKind,
};

use crate::icons::{LucideIcon, lucide_icon};
use crate::theme::OfficeTheme;

use super::ribbon_popups::{RibbonPopupKind, render_popup_scrollbar_indicator};
use super::{DocumentTab, PlumeWorkspace, display_font_name_cn};

/// 选中浮动迷你工具栏的嵌入式子浮层（荧光笔颜色 / 对齐方式 / 项目符号编号）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MiniToolbarSubPopup {
    Highlight,
    Alignment,
    List,
}

/// Word 选中文本浮动迷你工具栏状态。
#[derive(Debug, Clone, Copy)]
pub struct DocMiniToolbarState {
    /// 选区顶部中心/左对齐参考坐标（用于定位工具栏在选区正上方或下方）。
    pub anchor: Point<Pixels>,
    /// 选区底边 Y（当选区靠近窗口顶部时自动翻转至选区下方避免遮挡功能区）。
    pub selection_bottom_y: f32,
    /// 当前展开的子选择气泡（荧光笔 / 对齐 / 列表）。
    pub sub_popup: Option<MiniToolbarSubPopup>,
}

/// WPS「字体」设置对话框活动页签。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DocFontDialogTab {
    #[default]
    Font,
    Spacing,
}

/// WPS「字体」设置对话框状态。
#[derive(Debug, Clone)]
pub struct DocFontDialogState {
    pub tab: DocFontDialogTab,
    pub settings: DocFontSettings,
    /// 预览框展示文本（优先取用户当前选中文本，无选区则取活动段前 16 字或默认示例）。
    pub preview_text: String,
}

/// WPS「段落」设置对话框活动页签。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DocParagraphDialogTab {
    #[default]
    IndentsAndSpacing,
    LineAndPageBreaks,
}

/// WPS「段落」设置对话框状态。
#[derive(Debug, Clone)]
pub struct DocParagraphDialogState {
    pub tab: DocParagraphDialogTab,
    pub settings: DocParagraphSettings,
}

/// 字体对话框内置中文字体候选项（实机 DirectWrite 原生支持）。
const DIALOG_CN_FONTS: &[(&str, &str)] = &[
    ("SimSun", "宋体"),
    ("Microsoft YaHei", "微软雅黑"),
    ("SimHei", "黑体"),
    ("KaiTi", "楷体"),
    ("FangSong", "仿宋"),
    ("DengXian", "等线"),
    ("NSimSun", "新宋体"),
    ("Microsoft YaHei Light", "微软雅黑 Light"),
];

/// 字体对话框内置西文字体候选项。
const DIALOG_ASCII_FONTS: &[&str] = &[
    "Calibri",
    "Times New Roman",
    "Arial",
    "Segoe UI",
    "Consolas",
    "Georgia",
];

/// 字体对话框快捷字号列表（涵盖初号~八号与 WPS 常用含半磅字号如 `13.5`）。
const DIALOG_FONT_SIZES: &[(&str, u16)] = &[
    ("初号", 420),
    ("小初", 360),
    ("一号", 260),
    ("小一", 240),
    ("二号", 220),
    ("小二", 180),
    ("三号", 160),
    ("小三", 150),
    ("四号", 140),
    ("小四", 120),
    ("五号", 105),
    ("小五", 90),
    ("六号", 75),
    ("小六", 65),
    ("七号", 55),
    ("八号", 50),
    ("8", 80),
    ("9", 90),
    ("10", 100),
    ("10.5", 105),
    ("11", 110),
    ("12", 120),
    ("13.5", 135),
    ("14", 140),
    ("16", 160),
    ("18", 180),
    ("20", 200),
    ("22", 220),
    ("24", 240),
    ("28", 280),
    ("36", 360),
    ("48", 480),
    ("72", 720),
];

/// 字体对话框内置快捷色板（自动 + 10 常用办公色）。
const DIALOG_FONT_COLORS: &[(&str, Option<u32>)] = &[
    ("自动", None),
    ("纯黑", Some(0x1F2329)),
    ("公文蓝", Some(0x2B579A)),
    ("亮蓝", Some(0x2563EB)),
    ("正文红", Some(0xC00000)),
    ("警示红", Some(0xDC2626)),
    ("深橙", Some(0xD97706)),
    ("办公绿", Some(0x1D6F42)),
    ("青蓝", Some(0x0D9488)),
    ("典雅紫", Some(0x7C3AED)),
    ("次要灰", Some(0x64748B)),
];

impl PlumeWorkspace {
    /// 打开 WPS Word「字体」设置对话框（支持 `Ctrl+D`、右键「字体(F)...」与功能区入口，精准回显当前选中文字的字符格式）。
    pub(super) fn open_doc_font_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sel = self.doc_editor.read(cx).selection();
        let selected = self.doc_editor.read(cx).selected_text();
        let Some(DocumentTab::Doc(doc)) = self.current_tab() else {
            return;
        };
        let para_idx = sel.head.para.min(doc.state.paragraph_count().saturating_sub(1));
        let para_view = doc.state.paragraph_view(para_idx);
        let settings = doc.font_at_range(sel);
        let raw_preview = if !selected.trim().is_empty() {
            selected.replace(['\r', '\n'], " ")
        } else if let Some(ref v) = para_view
            && !v.text.trim().is_empty()
        {
            v.text.trim().to_string()
        } else {
            "Plume Office 字体排版预览 AaBb".to_string()
        };
        let preview_text: String = raw_preview.chars().take(18).collect();

        self.context_menu = None;
        self.doc_mini_toolbar = None;
        self.ribbon_popup = None;
        self.doc_paragraph_dialog = None;
        self.doc_font_dialog = Some(DocFontDialogState {
            tab: DocFontDialogTab::Font,
            settings,
            preview_text,
        });
        window.prevent_default();
        cx.notify();
    }

    /// 打开 WPS Word「段落」设置对话框（支持右键「段落(P)...」与功能区入口）。
    pub(super) fn open_doc_paragraph_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ed_sel_para = self.doc_editor.read(cx).selection().head.para;
        let Some(DocumentTab::Doc(doc)) = self.current_tab() else {
            return;
        };
        let para_idx = ed_sel_para.min(doc.state.paragraph_count().saturating_sub(1));
        let settings = doc
            .state
            .paragraph_view(para_idx)
            .map(|v| v.to_paragraph_settings())
            .unwrap_or_default();

        self.context_menu = None;
        self.doc_mini_toolbar = None;
        self.ribbon_popup = None;
        self.doc_font_dialog = None;
        self.doc_paragraph_dialog = Some(DocParagraphDialogState {
            tab: DocParagraphDialogTab::IndentsAndSpacing,
            settings,
        });
        window.prevent_default();
        cx.notify();
    }

    /// 提交 WPS「字体」对话框配置：有选区时严格仅作用于选中字符，无选区时作用于当前段落（写入原子撤销栈）。
    pub(super) fn commit_doc_font_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dlg) = self.doc_font_dialog.take() else {
            return;
        };
        let settings = dlg.settings;
        let sel = self.doc_editor.read(cx).selection();
        if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
            doc.apply_char_format_to_range("字体格式设置", sel, |f| {
                *f = settings.clone();
            });
        }
        self.recent_fonts
            .retain(|f| !f.eq_ignore_ascii_case(&settings.east_asia_font));
        self.recent_fonts.insert(0, settings.east_asia_font.clone());
        self.recent_fonts.truncate(6);
        if let Some(c) = settings.text_color {
            self.last_text_color = c;
        }
        if settings.highlight_color != DocHighlightColor::None {
            self.last_doc_highlight = settings.highlight_color;
        }
        self.status_hint = format!(
            "已应用字体设置：{} · {}（Ctrl+Z 可撤销）",
            display_font_name_cn(&settings.east_asia_font),
            format_font_size_label(settings.font_size_tenth_pt, true)
        );
        self.focus_doc_editor(window, cx);
        cx.notify();
    }

    /// 提交 WPS「段落」对话框配置至当前选区覆盖的所有段落（写入原子撤销栈）。
    pub(super) fn commit_doc_paragraph_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dlg) = self.doc_paragraph_dialog.take() else {
            return;
        };
        let settings = dlg.settings;
        let span = self.doc_editor.read(cx).selected_para_span();
        if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
            doc.apply_to_para_span_labeled("段落排版设置", span, |st, p| {
                st.apply_paragraph_settings(p, &settings);
            });
        }
        self.status_hint = format!(
            "已应用段落设置：{} · {}（Ctrl+Z 可撤销）",
            settings.alignment.display_name(),
            settings.line_spacing_kind.display_name()
        );
        self.focus_doc_editor(window, cx);
        cx.notify();
    }

    /// 根据当前 Word 文本选区屏幕矩形刷新/弹出 WPS 选中浮动迷你工具栏。
    pub(super) fn show_doc_mini_toolbar_for_selection(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.current_tab(), Some(DocumentTab::Doc(_)))
            || self.context_menu.is_some()
            || self.doc_font_dialog.is_some()
            || self.doc_paragraph_dialog.is_some()
        {
            self.doc_mini_toolbar = None;
            return;
        }
        let ed = self.doc_editor.read(cx);
        if ed.selection().is_empty() {
            self.doc_mini_toolbar = None;
            return;
        }
        if let Some(bounds) = ed.selection_screen_bounds() {
            self.doc_mini_toolbar = Some(DocMiniToolbarState {
                anchor: bounds.origin,
                selection_bottom_y: f32::from(bounds.bottom()),
                sub_popup: None,
            });
        }
    }

    /// 切换 Word 格式刷（采集当前选区/光标处的字符级字体格式与所在段落排版格式；拖选目标文字仅刷字符，单击刷整段）。
    pub(super) fn toggle_doc_format_painter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.doc_format_painter.is_some() {
            self.doc_format_painter = None;
            self.status_hint = "已退出文字格式刷".to_string();
        } else {
            let sel = self.doc_editor.read(cx).selection();
            if let Some(DocumentTab::Doc(doc)) = self.current_tab() {
                let p = sel.head.para.min(doc.state.paragraph_count().saturating_sub(1));
                if let Some(mut snap) = doc.state.capture_paragraph_format(p) {
                    snap.font = doc.font_at_range(sel);
                    self.doc_format_painter = Some(snap);
                    self.status_hint =
                        "文字格式刷已开启：拖选目标文字仅套用字体格式，单击段落套用整段格式（Esc 退出）"
                            .to_string();
                }
            }
        }
        self.focus_doc_editor(window, cx);
        cx.notify();
    }

    /// 对 Word 当前选区覆盖段落一键切换项目符号或编号列表（支持原子撤销）。
    pub(super) fn toggle_doc_list_prefix(
        &mut self,
        numbered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let span = self.doc_editor.read(cx).selected_para_span();
        let enabled = match self.current_tab_mut() {
            Some(DocumentTab::Doc(doc)) => doc.toggle_list_prefix_for_span(span, numbered).ok(),
            _ => None,
        };
        if let Some(on) = enabled {
            self.sync_doc_editor_from_active_doc(None, Some(window), cx);
            self.status_hint = match (numbered, on) {
                (false, true) => "已应用项目符号列表（Ctrl+Z 可撤销）".to_string(),
                (false, false) => "已取消项目符号列表".to_string(),
                (true, true) => "已应用编号列表（Ctrl+Z 可撤销）".to_string(),
                (true, false) => "已取消编号列表".to_string(),
            };
        }
        self.focus_doc_editor(window, cx);
        cx.notify();
    }

    /// 在 Word 当前光标/选区处插入超链接占位文本，并仅对新插入的超链接区间应用蓝色下划线样式（`Ctrl+K` / 右键「超链接(H)...」）。
    pub(super) fn insert_doc_hyperlink_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sel = self.doc_editor.read(cx).selection();
        let sel_text = self.doc_editor.read(cx).selected_text();
        let snippet = if sel_text.trim().is_empty() {
            "https://plume.office".to_string()
        } else {
            format!("{} (https://)", sel_text.trim())
        };
        let start = sel.ordered().0;
        let next_cursor = match self.current_tab_mut() {
            Some(DocumentTab::Doc(doc)) => match doc.replace_doc_range(sel, &snippet) {
                Ok(end) => {
                    let link_range = plume_doc::DocRange::new(start, end);
                    doc.apply_char_format_to_range("超链接样式", link_range, |f| {
                        f.text_color = Some(ColorRgb::from_u32_rgb(0x2563EB));
                        f.underline_kind = DocUnderlineKind::Single;
                    });
                    Some(end)
                }
                Err(_) => None,
            },
            _ => None,
        };
        if let Some(cursor) = next_cursor {
            self.sync_doc_editor_from_active_doc(
                Some(plume_doc::DocRange::collapsed(cursor)),
                Some(window),
                cx,
            );
            self.focus_doc_editor(window, cx);
        }
        self.status_hint = "已插入超链接文本（仅超链接文字设为蓝字下划线，Ctrl+Z 可撤销）".to_string();
        cx.notify();
    }

    /// Word「只粘贴文本」：剥离多余制表符与首尾空白，以纯净文本粘贴到当前位置。
    pub(super) fn paste_plain_text_doc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(raw) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            self.status_hint = "剪贴板暂无可粘贴的纯文本".to_string();
            cx.notify();
            return;
        };
        let cleaned = raw
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\t', " ");
        self.insert_text_into_doc(&cleaned, window, cx);
        self.status_hint = "已以纯文本模式粘贴（Ctrl+Z 可撤销）".to_string();
        cx.notify();
    }

    // ==================== 1. WPS 选中浮动迷你工具栏 ====================

    /// 渲染独立的 WPS 文本选中浮动迷你工具栏（精准悬浮于选中文本正上方，对应截图 1）。
    pub(super) fn render_doc_mini_toolbar_overlay(
        &self,
        state: DocMiniToolbarState,
        theme: OfficeTheme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let vp = window.viewport_size();
        let vw = f32::from(vp.width).max(360.0);
        let vh = f32::from(vp.height).max(240.0);
        let bar_w = 312.0f32;
        let bar_h = 64.0f32;

        let left = f32::from(state.anchor.x)
            .clamp(10.0, (vw - bar_w - 10.0).max(10.0));
        let above_y = f32::from(state.anchor.y) - bar_h - 10.0;
        let top = if above_y >= 138.0 {
            above_y
        } else {
            (state.selection_bottom_y + 10.0).min(vh - bar_h - 36.0)
        };

        let card = self.build_doc_mini_toolbar_card(true, state.sub_popup, left, top, theme, cx);

        div()
            .id("doc-selection-mini-toolbar-host")
            .absolute()
            .left(px(left))
            .top(px(top))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                cx.stop_propagation();
                w.prevent_default();
            })
            .child(card)
            .into_any_element()
    }

    /// 构造 WPS 双行迷你浮动工具栏本体（`standalone = true` 为截图 1 选中浮动模式；`false` 为截图 2 右键联动模式）。
    pub(super) fn build_doc_mini_toolbar_card(
        &self,
        standalone: bool,
        sub_popup: Option<MiniToolbarSubPopup>,
        bar_left: f32,
        bar_top: f32,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let para = match self.current_tab() {
            Some(DocumentTab::Doc(d)) => d.state.paragraph_view(d.active_paragraph),
            _ => return div().into_any_element(),
        };
        let sel_font = self.active_doc_font_at_selection(cx);
        let cur_font = sel_font.east_asia_font.as_str();
        let cur_size = sel_font.font_size_tenth_pt;
        let cur_bold = sel_font.bold;
        let cur_italic = sel_font.italic;
        let cur_underline = sel_font.underline_kind != DocUnderlineKind::None;
        let cur_align = para.as_ref().map(|p| p.alignment).unwrap_or(TextAlignKind::Left);
        let painter_on = self.doc_format_painter.is_some();

        let mini_btn = |id: &'static str,
                        icon: LucideIcon,
                        active: bool,
                        on_click: Box<dyn Fn(&mut Self, &mut Window, &mut Context<Self>)>,
                        cx: &mut Context<Self>| {
            div()
                .id(id)
                .w(px(26.0))
                .h(px(25.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(active, |d| {
                    d.bg(theme.accent_tint)
                        .border_1()
                        .border_color(theme.accent)
                })
                .when(!active, |d| d.hover(move |s| s.bg(theme.hover_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        w.prevent_default();
                        on_click(this, w, cx);
                    }),
                )
                .child(lucide_icon(
                    icon,
                    13.5,
                    if active {
                        theme.accent
                    } else {
                        theme.text_primary
                    },
                ))
        };

        // 紧凑字体下拉按钮
        let font_combo = div()
            .id(if standalone { "mt-font" } else { "cmt-font" })
            .h(px(24.0))
            .w(px(86.0))
            .px(px(6.0))
            .rounded(px(3.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(2.0))
            .cursor_pointer()
            .hover(move |s| s.border_color(theme.accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    w.prevent_default();
                    this.context_menu = None;
                    let ax = (f32::from(ev.position.x) - 36.0).max(8.0);
                    let ay = f32::from(ev.position.y) + 14.0;
                    this.toggle_ribbon_popup(RibbonPopupKind::FontFamily, ax, ay, w, cx);
                }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(11.0))
                    .text_color(theme.text_primary)
                    .child(display_font_name_cn(cur_font)),
            )
            .child(lucide_icon(LucideIcon::ChevronDown, 10.0, theme.text_secondary));

        // 紧凑字号下拉按钮
        let size_combo = div()
            .id(if standalone { "mt-size" } else { "cmt-size" })
            .h(px(24.0))
            .w(px(56.0))
            .px(px(5.0))
            .rounded(px(3.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .hover(move |s| s.border_color(theme.accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    w.prevent_default();
                    this.context_menu = None;
                    let ax = (f32::from(ev.position.x) - 24.0).max(8.0);
                    let ay = f32::from(ev.position.y) + 14.0;
                    this.toggle_ribbon_popup(RibbonPopupKind::FontSize, ax, ay, w, cx);
                }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(11.0))
                    .text_color(theme.text_primary)
                    .child(format_font_size_label(cur_size, true)),
            )
            .child(lucide_icon(LucideIcon::ChevronDown, 10.0, theme.text_secondary));

        // A+ / A- 按钮
        let inc_btn = div()
            .id(if standalone { "mt-inc" } else { "cmt-inc" })
            .w(px(24.0))
            .h(px(24.0))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text_primary)
            .hover(move |s| s.bg(theme.hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    cx.stop_propagation();
                    w.prevent_default();
                    this.step_active_font_size(10, w, cx);
                }),
            )
            .child("A⁺");
        let dec_btn = div()
            .id(if standalone { "mt-dec" } else { "cmt-dec" })
            .w(px(24.0))
            .h(px(24.0))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_primary)
            .hover(move |s| s.bg(theme.hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    cx.stop_propagation();
                    w.prevent_default();
                    this.step_active_font_size(-10, w, cx);
                }),
            )
            .child("A⁻");

        // 突出显示荧光笔分体按钮（左直接涂色 / 右下拉选色）
        let hl_bar_color = self
            .last_doc_highlight
            .to_rgb()
            .map(|c| rgb(((c.r as u32) << 16) | ((c.g as u32) << 8) | (c.b as u32)))
            .unwrap_or_else(|| rgb(0xFACC15));
        let highlight_split = div()
            .h(px(25.0))
            .rounded(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .when(sub_popup == Some(MiniToolbarSubPopup::Highlight), |d| {
                d.bg(theme.accent_tint)
            })
            .child(
                div()
                    .id(if standalone { "mt-hl-apply" } else { "cmt-hl-apply" })
                    .w(px(22.0))
                    .h_full()
                    .rounded_l(px(4.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(1.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            let color = this.last_doc_highlight;
                            this.apply_doc_char_format_to_selection(
                                "设置突出显示",
                                |f| f.highlight_color = color,
                                w,
                                cx,
                            );
                            this.status_hint =
                                format!("已应用突出显示：{}", color.display_name());
                            cx.notify();
                        }),
                    )
                    .child(lucide_icon(LucideIcon::Highlighter, 12.5, theme.text_primary))
                    .child(div().w(px(14.0)).h(px(2.5)).rounded(px(1.0)).bg(hl_bar_color)),
            )
            .child(
                div()
                    .id(if standalone { "mt-hl-drop" } else { "cmt-hl-drop" })
                    .w(px(12.0))
                    .h_full()
                    .rounded_r(px(4.0))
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
                            if standalone {
                                if let Some(ref mut st) = this.doc_mini_toolbar {
                                    st.sub_popup = if st.sub_popup
                                        == Some(MiniToolbarSubPopup::Highlight)
                                    {
                                        None
                                    } else {
                                        Some(MiniToolbarSubPopup::Highlight)
                                    };
                                }
                            } else {
                                this.context_menu = None;
                                this.doc_mini_toolbar = Some(DocMiniToolbarState {
                                    anchor: gpui::point(px(bar_left), px(bar_top + 74.0)),
                                    selection_bottom_y: bar_top,
                                    sub_popup: Some(MiniToolbarSubPopup::Highlight),
                                });
                            }
                            cx.notify();
                        }),
                    )
                    .child(lucide_icon(LucideIcon::ChevronDown, 9.0, theme.text_secondary)),
            );

        // 字体颜色分体按钮（左直接套用 / 右下拉打开 10×6 调色板）
        let tc = self.last_text_color;
        let tc_bar = rgb(((tc.r as u32) << 16) | ((tc.g as u32) << 8) | (tc.b as u32));
        let text_color_split = div()
            .h(px(25.0))
            .rounded(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .child(
                div()
                    .id(if standalone { "mt-tc-apply" } else { "cmt-tc-apply" })
                    .w(px(22.0))
                    .h_full()
                    .rounded_l(px(4.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(0.5))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            let c = this.last_text_color;
                            this.apply_text_color_choice(Some(c), w, cx);
                        }),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .line_height(px(13.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("A"),
                    )
                    .child(div().w(px(14.0)).h(px(2.5)).rounded(px(1.0)).bg(tc_bar)),
            )
            .child(
                div()
                    .id(if standalone { "mt-tc-drop" } else { "cmt-tc-drop" })
                    .w(px(12.0))
                    .h_full()
                    .rounded_r(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            this.context_menu = None;
                            let ax = (f32::from(ev.position.x) - 30.0).max(8.0);
                            let ay = f32::from(ev.position.y) + 14.0;
                            this.toggle_ribbon_popup(RibbonPopupKind::TextColor, ax, ay, w, cx);
                        }),
                    )
                    .child(lucide_icon(LucideIcon::ChevronDown, 9.0, theme.text_secondary)),
            );

        // 对齐方式快速选择按钮
        let align_icon = match cur_align {
            TextAlignKind::Left => LucideIcon::AlignLeft,
            TextAlignKind::Center => LucideIcon::AlignCenter,
            TextAlignKind::Right => LucideIcon::AlignRight,
            TextAlignKind::Justify => LucideIcon::AlignJustify,
        };
        let align_btn = div()
            .id(if standalone { "mt-align" } else { "cmt-align" })
            .h(px(25.0))
            .px(px(4.0))
            .rounded(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .cursor_pointer()
            .when(sub_popup == Some(MiniToolbarSubPopup::Alignment), |d| {
                d.bg(theme.accent_tint).border_1().border_color(theme.accent)
            })
            .when(sub_popup != Some(MiniToolbarSubPopup::Alignment), |d| {
                d.hover(move |s| s.bg(theme.hover_bg))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, w, cx| {
                    cx.stop_propagation();
                    w.prevent_default();
                    if standalone {
                        if let Some(ref mut st) = this.doc_mini_toolbar {
                            st.sub_popup = if st.sub_popup == Some(MiniToolbarSubPopup::Alignment) {
                                None
                            } else {
                                Some(MiniToolbarSubPopup::Alignment)
                            };
                        }
                    } else {
                        let next = match cur_align {
                            TextAlignKind::Left => TextAlignKind::Center,
                            TextAlignKind::Center => TextAlignKind::Right,
                            TextAlignKind::Right => TextAlignKind::Justify,
                            TextAlignKind::Justify => TextAlignKind::Left,
                        };
                        this.apply_doc_format_to_selection(
                            |st, p| st.set_paragraph_alignment(p, next),
                            w,
                            cx,
                        );
                        this.status_hint = format!("已切换为{}", next.display_name());
                    }
                    cx.notify();
                }),
            )
            .child(lucide_icon(align_icon, 13.5, theme.accent))
            .child(lucide_icon(LucideIcon::ChevronDown, 9.0, theme.text_secondary));

        // 项目符号与编号按钮
        let list_btn = div()
            .id(if standalone { "mt-list" } else { "cmt-list" })
            .h(px(25.0))
            .px(px(4.0))
            .rounded(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .cursor_pointer()
            .when(sub_popup == Some(MiniToolbarSubPopup::List), |d| {
                d.bg(theme.accent_tint).border_1().border_color(theme.accent)
            })
            .when(sub_popup != Some(MiniToolbarSubPopup::List), |d| {
                d.hover(move |s| s.bg(theme.hover_bg))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, w, cx| {
                    cx.stop_propagation();
                    w.prevent_default();
                    if standalone {
                        if let Some(ref mut st) = this.doc_mini_toolbar {
                            st.sub_popup = if st.sub_popup == Some(MiniToolbarSubPopup::List) {
                                None
                            } else {
                                Some(MiniToolbarSubPopup::List)
                            };
                        }
                        cx.notify();
                    } else {
                        this.context_menu = None;
                        this.toggle_doc_list_prefix(false, w, cx);
                    }
                }),
            )
            .child(lucide_icon(LucideIcon::List, 13.5, theme.text_primary))
            .child(lucide_icon(LucideIcon::ChevronDown, 9.0, theme.text_secondary));

        // 按截图 1（选中独立浮动栏）与截图 2（右键联动紧凑栏）精准排布两行按钮
        let (row1, row2) = if standalone {
            let r1 = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .child(mini_btn(
                    "mt-copy",
                    LucideIcon::Copy,
                    false,
                    Box::new(|this, _, cx| {
                        this.copy_action(cx);
                        this.doc_mini_toolbar = None;
                    }),
                    cx,
                ))
                .child(mini_btn(
                    "mt-paste",
                    LucideIcon::ClipboardPaste,
                    false,
                    Box::new(|this, w, cx| {
                        this.paste_action(w, cx);
                        this.doc_mini_toolbar = None;
                    }),
                    cx,
                ))
                .child(div().w(px(1.0)).h(px(16.0)).mx(px(1.0)).bg(theme.border_subtle))
                .child(font_combo)
                .child(size_combo)
                .child(inc_btn)
                .child(dec_btn);

            let r2 = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .child(mini_btn(
                    "mt-cut",
                    LucideIcon::Scissors,
                    false,
                    Box::new(|this, w, cx| {
                        this.cut_action(w, cx);
                        this.doc_mini_toolbar = None;
                    }),
                    cx,
                ))
                .child(mini_btn(
                    "mt-painter",
                    LucideIcon::Paintbrush,
                    painter_on,
                    Box::new(|this, w, cx| {
                        this.toggle_doc_format_painter(w, cx);
                    }),
                    cx,
                ))
                .child(div().w(px(1.0)).h(px(16.0)).mx(px(2.0)).bg(theme.border_subtle))
                .child(mini_btn(
                    "mt-bold",
                    LucideIcon::Bold,
                    cur_bold,
                    Box::new(|this, w, cx| {
                        this.toggle_doc_bold_action(w, cx);
                    }),
                    cx,
                ))
                .child(mini_btn(
                    "mt-italic",
                    LucideIcon::Italic,
                    cur_italic,
                    Box::new(|this, w, cx| {
                        this.toggle_doc_italic_action(w, cx);
                    }),
                    cx,
                ))
                .child(mini_btn(
                    "mt-underline",
                    LucideIcon::Underline,
                    cur_underline,
                    Box::new(|this, w, cx| {
                        this.toggle_doc_underline_action(w, cx);
                    }),
                    cx,
                ))
                .child(highlight_split)
                .child(text_color_split)
                .child(align_btn)
                .child(list_btn);
            (r1, r2)
        } else {
            // 截图 2：右键菜单下方联动紧凑双行工具栏
            let r1 = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .child(font_combo)
                .child(size_combo)
                .child(inc_btn)
                .child(dec_btn)
                .child(list_btn);

            let r2 = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(2.5))
                .child(mini_btn(
                    "cmt-bold",
                    LucideIcon::Bold,
                    cur_bold,
                    Box::new(|this, w, cx| {
                        this.toggle_doc_bold_action(w, cx);
                    }),
                    cx,
                ))
                .child(mini_btn(
                    "cmt-italic",
                    LucideIcon::Italic,
                    cur_italic,
                    Box::new(|this, w, cx| {
                        this.toggle_doc_italic_action(w, cx);
                    }),
                    cx,
                ))
                .child(mini_btn(
                    "cmt-underline",
                    LucideIcon::Underline,
                    cur_underline,
                    Box::new(|this, w, cx| {
                        this.toggle_doc_underline_action(w, cx);
                    }),
                    cx,
                ))
                .child(highlight_split)
                .child(text_color_split)
                .child(align_btn)
                .child(mini_btn(
                    "cmt-painter",
                    LucideIcon::Paintbrush,
                    painter_on,
                    Box::new(|this, w, cx| {
                        this.context_menu = None;
                        this.toggle_doc_format_painter(w, cx);
                    }),
                    cx,
                ));
            (r1, r2)
        };

        let mut wrapper = div().flex().flex_col().gap(px(4.0)).child(
            div()
                .bg(theme.surface_white)
                .border_1()
                .border_color(theme.border_subtle)
                .rounded(px(6.0))
                .shadow_lg()
                .px(px(6.0))
                .py(px(5.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(row1)
                .child(row2),
        );

        // 渲染子浮层（荧光笔 8 色板 / 4 项对齐菜单 / 项目符号编号菜单）
        if let Some(sub) = sub_popup {
            let sub_card: AnyElement = match sub {
                MiniToolbarSubPopup::Highlight => {
                    let mut swatches = div()
                        .bg(theme.surface_white)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .rounded(px(6.0))
                        .shadow_lg()
                        .p(px(6.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0));
                    for (i, &hl) in DocHighlightColor::ALL.iter().enumerate() {
                        let fill_c = hl
                            .to_rgb()
                            .map(|c| rgb(((c.r as u32) << 16) | ((c.g as u32) << 8) | (c.b as u32)))
                            .unwrap_or(theme.surface_white);
                        let is_none = hl == DocHighlightColor::None;
                        swatches = swatches.child(
                            div()
                                .id(("mt-hl-opt", i))
                                .h(px(22.0))
                                .px(px(if is_none { 6.0 } else { 0.0 }))
                                .min_w(px(22.0))
                                .rounded(px(4.0))
                                .bg(fill_c)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.border_color(theme.accent))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, w, cx| {
                                        cx.stop_propagation();
                                        w.prevent_default();
                                        if hl != DocHighlightColor::None {
                                            this.last_doc_highlight = hl;
                                        }
                                        this.apply_doc_char_format_to_selection(
                                            "设置突出显示",
                                            |f| f.highlight_color = hl,
                                            w,
                                            cx,
                                        );
                                        if let Some(ref mut st) = this.doc_mini_toolbar {
                                            st.sub_popup = None;
                                        }
                                        this.status_hint =
                                            format!("已设置突出显示：{}", hl.display_name());
                                        cx.notify();
                                    }),
                                )
                                .when(is_none, |d| {
                                    d.text_size(px(10.5))
                                        .text_color(theme.text_secondary)
                                        .child("无颜色")
                                }),
                        );
                    }
                    swatches.into_any_element()
                }
                MiniToolbarSubPopup::Alignment => {
                    let opts = [
                        (TextAlignKind::Left, LucideIcon::AlignLeft, "左对齐"),
                        (TextAlignKind::Center, LucideIcon::AlignCenter, "居中对齐"),
                        (TextAlignKind::Right, LucideIcon::AlignRight, "右对齐"),
                        (TextAlignKind::Justify, LucideIcon::AlignJustify, "两端对齐"),
                    ];
                    let mut row = div()
                        .bg(theme.surface_white)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .rounded(px(6.0))
                        .shadow_lg()
                        .p(px(4.0))
                        .flex()
                        .flex_row()
                        .gap(px(3.0));
                    for (i, (kind, icon, lbl)) in opts.into_iter().enumerate() {
                        let active = cur_align == kind;
                        row = row.child(
                            div()
                                .id(("mt-align-opt", i))
                                .h(px(24.0))
                                .px(px(7.0))
                                .rounded(px(4.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .when(active, |d| {
                                    d.bg(theme.accent_tint)
                                        .border_1()
                                        .border_color(theme.accent)
                                        .text_color(theme.accent)
                                })
                                .when(!active, |d| {
                                    d.text_color(theme.text_primary)
                                        .hover(move |s| s.bg(theme.hover_bg))
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, w, cx| {
                                        cx.stop_propagation();
                                        w.prevent_default();
                                        this.apply_doc_format_to_selection(
                                            |st, p| st.set_paragraph_alignment(p, kind),
                                            w,
                                            cx,
                                        );
                                        if let Some(ref mut st) = this.doc_mini_toolbar {
                                            st.sub_popup = None;
                                        }
                                        this.status_hint = format!("已设为{lbl}");
                                        cx.notify();
                                    }),
                                )
                                .child(lucide_icon(
                                    icon,
                                    12.5,
                                    if active { theme.accent } else { theme.text_secondary },
                                ))
                                .child(lbl),
                        );
                    }
                    row.into_any_element()
                }
                MiniToolbarSubPopup::List => div()
                    .bg(theme.surface_white)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .rounded(px(6.0))
                    .shadow_lg()
                    .p(px(4.0))
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .child(
                        div()
                            .id("mt-list-bullet")
                            .h(px(25.0))
                            .px(px(8.0))
                            .rounded(px(4.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(theme.text_primary)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    if let Some(ref mut st) = this.doc_mini_toolbar {
                                        st.sub_popup = None;
                                    }
                                    this.toggle_doc_list_prefix(false, w, cx);
                                }),
                            )
                            .child(lucide_icon(LucideIcon::List, 13.0, theme.accent))
                            .child("项目符号 (•)"),
                    )
                    .child(
                        div()
                            .id("mt-list-num")
                            .h(px(25.0))
                            .px(px(8.0))
                            .rounded(px(4.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(theme.text_primary)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    if let Some(ref mut st) = this.doc_mini_toolbar {
                                        st.sub_popup = None;
                                    }
                                    this.toggle_doc_list_prefix(true, w, cx);
                                }),
                            )
                            .child(lucide_icon(LucideIcon::ListOrdered, 13.0, theme.accent))
                            .child("编号列表 (1.)"),
                    )
                    .into_any_element(),
            };
            wrapper = wrapper.child(sub_card);
        }

        wrapper.into_any_element()
    }

    // ==================== 2. WPS「段落」设置对话框（截图 3 & 4） ====================

    /// 渲染经典 WPS Word「段落」双页签设置对话框（缩进和间距 + 换行和分页 + 实时排版预览）。
    pub(super) fn render_doc_paragraph_dialog(
        &self,
        dlg: &DocParagraphDialogState,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let s = &dlg.settings;
        let is_dark = theme.appearance.is_dark();
        let primary_bg = if is_dark { rgb(0x2B6CB0) } else { theme.accent };
        let primary_hover = if is_dark {
            rgb(0x3681CE)
        } else {
            theme.accent_hover
        };

        let section_header = |title: &'static str| {
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.accent)
                        .child(title),
                )
                .child(div().flex_1().h(px(1.0)).bg(theme.border_subtle))
        };

        let tab_btn = |id: &'static str, label: &'static str, tab: DocParagraphDialogTab, cx: &mut Context<Self>| {
            let active = dlg.tab == tab;
            div()
                .id(id)
                .h(px(28.0))
                .px(px(14.0))
                .rounded_t(px(5.0))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .when(active, |d| {
                    d.bg(theme.surface_white)
                        .border_t_2()
                        .border_l_1()
                        .border_r_1()
                        .border_color(theme.accent)
                        .text_color(theme.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!active, |d| {
                    d.bg(theme.subtle_panel_bg)
                        .text_color(theme.text_secondary)
                        .hover(move |st| st.bg(theme.hover_bg))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        w.prevent_default();
                        if let Some(ref mut d) = this.doc_paragraph_dialog {
                            d.tab = tab;
                        }
                        cx.notify();
                    }),
                )
                .child(label)
        };

        let body: AnyElement = match dlg.tab {
            DocParagraphDialogTab::IndentsAndSpacing => {
                // 对齐方式 4 选 1
                let mut align_row = div().flex().flex_row().gap(px(3.0));
                for (i, kind) in [
                    TextAlignKind::Left,
                    TextAlignKind::Center,
                    TextAlignKind::Right,
                    TextAlignKind::Justify,
                ]
                .into_iter()
                .enumerate()
                {
                    let active = s.alignment == kind;
                    align_row = align_row.child(dlg_pill_btn(
                        ("pdlg-al", i),
                        kind.display_name(),
                        active,
                        theme,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                d.settings.alignment = kind;
                            }
                            cx.notify();
                        }),
                    ));
                }

                // 大纲级别 4 选 1
                let mut outline_row = div().flex().flex_row().gap(px(3.0));
                for (i, (lvl, lbl)) in [
                    (None, "正文"),
                    (Some(0u8), "1 级"),
                    (Some(1u8), "2 级"),
                    (Some(2u8), "3 级"),
                ]
                .into_iter()
                .enumerate()
                {
                    let active = s.outline_level == lvl;
                    outline_row = outline_row.child(dlg_pill_btn(
                        ("pdlg-ol", i),
                        lbl,
                        active,
                        theme,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                d.settings.outline_level = lvl;
                            }
                            cx.notify();
                        }),
                    ));
                }

                // 特殊缩进格式 3 选 1
                let mut special_row = div().flex().flex_row().gap(px(3.0));
                for (i, sp) in [
                    DocSpecialIndent::None,
                    DocSpecialIndent::FirstLine,
                    DocSpecialIndent::Hanging,
                ]
                .into_iter()
                .enumerate()
                {
                    let active = s.special_indent == sp;
                    special_row = special_row.child(dlg_pill_btn(
                        ("pdlg-sp", i),
                        sp.display_name(),
                        active,
                        theme,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                d.settings.special_indent = sp;
                                if sp == DocSpecialIndent::None {
                                    d.settings.special_indent_pt = 0.0;
                                } else if d.settings.special_indent_pt < 1.0 {
                                    d.settings.special_indent_pt = 21.0;
                                }
                            }
                            cx.notify();
                        }),
                    ));
                }

                // 行距类型 5 选 1
                let mut ls_row = div().flex().flex_row().gap(px(3.0));
                for (i, &(kind, short_lbl)) in [
                    (DocLineSpacingKind::Single, "单倍"),
                    (DocLineSpacingKind::OneAndHalf, "1.5倍"),
                    (DocLineSpacingKind::Double, "2倍"),
                    (DocLineSpacingKind::Multiple, "多倍"),
                    (DocLineSpacingKind::ExactPt, "固定值"),
                ]
                .iter()
                .enumerate()
                {
                    let active = s.line_spacing_kind == kind;
                    ls_row = ls_row.child(dlg_pill_btn(
                        ("pdlg-ls", i),
                        short_lbl,
                        active,
                        theme,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                d.settings.line_spacing_kind = kind;
                                d.settings.line_spacing_value = match kind {
                                    DocLineSpacingKind::Single => 1.0,
                                    DocLineSpacingKind::OneAndHalf => 1.5,
                                    DocLineSpacingKind::Double => 2.0,
                                    DocLineSpacingKind::Multiple => {
                                        if d.settings.line_spacing_value > 5.0 {
                                            1.25
                                        } else {
                                            d.settings.line_spacing_value.clamp(0.8, 4.0)
                                        }
                                    }
                                    DocLineSpacingKind::ExactPt => {
                                        if d.settings.line_spacing_value < 8.0 {
                                            20.0
                                        } else {
                                            d.settings.line_spacing_value
                                        }
                                    }
                                };
                            }
                            cx.notify();
                        }),
                    ));
                }

                let left_chars = s.indent_left_pt / 10.5;
                let right_chars = s.indent_right_pt / 10.5;
                let spec_chars = s.special_indent_pt / 10.5;
                let before_lines = s.space_before_pt / 12.0;
                let after_lines = s.space_after_pt / 12.0;
                let ls_val_str = if s.line_spacing_kind == DocLineSpacingKind::ExactPt {
                    format!("{:.0} 磅", s.line_spacing_value)
                } else {
                    format!("{:.2} 倍", s.line_spacing_value)
                };

                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    // 常规
                    .child(section_header("常规"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(theme.text_secondary)
                                                    .child("对齐方式(G):"),
                                            )
                                            .child(align_row),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(theme.text_secondary)
                                                    .child("大纲级别(O):"),
                                            )
                                            .child(outline_row),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(dlg_radio_btn(
                                                "pdlg-dir-ltr",
                                                "从左向右(L)",
                                                !s.right_to_left,
                                                theme,
                                                cx.listener(|this, _, w, cx| {
                                                    cx.stop_propagation();
                                                    w.prevent_default();
                                                    if let Some(ref mut d) =
                                                        this.doc_paragraph_dialog
                                                    {
                                                        d.settings.right_to_left = false;
                                                    }
                                                    cx.notify();
                                                }),
                                            ))
                                            .child(dlg_radio_btn(
                                                "pdlg-dir-rtl",
                                                "从右向左(F)",
                                                s.right_to_left,
                                                theme,
                                                cx.listener(|this, _, w, cx| {
                                                    cx.stop_propagation();
                                                    w.prevent_default();
                                                    if let Some(ref mut d) =
                                                        this.doc_paragraph_dialog
                                                    {
                                                        d.settings.right_to_left = true;
                                                    }
                                                    cx.notify();
                                                }),
                                            )),
                                    ),
                            ),
                    )
                    // 缩进
                    .child(section_header("缩进"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(dlg_stepper_row(
                                        "pdlg-ind-l",
                                        "文本之前(R):",
                                        format!("{left_chars:.1} 字符"),
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                                d.settings.indent_left_pt =
                                                    (d.settings.indent_left_pt - 5.25).max(0.0);
                                            }
                                            cx.notify();
                                        }),
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                                d.settings.indent_left_pt =
                                                    (d.settings.indent_left_pt + 5.25).min(210.0);
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(theme.text_secondary)
                                                    .child("特殊格式(S):"),
                                            )
                                            .child(special_row),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(dlg_stepper_row(
                                        "pdlg-ind-r",
                                        "文本之后(X):",
                                        format!("{right_chars:.1} 字符"),
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                                d.settings.indent_right_pt =
                                                    (d.settings.indent_right_pt - 5.25).max(0.0);
                                            }
                                            cx.notify();
                                        }),
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                                d.settings.indent_right_pt =
                                                    (d.settings.indent_right_pt + 5.25).min(210.0);
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(dlg_stepper_row(
                                        "pdlg-ind-sp",
                                        "度量值(Y):",
                                        format!("{spec_chars:.1} 字符"),
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                                d.settings.special_indent_pt =
                                                    (d.settings.special_indent_pt - 5.25).max(0.0);
                                                if d.settings.special_indent_pt <= 0.1 {
                                                    d.settings.special_indent =
                                                        DocSpecialIndent::None;
                                                }
                                            }
                                            cx.notify();
                                        }),
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                                if d.settings.special_indent
                                                    == DocSpecialIndent::None
                                                {
                                                    d.settings.special_indent =
                                                        DocSpecialIndent::FirstLine;
                                                }
                                                d.settings.special_indent_pt =
                                                    (d.settings.special_indent_pt + 5.25).min(126.0);
                                            }
                                            cx.notify();
                                        }),
                                    )),
                            )
                            .child(dlg_checkbox(
                                "pdlg-adj-r",
                                "如果定义了文档网格，则自动调整右缩进(D)",
                                s.adjust_right_indent,
                                theme,
                                cx.listener(|this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    if let Some(ref mut d) = this.doc_paragraph_dialog {
                                        d.settings.adjust_right_indent =
                                            !d.settings.adjust_right_indent;
                                    }
                                    cx.notify();
                                }),
                            )),
                    )
                    // 间距
                    .child(section_header("间距"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(dlg_stepper_row(
                                        "pdlg-sp-b",
                                        "段前(B):",
                                        format!("{before_lines:.1} 行"),
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                                d.settings.space_before_pt =
                                                    (d.settings.space_before_pt - 6.0).max(0.0);
                                            }
                                            cx.notify();
                                        }),
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                                d.settings.space_before_pt =
                                                    (d.settings.space_before_pt + 6.0).min(120.0);
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(theme.text_secondary)
                                                    .child("行距(N):"),
                                            )
                                            .child(ls_row),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(dlg_stepper_row(
                                        "pdlg-sp-e",
                                        "段后(E):",
                                        format!("{after_lines:.1} 行"),
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                                d.settings.space_after_pt =
                                                    (d.settings.space_after_pt - 6.0).max(0.0);
                                            }
                                            cx.notify();
                                        }),
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                                d.settings.space_after_pt =
                                                    (d.settings.space_after_pt + 6.0).min(120.0);
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(dlg_stepper_row(
                                        "pdlg-ls-val",
                                        "设置值(A):",
                                        ls_val_str,
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                                if d.settings.line_spacing_kind
                                                    == DocLineSpacingKind::ExactPt
                                                {
                                                    d.settings.line_spacing_value =
                                                        (d.settings.line_spacing_value - 1.0)
                                                            .max(10.0);
                                                } else {
                                                    d.settings.line_spacing_kind =
                                                        DocLineSpacingKind::Multiple;
                                                    d.settings.line_spacing_value =
                                                        (d.settings.line_spacing_value - 0.25)
                                                            .max(0.75);
                                                }
                                            }
                                            cx.notify();
                                        }),
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_paragraph_dialog {
                                                if d.settings.line_spacing_kind
                                                    == DocLineSpacingKind::ExactPt
                                                {
                                                    d.settings.line_spacing_value =
                                                        (d.settings.line_spacing_value + 1.0)
                                                            .min(80.0);
                                                } else {
                                                    d.settings.line_spacing_kind =
                                                        DocLineSpacingKind::Multiple;
                                                    d.settings.line_spacing_value =
                                                        (d.settings.line_spacing_value + 0.25)
                                                            .min(4.0);
                                                }
                                            }
                                            cx.notify();
                                        }),
                                    )),
                            )
                            .child(dlg_checkbox(
                                "pdlg-snap",
                                "如果定义了文档网格，则与网格对齐(W)",
                                s.snap_to_grid,
                                theme,
                                cx.listener(|this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    if let Some(ref mut d) = this.doc_paragraph_dialog {
                                        d.settings.snap_to_grid = !d.settings.snap_to_grid;
                                    }
                                    cx.notify();
                                }),
                            )),
                    )
                    .into_any_element()
            }

            DocParagraphDialogTab::LineAndPageBreaks => div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(section_header("分页"))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(24.0))
                                .child(div().w(px(180.0)).child(dlg_checkbox(
                                    "pdlg-widow",
                                    "孤行控制(C)",
                                    s.widow_control,
                                    theme,
                                    cx.listener(|this, _, w, cx| {
                                        cx.stop_propagation();
                                        w.prevent_default();
                                        if let Some(ref mut d) = this.doc_paragraph_dialog {
                                            d.settings.widow_control = !d.settings.widow_control;
                                        }
                                        cx.notify();
                                    }),
                                )))
                                .child(div().w(px(180.0)).child(dlg_checkbox(
                                    "pdlg-knext",
                                    "与下段同页(X)",
                                    s.keep_with_next,
                                    theme,
                                    cx.listener(|this, _, w, cx| {
                                        cx.stop_propagation();
                                        w.prevent_default();
                                        if let Some(ref mut d) = this.doc_paragraph_dialog {
                                            d.settings.keep_with_next = !d.settings.keep_with_next;
                                        }
                                        cx.notify();
                                    }),
                                ))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(24.0))
                                .child(div().w(px(180.0)).child(dlg_checkbox(
                                    "pdlg-ktog",
                                    "段中不分页(K)",
                                    s.keep_together,
                                    theme,
                                    cx.listener(|this, _, w, cx| {
                                        cx.stop_propagation();
                                        w.prevent_default();
                                        if let Some(ref mut d) = this.doc_paragraph_dialog {
                                            d.settings.keep_together = !d.settings.keep_together;
                                        }
                                        cx.notify();
                                    }),
                                )))
                                .child(div().w(px(180.0)).child(dlg_checkbox(
                                    "pdlg-pb",
                                    "段前分页(B)",
                                    s.page_break_before,
                                    theme,
                                    cx.listener(|this, _, w, cx| {
                                        cx.stop_propagation();
                                        w.prevent_default();
                                        if let Some(ref mut d) = this.doc_paragraph_dialog {
                                            d.settings.page_break_before =
                                                !d.settings.page_break_before;
                                        }
                                        cx.notify();
                                    }),
                                ))),
                        ),
                )
                .child(section_header("换行"))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(dlg_checkbox(
                            "pdlg-kinsoku",
                            "按中文习惯控制首尾字符(U)",
                            s.kinsoku,
                            theme,
                            cx.listener(|this, _, w, cx| {
                                cx.stop_propagation();
                                w.prevent_default();
                                if let Some(ref mut d) = this.doc_paragraph_dialog {
                                    d.settings.kinsoku = !d.settings.kinsoku;
                                }
                                cx.notify();
                            }),
                        ))
                        .child(dlg_checkbox(
                            "pdlg-midword",
                            "允许西文在单词中间换行(W)",
                            s.allow_latin_mid_word_wrap,
                            theme,
                            cx.listener(|this, _, w, cx| {
                                cx.stop_propagation();
                                w.prevent_default();
                                if let Some(ref mut d) = this.doc_paragraph_dialog {
                                    d.settings.allow_latin_mid_word_wrap =
                                        !d.settings.allow_latin_mid_word_wrap;
                                }
                                cx.notify();
                            }),
                        ))
                        .child(dlg_checkbox(
                            "pdlg-overflow-p",
                            "允许标点溢出边界(N)",
                            s.overflow_punct,
                            theme,
                            cx.listener(|this, _, w, cx| {
                                cx.stop_propagation();
                                w.prevent_default();
                                if let Some(ref mut d) = this.doc_paragraph_dialog {
                                    d.settings.overflow_punct = !d.settings.overflow_punct;
                                }
                                cx.notify();
                            }),
                        )),
                )
                .child(section_header("字符间距"))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(dlg_checkbox(
                            "pdlg-top-p",
                            "允许行首标点压缩(L)",
                            s.top_line_punct,
                            theme,
                            cx.listener(|this, _, w, cx| {
                                cx.stop_propagation();
                                w.prevent_default();
                                if let Some(ref mut d) = this.doc_paragraph_dialog {
                                    d.settings.top_line_punct = !d.settings.top_line_punct;
                                }
                                cx.notify();
                            }),
                        ))
                        .child(dlg_checkbox(
                            "pdlg-auto-de",
                            "自动调整中文与西文的间距(E)",
                            s.auto_space_de,
                            theme,
                            cx.listener(|this, _, w, cx| {
                                cx.stop_propagation();
                                w.prevent_default();
                                if let Some(ref mut d) = this.doc_paragraph_dialog {
                                    d.settings.auto_space_de = !d.settings.auto_space_de;
                                }
                                cx.notify();
                            }),
                        ))
                        .child(dlg_checkbox(
                            "pdlg-auto-dn",
                            "自动调整中文与数字的间距(S)",
                            s.auto_space_dn,
                            theme,
                            cx.listener(|this, _, w, cx| {
                                cx.stop_propagation();
                                w.prevent_default();
                                if let Some(ref mut d) = this.doc_paragraph_dialog {
                                    d.settings.auto_space_dn = !d.settings.auto_space_dn;
                                }
                                cx.notify();
                            }),
                        )),
                )
                .into_any_element(),
        };

        // 实时排版预览区（对照 WPS 截图 3/4：浅灰前一段落 + 当前实时参数段落 + 浅灰后一段落）
        let prev_l = (s.indent_left_pt * 0.7).clamp(0.0, 90.0);
        let prev_r = (s.indent_right_pt * 0.7).clamp(0.0, 90.0);
        let prev_first = match s.special_indent {
            DocSpecialIndent::FirstLine => (s.special_indent_pt * 0.7).clamp(0.0, 48.0),
            _ => 0.0,
        };
        let prev_hang = match s.special_indent {
            DocSpecialIndent::Hanging => (s.special_indent_pt * 0.7).clamp(0.0, 48.0),
            _ => 0.0,
        };
        let prev_before = (s.space_before_pt * 0.45).clamp(2.0, 18.0);
        let prev_after = (s.space_after_pt * 0.45).clamp(2.0, 18.0);
        let prev_lh = match s.line_spacing_kind {
            DocLineSpacingKind::Single => 12.0,
            DocLineSpacingKind::OneAndHalf => 15.0,
            DocLineSpacingKind::Double => 18.0,
            DocLineSpacingKind::Multiple => (11.5 * s.line_spacing_value).clamp(11.0, 22.0),
            DocLineSpacingKind::ExactPt => (s.line_spacing_value * 0.72).clamp(11.0, 22.0),
        };

        let preview_align_cls = |el: gpui::Div| match s.alignment {
            TextAlignKind::Center => el.text_center(),
            TextAlignKind::Right => el.text_right(),
            _ => el.text_left(),
        };

        let preview_box = div()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(section_header("预览"))
            .child(
                div()
                    .w_full()
                    .h(px(94.0))
                    .rounded(px(5.0))
                    .bg(theme.paper_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .px(px(14.0))
                    .py(px(7.0))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(9.0))
                            .line_height(px(11.5))
                            .text_color(theme.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child("前一段落前一段落前一段落前一段落前一段落前一段落前一段落前一段落前一段落前一段落"),
                    )
                    .child(
                        div()
                            .pt(px(prev_before))
                            .pb(px(prev_after))
                            .pl(px(prev_l))
                            .pr(px(prev_r))
                            .flex()
                            .flex_col()
                            .child(
                                preview_align_cls(
                                    div()
                                        .pl(px(prev_first))
                                        .text_size(px(9.5))
                                        .line_height(px(prev_lh))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_primary),
                                )
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child("当前段落实时预览：支持首行缩进、悬挂缩进、倍距与固定行距实时对照。"),
                            )
                            .child(
                                preview_align_cls(
                                    div()
                                        .pl(px(prev_hang))
                                        .text_size(px(9.5))
                                        .line_height(px(prev_lh))
                                        .text_color(theme.text_primary),
                                )
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child("Plume Office 原生 DirectWrite 排版与 .docx 段落属性无损同步保存。"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(9.0))
                            .line_height(px(11.5))
                            .text_color(theme.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child("后一段落后一段落后一段落后一段落后一段落后一段落后一段落后一段落后一段落后一段落"),
                    ),
            );

        let modal = div()
            .id("wps-paragraph-dialog")
            .w(px(492.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(8.0))
            .shadow_lg()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                cx.stop_propagation();
                w.prevent_default();
            })
            // 标题栏
            .child(
                div()
                    .h(px(38.0))
                    .px(px(14.0))
                    .bg(theme.header_bg)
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
                            .gap(px(8.0))
                            .child(
                                div()
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded(px(4.0))
                                    .bg(primary_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(lucide_icon(LucideIcon::Pilcrow, 12.0, gpui::white())),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child("段落"),
                            ),
                    )
                    .child(
                        div()
                            .id("pdlg-close-x")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |st| st.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    this.doc_paragraph_dialog = None;
                                    this.focus_doc_editor(w, cx);
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::X, 14.0, theme.text_secondary)),
                    ),
            )
            // 页签栏
            .child(
                div()
                    .px(px(14.0))
                    .pt(px(8.0))
                    .bg(theme.ribbon_bg)
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .child(tab_btn(
                        "pdlg-tab-indent",
                        "缩进和间距(I)",
                        DocParagraphDialogTab::IndentsAndSpacing,
                        cx,
                    ))
                    .child(tab_btn(
                        "pdlg-tab-breaks",
                        "换行和分页(P)",
                        DocParagraphDialogTab::LineAndPageBreaks,
                        cx,
                    )),
            )
            // 主内容区 + 预览
            .child(
                div()
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(body)
                    .child(preview_box),
            )
            // 底部按钮栏
            .child(
                div()
                    .px(px(14.0))
                    .py(px(10.0))
                    .bg(theme.header_bg)
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("pdlg-reset")
                            .h(px(28.0))
                            .px(px(12.0))
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(theme.border_subtle)
                            .bg(theme.surface_white)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(theme.text_primary)
                            .hover(move |st| st.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    if let Some(ref mut d) = this.doc_paragraph_dialog {
                                        d.settings = DocParagraphSettings::default();
                                    }
                                    cx.notify();
                                }),
                            )
                            .child("恢复默认(D)"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("pdlg-cancel")
                                    .h(px(28.0))
                                    .px(px(16.0))
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .bg(theme.surface_white)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_primary)
                                    .hover(move |st| st.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            this.doc_paragraph_dialog = None;
                                            this.focus_doc_editor(w, cx);
                                            cx.notify();
                                        }),
                                    )
                                    .child("取消"),
                            )
                            .child(
                                div()
                                    .id("pdlg-ok")
                                    .h(px(28.0))
                                    .px(px(20.0))
                                    .rounded(px(4.0))
                                    .bg(primary_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui::white())
                                    .hover(move |st| st.bg(primary_hover))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            this.commit_doc_paragraph_dialog(w, cx);
                                        }),
                                    )
                                    .child("确定"),
                            ),
                    ),
            );

        div()
            .id("wps-paragraph-dialog-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000048))
            .flex()
            .items_center()
            .justify_center()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.doc_paragraph_dialog = None;
                    this.focus_doc_editor(w, cx);
                    cx.notify();
                }),
            )
            .child(modal)
            .into_any_element()
    }

    // ==================== 3. WPS「字体」设置对话框（截图 5 & 6） ====================

    /// 渲染经典 WPS Word「字体」双页签设置对话框（字体 + 字符间距 + 实时字体预览框）。
    pub(super) fn render_doc_font_dialog(
        &self,
        dlg: &DocFontDialogState,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let s = &dlg.settings;
        let is_dark = theme.appearance.is_dark();
        let primary_bg = if is_dark { rgb(0x2B6CB0) } else { theme.accent };
        let primary_hover = if is_dark {
            rgb(0x3681CE)
        } else {
            theme.accent_hover
        };

        let section_header = |title: &'static str| {
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.accent)
                        .child(title),
                )
                .child(div().flex_1().h(px(1.0)).bg(theme.border_subtle))
        };

        let tab_btn = |id: &'static str, label: &'static str, tab: DocFontDialogTab, cx: &mut Context<Self>| {
            let active = dlg.tab == tab;
            div()
                .id(id)
                .h(px(28.0))
                .px(px(14.0))
                .rounded_t(px(5.0))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .when(active, |d| {
                    d.bg(theme.surface_white)
                        .border_t_2()
                        .border_l_1()
                        .border_r_1()
                        .border_color(theme.accent)
                        .text_color(theme.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!active, |d| {
                    d.bg(theme.subtle_panel_bg)
                        .text_color(theme.text_secondary)
                        .hover(move |st| st.bg(theme.hover_bg))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        w.prevent_default();
                        if let Some(ref mut d) = this.doc_font_dialog {
                            d.tab = tab;
                        }
                        cx.notify();
                    }),
                )
                .child(label)
        };

        let body: AnyElement = match dlg.tab {
            DocFontDialogTab::Font => {
                // 1. 中文字体滚动列表
                let mut cn_list = div()
                    .id("fdlg-cn-scroll")
                    .w_full()
                    .h(px(94.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.font_dialog_cn_scroll)
                    .pr(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(1.0));
                for (i, &(raw, cn_lbl)) in DIALOG_CN_FONTS.iter().enumerate() {
                    let active = s.east_asia_font.eq_ignore_ascii_case(raw);
                    cn_list = cn_list.child(
                        div()
                            .id(("fdlg-cn-f", i))
                            .h(px(23.0))
                            .px(px(7.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .font_family(raw)
                            .text_size(px(12.0))
                            .when(active, |d| {
                                d.bg(theme.accent_tint)
                                    .text_color(theme.accent)
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!active, |d| {
                                d.text_color(theme.text_primary)
                                    .hover(move |st| st.bg(theme.hover_bg))
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    if let Some(ref mut d) = this.doc_font_dialog {
                                        d.settings.east_asia_font = raw.to_string();
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(cn_lbl),
                    );
                }
                let mut cn_box = div()
                    .relative()
                    .w_full()
                    .rounded(px(4.0))
                    .bg(theme.ribbon_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .p(px(2.0))
                    .child(cn_list);
                if let Some(sb) = render_popup_scrollbar_indicator(&self.font_dialog_cn_scroll, 94.0)
                {
                    cn_box = cn_box.child(sb);
                }

                // 西文字体胶囊循环切换
                let mut ascii_pills = div().flex().flex_row().flex_wrap().gap(px(3.0));
                for (i, &af) in DIALOG_ASCII_FONTS.iter().take(4).enumerate() {
                    let active = s.ascii_font.eq_ignore_ascii_case(af);
                    ascii_pills = ascii_pills.child(dlg_pill_btn(
                        ("fdlg-af", i),
                        af,
                        active,
                        theme,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            if let Some(ref mut d) = this.doc_font_dialog {
                                d.settings.ascii_font = af.to_string();
                            }
                            cx.notify();
                        }),
                    ));
                }

                // 2. 字形列表（常规 / 倾斜 / 加粗 / 加粗 倾斜）
                let style_opts = [
                    ("常规", false, false),
                    ("倾斜", false, true),
                    ("加粗", true, false),
                    ("加粗 倾斜", true, true),
                ];
                let mut style_list = div()
                    .w_full()
                    .h(px(124.0))
                    .rounded(px(4.0))
                    .bg(theme.ribbon_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .p(px(2.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0));
                for (i, (lbl, b, it)) in style_opts.into_iter().enumerate() {
                    let active = s.bold == b && s.italic == it;
                    let mut row = div()
                        .id(("fdlg-st", i))
                        .h(px(25.0))
                        .px(px(7.0))
                        .rounded(px(3.0))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .when(b, |d| d.font_weight(FontWeight::BOLD))
                        .when(it, |d| d.italic())
                        .when(active, |d| d.bg(theme.accent_tint).text_color(theme.accent))
                        .when(!active, |d| {
                            d.text_color(theme.text_primary)
                                .hover(move |st| st.bg(theme.hover_bg))
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                w.prevent_default();
                                if let Some(ref mut d) = this.doc_font_dialog {
                                    d.settings.bold = b;
                                    d.settings.italic = it;
                                }
                                cx.notify();
                            }),
                        )
                        .child(lbl);
                    let _ = &mut row;
                    style_list = style_list.child(row);
                }

                // 3. 字号列表（中文字号 + 数值含 13.5pt）
                let mut sz_list = div()
                    .id("fdlg-sz-scroll")
                    .w_full()
                    .h(px(124.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.font_dialog_sz_scroll)
                    .pr(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(1.0));
                for (i, &(lbl, val)) in DIALOG_FONT_SIZES.iter().enumerate() {
                    let active = s.font_size_tenth_pt == val;
                    let pt_txt = if val % 10 == 0 {
                        format!("{}pt", val / 10)
                    } else {
                        format!("{:.1}pt", val as f32 / 10.0)
                    };
                    sz_list = sz_list.child(
                        div()
                            .id(("fdlg-sz-opt", i))
                            .h(px(22.0))
                            .px(px(6.0))
                            .rounded(px(3.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .when(active, |d| {
                                d.bg(theme.accent_tint)
                                    .text_color(theme.accent)
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!active, |d| {
                                d.text_color(theme.text_primary)
                                    .hover(move |st| st.bg(theme.hover_bg))
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    if let Some(ref mut d) = this.doc_font_dialog {
                                        d.settings.font_size_tenth_pt = val;
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(lbl)
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(theme.text_muted)
                                    .child(pt_txt),
                            ),
                    );
                }
                let mut sz_box = div()
                    .relative()
                    .w_full()
                    .rounded(px(4.0))
                    .bg(theme.ribbon_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .p(px(2.0))
                    .child(sz_list);
                if let Some(sb) = render_popup_scrollbar_indicator(&self.font_dialog_sz_scroll, 124.0)
                {
                    sz_box = sz_box.child(sb);
                }

                // 字体颜色快速色板
                let mut color_row = div().flex().flex_row().items_center().gap(px(4.0));
                for (i, &(lbl, hex_opt)) in DIALOG_FONT_COLORS.iter().enumerate() {
                    let target = hex_opt.map(ColorRgb::from_u32_rgb);
                    let active = s.text_color == target;
                    let swatch_bg = hex_opt.map(rgb).unwrap_or(theme.text_primary);
                    color_row = color_row.child(
                        div()
                            .id(("fdlg-col", i))
                            .h(px(20.0))
                            .min_w(px(if hex_opt.is_none() { 34.0 } else { 20.0 }))
                            .px(px(if hex_opt.is_none() { 5.0 } else { 0.0 }))
                            .rounded(px(3.0))
                            .bg(if hex_opt.is_none() {
                                theme.subtle_panel_bg
                            } else {
                                swatch_bg
                            })
                            .border_1()
                            .border_color(if active {
                                theme.accent
                            } else {
                                theme.border_subtle
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |st| st.border_color(theme.accent))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    if let Some(ref mut d) = this.doc_font_dialog {
                                        d.settings.text_color = target;
                                    }
                                    cx.notify();
                                }),
                            )
                            .when(hex_opt.is_none(), |d| {
                                d.text_size(px(10.0))
                                    .text_color(theme.text_primary)
                                    .child(lbl)
                            }),
                    );
                }

                // 下划线线型行
                let mut ul_row = div().flex().flex_row().items_center().gap(px(3.0));
                for (i, &ul) in [
                    DocUnderlineKind::None,
                    DocUnderlineKind::Single,
                    DocUnderlineKind::Double,
                    DocUnderlineKind::Thick,
                    DocUnderlineKind::Dotted,
                    DocUnderlineKind::Wave,
                ]
                .iter()
                .enumerate()
                {
                    let active = s.underline_kind == ul;
                    ul_row = ul_row.child(dlg_pill_btn(
                        ("fdlg-ul", i),
                        ul.display_name(),
                        active,
                        theme,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            if let Some(ref mut d) = this.doc_font_dialog {
                                d.settings.underline_kind = ul;
                            }
                            cx.notify();
                        }),
                    ));
                }

                // 突出显示荧光笔行
                let mut hl_row = div().flex().flex_row().items_center().gap(px(4.0));
                for (i, &hl) in DocHighlightColor::ALL.iter().enumerate() {
                    let active = s.highlight_color == hl;
                    let is_none = hl == DocHighlightColor::None;
                    let bg_c = hl
                        .to_rgb()
                        .map(|c| rgb(((c.r as u32) << 16) | ((c.g as u32) << 8) | (c.b as u32)))
                        .unwrap_or(theme.subtle_panel_bg);
                    hl_row = hl_row.child(
                        div()
                            .id(("fdlg-hl", i))
                            .h(px(20.0))
                            .min_w(px(if is_none { 34.0 } else { 20.0 }))
                            .px(px(if is_none { 5.0 } else { 0.0 }))
                            .rounded(px(3.0))
                            .bg(bg_c)
                            .border_1()
                            .border_color(if active {
                                theme.accent
                            } else {
                                theme.border_subtle
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |st| st.border_color(theme.accent))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    if let Some(ref mut d) = this.doc_font_dialog {
                                        d.settings.highlight_color = hl;
                                    }
                                    cx.notify();
                                }),
                            )
                            .when(is_none, |d| {
                                d.text_size(px(10.0))
                                    .text_color(theme.text_primary)
                                    .child("无")
                            }),
                    );
                }

                let cur_size_display = if s.font_size_tenth_pt % 10 == 0 {
                    format!("{}", s.font_size_tenth_pt / 10)
                } else {
                    format!("{:.1}", s.font_size_tenth_pt as f32 / 10.0)
                };

                div()
                    .flex()
                    .flex_col()
                    .gap(px(9.0))
                    // 经典三列字体/字形/字号选择器
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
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
                                                    .text_color(theme.text_secondary)
                                                    .child("中文字体(T):"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.accent)
                                                    .child(display_font_name_cn(&s.east_asia_font)),
                                            ),
                                    )
                                    .child(cn_box)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(4.0))
                                            .pt(px(2.0))
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_size(px(10.5))
                                                    .text_color(theme.text_secondary)
                                                    .child("西文(X):"),
                                            )
                                            .child(ascii_pills),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(106.0))
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(theme.text_secondary)
                                            .child("字形(Y):"),
                                    )
                                    .child(style_list),
                            )
                            .child(
                                div()
                                    .w(px(116.0))
                                    .flex_shrink_0()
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
                                                    .text_color(theme.text_secondary)
                                                    .child("字号(S):"),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(2.0))
                                                    .child(
                                                        div()
                                                            .id("fdlg-sz-minus")
                                                            .w(px(16.0))
                                                            .h(px(16.0))
                                                            .rounded(px(3.0))
                                                            .bg(theme.subtle_panel_bg)
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .cursor_pointer()
                                                            .text_size(px(10.0))
                                                            .hover(move |st| st.bg(theme.hover_bg))
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                cx.listener(|this, _, w, cx| {
                                                                    cx.stop_propagation();
                                                                    w.prevent_default();
                                                                    if let Some(ref mut d) =
                                                                        this.doc_font_dialog
                                                                    {
                                                                        d.settings
                                                                            .font_size_tenth_pt = d
                                                                            .settings
                                                                            .font_size_tenth_pt
                                                                            .saturating_sub(5)
                                                                            .max(50);
                                                                    }
                                                                    cx.notify();
                                                                }),
                                                            )
                                                            .child("-"),
                                                    )
                                                    .child(
                                                        div()
                                                            .min_w(px(26.0))
                                                            .text_center()
                                                            .text_size(px(10.5))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(theme.accent)
                                                            .child(cur_size_display),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("fdlg-sz-plus")
                                                            .w(px(16.0))
                                                            .h(px(16.0))
                                                            .rounded(px(3.0))
                                                            .bg(theme.subtle_panel_bg)
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .cursor_pointer()
                                                            .text_size(px(10.0))
                                                            .hover(move |st| st.bg(theme.hover_bg))
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                cx.listener(|this, _, w, cx| {
                                                                    cx.stop_propagation();
                                                                    w.prevent_default();
                                                                    if let Some(ref mut d) =
                                                                        this.doc_font_dialog
                                                                    {
                                                                        d.settings
                                                                            .font_size_tenth_pt = (d
                                                                            .settings
                                                                            .font_size_tenth_pt
                                                                            + 5)
                                                                        .min(720);
                                                                    }
                                                                    cx.notify();
                                                                }),
                                                            )
                                                            .child("+"),
                                                    ),
                                            ),
                                    )
                                    .child(sz_box),
                            ),
                    )
                    // 所有文字
                    .child(section_header("所有文字"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .w(px(72.0))
                                            .flex_shrink_0()
                                            .text_size(px(11.0))
                                            .text_color(theme.text_secondary)
                                            .child("字体颜色(C):"),
                                    )
                                    .child(color_row),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .w(px(72.0))
                                            .flex_shrink_0()
                                            .text_size(px(11.0))
                                            .text_color(theme.text_secondary)
                                            .child("下划线(U):"),
                                    )
                                    .child(ul_row),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .w(px(72.0))
                                            .flex_shrink_0()
                                            .text_size(px(11.0))
                                            .text_color(theme.text_secondary)
                                            .child("突出显示(H):"),
                                    )
                                    .child(hl_row),
                            ),
                    )
                    // 效果（2 列复选框，复刻截图 5）
                    .child(section_header("效果"))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(28.0))
                            .child(
                                div()
                                    .w(px(160.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(dlg_checkbox(
                                        "fdlg-eff-strike",
                                        "删除线(K)",
                                        s.strikethrough,
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.strikethrough =
                                                    !d.settings.strikethrough;
                                                if d.settings.strikethrough {
                                                    d.settings.double_strikethrough = false;
                                                }
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(dlg_checkbox(
                                        "fdlg-eff-dstrike",
                                        "双删除线(G)",
                                        s.double_strikethrough,
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.double_strikethrough =
                                                    !d.settings.double_strikethrough;
                                                if d.settings.double_strikethrough {
                                                    d.settings.strikethrough = false;
                                                }
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(dlg_checkbox(
                                        "fdlg-eff-sup",
                                        "上标(P)",
                                        s.superscript,
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.superscript = !d.settings.superscript;
                                                if d.settings.superscript {
                                                    d.settings.subscript = false;
                                                }
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(dlg_checkbox(
                                        "fdlg-eff-sub",
                                        "下标(B)",
                                        s.subscript,
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.subscript = !d.settings.subscript;
                                                if d.settings.subscript {
                                                    d.settings.superscript = false;
                                                }
                                            }
                                            cx.notify();
                                        }),
                                    )),
                            )
                            .child(
                                div()
                                    .w(px(180.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(dlg_checkbox(
                                        "fdlg-eff-scaps",
                                        "小型大写字母(M)",
                                        s.small_caps,
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.small_caps = !d.settings.small_caps;
                                                if d.settings.small_caps {
                                                    d.settings.all_caps = false;
                                                }
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(dlg_checkbox(
                                        "fdlg-eff-acaps",
                                        "全部大写字母(A)",
                                        s.all_caps,
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.all_caps = !d.settings.all_caps;
                                                if d.settings.all_caps {
                                                    d.settings.small_caps = false;
                                                }
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(dlg_checkbox(
                                        "fdlg-eff-hidden",
                                        "隐藏文字(H)",
                                        s.hidden,
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.hidden = !d.settings.hidden;
                                            }
                                            cx.notify();
                                        }),
                                    )),
                            ),
                    )
                    .into_any_element()
            }

            DocFontDialogTab::Spacing => {
                // 字符缩放行
                let mut scale_row = div().flex().flex_row().gap(px(4.0));
                for (i, &pct) in [150u16, 120, 100, 90, 80, 66].iter().enumerate() {
                    let active = s.width_scale_pct == pct;
                    scale_row = scale_row.child(dlg_pill_btn(
                        ("fdlg-sc", i),
                        match pct {
                            150 => "150%",
                            120 => "120%",
                            100 => "100%",
                            90 => "90%",
                            80 => "80%",
                            _ => "66%",
                        },
                        active,
                        theme,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            w.prevent_default();
                            if let Some(ref mut d) = this.doc_font_dialog {
                                d.settings.width_scale_pct = pct;
                            }
                            cx.notify();
                        }),
                    ));
                }

                let spacing_mode = if s.char_spacing_pt > 0.05 {
                    1
                } else if s.char_spacing_pt < -0.05 {
                    2
                } else {
                    0
                };
                let pos_mode = if s.char_position_pt > 0.05 {
                    1
                } else if s.char_position_pt < -0.05 {
                    2
                } else {
                    0
                };

                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(section_header("字符缩放与间距"))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .w(px(62.0))
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child("缩放(C):"),
                            )
                            .child(scale_row),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .w(px(62.0))
                                            .text_size(px(11.5))
                                            .text_color(theme.text_secondary)
                                            .child("间距(S):"),
                                    )
                                    .child(dlg_pill_btn(
                                        "fdlg-sp-std",
                                        "标准",
                                        spacing_mode == 0,
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.char_spacing_pt = 0.0;
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(dlg_pill_btn(
                                        "fdlg-sp-exp",
                                        "加宽",
                                        spacing_mode == 1,
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.char_spacing_pt =
                                                    d.settings.char_spacing_pt.abs().max(1.0);
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(dlg_pill_btn(
                                        "fdlg-sp-cond",
                                        "紧缩",
                                        spacing_mode == 2,
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.char_spacing_pt =
                                                    -(d.settings.char_spacing_pt.abs().max(0.5));
                                            }
                                            cx.notify();
                                        }),
                                    )),
                            )
                            .child(dlg_stepper_row(
                                "fdlg-sp-val",
                                "值(B):",
                                format!("{:.1} 磅", s.char_spacing_pt.abs()),
                                theme,
                                cx.listener(|this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    if let Some(ref mut d) = this.doc_font_dialog {
                                        d.settings.char_spacing_pt =
                                            (d.settings.char_spacing_pt - 0.5).clamp(-10.0, 20.0);
                                    }
                                    cx.notify();
                                }),
                                cx.listener(|this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    if let Some(ref mut d) = this.doc_font_dialog {
                                        d.settings.char_spacing_pt =
                                            (d.settings.char_spacing_pt + 0.5).clamp(-10.0, 20.0);
                                    }
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .w(px(62.0))
                                            .text_size(px(11.5))
                                            .text_color(theme.text_secondary)
                                            .child("位置(P):"),
                                    )
                                    .child(dlg_pill_btn(
                                        "fdlg-pos-std",
                                        "标准",
                                        pos_mode == 0,
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.char_position_pt = 0.0;
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(dlg_pill_btn(
                                        "fdlg-pos-up",
                                        "提升",
                                        pos_mode == 1,
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.char_position_pt =
                                                    d.settings.char_position_pt.abs().max(2.0);
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(dlg_pill_btn(
                                        "fdlg-pos-dn",
                                        "降低",
                                        pos_mode == 2,
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.char_position_pt =
                                                    -(d.settings.char_position_pt.abs().max(2.0));
                                            }
                                            cx.notify();
                                        }),
                                    )),
                            )
                            .child(dlg_stepper_row(
                                "fdlg-pos-val",
                                "值(Y):",
                                format!("{:.1} 磅", s.char_position_pt.abs()),
                                theme,
                                cx.listener(|this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    if let Some(ref mut d) = this.doc_font_dialog {
                                        d.settings.char_position_pt =
                                            (d.settings.char_position_pt - 0.5).clamp(-15.0, 15.0);
                                    }
                                    cx.notify();
                                }),
                                cx.listener(|this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    if let Some(ref mut d) = this.doc_font_dialog {
                                        d.settings.char_position_pt =
                                            (d.settings.char_position_pt + 0.5).clamp(-15.0, 15.0);
                                    }
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(section_header("排版微调"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .child(dlg_checkbox(
                                        "fdlg-kern",
                                        "为字体调整字间距(K)",
                                        s.kerning_enabled,
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.kerning_enabled =
                                                    !d.settings.kerning_enabled;
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(dlg_stepper_row(
                                        "fdlg-kern-pt",
                                        "最小字号:",
                                        format!("{:.0} 磅或更大", s.kerning_min_pt),
                                        theme,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.kerning_min_pt =
                                                    (d.settings.kerning_min_pt - 1.0).max(1.0);
                                            }
                                            cx.notify();
                                        }),
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            if let Some(ref mut d) = this.doc_font_dialog {
                                                d.settings.kerning_min_pt =
                                                    (d.settings.kerning_min_pt + 1.0).min(72.0);
                                            }
                                            cx.notify();
                                        }),
                                    )),
                            )
                            .child(dlg_checkbox(
                                "fdlg-grid",
                                "如果定义了文档网格，则对齐网格(W)",
                                s.snap_to_grid,
                                theme,
                                cx.listener(|this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    if let Some(ref mut d) = this.doc_font_dialog {
                                        d.settings.snap_to_grid = !d.settings.snap_to_grid;
                                    }
                                    cx.notify();
                                }),
                            )),
                    )
                    .into_any_element()
            }
        };

        // 实时字体预览框（对照截图 5/6：左右基线引导线 + 真实字体/字号/颜色/高亮/上下标/删除线渲染）
        let prev_sz = ((s.font_size_tenth_pt as f32 / 10.0) * 1.25).clamp(11.0, 28.0);
        let prev_sz = if s.superscript || s.subscript {
            (prev_sz * 0.78).max(10.0)
        } else {
            prev_sz
        };
        let mut prev_ink = theme.adapt_ink_color(s.text_color, false);
        if s.hidden {
            prev_ink.a = 0.35;
        }
        let preview_display = if s.all_caps || s.small_caps {
            dlg.preview_text.to_uppercase()
        } else {
            dlg.preview_text.clone()
        };
        let mut sample_el = div()
            .px(px(6.0))
            .py(px(2.0))
            .rounded(px(2.0))
            .font_family(s.east_asia_font.clone())
            .text_size(px(prev_sz))
            .text_color(prev_ink)
            .when(s.bold, |d| d.font_weight(FontWeight::BOLD))
            .when(s.italic, |d| d.italic())
            .when(s.underline_kind != DocUnderlineKind::None, |d| d.underline())
            .when(s.strikethrough || s.double_strikethrough, |d| d.line_through())
            .when(s.superscript || s.char_position_pt > 0.5, |d| d.mb(px(8.0)))
            .when(s.subscript || s.char_position_pt < -0.5, |d| d.mt(px(8.0)));
        if let Some(hl_rgb) = s.highlight_color.to_rgb() {
            let hl_col: Rgba = if is_dark {
                Rgba {
                    r: hl_rgb.r as f32 / 255.0 * 0.55,
                    g: hl_rgb.g as f32 / 255.0 * 0.55,
                    b: hl_rgb.b as f32 / 255.0 * 0.55,
                    a: 0.55,
                }
            } else {
                rgb(((hl_rgb.r as u32) << 16) | ((hl_rgb.g as u32) << 8) | (hl_rgb.b as u32))
            };
            sample_el = sample_el.bg(hl_col);
        }
        sample_el = sample_el.child(preview_display);

        let _ = (CHINESE_FONT_SIZES, FontStyle::Normal);
        let preview_summary = format!(
            "中文字体：{} · 西文字体：{} · 字号：{}",
            display_font_name_cn(&s.east_asia_font),
            s.ascii_font,
            format_font_size_label(s.font_size_tenth_pt, true)
        );

        let preview_box = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(section_header("预览"))
            .child(
                div()
                    .w_full()
                    .h(px(64.0))
                    .rounded(px(5.0))
                    .bg(theme.paper_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .px(px(14.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .overflow_hidden()
                    .child(div().w(px(52.0)).h(px(1.0)).bg(theme.border_subtle))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(sample_el),
                    )
                    .child(div().w(px(52.0)).h(px(1.0)).bg(theme.border_subtle)),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme.text_muted)
                    .child(preview_summary),
            );

        let modal = div()
            .id("wps-font-dialog")
            .w(px(508.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(8.0))
            .shadow_lg()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                cx.stop_propagation();
                w.prevent_default();
            })
            // 标题栏
            .child(
                div()
                    .h(px(38.0))
                    .px(px(14.0))
                    .bg(theme.header_bg)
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
                            .gap(px(8.0))
                            .child(
                                div()
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded(px(4.0))
                                    .bg(primary_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(lucide_icon(LucideIcon::Type, 12.0, gpui::white())),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child("字体"),
                            ),
                    )
                    .child(
                        div()
                            .id("fdlg-close-x")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |st| st.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    this.doc_font_dialog = None;
                                    this.focus_doc_editor(w, cx);
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::X, 14.0, theme.text_secondary)),
                    ),
            )
            // 页签栏
            .child(
                div()
                    .px(px(14.0))
                    .pt(px(8.0))
                    .bg(theme.ribbon_bg)
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .child(tab_btn("fdlg-tab-font", "字体(N)", DocFontDialogTab::Font, cx))
                    .child(tab_btn(
                        "fdlg-tab-spacing",
                        "字符间距(R)",
                        DocFontDialogTab::Spacing,
                        cx,
                    )),
            )
            // 主内容区 + 预览
            .child(
                div()
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(9.0))
                    .child(body)
                    .child(preview_box),
            )
            // 底部按钮栏
            .child(
                div()
                    .px(px(14.0))
                    .py(px(10.0))
                    .bg(theme.header_bg)
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("fdlg-reset")
                            .h(px(28.0))
                            .px(px(12.0))
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(theme.border_subtle)
                            .bg(theme.surface_white)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(theme.text_primary)
                            .hover(move |st| st.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    cx.stop_propagation();
                                    w.prevent_default();
                                    if let Some(ref mut d) = this.doc_font_dialog {
                                        d.settings = DocFontSettings::default();
                                    }
                                    cx.notify();
                                }),
                            )
                            .child("恢复默认(D)"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("fdlg-cancel")
                                    .h(px(28.0))
                                    .px(px(16.0))
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .bg(theme.surface_white)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_primary)
                                    .hover(move |st| st.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            this.doc_font_dialog = None;
                                            this.focus_doc_editor(w, cx);
                                            cx.notify();
                                        }),
                                    )
                                    .child("取消"),
                            )
                            .child(
                                div()
                                    .id("fdlg-ok")
                                    .h(px(28.0))
                                    .px(px(20.0))
                                    .rounded(px(4.0))
                                    .bg(primary_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui::white())
                                    .hover(move |st| st.bg(primary_hover))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            cx.stop_propagation();
                                            w.prevent_default();
                                            this.commit_doc_font_dialog(w, cx);
                                        }),
                                    )
                                    .child("确定"),
                            ),
                    ),
            );

        div()
            .id("wps-font-dialog-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000048))
            .flex()
            .items_center()
            .justify_center()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.doc_font_dialog = None;
                    this.focus_doc_editor(w, cx);
                    cx.notify();
                }),
            )
            .child(modal)
            .into_any_element()
    }
}

// ==================== 对话框通用 Win11 精致原子控件 ====================

/// 轻量胶囊单选按钮（用于对齐、大纲级别、行距、缩放等分段选择）。
fn dlg_pill_btn(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    active: bool,
    theme: OfficeTheme,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(22.0))
        .px(px(7.0))
        .rounded(px(4.0))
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
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .whitespace_nowrap()
        .text_size(px(11.0))
        .text_color(if active {
            theme.accent
        } else {
            theme.text_primary
        })
        .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
        .hover(move |st| st.border_color(theme.accent))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label)
}

/// 精致 Win11 矢量复选框（用于字体效果与段落分页/换行选项）。
fn dlg_checkbox(
    id: &'static str,
    label: &'static str,
    checked: bool,
    theme: OfficeTheme,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let unchecked_border = if theme.appearance.is_dark() {
        rgb(0x64748B)
    } else {
        rgb(0x94A3B8)
    };
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, on_click)
        .child(
            div()
                .w(px(14.0))
                .h(px(14.0))
                .rounded(px(3.0))
                .border_1()
                .border_color(if checked {
                    theme.accent
                } else {
                    unchecked_border
                })
                .bg(if checked {
                    theme.accent
                } else {
                    theme.surface_white
                })
                .flex()
                .items_center()
                .justify_center()
                .when(checked, |d| {
                    d.child(lucide_icon(LucideIcon::Check, 10.5, gpui::white()))
                }),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(theme.text_primary)
                .child(label),
        )
}

/// 精致 Win11 圆点单选框（用于文本方向从左向右 / 从右向左）。
fn dlg_radio_btn(
    id: &'static str,
    label: &'static str,
    selected: bool,
    theme: OfficeTheme,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, on_click)
        .child(
            div()
                .w(px(13.0))
                .h(px(13.0))
                .rounded(px(7.0))
                .border_1()
                .border_color(if selected {
                    theme.accent
                } else {
                    theme.border_subtle
                })
                .bg(theme.surface_white)
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |d| {
                    d.child(div().w(px(6.5)).h(px(6.5)).rounded(px(4.0)).bg(theme.accent))
                }),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme.text_primary)
                .child(label),
        )
}

/// 带 `−` / `+` 步进器的数值输入条（用于缩进、段前段后、行距值与字符间距）。
fn dlg_stepper_row(
    id_prefix: &'static str,
    label: &'static str,
    value_text: String,
    theme: OfficeTheme,
    on_dec: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
    on_inc: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme.text_secondary)
                .whitespace_nowrap()
                .child(label),
        )
        .child(
            div()
                .h(px(23.0))
                .rounded(px(4.0))
                .bg(theme.surface_white)
                .border_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_row()
                .items_center()
                .overflow_hidden()
                .child(
                    div()
                        .id((id_prefix, 0usize))
                        .w(px(20.0))
                        .h_full()
                        .border_r_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(11.0))
                        .text_color(theme.text_secondary)
                        .hover(move |st| st.bg(theme.hover_bg))
                        .on_mouse_down(MouseButton::Left, on_dec)
                        .child("−"),
                )
                .child(
                    div()
                        .min_w(px(62.0))
                        .px(px(6.0))
                        .text_center()
                        .whitespace_nowrap()
                        .text_size(px(11.0))
                        .text_color(theme.text_primary)
                        .child(value_text),
                )
                .child(
                    div()
                        .id((id_prefix, 1usize))
                        .w(px(20.0))
                        .h_full()
                        .border_l_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(11.0))
                        .text_color(theme.text_secondary)
                        .hover(move |st| st.bg(theme.hover_bg))
                        .on_mouse_down(MouseButton::Left, on_inc)
                        .child("+"),
                ),
        )
}
