//! Plume Office 现代极简视觉配色与全局主题系统（支持 3 种全局外观：标准浅色 / 护眼豆沙绿 / 夜间深色 × 3 种文档模式强调色）。

use gpui::{Hsla, Rgba, rgb, rgba};
use plume_core::ColorRgb;

/// 当前激活标签的模式，用于驱动顶部强调色与功能区切换。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfficeMode {
    /// WPS 风格首页（深海青蓝中性品牌主题）。
    Home,
    /// 电子表格模式（Excel 绿主题）。
    Sheet,
    /// 文字处理模式（Word 蓝主题）。
    Doc,
}

/// 全局应用外观主题（统一覆盖标题栏、功能区、标签栏、表格网格、Word A4 纸面、首页与所有浮层弹窗）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppearanceTheme {
    /// 标准浅色（Win11 现代明亮极简）。
    #[default]
    Light,
    /// 护眼模式（经典 WPS 低蓝光豆沙绿全局护眼主题）。
    EyeCare,
    /// 夜间模式（低眩光深色暗黑全局主题）。
    Dark,
}

impl AppearanceTheme {
    /// 返回中文主题名称。
    pub const fn label(self) -> &'static str {
        match self {
            Self::Light => "浅色",
            Self::EyeCare => "护眼",
            Self::Dark => "夜间",
        }
    }

    /// 依次循环切换下一个全局外观主题（浅色 -> 护眼 -> 夜间 -> 浅色）。
    pub const fn next(self) -> Self {
        match self {
            Self::Light => Self::EyeCare,
            Self::EyeCare => Self::Dark,
            Self::Dark => Self::Light,
        }
    }

    /// 当前是否为深色夜间模式。
    #[inline]
    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }
}

/// 经典 WPS 高信息密度现代极简主题色板（完整适配标准浅色、护眼模式与夜间深色）。
#[derive(Debug, Clone, Copy)]
pub struct OfficeTheme {
    /// 当前全局外观模式。
    pub appearance: AppearanceTheme,
    /// 顶部融合标题栏底色（深色模式下采用沉稳深色，避免刺眼）。
    pub titlebar_bg: Rgba,
    /// 顶部标题栏按钮悬浮态底色。
    pub titlebar_hover: Rgba,
    /// 主强调色（按钮激活文字、选区主框、勾选框实底）。
    pub accent: Rgba,
    /// 主强调色悬浮态。
    pub accent_hover: Rgba,
    /// 浅强调背景（按钮激活底色、下拉高亮行）。
    pub accent_tint: Rgba,
    /// 选区半透明蒙层。
    pub selection_overlay: Rgba,
    /// 行列标题联动高亮背景。
    pub header_highlight: Rgba,
    /// 应用中性底色（标签栏与根底色）。
    pub app_bg: Rgba,
    /// Ribbon 工具区背景色。
    pub ribbon_bg: Rgba,
    /// 卡片、弹窗、激活标签与输入框底色。
    pub surface_white: Rgba,
    /// 电子表格网格与 Word A4 纸张画布底色（浅色纯白 / 护眼豆沙绿 / 夜间深炭灰）。
    pub paper_bg: Rgba,
    /// 文字模式工作台桌面背景。
    pub doc_desk_bg: Rgba,
    /// 表头、标尺、任务图标轨与辅助栏底色。
    pub header_bg: Rgba,
    /// 浮层分组标题、非激活标签与次级卡片底色。
    pub subtle_panel_bg: Rgba,
    /// 通用微弱边框线。
    pub border_subtle: Rgba,
    /// 电子表格 1px 清晰网格线。
    pub grid_line: Rgba,
    /// 主要文字颜色。
    pub text_primary: Rgba,
    /// 次级文字颜色。
    pub text_secondary: Rgba,
    /// 弱化提示文字颜色。
    pub text_muted: Rgba,
    /// 按钮悬浮浅底色。
    pub hover_bg: Rgba,
    /// 滚动条轨道色。
    pub scrollbar_track: Rgba,
    /// 滚动条拇指色。
    pub scrollbar_thumb: Rgba,
    /// 关闭窗口按钮 Win11 经典红。
    pub close_red: Rgba,
}

impl OfficeTheme {
    /// 按当前文档模式返回默认标准浅色主题色板。
    pub fn for_mode(mode: OfficeMode) -> Self {
        Self::for_mode_and_appearance(mode, AppearanceTheme::Light)
    }

    /// 按当前文档模式与全局外观主题（浅色 / 护眼 / 夜间）生成全套和谐配色。
    pub fn for_mode_and_appearance(mode: OfficeMode, appearance: AppearanceTheme) -> Self {
        match appearance {
            AppearanceTheme::Light => {
                let (accent, accent_hover, accent_tint, selection_overlay, header_highlight, doc_desk_bg) =
                    match mode {
                        OfficeMode::Home => (
                            rgb(0x1E4E5F),
                            rgb(0x173D4B),
                            rgb(0xE6F1F5),
                            rgba(0x1E4E5F20),
                            rgb(0xDCEAF0),
                            rgb(0xF5F7FA),
                        ),
                        OfficeMode::Sheet => (
                            rgb(0x1D6F42),
                            rgb(0x165934),
                            rgb(0xE6F4EC),
                            rgba(0x1D6F421E),
                            rgb(0xD8EDE1),
                            rgb(0xECEFF4),
                        ),
                        OfficeMode::Doc => (
                            rgb(0x2B579A),
                            rgb(0x21447A),
                            rgb(0xE8F0FA),
                            rgba(0x2B579A24),
                            rgb(0xDCE8F8),
                            rgb(0xECEFF4),
                        ),
                    };
                Self {
                    appearance,
                    titlebar_bg: accent,
                    titlebar_hover: accent_hover,
                    accent,
                    accent_hover,
                    accent_tint,
                    selection_overlay,
                    header_highlight,
                    app_bg: rgb(0xF3F5F8),
                    ribbon_bg: rgb(0xFAFBFC),
                    surface_white: rgb(0xFFFFFF),
                    paper_bg: rgb(0xFFFFFF),
                    doc_desk_bg,
                    header_bg: rgb(0xF5F7FA),
                    subtle_panel_bg: rgb(0xE9EEF4),
                    border_subtle: rgb(0xDCE1E8),
                    grid_line: rgb(0xE2E6EC),
                    text_primary: rgb(0x1F2329),
                    text_secondary: rgb(0x57606A),
                    text_muted: rgb(0x8C959F),
                    hover_bg: rgb(0xEAEFF5),
                    scrollbar_track: rgb(0xE8ECF2),
                    scrollbar_thumb: rgb(0xAAB5C4),
                    close_red: rgb(0xE81123),
                }
            }
            AppearanceTheme::EyeCare => {
                let (accent, accent_hover, accent_tint, selection_overlay, header_highlight) =
                    match mode {
                        OfficeMode::Home => (
                            rgb(0x275B4F),
                            rgb(0x1E483E),
                            rgb(0xCDE3D9),
                            rgba(0x275B4F22),
                            rgb(0xC6DFD4),
                        ),
                        OfficeMode::Sheet => (
                            rgb(0x1F6A42),
                            rgb(0x175434),
                            rgb(0xCCE4CF),
                            rgba(0x1F6A4220),
                            rgb(0xC4DFC7),
                        ),
                        OfficeMode::Doc => (
                            rgb(0x2B5886),
                            rgb(0x21466C),
                            rgb(0xCDE0E8),
                            rgba(0x2B588624),
                            rgb(0xC5DAE4),
                        ),
                    };
                Self {
                    appearance,
                    titlebar_bg: accent,
                    titlebar_hover: accent_hover,
                    accent,
                    accent_hover,
                    accent_tint,
                    selection_overlay,
                    header_highlight,
                    app_bg: rgb(0xDCE8D0),
                    ribbon_bg: rgb(0xEAF2E2),
                    surface_white: rgb(0xF0F6E8),
                    paper_bg: rgb(0xE3EDCD),
                    doc_desk_bg: rgb(0xD4E2C7),
                    header_bg: rgb(0xE2ECD8),
                    subtle_panel_bg: rgb(0xD6E4CA),
                    border_subtle: rgb(0xC1D4B3),
                    grid_line: rgb(0xC5D7B5),
                    text_primary: rgb(0x1F2D21),
                    text_secondary: rgb(0x475B4A),
                    text_muted: rgb(0x6D8371),
                    hover_bg: rgb(0xD8E6CC),
                    scrollbar_track: rgb(0xD2E1C5),
                    scrollbar_thumb: rgb(0x95B088),
                    close_red: rgb(0xD93025),
                }
            }
            AppearanceTheme::Dark => {
                let (
                    titlebar_bg,
                    titlebar_hover,
                    accent,
                    accent_hover,
                    accent_tint,
                    selection_overlay,
                    header_highlight,
                ) = match mode {
                    OfficeMode::Home => (
                        rgb(0x182C38),
                        rgb(0x213A4A),
                        rgb(0x48B8D0),
                        rgb(0x389DB3),
                        rgba(0x48B8D028),
                        rgba(0x48B8D026),
                        rgb(0x1F3542),
                    ),
                    OfficeMode::Sheet => (
                        rgb(0x143D28),
                        rgb(0x1B5035),
                        rgb(0x38B872),
                        rgb(0x2C9A5E),
                        rgba(0x38B87228),
                        rgba(0x38B87224),
                        rgb(0x1D372B),
                    ),
                    OfficeMode::Doc => (
                        rgb(0x1A3358),
                        rgb(0x234473),
                        rgb(0x5B9BF0),
                        rgb(0x4584D9),
                        rgba(0x5B9BF028),
                        rgba(0x5B9BF02A),
                        rgb(0x1F314A),
                    ),
                };
                Self {
                    appearance,
                    titlebar_bg,
                    titlebar_hover,
                    accent,
                    accent_hover,
                    accent_tint,
                    selection_overlay,
                    header_highlight,
                    app_bg: rgb(0x15181E),
                    ribbon_bg: rgb(0x1E222B),
                    surface_white: rgb(0x252A34),
                    paper_bg: rgb(0x1C2028),
                    doc_desk_bg: rgb(0x13161C),
                    header_bg: rgb(0x20252F),
                    subtle_panel_bg: rgb(0x2A303D),
                    border_subtle: rgb(0x343C4B),
                    grid_line: rgb(0x2D3443),
                    text_primary: rgb(0xE6ECF5),
                    text_secondary: rgb(0xA6B1C2),
                    text_muted: rgb(0x788496),
                    hover_bg: rgb(0x2E3544),
                    scrollbar_track: rgb(0x20252F),
                    scrollbar_thumb: rgb(0x4B5668),
                    close_red: rgb(0xE81123),
                }
            }
        }
    }

    /// 将单元格显式填充色适配为当前外观下的低眩光显示底色（仅影响显示渲染，不改写原始 `.xlsx` 文件色值）。
    ///
    /// 返回 `(显示底色, 是否为深色表面)`：在夜间深色模式下，浅粉彩/近白表头底色会被柔化映射为保留原色相的深色质感底面，
    /// 避免在暗黑网格上出现刺眼白条；饱和色填充则原样保留。
    pub fn adapt_cell_fill(&self, fill: ColorRgb) -> (Hsla, bool) {
        if !self.appearance.is_dark() {
            return (color_rgb_to_hsla(fill), false);
        }
        let lum = 0.299 * (fill.r as f32) + 0.587 * (fill.g as f32) + 0.114 * (fill.b as f32);
        if lum >= 185.0 {
            let mean = (fill.r as f32 + fill.g as f32 + fill.b as f32) / 3.0;
            let dr = ((fill.r as f32 - mean) * 2.0).clamp(-16.0, 22.0);
            let dg = ((fill.g as f32 - mean) * 2.0).clamp(-16.0, 22.0);
            let db = ((fill.b as f32 - mean) * 2.0).clamp(-16.0, 22.0);
            let r = (38.0 + dr).clamp(20.0, 78.0) / 255.0;
            let g = (42.0 + dg).clamp(22.0, 82.0) / 255.0;
            let b = (48.0 + db).clamp(24.0, 88.0) / 255.0;
            return (
                Rgba {
                    r,
                    g,
                    b,
                    a: fill.a as f32 / 255.0,
                }
                .into(),
                true,
            );
        }
        (color_rgb_to_hsla(fill), lum < 135.0)
    }

    /// 夜间深色无填充底面上自动将纯黑/深灰文字提亮为柔白，并对过暗的彩色标题（如深蓝标题 `#2B579A`）平滑提亮以保持高对比度。
    pub fn adapt_ink_color(&self, explicit: Option<ColorRgb>, has_explicit_bg: bool) -> Hsla {
        match explicit {
            None => {
                if self.appearance.is_dark() && has_explicit_bg {
                    rgb(0x1F2329).into()
                } else {
                    self.text_primary.into()
                }
            }
            Some(c) => {
                if self.appearance.is_dark() && !has_explicit_bg {
                    let lum = 0.299 * (c.r as f32) + 0.587 * (c.g as f32) + 0.114 * (c.b as f32);
                    let max_ch = c.r.max(c.g).max(c.b);
                    let min_ch = c.r.min(c.g).min(c.b);
                    let is_near_gray = max_ch.saturating_sub(min_ch) < 28;
                    if lum < 72.0 && is_near_gray {
                        return self.text_primary.into();
                    }
                    // 对深色纸面上亮度偏低的彩色标题/强调色（如深蓝/深绿/深红）做柔和高对比提亮
                    if lum < 110.0 {
                        let lift = (135.0 - lum) / 255.0;
                        let r = (c.r as f32 / 255.0 + lift * 0.55).clamp(0.0, 1.0);
                        let g = (c.g as f32 / 255.0 + lift * 0.72).clamp(0.0, 1.0);
                        let b = (c.b as f32 / 255.0 + lift * 0.85).clamp(0.0, 1.0);
                        return Rgba {
                            r,
                            g,
                            b,
                            a: c.a as f32 / 255.0,
                        }
                        .into();
                    }
                }
                color_rgb_to_hsla(c)
            }
        }
    }
}

/// 将领域层 [`ColorRgb`] 转换为 GPUI [`Hsla`] 颜色。
#[inline]
pub fn color_rgb_to_hsla(c: ColorRgb) -> Hsla {
    Rgba {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: c.a as f32 / 255.0,
    }
    .into()
}
