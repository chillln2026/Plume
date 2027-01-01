//! Plume Office 现代极简视觉配色与双模式主题令牌（表格绿 `#1D6F42` / 文字蓝 `#2B579A`）。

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

/// 经典 WPS 高信息密度现代极简主题色板。
#[derive(Debug, Clone, Copy)]
pub struct OfficeTheme {
    /// 主强调色（标题栏底色、选区主框）。
    pub accent: Rgba,
    /// 主强调色悬浮态。
    pub accent_hover: Rgba,
    /// 浅强调背景（按钮激活、选区行列头高亮）。
    pub accent_tint: Rgba,
    /// 选区半透明蒙层。
    pub selection_overlay: Rgba,
    /// 行列标题联动高亮背景。
    pub header_highlight: Rgba,
    /// 应用中性底色。
    pub app_bg: Rgba,
    /// Ribbon 工具区背景色。
    pub ribbon_bg: Rgba,
    /// 卡片与画布纯白底色。
    pub surface_white: Rgba,
    /// 文字模式浅灰工作台背景。
    pub doc_desk_bg: Rgba,
    /// 表头与辅助栏浅灰背景。
    pub header_bg: Rgba,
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
    /// 按钮悬浮浅灰底。
    pub hover_bg: Rgba,
    /// 关闭窗口按钮 Win11 经典红。
    pub close_red: Rgba,
}

impl OfficeTheme {
    /// 按当前文档模式返回对应的主题色板。
    pub fn for_mode(mode: OfficeMode) -> Self {
        match mode {
            OfficeMode::Home => Self {
                accent: rgb(0x1E4E5F),
                accent_hover: rgb(0x173D4B),
                accent_tint: rgb(0xE6F1F5),
                selection_overlay: rgba(0x1E4E5F20),
                header_highlight: rgb(0xDCEAF0),
                app_bg: rgb(0xF3F5F8),
                ribbon_bg: rgb(0xFAFBFC),
                surface_white: rgb(0xFFFFFF),
                doc_desk_bg: rgb(0xF5F7FA),
                header_bg: rgb(0xF5F7FA),
                border_subtle: rgb(0xDCE1E8),
                grid_line: rgb(0xE2E6EC),
                text_primary: rgb(0x1F2329),
                text_secondary: rgb(0x57606A),
                text_muted: rgb(0x8C959F),
                hover_bg: rgb(0xEAEFF5),
                close_red: rgb(0xE81123),
            },
            OfficeMode::Sheet => Self {
                accent: rgb(0x1D6F42),
                accent_hover: rgb(0x165934),
                accent_tint: rgb(0xE6F4EC),
                selection_overlay: rgba(0x1D6F421E),
                header_highlight: rgb(0xD8EDE1),
                app_bg: rgb(0xF3F5F8),
                ribbon_bg: rgb(0xFAFBFC),
                surface_white: rgb(0xFFFFFF),
                doc_desk_bg: rgb(0xECEFF4),
                header_bg: rgb(0xF5F7FA),
                border_subtle: rgb(0xDCE1E8),
                grid_line: rgb(0xE2E6EC),
                text_primary: rgb(0x1F2329),
                text_secondary: rgb(0x57606A),
                text_muted: rgb(0x8C959F),
                hover_bg: rgb(0xEAEFF5),
                close_red: rgb(0xE81123),
            },
            OfficeMode::Doc => Self {
                accent: rgb(0x2B579A),
                accent_hover: rgb(0x21447A),
                accent_tint: rgb(0xE8F0FA),
                selection_overlay: rgba(0x2B579A24),
                header_highlight: rgb(0xDCE8F8),
                app_bg: rgb(0xF3F5F8),
                ribbon_bg: rgb(0xFAFBFC),
                surface_white: rgb(0xFFFFFF),
                doc_desk_bg: rgb(0xECEFF4),
                header_bg: rgb(0xF5F7FA),
                border_subtle: rgb(0xDCE1E8),
                grid_line: rgb(0xE2E6EC),
                text_primary: rgb(0x1F2329),
                text_secondary: rgb(0x57606A),
                text_muted: rgb(0x8C959F),
                hover_bg: rgb(0xEAEFF5),
                close_red: rgb(0xE81123),
            },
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
