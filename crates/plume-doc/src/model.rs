//! 基于 `rdocx` 的 Word 文档底层状态、富文本段落属性、嵌入式表格与查找替换模型（严禁向 UI 层暴露第三方类型）。

use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;

use oxml_drawing::color::ColorChoice as DrawColorChoice;
use plume_core::{BorderEdge, BorderLineStyle, Borders, ColorRgb, PlumeError, PlumeResult};
use plume_io::{RdocxCodec, WordCodec};
use rdocx::paragraph::{ParagraphBorderEdge, ParagraphItemRef};
use rdocx::run::{BreakKind, RunItemRef};
use rdocx::table::{CellBorderEdge, TableBorderEdge, TableBorderRef, VMerge};
use rdocx::{
    Alignment as RdocxAlign, BodyItemRef, BorderStyle as RdocxBorderStyle, CT_OfficeStyleSheet,
    CT_RPr, Document as RdocxDoc, Length as RdocxLength, ListLevelSuffix, ParagraphRef,
    RunFontSlot as RdocxFontSlot, ST_DocGrid, StoryKind, TableRef,
    UnderlineStyle as RdocxUnderlineStyle,
};
use rdocx_oxml::borders::CT_BorderEdge;
use rdocx_oxml::content_control::{CT_Sdt, SdtContent};
use rdocx_oxml::document::BodyContent as OxmlBodyContent;
use rdocx_oxml::drawing::{
    AnchorAlignH, AnchorAlignV, CT_Anchor, CT_Drawing, CT_ShapeColor, ST_RelativeFromH,
    ST_RelativeFromV,
};
use rdocx_oxml::math::{MathArgument, MathExpression, OfficeMath};
use rdocx_oxml::text::{BreakType as OxmlBreakType, CT_P, RunContent as OxmlRunContent};
use rustc_hash::FxHashMap;

use crate::ooxml_aux::{DocAuxAssets, DocHeaderFooterView, decode_or_rasterize_image};

/// Word 段落内置样式类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParagraphStyleKind {
    /// 正文样式（默认宋体五号 10.5pt）。
    #[default]
    Normal,
    /// 一级标题（二号加粗 18pt）。
    Heading1,
    /// 二级标题（四号加粗 14pt）。
    Heading2,
    /// 三级标题（小四加粗 12pt）。
    Heading3,
}

impl ParagraphStyleKind {
    /// 转换为 OOXML 标准样式 ID。
    pub fn to_oxml_style_id(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Heading1 => "Heading1",
            Self::Heading2 => "Heading2",
            Self::Heading3 => "Heading3",
        }
    }

    /// 从 OOXML 样式 ID 识别内置样式。
    pub fn from_oxml_style_id(id: Option<&str>) -> Self {
        match id.map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("heading1" | "1" | "标题 1" | "标题1") => Self::Heading1,
            Some("heading2" | "2" | "标题 2" | "标题2") => Self::Heading2,
            Some("heading3" | "3" | "标题 3" | "标题3") => Self::Heading3,
            _ => Self::Normal,
        }
    }

    /// 返回样式对应的中文显示名称。
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Normal => "正文",
            Self::Heading1 => "标题 1",
            Self::Heading2 => "标题 2",
            Self::Heading3 => "标题 3",
        }
    }
}

/// 段落水平对齐方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextAlignKind {
    /// 左对齐。
    #[default]
    Left,
    /// 居中对齐。
    Center,
    /// 右对齐。
    Right,
    /// 两端对齐。
    Justify,
}

impl TextAlignKind {
    /// 返回对齐方式中文名称。
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Left => "左对齐",
            Self::Center => "居中",
            Self::Right => "右对齐",
            Self::Justify => "两端对齐",
        }
    }
}

/// 文字下划线线型（对应 WPS「字体」对话框「下划线线型」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DocUnderlineKind {
    #[default]
    None,
    Single,
    Double,
    Thick,
    Dotted,
    Dash,
    Wave,
}

impl DocUnderlineKind {
    /// 全部可选线型（用于 WPS 字体对话框下拉）。
    pub const ALL: &'static [Self] = &[
        Self::None,
        Self::Single,
        Self::Double,
        Self::Thick,
        Self::Dotted,
        Self::Dash,
        Self::Wave,
    ];

    /// 中文显示名称。
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::None => "(无)",
            Self::Single => "单下划线",
            Self::Double => "双下划线",
            Self::Thick => "粗下划线",
            Self::Dotted => "点式下划线",
            Self::Dash => "虚下划线",
            Self::Wave => "波浪线",
        }
    }

    fn to_rdocx(self) -> RdocxUnderlineStyle {
        match self {
            Self::None => RdocxUnderlineStyle::None,
            Self::Single => RdocxUnderlineStyle::Single,
            Self::Double => RdocxUnderlineStyle::Double,
            Self::Thick => RdocxUnderlineStyle::Thick,
            Self::Dotted => RdocxUnderlineStyle::Dotted,
            Self::Dash => RdocxUnderlineStyle::Dash,
            Self::Wave => RdocxUnderlineStyle::Wave,
        }
    }

    fn from_oxml_str(s: &str) -> Self {
        match s {
            "none" | "" => Self::None,
            "double" => Self::Double,
            "thick" => Self::Thick,
            "dotted" | "dottedHeavy" => Self::Dotted,
            "dash" | "dashedHeavy" | "dashLong" | "dashLongHeavy" | "dotDash"
            | "dashDotHeavy" | "dotDotDash" | "dashDotDotHeavy" => Self::Dash,
            "wave" | "wavyHeavy" | "wavyDouble" => Self::Wave,
            _ => Self::Single,
        }
    }
}

/// 文字荧光笔突出显示颜色（对应 OOXML `w:highlight` 与 WPS 浮动工具栏 `ab ▾`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DocHighlightColor {
    #[default]
    None,
    Yellow,
    Green,
    Cyan,
    Magenta,
    Red,
    Blue,
    LightGray,
}

impl DocHighlightColor {
    /// 全部常用突出显示色（用于浮动工具栏与字体对话框）。
    pub const ALL: &'static [Self] = &[
        Self::Yellow,
        Self::Green,
        Self::Cyan,
        Self::Magenta,
        Self::Red,
        Self::Blue,
        Self::LightGray,
        Self::None,
    ];

    /// 中文显示名称。
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::None => "无颜色",
            Self::Yellow => "黄色",
            Self::Green => "鲜绿",
            Self::Cyan => "青色",
            Self::Magenta => "粉红",
            Self::Red => "红色",
            Self::Blue => "蓝色",
            Self::LightGray => "浅灰",
        }
    }

    /// 转换为 OOXML `w:highlight` 关键字。
    pub const fn oxml_name(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Yellow => Some("yellow"),
            Self::Green => Some("green"),
            Self::Cyan => Some("cyan"),
            Self::Magenta => Some("magenta"),
            Self::Red => Some("red"),
            Self::Blue => Some("blue"),
            Self::LightGray => Some("lightGray"),
        }
    }

    /// 从 OOXML `w:highlight` 名称解析。
    pub fn from_oxml(name: Option<&str>) -> Self {
        match name.map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("yellow") => Self::Yellow,
            Some("green" | "darkgreen") => Self::Green,
            Some("cyan" | "darkcyan") => Self::Cyan,
            Some("magenta" | "darkmagenta") => Self::Magenta,
            Some("red" | "darkred") => Self::Red,
            Some("blue" | "darkblue") => Self::Blue,
            Some("lightgray" | "darkgray") => Self::LightGray,
            _ => Self::None,
        }
    }

    /// 返回适合纸面渲染的荧光笔 RGB 色值。
    pub const fn to_rgb(self) -> Option<ColorRgb> {
        match self {
            Self::None => None,
            Self::Yellow => Some(ColorRgb::from_u32_rgb(0xFEF08A)),
            Self::Green => Some(ColorRgb::from_u32_rgb(0xBBF7D0)),
            Self::Cyan => Some(ColorRgb::from_u32_rgb(0xA5F3FC)),
            Self::Magenta => Some(ColorRgb::from_u32_rgb(0xFBCFE8)),
            Self::Red => Some(ColorRgb::from_u32_rgb(0xFECACA)),
            Self::Blue => Some(ColorRgb::from_u32_rgb(0xBFDBFE)),
            Self::LightGray => Some(ColorRgb::from_u32_rgb(0xE2E8F0)),
        }
    }
}

/// 段落特殊缩进格式（对应 WPS「段落」对话框「特殊格式(S)」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DocSpecialIndent {
    #[default]
    None,
    FirstLine,
    Hanging,
}

impl DocSpecialIndent {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::None => "(无)",
            Self::FirstLine => "首行缩进",
            Self::Hanging => "悬挂缩进",
        }
    }
}

/// 段落行距类型（对应 WPS「段落」对话框「行距(N)」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DocLineSpacingKind {
    Single,
    #[default]
    OneAndHalf,
    Double,
    Multiple,
    ExactPt,
}

impl DocLineSpacingKind {
    pub const ALL: &'static [Self] = &[
        Self::Single,
        Self::OneAndHalf,
        Self::Double,
        Self::Multiple,
        Self::ExactPt,
    ];

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Single => "单倍行距",
            Self::OneAndHalf => "1.5 倍行距",
            Self::Double => "2 倍行距",
            Self::Multiple => "多倍行距",
            Self::ExactPt => "固定值",
        }
    }
}

/// WPS「字体」设置对话框完整数据载荷（覆盖「字体」与「字符间距」双页签，全部写入 OOXML）。
#[derive(Debug, Clone, PartialEq)]
pub struct DocFontSettings {
    /// 中文字体（`w:eastAsia`）。
    pub east_asia_font: String,
    /// 西文字体（`w:ascii` / `w:hAnsi`）。
    pub ascii_font: String,
    /// 加粗。
    pub bold: bool,
    /// 倾斜。
    pub italic: bool,
    /// 字号（0.1 磅为单位，如 `105` = 五号、`135` = 13.5 磅）。
    pub font_size_tenth_pt: u16,
    /// 字体颜色（`None` 为自动颜色）。
    pub text_color: Option<ColorRgb>,
    /// 下划线线型。
    pub underline_kind: DocUnderlineKind,
    /// 荧光笔突出显示颜色。
    pub highlight_color: DocHighlightColor,
    /// 删除线。
    pub strikethrough: bool,
    /// 双删除线。
    pub double_strikethrough: bool,
    /// 上标。
    pub superscript: bool,
    /// 下标。
    pub subscript: bool,
    /// 小型大写字母。
    pub small_caps: bool,
    /// 全部大写字母。
    pub all_caps: bool,
    /// 隐藏文字。
    pub hidden: bool,
    /// 字符水平缩放百分比（默认 `100`）。
    pub width_scale_pct: u16,
    /// 字符间距（磅，正值加宽、负值紧缩，默认 `0.0`）。
    pub char_spacing_pt: f32,
    /// 字符垂直位置偏移（磅，正值提升、负值降低，默认 `0.0`）。
    pub char_position_pt: f32,
    /// 是否启用字间距自动调整（`w:kern`）。
    pub kerning_enabled: bool,
    /// 启用字间距调整的最小字号（磅，默认 `1.0`）。
    pub kerning_min_pt: f32,
    /// 如果定义了文档网格则对齐网格。
    pub snap_to_grid: bool,
}

impl Default for DocFontSettings {
    fn default() -> Self {
        Self {
            east_asia_font: "SimSun".to_string(),
            ascii_font: "Calibri".to_string(),
            bold: false,
            italic: false,
            font_size_tenth_pt: 105,
            text_color: None,
            underline_kind: DocUnderlineKind::None,
            highlight_color: DocHighlightColor::None,
            strikethrough: false,
            double_strikethrough: false,
            superscript: false,
            subscript: false,
            small_caps: false,
            all_caps: false,
            hidden: false,
            width_scale_pct: 100,
            char_spacing_pt: 0.0,
            char_position_pt: 0.0,
            kerning_enabled: true,
            kerning_min_pt: 1.0,
            snap_to_grid: true,
        }
    }
}

/// WPS「段落」设置对话框完整数据载荷（覆盖「缩进和间距」与「换行和分页」双页签，全部写入 OOXML）。
#[derive(Debug, Clone, PartialEq)]
pub struct DocParagraphSettings {
    /// 对齐方式。
    pub alignment: TextAlignKind,
    /// 大纲级别（`None` = 正文文本，`Some(0)` = 1 级，`Some(1)` = 2 级，`Some(2)` = 3 级）。
    pub outline_level: Option<u8>,
    /// 文本方向是否为从右向左（默认 `false` 即从左向右）。
    pub right_to_left: bool,
    /// 文本之前缩进（磅，1 中文字符按 `10.5pt` 换算显示）。
    pub indent_left_pt: f32,
    /// 文本之后缩进（磅）。
    pub indent_right_pt: f32,
    /// 特殊缩进格式（无 / 首行缩进 / 悬挂缩进）。
    pub special_indent: DocSpecialIndent,
    /// 特殊缩进度量值（磅，默认两字符 `21.0pt`）。
    pub special_indent_pt: f32,
    /// 如果定义了文档网格则自动调整右缩进。
    pub adjust_right_indent: bool,
    /// 段前间距（磅）。
    pub space_before_pt: f32,
    /// 段后间距（磅）。
    pub space_after_pt: f32,
    /// 行距模式。
    pub line_spacing_kind: DocLineSpacingKind,
    /// 行距设置值（倍距模式为倍数如 `1.5`，固定值模式为磅数如 `20.0`）。
    pub line_spacing_value: f32,
    /// 如果定义了文档网格则与网格对齐。
    pub snap_to_grid: bool,
    /// 孤行控制。
    pub widow_control: bool,
    /// 与下段同页。
    pub keep_with_next: bool,
    /// 段中不分页。
    pub keep_together: bool,
    /// 段前分页。
    pub page_break_before: bool,
    /// 按中文习惯控制首尾字符（避头尾禁则）。
    pub kinsoku: bool,
    /// 允许西文在单词中间换行。
    pub allow_latin_mid_word_wrap: bool,
    /// 允许标点溢出边界。
    pub overflow_punct: bool,
    /// 允许行首标点压缩。
    pub top_line_punct: bool,
    /// 自动调整中文与西文的间距。
    pub auto_space_de: bool,
    /// 自动调整中文与数字的间距。
    pub auto_space_dn: bool,
}

impl Default for DocParagraphSettings {
    fn default() -> Self {
        Self {
            alignment: TextAlignKind::Left,
            outline_level: None,
            right_to_left: false,
            indent_left_pt: 0.0,
            indent_right_pt: 0.0,
            special_indent: DocSpecialIndent::None,
            special_indent_pt: 0.0,
            adjust_right_indent: true,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            line_spacing_kind: DocLineSpacingKind::Single,
            line_spacing_value: 1.0,
            snap_to_grid: true,
            widow_control: false,
            keep_with_next: false,
            keep_together: false,
            page_break_before: false,
            kinsoku: true,
            allow_latin_mid_word_wrap: false,
            overflow_punct: true,
            top_line_punct: false,
            auto_space_de: true,
            auto_space_dn: true,
        }
    }
}

/// 页面页边距预设配置（96 DPI 逻辑像素，严格对齐 Word / WPS A4 物理厘米换算）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageMargins {
    /// 预设显示名称。
    pub label: &'static str,
    /// 上边距（像素）。
    pub top_px: f32,
    /// 下边距（像素）。
    pub bottom_px: f32,
    /// 左边距（像素）。
    pub left_px: f32,
    /// 右边距（像素）。
    pub right_px: f32,
}

impl PageMargins {
    /// 标准 Word / WPS A4 常规页边距（上下 2.54cm = 72pt = 96px，左右 3.18cm = 90pt = 120px）。
    pub const NORMAL: Self = Self {
        label: "常规",
        top_px: 96.0,
        bottom_px: 96.0,
        left_px: 120.0,
        right_px: 120.0,
    };

    /// 标准 Word / WPS 窄页边距（四边 1.27cm = 36pt = 48px）。
    pub const NARROW: Self = Self {
        label: "窄边距",
        top_px: 48.0,
        bottom_px: 48.0,
        left_px: 48.0,
        right_px: 48.0,
    };

    /// 宽页边距（上下 2.54cm = 96px，左右 3.81cm = 144px，适合公文与阅读排版）。
    pub const WIDE: Self = Self {
        label: "宽边距",
        top_px: 96.0,
        bottom_px: 96.0,
        left_px: 144.0,
        right_px: 144.0,
    };

    /// 根据四边像素值构造页边距并自动识别是否匹配标准预设名。
    pub fn from_px(top_px: f32, bottom_px: f32, left_px: f32, right_px: f32) -> Self {
        let near = |a: f32, b: f32| (a - b).abs() < 4.5;
        let label = if near(top_px, Self::NORMAL.top_px)
            && near(bottom_px, Self::NORMAL.bottom_px)
            && near(left_px, Self::NORMAL.left_px)
            && near(right_px, Self::NORMAL.right_px)
        {
            Self::NORMAL.label
        } else if near(top_px, Self::NARROW.top_px)
            && near(bottom_px, Self::NARROW.bottom_px)
            && near(left_px, Self::NARROW.left_px)
            && near(right_px, Self::NARROW.right_px)
        {
            Self::NARROW.label
        } else if near(top_px, Self::WIDE.top_px)
            && near(bottom_px, Self::WIDE.bottom_px)
            && near(left_px, Self::WIDE.left_px)
            && near(right_px, Self::WIDE.right_px)
        {
            Self::WIDE.label
        } else {
            "自定义"
        };
        Self {
            label,
            top_px: top_px.clamp(0.0, 260.0),
            bottom_px: bottom_px.clamp(0.0, 260.0),
            left_px: left_px.clamp(0.0, 260.0),
            right_px: right_px.clamp(0.0, 260.0),
        }
    }
}

/// 从 `.docx` 节属性（`<w:sectPr>`）提取的完整页面纸张、页边距、分栏、行号与中文文档网格配置。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageSetup {
    /// 纸张逻辑像素宽度（96 DPI，标准 A4 = `794px`）。
    pub width_px: f32,
    /// 纸张逻辑像素高度（96 DPI，标准 A4 = `1123px`）。
    pub height_px: f32,
    /// 页面四边页边距（96 DPI 逻辑像素）。
    pub margins: PageMargins,
    /// 文档网格行跨度（磅，`w:docGrid w:linePitch`，中文 Word/WPS A4 默认 `15.6pt`）。
    pub doc_grid_line_pitch_pt: Option<f32>,
    /// 节分栏数（`<w:cols w:num>`，默认 `1` 栏，支持 `1..=4` 栏）。
    pub column_count: u8,
    /// 分栏间距（逻辑像素，默认 `24px`）。
    pub column_space_px: f32,
    /// 是否开启左侧行号显示（`<w:lnNumType>`）。
    pub show_line_numbers: bool,
}

impl Default for PageSetup {
    fn default() -> Self {
        Self {
            width_px: 794.0,
            height_px: 1123.0,
            margins: PageMargins::NORMAL,
            doc_grid_line_pitch_pt: None,
            column_count: 1,
            column_space_px: 24.0,
            show_line_numbers: false,
        }
    }
}

/// 内嵌图片二进制格式（通过魔数嗅探，供 GPU 画布解码缓存）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DocImageFormat {
    Png,
    Jpeg,
    Gif,
    Webp,
    Bmp,
    Svg,
    Unknown,
}

impl DocImageFormat {
    /// 根据图片文件头魔数自动识别格式。
    pub fn sniff(bytes: &[u8]) -> Self {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Self::Png
        } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Self::Jpeg
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Self::Gif
        } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            Self::Webp
        } else if bytes.starts_with(b"BM") {
            Self::Bmp
        } else if bytes
            .iter()
            .take(128)
            .copied()
            .collect::<Vec<_>>()
            .windows(4)
            .any(|w| w.eq_ignore_ascii_case(b"<svg"))
        {
            Self::Svg
        } else {
            Self::Unknown
        }
    }
}

/// 面向 GPU 画布渲染的内嵌/浮动图片快照（使用 `Arc<Vec<u8>>` 零拷贝共享字节流）。
#[derive(Debug, Clone, PartialEq)]
pub struct DocImageView {
    /// 基于关系 ID 与字节指纹生成的稳定缓存键（供 GPUI 纹理缓存复用）。
    pub id: u64,
    /// OOXML 图片关系 ID（如 `"rId7"`，供缩放、替换与删除图片精确定位）。
    pub rel_id: String,
    /// 该图片所在段落内的 Run 索引（0 起始，用于精准删除图片 Run 而不误伤同段文字）。
    pub run_index: usize,
    /// 目标逻辑渲染宽度（96 DPI 像素）。
    pub width_px: f32,
    /// 目标逻辑渲染高度（96 DPI 像素）。
    pub height_px: f32,
    /// 图片名称或替代描述文本。
    pub alt_text: String,
    /// 原始压缩图片字节流。
    pub bytes: Arc<Vec<u8>>,
    /// 嗅探到的图片格式。
    pub format: DocImageFormat,
}

/// 页面级绝对定位浮动对象（承载全页背景底图、装饰边框形状与绝对定位富文本文本框，如荣誉证书、封面页与定位文本框）。
#[derive(Debug, Clone, PartialEq)]
pub struct DocFloatingBox {
    /// 相对于页面左上角的 X 坐标（96 DPI 逻辑像素）。
    pub x_px: f32,
    /// 相对于页面左上角的 Y 坐标（96 DPI 逻辑像素）。
    pub y_px: f32,
    /// 目标逻辑宽度（96 DPI 像素）。
    pub width_px: f32,
    /// 目标逻辑高度（96 DPI 像素）。
    pub height_px: f32,
    /// 是否位于正文下方（`wp:anchor/@behindDoc`）。
    pub behind_doc: bool,
    /// OOXML Z 轴相对高度（`wp:anchor/@relativeHeight`，值越大越靠前）。
    pub z_order: u32,
    /// 形状背景填充色（`None` 表示透明 / `noFill`）。
    pub fill_color: Option<ColorRgb>,
    /// 形状描边边框 `(线宽 px, 颜色)`（`None` 表示无边框 / `noFill`）。
    pub stroke: Option<(f32, ColorRgb)>,
    /// 文本框四边内边距 `(left, top, right, bottom)`（96 DPI 像素）。
    pub insets_px: (f32, f32, f32, f32),
    /// 文本框垂直对齐方式（`0` = 顶对齐，`1` = 垂直居中，`2` = 底对齐）。
    pub v_align: u8,
    /// 纯浮动图片载荷（如全页背景花纹或浮动印章图）。
    pub image: Option<DocImageView>,
    /// 形状内 `<w:txbxContent>` 富文本段落列表（完整保留字体、字号、颜色、段落边框与内嵌图片）。
    pub paragraphs: Vec<ParagraphView>,
}

impl Default for PageMargins {
    fn default() -> Self {
        Self::NORMAL
    }
}

/// 段落内单个富文本片段（Run）的只读渲染快照，支持同一段落内局部选中文字独立设置字体/字号/加粗/斜体/下划线/删除线/颜色/荧光笔高亮/上下标。
#[derive(Debug, Clone, PartialEq)]
pub struct TextRunView {
    /// 片段在段落完整文本中的起始 UTF-8 字节偏移。
    pub byte_start: usize,
    /// 片段在段落完整文本中的结束 UTF-8 字节偏移。
    pub byte_end: usize,
    /// 片段文本内容。
    pub text: String,
    /// 片段独立的字符字体属性。
    pub font: DocFontSettings,
}

/// 面向 GPU 纸张画布的段落只读渲染快照。
#[derive(Debug, Clone, PartialEq)]
pub struct ParagraphView {
    /// 段落序号（从 0 开始，与 `WordState::paragraph_mut` 一致）。
    pub index: usize,
    /// 在文档正文子项中的槽位序号。
    pub body_slot: usize,
    /// 段落完整文本内容。
    pub text: String,
    /// 段落内按顺序切分的富文本 Run 列表（保证拼接后与 `text` 字节严格 1:1 对齐）。
    pub runs: Vec<TextRunView>,
    /// 段落样式级别。
    pub style: ParagraphStyleKind,
    /// 大纲级别（`None` 表示正文文本，`Some(0/1/2)` 对应 1~3 级标题）。
    pub outline_level: Option<u8>,
    /// 水平对齐方式。
    pub alignment: TextAlignKind,
    /// 是否从右向左书写方向。
    pub right_to_left: bool,
    /// 中文字体 / 主字体族名称。
    pub font_family: String,
    /// 西文字体族名称。
    pub ascii_font_family: String,
    /// 字号（以 0.1 磅为单位，如 `105` = 五号，`120` = 小四，`135` = 13.5pt）。
    pub font_size_tenth_pt: u16,
    /// 是否加粗。
    pub bold: bool,
    /// 是否斜体。
    pub italic: bool,
    /// 是否下划线。
    pub underline: bool,
    /// 下划线具体线型。
    pub underline_kind: DocUnderlineKind,
    /// 文本颜色。
    pub text_color: Option<ColorRgb>,
    /// 荧光笔突出显示颜色。
    pub highlight_color: DocHighlightColor,
    /// 是否删除线。
    pub strikethrough: bool,
    /// 是否双删除线。
    pub double_strikethrough: bool,
    /// 是否上标。
    pub superscript: bool,
    /// 是否下标。
    pub subscript: bool,
    /// 是否小型大写字母。
    pub small_caps: bool,
    /// 是否全部大写字母。
    pub all_caps: bool,
    /// 是否隐藏文字。
    pub hidden: bool,
    /// 字符缩放百分比（默认 100）。
    pub char_scale_pct: u16,
    /// 字符间距（磅）。
    pub char_spacing_pt: f32,
    /// 字符位置偏移（磅）。
    pub char_position_pt: f32,
    /// 字间距调整最小磅值（`None` 表示关闭）。
    pub char_kerning_pt: Option<f32>,
    /// 行距倍数（如 `1.0` / `1.5` / `2.0`）。
    pub line_spacing_multiple: f32,
    /// 固定行距或最小行距（磅，`Some` 时优先于倍距）。
    pub line_spacing_exact_pt: Option<f32>,
    /// 当 `line_spacing_exact_pt` 为 `Some` 时，标记规则是否为 `atLeast`（最小值）而非 `exact`（固定值）。
    pub line_spacing_at_least: bool,
    /// 左缩进（磅）。
    pub indent_left_pt: f32,
    /// 右缩进（磅）。
    pub indent_right_pt: f32,
    /// 首行缩进（磅，中文两字符约 `21.0pt`）。
    pub first_line_indent_pt: f32,
    /// 悬挂缩进（磅）。
    pub hanging_indent_pt: f32,
    /// 如果定义了文档网格则自动调整右缩进。
    pub adjust_right_indent: bool,
    /// 段前间距（磅）。
    pub space_before_pt: f32,
    /// 段后间距（磅）。
    pub space_after_pt: f32,
    /// 与网格对齐。
    pub snap_to_grid: bool,
    /// 孤行控制。
    pub widow_control: bool,
    /// 与下段同页。
    pub keep_with_next: bool,
    /// 段中不分页。
    pub keep_together: bool,
    /// 是否段前强制分页。
    pub page_break_before: bool,
    /// 是否段末含行内硬分页符（`<w:br w:type="page"/>`），触发下一块起新页。
    pub page_break_after: bool,
    /// OOXML 自动多级编号或项目符号前缀（如 `"1.1 "`、`"1) "`、`"• "`）。
    pub list_marker: Option<String>,
    /// 列表前缀是否为项目符号。
    pub list_marker_is_bullet: bool,
    /// 段落内嵌或锚定的图片列表。
    pub images: Vec<DocImageView>,
    /// 段落四周边框（线宽 px, 颜色），如引用块左灰竖线。
    pub border_left: Option<(f32, ColorRgb)>,
    pub border_right: Option<(f32, ColorRgb)>,
    pub border_top: Option<(f32, ColorRgb)>,
    pub border_bottom: Option<(f32, ColorRgb)>,
    /// 段落底纹填充色（`<w:shd>`）。
    pub shading_fill: Option<ColorRgb>,
    /// 段内超链接字节区间列表（用于蓝色下划线渲染）。
    pub hyperlink_ranges: Vec<(usize, usize)>,
    /// 段落内引用的脚注/尾注上标标记列表（如 `["i", "ii"]` 或 `["1"]`，仅用于展示不污染可编辑正文）。
    pub note_ref_markers: Vec<String>,
    /// 中文避头尾控制。
    pub kinsoku: bool,
    /// 允许西文在单词中间换行。
    pub allow_latin_mid_word_wrap: bool,
    /// 允许标点溢出边界。
    pub overflow_punct: bool,
    /// 允许行首标点压缩。
    pub top_line_punct: bool,
    /// 自动调整中文与西文间距。
    pub auto_space_de: bool,
    /// 自动调整中文与数字间距。
    pub auto_space_dn: bool,
}

impl ParagraphView {
    /// 读取指定 UTF-8 字节偏移位置对应的字符字体属性（供工具栏、迷你栏与字体对话框精准回显选中文字样式）。
    pub fn font_at_byte_offset(&self, offset: usize) -> DocFontSettings {
        if self.runs.is_empty() {
            return self.to_font_settings();
        }
        let clamped = offset.min(self.text.len());
        // 优先匹配包含该偏移的 Run；若恰好位于分界处且非段首，优先取包含该起点字符的 Run
        for r in &self.runs {
            if clamped >= r.byte_start && clamped < r.byte_end {
                return r.font.clone();
            }
        }
        self.runs
            .last()
            .map(|r| r.font.clone())
            .unwrap_or_else(|| self.to_font_settings())
    }

    /// 导出为 WPS「字体」对话框初始编辑配置。
    pub fn to_font_settings(&self) -> DocFontSettings {
        DocFontSettings {
            east_asia_font: self.font_family.clone(),
            ascii_font: self.ascii_font_family.clone(),
            bold: self.bold,
            italic: self.italic,
            font_size_tenth_pt: self.font_size_tenth_pt,
            text_color: self.text_color,
            underline_kind: if self.underline && self.underline_kind == DocUnderlineKind::None {
                DocUnderlineKind::Single
            } else {
                self.underline_kind
            },
            highlight_color: self.highlight_color,
            strikethrough: self.strikethrough,
            double_strikethrough: self.double_strikethrough,
            superscript: self.superscript,
            subscript: self.subscript,
            small_caps: self.small_caps,
            all_caps: self.all_caps,
            hidden: self.hidden,
            width_scale_pct: self.char_scale_pct,
            char_spacing_pt: self.char_spacing_pt,
            char_position_pt: self.char_position_pt,
            kerning_enabled: self.char_kerning_pt.is_some(),
            kerning_min_pt: self.char_kerning_pt.unwrap_or(1.0),
            snap_to_grid: self.snap_to_grid,
        }
    }

    /// 导出为 WPS「段落」对话框初始编辑配置。
    pub fn to_paragraph_settings(&self) -> DocParagraphSettings {
        let (special_indent, special_indent_pt) = if self.hanging_indent_pt > 0.1 {
            (DocSpecialIndent::Hanging, self.hanging_indent_pt)
        } else if self.first_line_indent_pt > 0.1 {
            (DocSpecialIndent::FirstLine, self.first_line_indent_pt)
        } else {
            (DocSpecialIndent::None, 0.0)
        };
        let (line_spacing_kind, line_spacing_value) = if let Some(exact) = self.line_spacing_exact_pt
        {
            (DocLineSpacingKind::ExactPt, exact)
        } else if (self.line_spacing_multiple - 1.0).abs() < 0.05 {
            (DocLineSpacingKind::Single, 1.0)
        } else if (self.line_spacing_multiple - 1.5).abs() < 0.05 {
            (DocLineSpacingKind::OneAndHalf, 1.5)
        } else if (self.line_spacing_multiple - 2.0).abs() < 0.05 {
            (DocLineSpacingKind::Double, 2.0)
        } else {
            (DocLineSpacingKind::Multiple, self.line_spacing_multiple)
        };
        DocParagraphSettings {
            alignment: self.alignment,
            outline_level: self.outline_level.or(match self.style {
                ParagraphStyleKind::Heading1 => Some(0),
                ParagraphStyleKind::Heading2 => Some(1),
                ParagraphStyleKind::Heading3 => Some(2),
                ParagraphStyleKind::Normal => None,
            }),
            right_to_left: self.right_to_left,
            indent_left_pt: self.indent_left_pt,
            indent_right_pt: self.indent_right_pt,
            special_indent,
            special_indent_pt,
            adjust_right_indent: self.adjust_right_indent,
            space_before_pt: self.space_before_pt,
            space_after_pt: self.space_after_pt,
            line_spacing_kind,
            line_spacing_value,
            snap_to_grid: self.snap_to_grid,
            widow_control: self.widow_control,
            keep_with_next: self.keep_with_next,
            keep_together: self.keep_together,
            page_break_before: self.page_break_before,
            kinsoku: self.kinsoku,
            allow_latin_mid_word_wrap: self.allow_latin_mid_word_wrap,
            overflow_punct: self.overflow_punct,
            top_line_punct: self.top_line_punct,
            auto_space_de: self.auto_space_de,
            auto_space_dn: self.auto_space_dn,
        }
    }
}

/// 单个 Word 表格单元格的样式与合并元数据。
#[derive(Debug, Clone, PartialEq)]
pub struct TableCellView {
    /// 水平合并列跨度（`w:gridSpan`，默认 `1`）。
    pub grid_span: u32,
    /// 是否属于纵向合并的延续单元格（`w:vMerge` Continue）。
    pub v_merge_continue: bool,
    /// 单元格显式宽度（磅）。
    pub width_pt: Option<f32>,
    /// 单元格底纹填充色（`<w:shd>`）。
    pub shading_fill: Option<ColorRgb>,
    /// 单元格四周边框。
    pub borders: Borders,
    /// 单元格主对齐方式。
    pub alignment: TextAlignKind,
    /// 单元格首段是否加粗。
    pub bold: bool,
    /// 单元格主字号（磅）。
    pub font_size_pt: f32,
    /// 单元格文字颜色。
    pub text_color: Option<ColorRgb>,
    /// 单元格内嵌图片列表。
    pub images: Vec<DocImageView>,
}

impl Default for TableCellView {
    fn default() -> Self {
        Self {
            grid_span: 1,
            v_merge_continue: false,
            width_pt: None,
            shading_fill: None,
            borders: Borders::default(),
            alignment: TextAlignKind::Left,
            bold: false,
            font_size_pt: 10.0,
            text_color: None,
            images: Vec::new(),
        }
    }
}

/// 面向 GPU 纸张画布的嵌入式 Word 表格只读渲染快照。
#[derive(Debug, Clone, PartialEq)]
pub struct TableView {
    /// 表格序号（从 0 开始，与 `WordState::table_mut` 一致）。
    pub table_index: usize,
    /// 在文档正文子项中的槽位序号。
    pub body_slot: usize,
    /// 二维单元格文本矩阵（行 × 列）。
    pub rows: Vec<Vec<String>>,
    /// 网格列宽列表（磅，来自 `<w:tblGrid>`）。
    pub col_widths_pt: Vec<f32>,
    /// 与 `rows` 对应的二维单元格样式/合并/边框/图片矩阵。
    pub cell_styles: Vec<Vec<TableCellView>>,
    /// 表格是否显式声明了可见边框（无边框布局表不再强制画深边框）。
    pub has_explicit_borders: bool,
}

/// 文档脚注或尾注条目（区分脚注/尾注排版位置与超链接样式）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocNoteItem {
    /// OOXML 编号 ID。
    pub id: i32,
    /// 显示标号（脚注用 `1, 2...`，尾注用小写罗马 `i, ii...`）。
    pub marker: String,
    /// 注释正文。
    pub text: String,
    /// `true` 为尾注（紧随正文末尾展示），`false` 为脚注（固定在页底展示）。
    pub is_endnote: bool,
    /// 注释正文是否含超链接（展示蓝色下划线链接风格）。
    pub has_hyperlink: bool,
}

/// 文档正文有序流块（精确保持段落、表格、内容控件与文本框在原 `.docx` 中的穿插顺序）。
#[derive(Debug, Clone, PartialEq)]
pub enum BodyBlockView {
    /// 文本段落块。
    Paragraph(ParagraphView),
    /// 嵌入式表格块。
    Table(TableView),
    /// 独立浮动文本框块（如封面/证书/文本框文档中的 `<w:txbxContent>`）。
    TextBox { text: String },
    /// 结构化内容控件块（如 `<w:sdt>` 自动目录 TOC，保持只读富文本呈现与真实位置）。
    ContentControl { paragraphs: Vec<ParagraphView> },
}

/// 查找命中结果条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindMatch {
    /// 命中的段落序号。
    pub para_index: usize,
    /// 命中子串在段落中的起始字节偏移。
    pub byte_start: usize,
    /// 命中子串在段落中的结束字节偏移。
    pub byte_end: usize,
    /// 命中在段落中的 0 起始字符列偏移。
    pub char_col: usize,
}

/// Word 全文连续编辑光标位置（段落序号 + 段落内 UTF-8 字节偏移）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct DocCursor {
    /// 段落序号（从 0 开始）。
    pub para: usize,
    /// 段落内 UTF-8 字符边界字节偏移。
    pub offset: usize,
}

impl DocCursor {
    /// 构造指定段落与字节偏移的光标位置。
    #[inline]
    pub const fn new(para: usize, offset: usize) -> Self {
        Self { para, offset }
    }
}

/// Word 全文连续选区（支持单段内与跨多段落自由拖选、`Ctrl+A` 全选及跨段编辑）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DocRange {
    /// 选区锚点（拖选起点）。
    pub anchor: DocCursor,
    /// 选区活动端（当前光标位置）。
    pub head: DocCursor,
}

impl DocRange {
    /// 构造折叠光标选区。
    #[inline]
    pub const fn collapsed(cursor: DocCursor) -> Self {
        Self {
            anchor: cursor,
            head: cursor,
        }
    }

    /// 构造起止选区。
    #[inline]
    pub const fn new(anchor: DocCursor, head: DocCursor) -> Self {
        Self { anchor, head }
    }

    /// 判断选区是否为空（仅光标）。
    #[inline]
    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }

    /// 返回按文档先后顺序规范化的 `(起点, 终点)`。
    #[inline]
    pub fn ordered(self) -> (DocCursor, DocCursor) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    /// 返回选区覆盖的段落闭区间 `(起始段, 结束段)`。
    #[inline]
    pub fn para_span(self) -> (usize, usize) {
        let (s, e) = self.ordered();
        (s.para, e.para)
    }

    /// 计算选区落在指定段落内的字节区间（若未覆盖该段则返回 `None`）。
    pub fn byte_range_in_para(self, para_idx: usize, para_len: usize) -> Option<std::ops::Range<usize>> {
        if self.is_empty() {
            return None;
        }
        let (s, e) = self.ordered();
        if para_idx < s.para || para_idx > e.para {
            return None;
        }
        let start = if para_idx == s.para {
            s.offset.min(para_len)
        } else {
            0
        };
        let end = if para_idx == e.para {
            e.offset.min(para_len)
        } else {
            para_len
        };
        if start < end || (s.para < e.para && para_idx > s.para && para_idx < e.para) {
            Some(start..end)
        } else {
            None
        }
    }
}

/// 段落完整格式快照（覆盖全部字体与段落对话框属性及各 Run 富文本切分，用于原子撤销栈与 Word 格式刷）。
#[derive(Debug, Clone, PartialEq)]
pub struct ParagraphFormatSnapshot {
    pub style: ParagraphStyleKind,
    pub font: DocFontSettings,
    pub paragraph: DocParagraphSettings,
    /// 段落内所有 Run 的 `(文本, 独立字符格式)` 快照（保障局部字符格式与多 Run 混排支持原子撤销）。
    pub runs: Vec<(String, DocFontSettings)>,
}

/// 文档实时统计指标（供状态栏显示页码、节、段落、表格与实时中英文字数）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DocStats {
    /// 估算总页数（至少为 1）。
    pub page_count: usize,
    /// 段落总数。
    pub paragraph_count: usize,
    /// 表格总数。
    pub table_count: usize,
    /// 非空白词/字统计（中文按字计，英文数字按词计）。
    pub word_count: usize,
    /// 含标点非空白字符总数。
    pub char_count: usize,
}

/// Word 文档内部状态，直接持有 `rdocx::Document` 以确保复杂 `.docx` 节点的无损透传。
pub struct WordState {
    /// 底层 `rdocx` 文档实例（堆装箱以避免在 Windows 1–2MB 默认栈上触发大帧溢出）。
    inner: Box<RdocxDoc>,
    /// 从 `.docx` 归档轻量提取的只读辅助渲染资源（页眉/页脚富图文与脚注超链接标记）。
    aux: DocAuxAssets,
}

impl fmt::Debug for WordState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WordState")
            .field("paragraph_count", &self.inner.paragraph_count())
            .field("table_count", &self.inner.table_count())
            .finish()
    }
}

impl WordState {
    /// 创建包含单个空段落的中文标准空白文档（宋体五号 10.5pt、标准 Word/WPS A4 常规页边距）。
    pub fn new_blank() -> Self {
        let mut inner = RdocxDoc::new();
        inner.set_margins(
            RdocxLength::pt(72.0),
            RdocxLength::pt(90.0),
            RdocxLength::pt(72.0),
            RdocxLength::pt(90.0),
        );
        {
            let mut p = inner.add_paragraph("");
            p.mark().set_font("SimSun");
            p.mark().set_size(10.5);
        }
        Self {
            inner: Box::new(inner),
            aux: DocAuxAssets::default(),
        }
    }

    /// 创建中文排版演示文档，展示标题样式、首行缩进、1.5 倍行距、中文避头尾断行与嵌入式表格。
    pub fn new_welcome_sample() -> Self {
        let mut inner = RdocxDoc::new();
        {
            let mut p = inner.add_paragraph("Plume Office 技术架构白皮书");
            p.set_style("Heading1");
            p.set_alignment(RdocxAlign::Center);
            p.set_space_after(RdocxLength::pt(10.0));
            apply_run_props(&mut p, |r| {
                r.set_bold(true);
                r.set_size(18.0);
                r.set_font("Microsoft YaHei");
            });
            p.mark().set_bold(true);
            p.mark().set_size(18.0);
            p.mark().set_font("Microsoft YaHei");
        }
        {
            let mut p = inner.add_paragraph("一、项目概述");
            p.set_style("Heading2");
            p.set_space_before(RdocxLength::pt(8.0));
            p.set_space_after(RdocxLength::pt(4.0));
            apply_run_props(&mut p, |r| {
                r.set_bold(true);
                r.set_size(14.0);
                r.set_color("2B579A");
            });
            p.mark().set_bold(true);
            p.mark().set_size(14.0);
            p.mark().set_color("2B579A");
        }
        {
            let mut p = inner.add_paragraph(
                "Plume Office 是一款纯 Rust 打造的 Windows 原生高性能办公套件，单窗口无缝集成电子表格（.xlsx）与文字处理（.docx）双引擎，采用 GPUI Direct3D 11 硬件加速渲染与 mimalloc 全局内存分配器，彻底告别 Electron 的高内存占用。",
            );
            p.set_first_line_indent(RdocxLength::pt(21.0));
            p.set_line_spacing_multiple(1.5);
            apply_run_props(&mut p, |r| {
                r.set_size(10.5);
                r.set_font("SimSun");
            });
            p.mark().set_size(10.5);
            p.mark().set_font("SimSun");
        }
        {
            let mut p = inner.add_paragraph("二、核心技术指标对比");
            p.set_style("Heading2");
            p.set_space_before(RdocxLength::pt(8.0));
            p.set_space_after(RdocxLength::pt(4.0));
            apply_run_props(&mut p, |r| {
                r.set_bold(true);
                r.set_size(14.0);
                r.set_color("2B579A");
            });
            p.mark().set_bold(true);
            p.mark().set_size(14.0);
            p.mark().set_color("2B579A");
        }
        {
            let mut tbl = inner.add_table(3, 3);
            tbl.set_borders(RdocxBorderStyle::Single, 4, "B8C2CE");
            tbl.set_width_pct(100.0);
            let seed = [
                ["模块", "底层引擎", "核心优势"],
                ["电子表格 (.xlsx)", "IronCalc + RoaringBitmap", "稀疏计算、4 象限冻结、CF_HTML 互通"],
                ["文字处理 (.docx)", "rdocx + 懒分页引擎", "无损 XML 透传、中文标点避头尾、多页 A4"],
            ];
            for (r_idx, row_vals) in seed.iter().enumerate() {
                for (c_idx, val) in row_vals.iter().enumerate() {
                    if let Some(mut cell) = tbl.cell(r_idx, c_idx) {
                        cell.set_text(val);
                    }
                }
            }
        }
        {
            let mut p = inner.add_paragraph("三、中文排版与无损兼容");
            p.set_style("Heading2");
            p.set_space_before(RdocxLength::pt(10.0));
            p.set_space_after(RdocxLength::pt(4.0));
            apply_run_props(&mut p, |r| {
                r.set_bold(true);
                r.set_size(14.0);
                r.set_color("2B579A");
            });
            p.mark().set_bold(true);
            p.mark().set_size(14.0);
            p.mark().set_color("2B579A");
        }
        {
            let mut p = inner.add_paragraph(
                "排版内核严格遵循中文标点避头尾禁则（如逗号、句号、书名号与括号），同时支持“初号至八号”中国标准字号映射、段落首行缩进、倍距行高、快速查找替换，并在回写 .docx 文件时完整保留原文档的批注、修订与页眉页脚等未编辑节点。",
            );
            p.set_first_line_indent(RdocxLength::pt(21.0));
            p.set_line_spacing_multiple(1.5);
            apply_run_props(&mut p, |r| {
                r.set_size(10.5);
                r.set_font("SimSun");
            });
            p.mark().set_size(10.5);
            p.mark().set_font("SimSun");
        }
        Self {
            inner: Box::new(inner),
            aux: DocAuxAssets::default(),
        }
    }

    /// 通过 `plume-io` 适配层打开本地 `.docx` 文档。
    pub fn open_file(path: &Path) -> PlumeResult<Self> {
        let mut inner = Box::new(RdocxCodec.open_file(path)?);
        if inner.paragraph_count() == 0 {
            inner.add_paragraph("");
        }
        let aux = DocAuxAssets::load_from_path(path);
        Ok(Self { inner, aux })
    }

    /// 通过 `plume-io` 适配层从字节流加载 `.docx` 文档。
    pub fn open_bytes(bytes: &[u8]) -> PlumeResult<Self> {
        let mut inner = Box::new(RdocxCodec.open_bytes(bytes)?);
        if inner.paragraph_count() == 0 {
            inner.add_paragraph("");
        }
        let aux = DocAuxAssets::load_from_bytes(bytes);
        Ok(Self { inner, aux })
    }

    /// 通过 `plume-io` 适配层无损保存至 `.docx` 文件。
    pub fn save_file(&mut self, path: &Path) -> PlumeResult<()> {
        RdocxCodec.save_file(&mut self.inner, path)
    }

    /// 通过 `plume-io` 适配层无损序列化为 `.docx` 字节流。
    pub fn save_bytes(&mut self) -> PlumeResult<Vec<u8>> {
        RdocxCodec.save_bytes(&mut self.inner)
    }

    /// 返回段落总数。
    pub fn paragraph_count(&self) -> usize {
        self.inner.paragraph_count()
    }

    /// 返回表格总数。
    pub fn table_count(&self) -> usize {
        self.inner.table_count()
    }

    /// 读取 `.docx` 节属性中的纸张尺寸、页边距（`<w:pgMar>`）与中文文档网格（`<w:docGrid>`）。
    pub fn page_setup(&self) -> PageSetup {
        let Some(sp) = self.inner.section_properties() else {
            return PageSetup::default();
        };
        let width_px = sp
            .page_width
            .filter(|tw| tw.0 > 0)
            .map(|tw| (tw.0 as f32 / 15.0).clamp(360.0, 1600.0))
            .unwrap_or(794.0);
        let height_px = sp
            .page_height
            .filter(|tw| tw.0 > 0)
            .map(|tw| (tw.0 as f32 / 15.0).clamp(480.0, 2200.0))
            .unwrap_or(1123.0);

        let top_px = sp
            .margin_top
            .map(|tw| tw.0 as f32 / 15.0)
            .unwrap_or(PageMargins::NORMAL.top_px);
        let bottom_px = sp
            .margin_bottom
            .map(|tw| tw.0 as f32 / 15.0)
            .unwrap_or(PageMargins::NORMAL.bottom_px);
        let left_px = sp
            .margin_left
            .map(|tw| tw.0 as f32 / 15.0)
            .unwrap_or(PageMargins::NORMAL.left_px);
        let right_px = sp
            .margin_right
            .map(|tw| tw.0 as f32 / 15.0)
            .unwrap_or(PageMargins::NORMAL.right_px);

        // 按 ECMA-376 §17.6.5：仅当 w:docGrid/@w:type 显式设为 lines / linesAndChars / snapToChars 时启用行网格吸附；
        // 缺省 type（None）或 default 不强制将行距向上吸附到网格
        let doc_grid_line_pitch_pt = sp.doc_grid.as_ref().and_then(|grid| {
            if !matches!(
                grid.grid_type,
                Some(ST_DocGrid::Lines | ST_DocGrid::LinesAndChars | ST_DocGrid::SnapToChars)
            ) {
                return None;
            }
            let pitch_tw = grid.line_pitch?.0;
            (pitch_tw > 0).then(|| (pitch_tw as f32 / 20.0).clamp(8.0, 72.0))
        });

        let (column_count, column_space_px) = self
            .inner
            .section(0)
            .and_then(|s| s.columns())
            .map(|(cnt, space)| {
                let c = cnt.clamp(1, 4) as u8;
                let sp_px = ((space.to_inches() as f32) * 96.0).clamp(8.0, 96.0);
                (c, sp_px)
            })
            .unwrap_or((1, 24.0));

        let show_line_numbers = self
            .inner
            .section(0)
            .and_then(|s| s.line_numbers())
            .is_some();

        PageSetup {
            width_px,
            height_px,
            margins: PageMargins::from_px(top_px, bottom_px, left_px, right_px),
            doc_grid_line_pitch_pt,
            column_count,
            column_space_px,
            show_line_numbers,
        }
    }

    /// 读取文档主节页眉纯文本（无页眉或仅空白时返回 `None`）。
    pub fn header_text(&self) -> Option<String> {
        self.aux
            .header
            .as_ref()
            .and_then(|h| h.text.clone())
            .or_else(|| {
                self.inner
                    .header_text()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
    }

    /// 读取文档主节页脚纯文本（无页脚或仅空白时返回 `None`）。
    pub fn footer_text(&self) -> Option<String> {
        self.aux
            .footer
            .as_ref()
            .and_then(|f| f.text.clone())
            .or_else(|| {
                self.inner
                    .footer_text()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
    }

    /// 读取主节页眉富视图（包含页眉内嵌图片与段落对齐方式；无辅助解析数据时回退纯文本视图）。
    pub fn header_view(&self) -> Option<DocHeaderFooterView> {
        if let Some(ref h) = self.aux.header
            && !h.is_empty()
        {
            return Some(h.clone());
        }
        self.header_text().map(|t| DocHeaderFooterView {
            text: Some(t),
            alignment: TextAlignKind::Center,
            images: Vec::new(),
        })
    }

    /// 读取主节页脚富视图（包含页脚内嵌图片与段落对齐方式）。
    pub fn footer_view(&self) -> Option<DocHeaderFooterView> {
        if let Some(ref f) = self.aux.footer
            && !f.is_empty()
        {
            return Some(f.clone());
        }
        self.footer_text().map(|t| DocHeaderFooterView {
            text: Some(t),
            alignment: TextAlignKind::Center,
            images: Vec::new(),
        })
    }

    /// 判断文档正文首个可见块是否为表格（用于表首文档正确初始化首页页码与焦点）。
    pub fn first_body_block_is_table(&self) -> bool {
        matches!(
            self.inner.raw_ct_document().body.content.first().map(AsRef::as_ref),
            Some(OxmlBodyContent::Table(_))
        )
    }

    /// 读取结构化脚注与尾注条目（区分脚注/尾注展示位置、罗马/阿拉伯编号及超链接样式）。
    pub fn doc_notes(&self) -> Vec<DocNoteItem> {
        let mut out = Vec::new();
        for (id, txt) in self.inner.footnotes() {
            let trimmed = txt.trim();
            if trimmed.is_empty() || id <= 0 {
                continue;
            }
            let has_hyperlink = self
                .aux
                .footnote_has_hyperlink
                .get(&id)
                .copied()
                .unwrap_or(false);
            out.push(DocNoteItem {
                id,
                marker: id.to_string(),
                text: trimmed.to_string(),
                is_endnote: false,
                has_hyperlink,
            });
        }
        if self.inner.paragraph_count() <= 40
            && let Ok(stories) = self.inner.other_story_texts()
        {
            let mut en_id = 1i32;
            for st in stories {
                if st.story.kind() == StoryKind::Endnote {
                    let joined: String = st
                        .items
                        .iter()
                        .map(|it| it.text.trim())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !joined.is_empty() {
                        out.push(DocNoteItem {
                            id: en_id,
                            marker: to_roman(en_id as u32).to_ascii_lowercase(),
                            text: joined,
                            is_endnote: true,
                            has_hyperlink: false,
                        });
                        en_id += 1;
                    }
                }
            }
        }
        out
    }

    /// 读取文档全部脚注与尾注条目 `(编号, 文本)`（对长文档避免全量 XML 故事重扫描以保持毫秒级打开）。
    pub fn notes(&self) -> Vec<(i32, String)> {
        self.doc_notes()
            .into_iter()
            .map(|n| (n.id, n.text))
            .collect()
    }

    /// 将用户在界面切换的页边距同步写入底层 OOXML `<w:sectPr><w:pgMar>`（保存 `.docx` 时持久化生效）。
    pub fn set_page_margins(&mut self, margins: PageMargins) {
        let to_len = |px: f32| RdocxLength::pt((px * 0.75) as f64);
        self.inner.set_margins(
            to_len(margins.top_px),
            to_len(margins.right_px),
            to_len(margins.bottom_px),
            to_len(margins.left_px),
        );
    }

    /// 查找指定段落索引在正文子项流中的槽位序号。
    pub fn body_slot_for_paragraph(&self, para_index: usize) -> Option<usize> {
        let mut p_seen = 0usize;
        for (slot, item) in self.inner.body_items().enumerate() {
            if matches!(item, BodyItemRef::Paragraph(_)) {
                if p_seen == para_index {
                    return Some(slot);
                }
                p_seen += 1;
            }
        }
        None
    }

    /// 查找指定表格索引在正文子项流中的槽位序号。
    pub fn body_slot_for_table(&self, table_index: usize) -> Option<usize> {
        let mut t_seen = 0usize;
        for (slot, item) in self.inner.body_items().enumerate() {
            if matches!(item, BodyItemRef::Table(_)) {
                if t_seen == table_index {
                    return Some(slot);
                }
                t_seen += 1;
            }
        }
        None
    }

    /// 读取指定段落纯文本（当段落内含 `<m:oMath>` 数学公式时按出现顺序内联拼接公式文本，确保编辑器与渲染字节一致）。
    pub fn paragraph_text(&self, index: usize) -> String {
        self.inner
            .paragraph(index)
            .map(|p| extract_paragraph_text_with_math(&p))
            .unwrap_or_default()
    }

    /// 读取指定段落的全部 `(文本, 字符字体配置)` Run 列表。
    pub fn capture_paragraph_runs(&self, index: usize) -> Vec<(String, DocFontSettings)> {
        self.paragraph_view(index)
            .map(|v| v.runs.into_iter().map(|r| (r.text, r.font)).collect())
            .unwrap_or_default()
    }

    /// 使用指定的富文本 Run 列表重建段落内容（保持段落 `pPr` 缩进/对齐/行距/分页属性完整不变，并自动合并相邻同样式 Run）。
    pub fn restore_paragraph_runs(
        &mut self,
        index: usize,
        runs: &[(String, DocFontSettings)],
        fallback_font: &DocFontSettings,
    ) {
        let merged = coalesce_runs(runs);
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            write_merged_runs_to_para(&mut para, &merged, fallback_font);
        }
    }

    /// 在保留段落内其它富文本 Run 样式的前提下，精确替换 `[byte_start..byte_end]` 字节区间文本。
    pub fn splice_paragraph_text_preserving_runs(
        &mut self,
        index: usize,
        byte_start: usize,
        byte_end: usize,
        replacement: &str,
    ) -> PlumeResult<()> {
        let Some(view) = self.paragraph_view(index) else {
            self.inner.add_paragraph(replacement);
            return Ok(());
        };
        let total = view.text.len();
        let s = clamp_utf8_local(&view.text, byte_start);
        let e = clamp_utf8_local(&view.text, byte_end).max(s);
        let active_font = if s > 0 && s == total {
            view.runs
                .last()
                .map(|r| r.font.clone())
                .unwrap_or_else(|| view.to_font_settings())
        } else {
            view.font_at_byte_offset(s)
        };

        let mut next_runs: Vec<(String, DocFontSettings)> = Vec::with_capacity(view.runs.len() + 2);
        let mut inserted = false;

        if view.runs.is_empty() {
            if !replacement.is_empty() {
                next_runs.push((replacement.to_string(), active_font.clone()));
            }
        } else {
            for r in &view.runs {
                if r.byte_end <= s {
                    next_runs.push((r.text.clone(), r.font.clone()));
                    if r.byte_end == s && !inserted && !replacement.is_empty() {
                        next_runs.push((replacement.to_string(), active_font.clone()));
                        inserted = true;
                    }
                } else if r.byte_start >= e {
                    if !inserted && !replacement.is_empty() {
                        next_runs.push((replacement.to_string(), active_font.clone()));
                        inserted = true;
                    }
                    next_runs.push((r.text.clone(), r.font.clone()));
                } else {
                    // 当前 Run 与被替换区间 `[s..e]` 存在重叠：保留前半与后半，中间插入 replacement
                    if s > r.byte_start {
                        let rel = clamp_utf8_local(&r.text, s - r.byte_start);
                        if rel > 0 {
                            next_runs.push((r.text[..rel].to_string(), r.font.clone()));
                        }
                    }
                    if !inserted && !replacement.is_empty() {
                        next_runs.push((replacement.to_string(), active_font.clone()));
                        inserted = true;
                    }
                    if e < r.byte_end {
                        let rel = clamp_utf8_local(&r.text, e - r.byte_start);
                        if rel < r.text.len() {
                            next_runs.push((r.text[rel..].to_string(), r.font.clone()));
                        }
                    }
                }
            }
            if !inserted && !replacement.is_empty() {
                next_runs.push((replacement.to_string(), active_font.clone()));
            }
        }

        let merged = coalesce_runs(&next_runs);
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            write_merged_runs_to_para(&mut para, &merged, &active_font);
        }
        Ok(())
    }

    /// 仅对段落内 `[byte_start..byte_end]` 选中字节区间应用字符级格式修改（复刻 WPS/Word 局部选中生效）。
    pub fn format_paragraph_byte_range(
        &mut self,
        index: usize,
        byte_start: usize,
        byte_end: usize,
        mut f: impl FnMut(&mut DocFontSettings),
    ) -> bool {
        let Some(view) = self.paragraph_view(index) else {
            return false;
        };
        let s = clamp_utf8_local(&view.text, byte_start);
        let e = clamp_utf8_local(&view.text, byte_end);
        if s >= e || view.runs.is_empty() {
            return false;
        }

        let mut next_runs: Vec<(String, DocFontSettings)> = Vec::with_capacity(view.runs.len() + 2);
        for r in &view.runs {
            if r.byte_end <= s || r.byte_start >= e {
                next_runs.push((r.text.clone(), r.font.clone()));
                continue;
            }
            let ov_start = s.max(r.byte_start) - r.byte_start;
            let ov_end = e.min(r.byte_end) - r.byte_start;
            let a = clamp_utf8_local(&r.text, ov_start);
            let b = clamp_utf8_local(&r.text, ov_end).max(a);

            if a > 0 {
                next_runs.push((r.text[..a].to_string(), r.font.clone()));
            }
            if b > a {
                let mut mutated = r.font.clone();
                f(&mut mutated);
                next_runs.push((r.text[a..b].to_string(), mutated));
            }
            if b < r.text.len() {
                next_runs.push((r.text[b..].to_string(), r.font.clone()));
            }
        }

        let fallback = view.to_font_settings();
        let merged = coalesce_runs(&next_runs);
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            write_merged_runs_to_para(&mut para, &merged, &fallback);
        }
        true
    }

    /// 读取指定选区起点（或折叠光标位置）的实时字符字体属性（用于判断 B/I/U 切换极性与回显工具栏/字体对话框）。
    pub fn font_at_doc_range(&self, range: DocRange) -> DocFontSettings {
        let (start, _) = range.ordered();
        self.paragraph_view(start.para)
            .map(|v| v.font_at_byte_offset(start.offset))
            .unwrap_or_default()
    }

    /// 更新指定段落文本内容（自动保留段落原有完整字体、字号、高亮、删除线、下划线线型与字符间距等全部属性）。
    pub fn set_paragraph_text(&mut self, index: usize, text: &str) -> PlumeResult<()> {
        let preserved_font = self.paragraph_view(index).map(|v| v.to_font_settings());
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.set_text(text)
                .map_err(|e| PlumeError::Document(format!("更新段落文本失败: {e}")))?;
        } else {
            self.inner.add_paragraph(text);
        }
        if let Some(font) = preserved_font {
            self.apply_font_settings(index, &font);
        }
        Ok(())
    }

    /// 在指定段落索引之后插入新段落，返回新段落的段落索引。
    pub fn insert_paragraph_after(&mut self, after_para_index: usize, text: &str) -> usize {
        let target_slot = self
            .body_slot_for_paragraph(after_para_index)
            .map(|s| s + 1)
            .unwrap_or_else(|| self.inner.body_items().count());
        let _ = self.inner.insert_paragraph(target_slot, text);
        (after_para_index + 1).min(self.inner.paragraph_count().saturating_sub(1))
    }

    /// 在指定段落索引位置插入新段落（用于撤销删除段落时精确还原）。
    pub fn insert_paragraph_at(&mut self, para_index: usize, text: &str) {
        let slot = if para_index == 0 {
            0
        } else {
            self.body_slot_for_paragraph(para_index)
                .unwrap_or_else(|| self.inner.body_items().count())
        };
        let _ = self.inner.insert_paragraph(slot, text);
    }

    /// 删除指定段落（文档至少保留 1 个段落）。
    pub fn remove_paragraph(&mut self, para_index: usize) -> bool {
        if self.inner.paragraph_count() <= 1 {
            return false;
        }
        let Some(slot) = self.body_slot_for_paragraph(para_index) else {
            return false;
        };
        self.inner.remove_content(slot)
    }

    /// 设置段落样式（正文 / 标题 1 / 标题 2 / 标题 3），同步刷新所有 Run 样式。
    pub fn set_paragraph_style(&mut self, index: usize, style: ParagraphStyleKind) {
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.set_style(style.to_oxml_style_id());
            let (bold, size_pt, color_hex) = match style {
                ParagraphStyleKind::Normal => (false, 10.5, None),
                ParagraphStyleKind::Heading1 => (true, 18.0, Some("1F2329")),
                ParagraphStyleKind::Heading2 => (true, 14.0, Some("2B579A")),
                ParagraphStyleKind::Heading3 => (true, 12.0, Some("2B579A")),
            };
            para.mark().set_bold(bold);
            para.mark().set_size(size_pt);
            para.mark().set_color_value(color_hex);
            apply_run_props(&mut para, |r| {
                r.set_bold(bold);
                r.set_size(size_pt);
                r.set_color_value(color_hex);
            });
        }
    }

    /// 设置段落水平对齐方式。
    pub fn set_paragraph_alignment(&mut self, index: usize, align: TextAlignKind) {
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            let r_align = match align {
                TextAlignKind::Left => RdocxAlign::Left,
                TextAlignKind::Center => RdocxAlign::Center,
                TextAlignKind::Right => RdocxAlign::Right,
                TextAlignKind::Justify => RdocxAlign::Justify,
            };
            para.set_alignment(r_align);
        }
    }

    /// 切换段落加粗属性（同步作用于段落标记与所有已有 Run）。
    pub fn toggle_paragraph_bold(&mut self, index: usize) {
        let cur = self
            .paragraph_view(index)
            .map(|p| p.bold)
            .unwrap_or(false);
        let next = !cur;
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.mark().set_bold(next);
            apply_run_props(&mut para, |r| r.set_bold(next));
        }
    }

    /// 切换段落斜体属性。
    pub fn toggle_paragraph_italic(&mut self, index: usize) {
        let cur = self
            .paragraph_view(index)
            .map(|p| p.italic)
            .unwrap_or(false);
        let next = !cur;
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.mark().set_italic(next);
            apply_run_props(&mut para, |r| r.set_italic(next));
        }
    }

    /// 切换段落下划线属性。
    pub fn toggle_paragraph_underline(&mut self, index: usize) {
        let cur = self
            .paragraph_view(index)
            .map(|p| p.underline)
            .unwrap_or(false);
        let next = !cur;
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.mark().set_underline(next);
            apply_run_props(&mut para, |r| r.set_underline(next));
        }
    }

    /// 设置段落字号（0.1 磅为单位，支持中文字号如五号 `105`、小四 `120`）。
    pub fn set_paragraph_font_size(&mut self, index: usize, tenth_pt: u16) {
        let pt = tenth_pt as f64 / 10.0;
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.mark().set_size(pt);
            apply_run_props(&mut para, |r| r.set_size(pt));
        }
    }

    /// 设置段落字体族（如 `SimSun`、`Microsoft YaHei`、`SimHei`、`KaiTi`）。
    pub fn set_paragraph_font_family(&mut self, index: usize, font_name: &str) {
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.mark().set_font(font_name);
            apply_run_props(&mut para, |r| r.set_font(font_name));
        }
    }

    /// 设置段落文字颜色（`None` 清除颜色恢复正文默认黑）。
    pub fn set_paragraph_text_color(&mut self, index: usize, color: Option<ColorRgb>) {
        let hex = color.map(|c| format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b));
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.mark().set_color_value(hex.as_deref());
            apply_run_props(&mut para, |r| r.set_color_value(hex.as_deref()));
        }
    }

    /// 设置段落倍距行高（如 `1.0` 单倍、`1.5` 倍、`2.0` 双倍）。
    pub fn set_paragraph_line_spacing(&mut self, index: usize, multiple: f32) {
        let clamped = multiple.clamp(1.0, 3.0) as f64;
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.set_line_spacing_multiple(clamped);
        }
    }

    /// 设置段落首行缩进（磅，`0.0` 表示显式清零首行缩进，覆盖样式或字符单位缩进）。
    pub fn set_paragraph_first_line_indent(&mut self, index: usize, pt: f32) {
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            if pt <= 0.1 {
                para.set_first_line_indent(RdocxLength::pt(0.0));
            } else {
                para.set_first_line_indent(RdocxLength::pt(pt as f64));
            }
        }
    }

    /// 调整段落左缩进（增减磅数，步长如 `18.0pt` / `-18.0pt`）。
    pub fn adjust_paragraph_left_indent(&mut self, index: usize, delta_pt: f32) {
        let cur = self
            .paragraph_view(index)
            .map(|p| p.indent_left_pt)
            .unwrap_or(0.0);
        let next = (cur + delta_pt).clamp(0.0, 180.0);
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            if next <= 0.1 {
                para.set_indent_left_value(None);
            } else {
                para.set_indent_left(RdocxLength::pt(next as f64));
            }
        }
    }

    /// 开关段落前的强制分页符（`w:pageBreakBefore`），返回切换后的状态。
    pub fn toggle_paragraph_page_break_before(&mut self, index: usize) -> bool {
        let cur = self
            .paragraph_view(index)
            .map(|p| p.page_break_before)
            .unwrap_or(false);
        let next = !cur;
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.set_page_break_before(next);
        }
        next
    }

    /// 设置段落荧光笔突出显示颜色（写入 OOXML `w:highlight`）。
    pub fn set_paragraph_highlight(&mut self, index: usize, color: DocHighlightColor) {
        let name = color.oxml_name();
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            apply_run_props(&mut para, |r| {
                r.set_highlight_value(name);
            });
        }
    }

    /// 切换段落删除线属性（写入 OOXML `w:strike`）。
    pub fn toggle_paragraph_strikethrough(&mut self, index: usize) {
        let cur = self
            .paragraph_view(index)
            .map(|p| p.strikethrough)
            .unwrap_or(false);
        let next = !cur;
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.mark().set_strike(next);
            apply_run_props(&mut para, |r| r.set_strike(next));
        }
    }

    /// 应用 WPS「字体」对话框完整配置（字体、西文字体、字形、字号、颜色、下划线线型、高亮、删除线、上下标、大小写与字符间距）。
    pub fn apply_font_settings(&mut self, index: usize, s: &DocFontSettings) {
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            apply_font_to_mark(&mut para, s);
            apply_run_props(&mut para, |r| {
                apply_font_to_run(r, s);
            });
        }
    }

    /// 应用 WPS「段落」对话框完整配置（缩进、段前段后、行距、对齐、大纲级别、分页与中文换行规则）。
    pub fn apply_paragraph_settings(&mut self, index: usize, s: &DocParagraphSettings) {
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            let r_align = match s.alignment {
                TextAlignKind::Left => RdocxAlign::Left,
                TextAlignKind::Center => RdocxAlign::Center,
                TextAlignKind::Right => RdocxAlign::Right,
                TextAlignKind::Justify => RdocxAlign::Justify,
            };
            para.set_alignment(r_align);
            para.set_outline_level_value(s.outline_level.map(u32::from));
            para.set_right_to_left_value(if s.right_to_left { Some(true) } else { None });

            if s.indent_left_pt <= 0.1 {
                para.set_indent_left_value(None);
            } else {
                para.set_indent_left(RdocxLength::pt(s.indent_left_pt.clamp(0.0, 240.0) as f64));
            }
            if s.indent_right_pt <= 0.1 {
                para.set_indent_right_value(None);
            } else {
                para.set_indent_right(RdocxLength::pt(s.indent_right_pt.clamp(0.0, 240.0) as f64));
            }
            match s.special_indent {
                DocSpecialIndent::None => {
                    para.set_signed_first_line_indent_value(None);
                    para.set_hanging_indent_value(None);
                }
                DocSpecialIndent::FirstLine => {
                    para.set_hanging_indent_value(None);
                    let pt = s.special_indent_pt.clamp(0.0, 180.0);
                    if pt <= 0.1 {
                        para.set_signed_first_line_indent_value(None);
                    } else {
                        para.set_first_line_indent(RdocxLength::pt(pt as f64));
                    }
                }
                DocSpecialIndent::Hanging => {
                    para.set_signed_first_line_indent_value(None);
                    let pt = s.special_indent_pt.clamp(0.0, 180.0);
                    if pt <= 0.1 {
                        para.set_hanging_indent_value(None);
                    } else {
                        para.set_hanging_indent(RdocxLength::pt(pt as f64));
                    }
                }
            }
            para.set_adjust_right_indent_value(Some(s.adjust_right_indent));

            if s.space_before_pt <= 0.05 {
                para.set_space_before_value(None);
            } else {
                para.set_space_before(RdocxLength::pt(s.space_before_pt.clamp(0.0, 160.0) as f64));
            }
            if s.space_after_pt <= 0.05 {
                para.set_space_after_value(None);
            } else {
                para.set_space_after(RdocxLength::pt(s.space_after_pt.clamp(0.0, 160.0) as f64));
            }

            match s.line_spacing_kind {
                DocLineSpacingKind::Single => para.set_line_spacing_multiple(1.0),
                DocLineSpacingKind::OneAndHalf => para.set_line_spacing_multiple(1.5),
                DocLineSpacingKind::Double => para.set_line_spacing_multiple(2.0),
                DocLineSpacingKind::Multiple => {
                    para.set_line_spacing_multiple(s.line_spacing_value.clamp(0.6, 5.0) as f64);
                }
                DocLineSpacingKind::ExactPt => {
                    para.set_line_spacing(s.line_spacing_value.clamp(8.0, 120.0) as f64);
                }
            }

            para.set_snap_to_grid_value(Some(s.snap_to_grid));
            para.set_widow_control_value(Some(s.widow_control));
            para.set_keep_with_next_value(Some(s.keep_with_next));
            para.set_keep_together_value(Some(s.keep_together));
            para.set_page_break_before(s.page_break_before);
            para.set_kinsoku_value(Some(s.kinsoku));
            para.set_word_wrap_value(Some(!s.allow_latin_mid_word_wrap));
            para.set_overflow_punct_value(Some(s.overflow_punct));
            para.set_top_line_punct_value(Some(s.top_line_punct));
            para.set_auto_space_de_value(Some(s.auto_space_de));
            para.set_auto_space_dn_value(Some(s.auto_space_dn));
        }
    }

    /// 采集指定段落完整排版格式快照（含所有 Run 的局部字符样式，供原子撤销/重做与 Word 格式刷使用）。
    pub fn capture_paragraph_format(&self, index: usize) -> Option<ParagraphFormatSnapshot> {
        let v = self.paragraph_view(index)?;
        let runs = v.runs.iter().map(|r| (r.text.clone(), r.font.clone())).collect();
        Some(ParagraphFormatSnapshot {
            style: v.style,
            font: v.to_font_settings(),
            paragraph: v.to_paragraph_settings(),
            runs,
        })
    }

    /// 将指定段落还原至给定的格式快照（同时还原段落级属性；当文本一致时同步还原每个 Run 的独立字符格式，避免格式刷误改文本）。
    pub fn restore_paragraph_format(&mut self, index: usize, snap: &ParagraphFormatSnapshot) {
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.set_style(snap.style.to_oxml_style_id());
        }
        self.apply_paragraph_settings(index, &snap.paragraph);
        let cur_text = self.paragraph_text(index);
        let snap_joined: String = snap.runs.iter().map(|(t, _)| t.as_str()).collect();
        if !snap.runs.is_empty() && snap_joined == cur_text {
            self.restore_paragraph_runs(index, &snap.runs, &snap.font);
        } else {
            self.apply_font_settings(index, &snap.font);
        }
    }

    /// 完整还原指定段落的样式、段落排版属性以及全部富文本 Run 内容（供跨段分段/合并命令的撤销重做使用）。
    pub fn restore_paragraph_full(&mut self, index: usize, snap: &ParagraphFormatSnapshot) {
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.set_style(snap.style.to_oxml_style_id());
        }
        self.apply_paragraph_settings(index, &snap.paragraph);
        self.restore_paragraph_runs(index, &snap.runs, &snap.font);
    }

    /// 清除段落自定义格式并恢复为标准中文正文（宋体五号、左对齐、无加粗斜体下划线与高亮）。
    pub fn clear_paragraph_format(&mut self, index: usize) {
        let default_snap = ParagraphFormatSnapshot {
            style: ParagraphStyleKind::Normal,
            font: DocFontSettings::default(),
            paragraph: DocParagraphSettings::default(),
            runs: Vec::new(),
        };
        self.restore_paragraph_format(index, &default_snap);
    }

    // ==================== 嵌入式基础表格操作 ====================

    /// 在指定段落之后插入带细边框的嵌入式 Word 表格，返回新表格的 0 起始表格序号。
    pub fn insert_table_after_paragraph(
        &mut self,
        after_para_index: usize,
        rows: usize,
        cols: usize,
    ) -> usize {
        let rows = rows.clamp(1, 30);
        let cols = cols.clamp(1, 12);
        let slot = self
            .body_slot_for_paragraph(after_para_index)
            .map(|s| s + 1)
            .unwrap_or_else(|| self.inner.body_items().count());

        {
            let mut tbl = self.inner.insert_table(slot, rows, cols);
            tbl.set_borders(RdocxBorderStyle::Single, 4, "B8C2CE");
            tbl.set_width_pct(100.0);
            for c in 0..cols {
                if let Some(mut cell) = tbl.cell(0, c) {
                    cell.set_text(&format!("表头 {}", c + 1));
                }
            }
        }

        // 计算新表格在全表序列中的 0 起始序号
        let mut t_idx = 0usize;
        for (i, item) in self.inner.body_items().enumerate() {
            if matches!(item, BodyItemRef::Table(_)) {
                if i == slot {
                    return t_idx;
                }
                t_idx += 1;
            }
        }
        self.inner.table_count().saturating_sub(1)
    }

    /// 读取指定表格单元格纯文本。
    pub fn table_cell_text(&self, table_index: usize, row: usize, col: usize) -> String {
        self.inner
            .table(table_index)
            .and_then(|t| t.cell(row, col).map(|c| c.text()))
            .unwrap_or_default()
    }

    /// 修改指定表格单元格文本。
    pub fn set_table_cell_text(
        &mut self,
        table_index: usize,
        row: usize,
        col: usize,
        text: &str,
    ) -> PlumeResult<()> {
        let mut table = self
            .inner
            .table_mut(table_index)
            .ok_or_else(|| PlumeError::Document(format!("表格 #{table_index} 不存在")))?;
        let mut cell = table
            .cell(row, col)
            .ok_or_else(|| PlumeError::Document(format!("表格单元格 ({row},{col}) 越界")))?;
        cell.try_set_text(text)
            .map_err(|e| PlumeError::Document(format!("写入表格单元格失败: {e}")))?;
        Ok(())
    }

    /// 向指定表格末尾追加一行，返回追加后的总行数。
    pub fn add_table_row(&mut self, table_index: usize) -> PlumeResult<usize> {
        let mut table = self
            .inner
            .table_mut(table_index)
            .ok_or_else(|| PlumeError::Document(format!("表格 #{table_index} 不存在")))?;
        table
            .add_row()
            .map_err(|e| PlumeError::Document(format!("新增表格行失败: {e}")))?;
        Ok(table.row_count())
    }

    /// 删除指定表格的某一行（至少保留 1 行）。
    pub fn remove_table_row(&mut self, table_index: usize, row_index: usize) -> PlumeResult<bool> {
        let cur_rows = self
            .inner
            .table(table_index)
            .map(|t| t.row_count())
            .unwrap_or(0);
        if cur_rows <= 1 {
            return Ok(false);
        }
        self.inner
            .remove_table_row(table_index, row_index)
            .map_err(|e| PlumeError::Document(format!("删除表格行失败: {e}")))
    }

    /// 向指定表格右侧追加一列。
    pub fn add_table_column(&mut self, table_index: usize) -> PlumeResult<()> {
        let cols = self
            .inner
            .table(table_index)
            .map(|t| t.column_count())
            .unwrap_or(0);
        if cols == 0 {
            return Err(PlumeError::Document("表格列数为 0".to_string()));
        }
        self.inner
            .insert_table_column(table_index, cols - 1, false)
            .map_err(|e| PlumeError::Document(format!("新增表格列失败: {e}")))
    }

    /// 删除指定表格的某一列（至少保留 1 列）。
    pub fn delete_table_column(&mut self, table_index: usize, col_index: usize) -> PlumeResult<()> {
        let cols = self
            .inner
            .table(table_index)
            .map(|t| t.column_count())
            .unwrap_or(0);
        if cols <= 1 {
            return Ok(());
        }
        self.inner
            .delete_table_column(table_index, col_index)
            .map_err(|e| PlumeError::Document(format!("删除表格列失败: {e}")))
    }

    /// 删除整个嵌入式表格。
    pub fn remove_table(&mut self, table_index: usize) -> bool {
        let Some(slot) = self.body_slot_for_table(table_index) else {
            return false;
        };
        self.inner.remove_content(slot)
    }

    // ==================== 内嵌图片插入与编辑 ====================

    /// 探测图片原始逻辑像素宽高（支持 PNG / JPEG / GIF / WebP / BMP，解析失败时兜底返回 `(320.0, 200.0)`）。
    pub fn probe_image_dimensions_px(bytes: &[u8]) -> (f32, f32) {
        if let Some(info) = oxml_media::probe(bytes)
            && info.width_px > 0
            && info.height_px > 0
        {
            return (info.width_px as f32, info.height_px as f32);
        }
        (320.0, 200.0)
    }

    /// 检查指定图片关系 ID 当前是否仍在包体中有效（用于撤销/重做时决定复用或重新嵌入）。
    pub fn has_image_rel(&self, rel_id: &str) -> bool {
        self.inner.image_data(rel_id).is_some()
    }

    /// 将原始图片字节嵌入 `.docx` 包体并返回分配的关系 ID（如 `"rId5"`）。
    pub fn embed_image_bytes(&mut self, bytes: &[u8], filename: &str) -> PlumeResult<String> {
        if DocImageFormat::sniff(bytes) == DocImageFormat::Unknown {
            return Err(PlumeError::Document(
                "不支持的图片格式（仅支持 PNG / JPEG / GIF / WebP / BMP）".to_string(),
            ));
        }
        Ok(self.inner.embed_image(bytes, filename))
    }

    /// 使用已嵌入的关系 ID 在指定段落末尾追加内嵌图片 Run，返回追加后的 Run 索引。
    pub fn append_picture_run(
        &mut self,
        para_index: usize,
        rel_id: &str,
        width_px: f32,
        height_px: f32,
    ) -> PlumeResult<usize> {
        let w_pt = (width_px.clamp(16.0, 1400.0) * 0.75) as f64;
        let h_pt = (height_px.clamp(16.0, 1400.0) * 0.75) as f64;
        let mut para = self
            .inner
            .paragraph_mut(para_index)
            .ok_or_else(|| PlumeError::Document(format!("段落 #{para_index} 不存在")))?;
        let run_idx = para.run_count();
        let mut run = para.add_run("");
        run.add_picture(rel_id, RdocxLength::pt(w_pt), RdocxLength::pt(h_pt));
        Ok(run_idx)
    }

    /// 修改指定关系 ID 对应图片的显示尺寸（96 DPI 像素 -> OOXML EMU，持久化至 `.docx`）。
    pub fn resize_image_by_rel_id(
        &mut self,
        rel_id: &str,
        width_px: f32,
        height_px: f32,
    ) -> PlumeResult<()> {
        let w_pt = (width_px.clamp(16.0, 1400.0) * 0.75) as f64;
        let h_pt = (height_px.clamp(16.0, 1400.0) * 0.75) as f64;
        self.inner
            .set_picture_size(rel_id, RdocxLength::pt(w_pt), RdocxLength::pt(h_pt))
            .map(|_| ())
            .map_err(|e| PlumeError::Document(format!("调整图片尺寸失败: {e}")))
    }

    /// 替换指定关系 ID 对应的底层图片二进制数据，保持原关系与文档内位置不变。
    pub fn replace_image_by_rel_id(&mut self, rel_id: &str, new_bytes: &[u8]) -> PlumeResult<()> {
        if DocImageFormat::sniff(new_bytes) == DocImageFormat::Unknown {
            return Err(PlumeError::Document(
                "不支持的图片格式（仅支持 PNG / JPEG / GIF / WebP / BMP）".to_string(),
            ));
        }
        self.inner
            .replace_image(rel_id, new_bytes)
            .map_err(|e| PlumeError::Document(format!("替换图片失败: {e}")))
    }

    /// 删除指定段落中的指定索引 Run（用于删除图片 Run 而不破坏同段其它文本）。
    pub fn remove_run_in_paragraph(
        &mut self,
        para_index: usize,
        run_index: usize,
    ) -> PlumeResult<()> {
        let mut para = self
            .inner
            .paragraph_mut(para_index)
            .ok_or_else(|| PlumeError::Document(format!("段落 #{para_index} 不存在")))?;
        para.remove_run(run_index)
            .map_err(|e| PlumeError::Document(format!("删除图片 Run 失败: {e}")))
    }

    // ==================== 查找与替换 ====================

    /// 在所有段落中检索目标关键字，返回全部命中位置。
    pub fn find_matches(&self, needle: &str, case_sensitive: bool) -> Vec<FindMatch> {
        if needle.is_empty() {
            return Vec::new();
        }
        let mut results = Vec::new();
        let lower_needle = if case_sensitive {
            String::new()
        } else {
            needle.to_lowercase()
        };

        for (para_index, p) in self.inner.paragraphs().into_iter().enumerate() {
            let text = p.text();
            if case_sensitive {
                let mut offset = 0usize;
                while let Some(rel) = text[offset..].find(needle) {
                    let byte_start = offset + rel;
                    let byte_end = byte_start + needle.len();
                    let char_col = text[..byte_start].chars().count();
                    results.push(FindMatch {
                        para_index,
                        byte_start,
                        byte_end,
                        char_col,
                    });
                    offset = byte_end;
                }
            } else {
                // 逐字符窗口匹配，保证中英文大小写不敏感时 UTF-8 字节偏移始终精确有效
                let needle_chars: Vec<char> = lower_needle.chars().collect();
                let n_len = needle_chars.len();
                if n_len == 0 {
                    continue;
                }
                let text_chars: Vec<(usize, char)> = text.char_indices().collect();
                let mut i = 0usize;
                while i + n_len <= text_chars.len() {
                    let matched = (0..n_len).all(|k| {
                        text_chars[i + k]
                            .1
                            .to_lowercase()
                            .eq(needle_chars[k].to_lowercase())
                    });
                    if matched {
                        let byte_start = text_chars[i].0;
                        let byte_end = if i + n_len < text_chars.len() {
                            text_chars[i + n_len].0
                        } else {
                            text.len()
                        };
                        results.push(FindMatch {
                            para_index,
                            byte_start,
                            byte_end,
                            char_col: i,
                        });
                        i += n_len;
                    } else {
                        i += 1;
                    }
                }
            }
        }
        results
    }

    /// 计算全局查找替换将会修改的段落快照 `(para_index, old_text, new_text)` 与总替换次数（供原子撤销命令使用）。
    pub fn compute_replace_all(
        &self,
        needle: &str,
        replacement: &str,
        case_sensitive: bool,
    ) -> (Vec<(usize, String, String)>, usize) {
        if needle.is_empty() {
            return (Vec::new(), 0);
        }
        let matches = self.find_matches(needle, case_sensitive);
        if matches.is_empty() {
            return (Vec::new(), 0);
        }

        let mut per_para: Vec<(usize, Vec<(usize, usize)>)> = Vec::new();
        for m in &matches {
            if let Some(last) = per_para.last_mut()
                && last.0 == m.para_index
            {
                last.1.push((m.byte_start, m.byte_end));
            } else {
                per_para.push((m.para_index, vec![(m.byte_start, m.byte_end)]));
            }
        }

        let mut diffs = Vec::with_capacity(per_para.len());
        for (para_idx, spans) in per_para {
            let old = self.paragraph_text(para_idx);
            let mut next = String::with_capacity(old.len());
            let mut cursor = 0usize;
            for (s, e) in spans {
                if s >= cursor && e <= old.len() {
                    next.push_str(&old[cursor..s]);
                    next.push_str(replacement);
                    cursor = e;
                }
            }
            next.push_str(&old[cursor..]);
            if next != old {
                diffs.push((para_idx, old, next));
            }
        }
        (diffs, matches.len())
    }

    /// 直接调用底层 `rdocx` 执行全量文本替换（保留既有调用兼容）。
    pub fn replace_all(&mut self, needle: &str, replacement: &str) -> usize {
        if needle.is_empty() {
            return 0;
        }
        self.inner.replace_text(needle, replacement)
    }

    // ==================== 视图快照与统计 ====================

    /// 读取单个段落的渲染视图快照（走完整 `styles.xml` / `docDefaults` / `docGrid` 继承解析）。
    pub fn paragraph_view(&self, para_index: usize) -> Option<ParagraphView> {
        let slot = self.body_slot_for_paragraph(para_index).unwrap_or(para_index);
        let grid_pitch = self.page_setup().doc_grid_line_pitch_pt;
        let mut style_cache = StyleResolveCache::default();
        let mut img_cache = ImageBytesCache::default();
        let raw_ct_p = self
            .inner
            .raw_ct_document()
            .body
            .content
            .get(slot)
            .and_then(|c| match c.as_ref() {
                OxmlBodyContent::Paragraph(cp) => Some(cp.as_ref()),
                _ => None,
            });
        self.inner.paragraph(para_index).map(|p| {
            let mut pv = build_paragraph_view(
                &self.inner,
                para_index,
                slot,
                &p,
                raw_ct_p,
                grid_pitch,
                &mut style_cache,
                &mut img_cache,
                None,
            );
            append_aux_para_images(&mut pv.images, self.aux.para_extras.get(&para_index));
            pv
        })
    }

    /// 生成全部段落的只读渲染视图快照列表（含样式继承缓存、自动多级编号、行内分页符与内嵌图片）。
    pub fn paragraphs_view(&self) -> Vec<ParagraphView> {
        let grid_pitch = self.page_setup().doc_grid_line_pitch_pt;
        let mut style_cache = StyleResolveCache::default();
        let mut img_cache = ImageBytesCache::default();
        let mut num_tracker = NumberingTracker::new(&self.inner);
        let mut out = Vec::new();
        let mut p_idx = 0usize;
        let raw_items = &self.inner.raw_ct_document().body.content;
        for (slot, item) in self.inner.body_items().enumerate() {
            if let BodyItemRef::Paragraph(p) = item {
                let raw_ct_p = raw_items.get(slot).and_then(|c| match c.as_ref() {
                    OxmlBodyContent::Paragraph(cp) => Some(cp.as_ref()),
                    _ => None,
                });
                let mut pv = build_paragraph_view(
                    &self.inner,
                    p_idx,
                    slot,
                    &p,
                    raw_ct_p,
                    grid_pitch,
                    &mut style_cache,
                    &mut img_cache,
                    Some(&mut num_tracker),
                );
                append_aux_para_images(&mut pv.images, self.aux.para_extras.get(&p_idx));
                out.push(pv);
                p_idx += 1;
            }
        }
        out
    }

    /// 按原始 `.docx` 正文出现顺序生成段落、表格、内容控件（如 TOC 自动目录）与独立文本框的混合渲染块序列。
    pub fn body_blocks_view(&self) -> Vec<BodyBlockView> {
        let grid_pitch = self.page_setup().doc_grid_line_pitch_pt;
        let mut style_cache = StyleResolveCache::default();
        let mut img_cache = ImageBytesCache::default();
        let mut num_tracker = NumberingTracker::new(&self.inner);
        let mut out = Vec::new();
        let mut p_idx = 0usize;
        let mut t_idx = 0usize;
        let raw_items = &self.inner.raw_ct_document().body.content;
        for (slot, item) in self.inner.body_items().enumerate() {
            match item {
                BodyItemRef::Paragraph(p) => {
                    let raw_ct_p = raw_items.get(slot).and_then(|c| match c.as_ref() {
                        OxmlBodyContent::Paragraph(cp) => Some(cp.as_ref()),
                        _ => None,
                    });
                    let mut pv = build_paragraph_view(
                        &self.inner,
                        p_idx,
                        slot,
                        &p,
                        raw_ct_p,
                        grid_pitch,
                        &mut style_cache,
                        &mut img_cache,
                        Some(&mut num_tracker),
                    );
                    append_aux_para_images(&mut pv.images, self.aux.para_extras.get(&p_idx));
                    out.push(BodyBlockView::Paragraph(pv));
                    p_idx += 1;
                }
                BodyItemRef::Table(t) => {
                    out.push(BodyBlockView::Table(build_table_view(
                        &self.inner,
                        t_idx,
                        slot,
                        &t,
                        &mut img_cache,
                    )));
                    t_idx += 1;
                }
                _ => {
                    // 展开 `<w:sdt>` 结构化内容控件（例如自动目录 TOC），保留富文本样式与分节换页
                    if let Some(OxmlBodyContent::ContentControl(sdt)) =
                        raw_items.get(slot).map(AsRef::as_ref)
                    {
                        let mut sdt_paras = Vec::new();
                        collect_sdt_paragraphs(
                            &self.inner,
                            sdt,
                            grid_pitch,
                            &mut style_cache,
                            &mut img_cache,
                            &mut sdt_paras,
                        );
                        if !sdt_paras.is_empty() {
                            out.push(BodyBlockView::ContentControl {
                                paragraphs: sdt_paras,
                            });
                        }
                    }
                }
            }
        }

        // 若文档正文段数极少（如纯 VML 旧版文本框文档）且尚未由绝对定位浮动形状提取，则兜底提取文本框纯文本
        let has_positioned_shapes = p_idx <= 10 && self.has_anchored_floating_shapes();
        if p_idx <= 10
            && !has_positioned_shapes
            && let Ok(stories) = self.inner.other_story_texts()
        {
            for st in stories {
                if st.story.kind() == StoryKind::TextBox {
                    let text: String = st
                        .items
                        .iter()
                        .map(|it| it.text.trim())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !text.is_empty() {
                        out.push(BodyBlockView::TextBox { text });
                    }
                }
            }
        }
        out
    }

    /// 检查文档前若干段是否包含已由 DrawingML `wp:anchor` 建模的绝对定位形状/文本框（避免与 `other_story_texts` 重复堆叠）。
    fn has_anchored_floating_shapes(&self) -> bool {
        for item in &self.inner.raw_ct_document().body.content {
            let OxmlBodyContent::Paragraph(ct_p) = item.as_ref() else {
                continue;
            };
            for r in &ct_p.runs {
                if r.alt_drawings
                    .iter()
                    .any(|d| d.anchor.as_ref().is_some_and(|a| a.shape.is_some()))
                {
                    return true;
                }
                if r.content.iter().any(|c| {
                    matches!(
                        c,
                        OxmlRunContent::Drawing(d)
                            if d.anchor.as_ref().is_some_and(|a| a.shape.is_some())
                    )
                }) {
                    return true;
                }
            }
        }
        false
    }

    /// 提取页面级绝对定位浮动对象（全页/页面锚定底图、装饰边框形状与 `<w:txbxContent>` 富文本文本框），按真实 Z 轴顺序排序。
    pub fn floating_boxes(&self, setup: &PageSetup) -> Vec<DocFloatingBox> {
        let mut out = Vec::new();
        let para_count = self.inner.paragraph_count();
        let collect_shapes = para_count <= 12;
        let theme = self.inner.theme();
        let mut img_cache = ImageBytesCache::default();
        let mut style_cache = StyleResolveCache::default();

        for item in &self.inner.raw_ct_document().body.content {
            let OxmlBodyContent::Paragraph(ct_p) = item.as_ref() else {
                continue;
            };
            for ct_r in &ct_p.runs {
                let direct_drawings = ct_r.content.iter().filter_map(|c| match c {
                    OxmlRunContent::Drawing(d) => Some(d),
                    _ => None,
                });
                for drawing in direct_drawings.chain(ct_r.alt_drawings.iter()) {
                    let Some(anchor) = &drawing.anchor else {
                        continue;
                    };
                    if let Some(fbox) = build_floating_box_from_anchor(
                        &self.inner,
                        anchor,
                        setup,
                        theme,
                        collect_shapes,
                        &mut style_cache,
                        &mut img_cache,
                    ) {
                        out.push(fbox);
                    }
                }
            }
        }

        // 按 OOXML 堆叠规范排序：`behindDoc="1"` 位于底层，同层按 `relativeHeight` 升序叠加
        out.sort_by_key(|b| (u8::from(!b.behind_doc), b.z_order));
        out
    }

    /// 计算实时中英文字数、段落数、表格数与页数估算（对齐 WPS/Word 中文统计口径：汉字与全角中文标点按字计，连续拉丁/数字按词计）。
    pub fn stats(&self) -> DocStats {
        let paras = self.inner.paragraphs();
        let tables = self.inner.tables();
        let mut word_count = 0usize;
        let mut char_count = 0usize;

        let mut count_str = |text: &str| {
            let mut in_ascii_word = false;
            for ch in text.chars() {
                if !ch.is_whitespace() {
                    char_count += 1;
                }
                if is_cjk_or_fullwidth_punct(ch) {
                    in_ascii_word = false;
                    word_count += 1;
                } else if ch.is_alphanumeric() {
                    if !in_ascii_word {
                        word_count += 1;
                        in_ascii_word = true;
                    }
                } else {
                    in_ascii_word = false;
                }
            }
        };

        for p in &paras {
            count_str(&p.text());
        }
        for t in &tables {
            for r in 0..t.row_count() {
                if let Some(row) = t.row(r) {
                    for c in 0..row.cell_count() {
                        if let Some(cell) = row.cell(c) {
                            count_str(&cell.text());
                        }
                    }
                }
            }
        }

        let estimated_lines: usize = paras
            .iter()
            .map(|p| (p.text().chars().count() / 36).max(1))
            .sum::<usize>()
            + tables.iter().map(|t| t.row_count() * 2).sum::<usize>();
        let page_count = (estimated_lines / 34 + 1).max(1);

        DocStats {
            page_count,
            paragraph_count: paras.len(),
            table_count: tables.len(),
            word_count,
            char_count,
        }
    }
}

/// 将完整 `DocFontSettings` 写入段落标记 `p.mark()`。
fn apply_font_to_mark(para: &mut rdocx::Paragraph<'_>, s: &DocFontSettings) {
    let pt = (s.font_size_tenth_pt as f64 / 10.0).clamp(5.0, 144.0);
    let hex = s
        .text_color
        .map(|c| format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b));
    let has_ul = s.underline_kind != DocUnderlineKind::None;
    para.mark().set_font(&s.east_asia_font);
    para.mark().set_size(pt);
    para.mark().set_bold(s.bold);
    para.mark().set_italic(s.italic);
    para.mark().set_underline(has_ul);
    para.mark().set_strike(s.strikethrough);
    para.mark().set_color_value(hex.as_deref());
}

/// 将完整 `DocFontSettings` 写入单个 `rdocx::Run`。
fn apply_font_to_run(r: &mut rdocx::Run<'_>, s: &DocFontSettings) {
    let pt = (s.font_size_tenth_pt as f64 / 10.0).clamp(5.0, 144.0);
    let hex = s
        .text_color
        .map(|c| format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b));
    let has_ul = s.underline_kind != DocUnderlineKind::None;
    let rdocx_ul = s.underline_kind.to_rdocx();
    let hl_name = s.highlight_color.oxml_name();
    let spacing_len = if s.char_spacing_pt.abs() > 0.05 {
        Some(RdocxLength::pt(s.char_spacing_pt as f64))
    } else {
        None
    };
    let pos_half_pt = if s.char_position_pt.abs() > 0.05 {
        Some((s.char_position_pt * 2.0).round() as i32)
    } else {
        None
    };
    let scale_val = if s.width_scale_pct == 100 || s.width_scale_pct == 0 {
        None
    } else {
        Some(s.width_scale_pct as u32)
    };
    let kern_val = if s.kerning_enabled {
        Some(s.kerning_min_pt.max(0.5) as f64)
    } else {
        None
    };

    r.set_font(&s.east_asia_font);
    r.set_slot_font(RdocxFontSlot::EastAsia, Some(&s.east_asia_font));
    let ascii = if s.ascii_font.trim().is_empty() {
        s.east_asia_font.as_str()
    } else {
        s.ascii_font.as_str()
    };
    r.set_slot_font(RdocxFontSlot::Ascii, Some(ascii));
    r.set_slot_font(RdocxFontSlot::HighAnsi, Some(ascii));
    r.set_size(pt);
    r.set_bold(s.bold);
    r.set_italic(s.italic);
    if has_ul {
        r.set_underline_style(rdocx_ul);
    } else {
        r.set_underline_style_value(None);
    }
    r.set_color_value(hex.as_deref());
    r.set_highlight_value(hl_name);
    r.set_strike(s.strikethrough);
    r.set_double_strike(s.double_strikethrough);
    if s.superscript {
        r.set_superscript_value(Some(true));
    } else if s.subscript {
        r.set_subscript_value(Some(true));
    } else {
        r.set_superscript_value(None);
        r.set_subscript_value(None);
    }
    r.set_small_caps(s.small_caps);
    r.set_all_caps(s.all_caps);
    r.set_hidden(s.hidden);
    r.set_width_scale_value(scale_val);
    let _ = r.try_set_character_spacing_value(spacing_len);
    r.set_position_value(pos_half_pt);
    r.set_kern_value(kern_val);
    r.set_snap_to_grid_value(Some(s.snap_to_grid));
}

/// 合并相邻具有相同 `DocFontSettings` 的 Run 并过滤空串，保持 OOXML 精简无碎片。
fn coalesce_runs(runs: &[(String, DocFontSettings)]) -> Vec<(String, DocFontSettings)> {
    let mut out: Vec<(String, DocFontSettings)> = Vec::with_capacity(runs.len());
    for (txt, font) in runs {
        if txt.is_empty() {
            continue;
        }
        if let Some((prev_txt, prev_font)) = out.last_mut()
            && prev_font == font
        {
            prev_txt.push_str(txt);
            continue;
        }
        out.push((txt.clone(), font.clone()));
    }
    out
}

/// 将已合并的 Run 列表写回 `rdocx::Paragraph`（保留段落 `pPr` 与根属性完整不变）。
fn write_merged_runs_to_para(
    para: &mut rdocx::Paragraph<'_>,
    merged: &[(String, DocFontSettings)],
    fallback_font: &DocFontSettings,
) {
    let _ = para.set_text("");
    let mark_font = merged.first().map(|(_, f)| f).unwrap_or(fallback_font);
    apply_font_to_mark(para, mark_font);
    for (txt, font) in merged {
        let mut r = para.add_run(txt);
        apply_font_to_run(&mut r, font);
    }
}

/// 从解析后的有效 `CT_RPr`（已自动叠加 `docDefaults` -> 段落样式 -> 字符样式 -> 段落标记 -> 直接 `rPr`）提取完整 [`DocFontSettings`]。
fn extract_effective_rpr_font(rpr: &CT_RPr, fallback: &DocFontSettings) -> DocFontSettings {
    let east_asia_font = rpr
        .font_east_asia
        .as_deref()
        .or(rpr.font_ascii.as_deref())
        .or(rpr.font_hansi.as_deref())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| fallback.east_asia_font.clone());
    let ascii_font = rpr
        .font_ascii
        .as_deref()
        .or(rpr.font_hansi.as_deref())
        .or(rpr.font_east_asia.as_deref())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| fallback.ascii_font.clone());
    let font_size_tenth_pt = rpr
        .sz
        .filter(|hp| hp.0 > 0)
        .map(|hp| ((hp.0 as f32 / 2.0) * 10.0).round() as u16)
        .unwrap_or(fallback.font_size_tenth_pt);
    let bold = rpr.bold.unwrap_or(fallback.bold);
    let italic = rpr.italic.unwrap_or(fallback.italic);
    let underline_kind = rpr
        .underline
        .map(|u| DocUnderlineKind::from_oxml_str(u.to_str()))
        .unwrap_or(fallback.underline_kind);
    let text_color = rpr
        .color
        .as_deref()
        .and_then(ColorRgb::from_hex)
        .or(fallback.text_color);
    let highlight_color = rpr
        .highlight
        .map(|h| DocHighlightColor::from_oxml(Some(h.to_str())))
        .unwrap_or(DocHighlightColor::None);
    let strikethrough = rpr.strike.unwrap_or(fallback.strikethrough);
    let double_strikethrough = rpr.dstrike.unwrap_or(false);
    let vert = rpr.vert_align.as_deref();
    let superscript = vert == Some("superscript");
    let subscript = vert == Some("subscript");
    let small_caps = rpr.small_caps.unwrap_or(false);
    let all_caps = rpr.caps.unwrap_or(false);
    let hidden = rpr.vanish.unwrap_or(false);
    let width_scale_pct = rpr.width_scale.unwrap_or(100).clamp(10, 600) as u16;
    let char_spacing_pt = rpr
        .spacing
        .map(|tw| tw.0 as f32 / 20.0)
        .unwrap_or(0.0);
    let char_position_pt = rpr.position.map(|hp| hp as f32 / 2.0).unwrap_or(0.0);
    let kern = rpr.kern.map(|hp| hp.0 as f32 / 2.0);
    let snap_to_grid = rpr.snap_to_grid.unwrap_or(fallback.snap_to_grid);

    DocFontSettings {
        east_asia_font,
        ascii_font,
        bold,
        italic,
        font_size_tenth_pt,
        text_color,
        underline_kind,
        highlight_color,
        strikethrough,
        double_strikethrough,
        superscript,
        subscript,
        small_caps,
        all_caps,
        hidden,
        width_scale_pct,
        char_spacing_pt,
        char_position_pt,
        kerning_enabled: kern.is_some(),
        kerning_min_pt: kern.unwrap_or(1.0),
        snap_to_grid,
    }
}

/// 将字节偏移安全收敛至 UTF-8 字符边界。
#[inline]
fn clamp_utf8_local(s: &str, offset: usize) -> usize {
    let mut i = offset.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// 将指定格式修改闭包应用到段落内所有现存 Run。
fn apply_run_props(para: &mut rdocx::Paragraph<'_>, mut f: impl FnMut(&mut rdocx::Run<'_>)) {
    let count = para.run_count();
    for i in 0..count {
        if let Some(mut run) = para.run_mut(i) {
            f(&mut run);
        }
    }
}

/// 单次遍历期间按 `style_id` 缓存 `resolve_run_properties`，显著加速百段长文档解析。
#[derive(Default)]
struct StyleResolveCache {
    run_props: FxHashMap<Option<String>, CT_RPr>,
}

impl StyleResolveCache {
    fn resolve_para_rpr(&mut self, doc: &RdocxDoc, style_id: Option<&str>) -> &CT_RPr {
        let key = style_id.map(str::to_string);
        self.run_props
            .entry(key)
            .or_insert_with(|| doc.resolve_run_properties(style_id, None))
    }
}

/// 单次遍历期间按关系 ID 缓存已解压的图片字节（避免同一图片被多次重复读取与克隆）。
#[derive(Default)]
struct ImageBytesCache {
    by_rel_id: FxHashMap<String, Option<(u64, DocImageFormat, Arc<Vec<u8>>)>>,
}

impl ImageBytesCache {
    fn load(
        &mut self,
        doc: &RdocxDoc,
        rel_id: &str,
    ) -> Option<(u64, DocImageFormat, Arc<Vec<u8>>)> {
        if let Some(entry) = self.by_rel_id.get(rel_id) {
            return entry.clone();
        }
        let loaded = doc.image_data(rel_id).filter(|b| !b.is_empty()).map(|raw| {
            let (fmt, final_bytes) = decode_or_rasterize_image(raw);
            let mut hasher = rustc_hash::FxHasher::default();
            rel_id.hash(&mut hasher);
            final_bytes.len().hash(&mut hasher);
            if let Some(head) = final_bytes.get(..32.min(final_bytes.len())) {
                head.hash(&mut hasher);
            }
            let id = hasher.finish().max(1);
            (id, fmt, Arc::new(final_bytes))
        });
        self.by_rel_id.insert(rel_id.to_string(), loaded.clone());
        loaded
    }
}

/// OOXML 自动多级编号与项目符号状态机（支持 `numId` / `abstractNumId` 多级计数器、中文序号与常见符号字体映射）。
struct NumberingTracker {
    /// `num_id -> abstract_num_id` 映射（同抽象编号共享多级计数器）。
    num_to_abstract: FxHashMap<u32, u32>,
    /// `abstract_num_id -> [level 0..9]` 当前计数值（`0` 表示尚未开始）。
    counters: FxHashMap<u32, [u32; 9]>,
}

impl NumberingTracker {
    fn new(doc: &RdocxDoc) -> Self {
        let mut num_to_abstract = FxHashMap::default();
        for inst in doc.numbering_instances() {
            num_to_abstract.insert(inst.id, inst.definition_id);
        }
        Self {
            num_to_abstract,
            counters: FxHashMap::default(),
        }
    }

    /// 根据当前段落的 `(num_id, ilvl)` 推进计数器并生成最终显示前缀 `(marker, is_bullet, inherit_left_pt, inherit_hanging_pt)`。
    fn next_marker(
        &mut self,
        doc: &RdocxDoc,
        num_id: u32,
        ilvl: u32,
    ) -> Option<(String, bool, Option<f32>, Option<f32>)> {
        if num_id == 0 {
            return None;
        }
        let lvl = ilvl.min(8) as usize;
        let info = doc.numbering_level(num_id, lvl as u32)?;
        let left_pt = info.indent_left.map(|tw| (tw.0 as f32 / 20.0).max(0.0));
        let hang_pt = info.indent_hanging.map(|tw| (tw.0 as f32 / 20.0).max(0.0));

        if info.format_name.eq_ignore_ascii_case("none") {
            return None;
        }

        let suffix = match info.suffix {
            ListLevelSuffix::Tab | ListLevelSuffix::Space => " ",
            ListLevelSuffix::Nothing => "",
        };

        if info.format_name.eq_ignore_ascii_case("bullet") {
            let raw_glyph = info.level_text.unwrap_or("•");
            let glyph = normalize_bullet_glyph(raw_glyph, lvl);
            return Some((format!("{glyph}{suffix}"), true, left_pt, hang_pt));
        }

        let group_id = self
            .num_to_abstract
            .get(&num_id)
            .copied()
            .unwrap_or(num_id);
        let entry = self.counters.entry(group_id).or_insert([0; 9]);

        // 若上级尚未初始化且模板引用了上级占位符，初始化上级为起始值
        for prev in 0..lvl {
            if entry[prev] == 0 {
                let prev_start = doc
                    .numbering_level(num_id, prev as u32)
                    .map(|l| l.start)
                    .unwrap_or(1);
                entry[prev] = prev_start;
            }
        }
        if entry[lvl] == 0 {
            entry[lvl] = info.start;
        } else {
            entry[lvl] = entry[lvl].saturating_add(1);
        }
        // 重置所有更深层级计数器
        for deeper in (lvl + 1)..9 {
            entry[deeper] = 0;
        }

        let template = info.level_text.unwrap_or("%1.");
        let mut rendered = String::with_capacity(template.len() + 8);
        let bytes = template.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
                let ref_lvl = (bytes[i + 1] - b'1') as usize;
                if ref_lvl < 9 {
                    let val = entry[ref_lvl].max(1);
                    let fmt_name = if ref_lvl == lvl {
                        info.format_name
                    } else {
                        doc.numbering_level(num_id, ref_lvl as u32)
                            .map(|l| l.format_name)
                            .unwrap_or("decimal")
                    };
                    rendered.push_str(&format_list_number(val, fmt_name));
                    i += 2;
                    continue;
                }
            }
            let ch = template[i..].chars().next().unwrap();
            rendered.push(ch);
            i += ch.len_utf8();
        }
        rendered.push_str(suffix);
        Some((rendered, false, left_pt, hang_pt))
    }
}

/// 将 Symbol / Wingdings 私有区项目符号映射为标准 Unicode 清晰圆点/方点。
fn normalize_bullet_glyph(raw: &str, level: usize) -> &'static str {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return match level % 3 {
            0 => "•",
            1 => "◦",
            _ => "▪",
        };
    }
    let ch = trimmed.chars().next().unwrap_or('•');
    match ch {
        '\u{F0B7}' | '\u{2022}' | '·' | '●' => "•",
        'o' | '\u{F06F}' | '\u{25E6}' | '○' => "◦",
        '\u{F0A7}' | '\u{F076}' | '\u{25AA}' | '■' | 'n' => "▪",
        '\u{F0D8}' | '\u{25B8}' => "▸",
        '\u{F0FC}' | '✓' => "✓",
        '-' | '–' | '—' => "–",
        _ if (ch as u32) >= 0xF000 => match level % 3 {
            0 => "•",
            1 => "◦",
            _ => "▪",
        },
        _ => match level % 3 {
            0 => "•",
            1 => "◦",
            _ => "▪",
        },
    }
}

/// 按 OOXML `w:numFmt` 格式化序号（支持阿拉伯数字、补零、大小写字母、罗马数字、天干地支与中文数字）。
fn format_list_number(val: u32, fmt: &str) -> String {
    match fmt {
        "decimalZero" => format!("{val:02}"),
        "lowerLetter" => {
            let idx = ((val.saturating_sub(1)) % 26) as u8;
            ((b'a' + idx) as char).to_string()
        }
        "upperLetter" => {
            let idx = ((val.saturating_sub(1)) % 26) as u8;
            ((b'A' + idx) as char).to_string()
        }
        "lowerRoman" => to_roman(val).to_ascii_lowercase(),
        "upperRoman" => to_roman(val),
        // ECMA-376 §17.18.59: ideographTraditional 对应天干甲乙丙丁戊己庚辛壬癸（超过 10 回退阿拉伯数字）
        "ideographTraditional" => to_heavenly_stem(val),
        "ideographZodiac" => to_earthly_branch(val),
        "chineseCounting"
        | "chineseCountingThousand"
        | "taiwaneseCounting"
        | "japaneseCounting"
        | "japaneseDigitalTenThousand" => to_chinese_numeral(val),
        _ => val.to_string(),
    }
}

fn to_heavenly_stem(n: u32) -> String {
    const STEMS: &[char] = &['甲', '乙', '丙', '丁', '戊', '己', '庚', '辛', '壬', '癸'];
    if (1..=10).contains(&n) {
        STEMS[(n - 1) as usize].to_string()
    } else {
        n.to_string()
    }
}

fn to_earthly_branch(n: u32) -> String {
    const BRANCHES: &[char] = &[
        '子', '丑', '寅', '卯', '辰', '巳', '午', '未', '申', '酉', '戌', '亥',
    ];
    if (1..=12).contains(&n) {
        BRANCHES[(n - 1) as usize].to_string()
    } else {
        n.to_string()
    }
}

fn to_roman(mut n: u32) -> String {
    if n == 0 || n > 3999 {
        return n.to_string();
    }
    const TABLE: &[(u32, &str)] = &[
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut s = String::new();
    for &(v, sym) in TABLE {
        while n >= v {
            s.push_str(sym);
            n -= v;
        }
    }
    s
}

fn to_chinese_numeral(n: u32) -> String {
    const DIGITS: &[char] = &['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
    match n {
        0 => "零".to_string(),
        1..=9 => DIGITS[n as usize].to_string(),
        10 => "十".to_string(),
        11..=19 => format!("十{}", DIGITS[(n - 10) as usize]),
        20..=99 => {
            let tens = (n / 10) as usize;
            let ones = (n % 10) as usize;
            if ones == 0 {
                format!("{}十", DIGITS[tens])
            } else {
                format!("{}十{}", DIGITS[tens], DIGITS[ones])
            }
        }
        _ => n.to_string(),
    }
}

/// 将原始边框三元组 `(样式名, 线宽 1/8pt, 颜色 hex)` 转换为内部 `(线宽 px, 颜色)` 元组（过滤 `none`/`nil`）。
fn parse_p_border_parts(
    val_name: &str,
    sz: Option<u32>,
    color: Option<&str>,
) -> Option<(f32, ColorRgb)> {
    if val_name.eq_ignore_ascii_case("none") || val_name.eq_ignore_ascii_case("nil") {
        return None;
    }
    let width_px = ((sz.unwrap_or(6) as f32 / 8.0) * (96.0 / 72.0)).clamp(1.0, 6.0);
    let col = color
        .and_then(ColorRgb::from_hex)
        .unwrap_or(ColorRgb::from_u32_rgb(0x94A3B8));
    Some((width_px, col))
}

/// 将 `rdocx::table::TableBorderRef` 转换为内部 [`BorderEdge`]。
fn parse_table_border_ref(b: Option<TableBorderRef<'_>>) -> BorderEdge {
    let Some(b) = b else {
        return BorderEdge::default();
    };
    let name = b.style();
    if name.eq_ignore_ascii_case("none") || name.eq_ignore_ascii_case("nil") {
        return BorderEdge::default();
    }
    let sz = b.size_eighths_pt().unwrap_or(4);
    let style = if name.contains("double") {
        BorderLineStyle::Double
    } else if name.contains("dot") {
        BorderLineStyle::Dotted
    } else if name.contains("dash") {
        BorderLineStyle::Dashed
    } else if sz >= 18 {
        BorderLineStyle::Thick
    } else if sz >= 10 {
        BorderLineStyle::Medium
    } else {
        BorderLineStyle::Thin
    };
    let color = b
        .color()
        .and_then(ColorRgb::from_hex)
        .unwrap_or(ColorRgb::from_u32_rgb(0x94A3B8));
    BorderEdge {
        style,
        color: Some(color),
    }
}

/// 将 `CT_BorderEdge`（来自 `styles.xml` 表格样式继承链）转换为内部 [`BorderEdge`]。
fn parse_ct_border_edge(edge: Option<&CT_BorderEdge>) -> BorderEdge {
    let Some(b) = edge else {
        return BorderEdge::default();
    };
    let name = b.val.to_str();
    if name.eq_ignore_ascii_case("none") || name.eq_ignore_ascii_case("nil") {
        return BorderEdge::default();
    }
    let sz = b.sz.unwrap_or(4);
    let style = if name.contains("double") {
        BorderLineStyle::Double
    } else if name.contains("dot") {
        BorderLineStyle::Dotted
    } else if name.contains("dash") {
        BorderLineStyle::Dashed
    } else if sz >= 18 {
        BorderLineStyle::Thick
    } else if sz >= 10 {
        BorderLineStyle::Medium
    } else {
        BorderLineStyle::Thin
    };
    let color = b
        .color
        .as_deref()
        .and_then(ColorRgb::from_hex)
        .unwrap_or(ColorRgb::from_u32_rgb(0x475569));
    BorderEdge {
        style,
        color: Some(color),
    }
}

/// 沿 `styles.xml` 表格样式继承链（`style_id -> basedOn -> ...`）合并默认边框与底纹，修复 `TableGrid` 等内置表样式边框丢失。
fn resolve_table_style_borders_and_shading(
    doc: &RdocxDoc,
    style_id: Option<&str>,
) -> ([BorderEdge; 6], Option<ColorRgb>) {
    let mut borders = [BorderEdge::default(); 6];
    let mut shading: Option<ColorRgb> = None;
    let Some(mut cur_id) = style_id.map(str::to_string) else {
        return (borders, shading);
    };
    // 收集从基样式到子样式的顺序，子样式覆盖基样式
    let mut chain = Vec::new();
    for _ in 0..8 {
        let Some(st) = doc.style(&cur_id) else {
            break;
        };
        let next = st.based_on().map(str::to_string);
        chain.push(cur_id);
        match next {
            Some(parent) if !chain.contains(&parent) => cur_id = parent,
            _ => break,
        }
    }
    for id in chain.into_iter().rev() {
        let Some(st) = doc.style(&id) else {
            continue;
        };
        if let Some(tbl_pr) = st.table_properties() {
            if let Some(ref tb) = tbl_pr.borders {
                let edges = [
                    tb.top.as_ref(),
                    tb.bottom.as_ref(),
                    tb.left.as_ref(),
                    tb.right.as_ref(),
                    tb.inside_h.as_ref(),
                    tb.inside_v.as_ref(),
                ];
                for (slot, edge_opt) in edges.into_iter().enumerate() {
                    if let Some(e) = edge_opt {
                        borders[slot] = parse_ct_border_edge(Some(e));
                    }
                }
            }
            if let Some(col) = tbl_pr
                .shading
                .as_ref()
                .and_then(|s| s.fill.as_deref())
                .and_then(ColorRgb::from_hex)
                .filter(|c| *c != ColorRgb::WHITE)
            {
                shading = Some(col);
            }
        }
    }
    // 兜底：若显式引用标准 `TableGrid` 且样式库未内联定义（极简生成文档），补齐标准细黑网格线
    if style_id.is_some_and(|s| s.eq_ignore_ascii_case("TableGrid"))
        && borders.iter().all(|b| b.style == BorderLineStyle::None)
    {
        let grid_edge = BorderEdge {
            style: BorderLineStyle::Thin,
            color: Some(ColorRgb::from_u32_rgb(0x334155)),
        };
        borders = [grid_edge; 6];
    }
    (borders, shading)
}

/// 将 OOXML `<m:oMath>` / `<m:oMathPara>` 格式化为清晰可读的 Unicode 数学表达文本（如 `√(-5)`、`x^2`、`a/b`）。
fn format_office_math(omath: &OfficeMath) -> String {
    match omath {
        OfficeMath::Inline(eq) => format_math_exprs(&eq.expressions),
        OfficeMath::Display(para) => para
            .equations
            .iter()
            .map(|eq| format_math_exprs(&eq.expressions))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("  "),
    }
}

fn format_math_arg(arg: &MathArgument) -> String {
    format_math_exprs(&arg.expressions)
}

fn format_math_exprs(exprs: &[MathExpression]) -> String {
    let mut out = String::new();
    for expr in exprs {
        match expr {
            MathExpression::Run(r) => out.push_str(&r.text),
            MathExpression::Fraction(f) => {
                out.push_str(&format_math_arg(&f.numerator));
                out.push('/');
                out.push_str(&format_math_arg(&f.denominator));
            }
            MathExpression::Superscript(s) => {
                out.push_str(&format_math_arg(&s.base));
                let sc = format_math_arg(&s.script);
                if !sc.is_empty() {
                    out.push('^');
                    out.push_str(&sc);
                }
            }
            MathExpression::Subscript(s) => {
                out.push_str(&format_math_arg(&s.base));
                let sc = format_math_arg(&s.script);
                if !sc.is_empty() {
                    out.push('_');
                    out.push_str(&sc);
                }
            }
            MathExpression::SubSuperscript(s) => {
                out.push_str(&format_math_arg(&s.base));
                let sub = format_math_arg(&s.subscript);
                let sup = format_math_arg(&s.superscript);
                if !sub.is_empty() {
                    out.push('_');
                    out.push_str(&sub);
                }
                if !sup.is_empty() {
                    out.push('^');
                    out.push_str(&sup);
                }
            }
            MathExpression::PreSubSuperscript(s) => {
                out.push_str(&format_math_arg(&s.base));
            }
            MathExpression::Radical(r) => {
                let deg = format_math_arg(&r.degree);
                if !r.hide_degree && !deg.is_empty() {
                    out.push_str(&deg);
                }
                out.push('√');
                out.push_str(&format_math_arg(&r.base));
            }
            MathExpression::Delimiter(d) => {
                let beg = if d.begin_character.is_empty() {
                    "("
                } else {
                    d.begin_character.as_str()
                };
                let end = if d.end_character.is_empty() {
                    ")"
                } else {
                    d.end_character.as_str()
                };
                let sep = if d.separator_character.is_empty() {
                    ", "
                } else {
                    d.separator_character.as_str()
                };
                out.push_str(beg);
                let parts: Vec<String> = d.arguments.iter().map(format_math_arg).collect();
                out.push_str(&parts.join(sep));
                out.push_str(end);
            }
            MathExpression::Nary(n) => {
                out.push_str(if n.character.is_empty() {
                    "∑"
                } else {
                    n.character.as_str()
                });
                let sub = format_math_arg(&n.subscript);
                let sup = format_math_arg(&n.superscript);
                if !n.hide_subscript && !sub.is_empty() {
                    out.push('_');
                    out.push_str(&sub);
                }
                if !n.hide_superscript && !sup.is_empty() {
                    out.push('^');
                    out.push_str(&sup);
                }
                out.push_str(&format_math_arg(&n.base));
            }
            MathExpression::Function(f) => {
                out.push_str(&format_math_arg(&f.name));
                out.push_str(&format_math_arg(&f.base));
            }
            MathExpression::LowerLimit(l) | MathExpression::UpperLimit(l) => {
                out.push_str(&format_math_arg(&l.base));
                let lim = format_math_arg(&l.limit);
                if !lim.is_empty() {
                    out.push('_');
                    out.push_str(&lim);
                }
            }
            MathExpression::Accent(a) => out.push_str(&format_math_arg(&a.base)),
            MathExpression::Bar(b) => out.push_str(&format_math_arg(&b.base)),
            MathExpression::Box(b) => out.push_str(&format_math_arg(&b.base)),
            MathExpression::BorderBox(b) => out.push_str(&format_math_arg(&b.base)),
            MathExpression::GroupCharacter(g) => out.push_str(&format_math_arg(&g.base)),
            MathExpression::Phantom(p) => out.push_str(&format_math_arg(&p.base)),
            MathExpression::Matrix(m) => {
                let rows: Vec<String> = m
                    .rows
                    .iter()
                    .map(|row| {
                        row.cells
                            .iter()
                            .map(format_math_arg)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .collect();
                out.push_str(&rows.join("; "));
            }
            MathExpression::EquationArray(ea) => {
                let eqs: Vec<String> = ea.equations.iter().map(format_math_arg).collect();
                out.push_str(&eqs.join("; "));
            }
        }
    }
    out
}

/// 按源码顺序提取段落纯文本并内联展开 `<m:oMath>` 数学公式（无公式时直接走零开销 `p.text()`）。
fn extract_paragraph_text_with_math(p: &ParagraphRef<'_>) -> String {
    let mut has_math = false;
    for item in p.items() {
        if matches!(item, ParagraphItemRef::Equation(_)) {
            has_math = true;
            break;
        }
    }
    if !has_math {
        return p.text();
    }
    let mut out = String::new();
    for item in p.items() {
        match item {
            ParagraphItemRef::Run(r) => out.push_str(&r.text()),
            ParagraphItemRef::Hyperlink(h) => out.push_str(&h.text()),
            ParagraphItemRef::Equation(omath) => out.push_str(&format_office_math(omath)),
            _ => {}
        }
    }
    out
}

/// 将按段落采集的 VML 图片 / OOXML 图表 SVG / chartEx 回退图合并至段落图片列表（按 `rel_id` 去重）。
fn append_aux_para_images(dst: &mut Vec<DocImageView>, extras: Option<&Vec<DocImageView>>) {
    let Some(extras) = extras else {
        return;
    };
    for ex in extras {
        if !dst.iter().any(|existing| existing.rel_id == ex.rel_id) {
            dst.push(ex.clone());
        }
    }
}

/// 递归提取 `<w:sdt><w:sdtContent>` 内的只读富文本段落（用于自动目录 TOC 等结构化内容控件）。
fn collect_sdt_paragraphs(
    doc: &RdocxDoc,
    sdt: &CT_Sdt,
    grid_pitch_pt: Option<f32>,
    style_cache: &mut StyleResolveCache,
    img_cache: &mut ImageBytesCache,
    out: &mut Vec<ParagraphView>,
) {
    for item in &sdt.content {
        match item {
            SdtContent::Paragraph(ct_p) => {
                let pv = build_ct_paragraph_view(
                    doc,
                    out.len(),
                    ct_p,
                    grid_pitch_pt,
                    style_cache,
                    img_cache,
                    true,
                );
                if !pv.text.trim().is_empty() || !pv.images.is_empty() || pv.page_break_after {
                    out.push(pv);
                }
            }
            SdtContent::ContentControl(nested) => {
                collect_sdt_paragraphs(doc, nested, grid_pitch_pt, style_cache, img_cache, out);
            }
            _ => {}
        }
    }
}

/// 从 `rdocx::Document` + `rdocx::ParagraphRef` 按完整 OOXML 继承链（`docDefaults` -> `styles.xml` -> `pPr`/`rPr`）提取 [`ParagraphView`] 快照。
#[allow(clippy::too_many_arguments)]
fn build_paragraph_view(
    doc: &RdocxDoc,
    index: usize,
    body_slot: usize,
    p: &ParagraphRef<'_>,
    raw_ct_p: Option<&CT_P>,
    grid_pitch_pt: Option<f32>,
    style_cache: &mut StyleResolveCache,
    img_cache: &mut ImageBytesCache,
    num_tracker: Option<&mut NumberingTracker>,
) -> ParagraphView {
    let eff_ppr = doc.effective_paragraph_properties(p);
    let style = ParagraphStyleKind::from_oxml_style_id(p.style_id());
    let alignment = match eff_ppr.jc.map(|jc| jc.to_str()) {
        Some("center") => TextAlignKind::Center,
        Some("right") | Some("end") => TextAlignKind::Right,
        Some("both") | Some("distribute") => TextAlignKind::Justify,
        _ => TextAlignKind::Left,
    };

    let mark = p.mark();
    let default_size = match style {
        ParagraphStyleKind::Heading1 => 180,
        ParagraphStyleKind::Heading2 => 140,
        ParagraphStyleKind::Heading3 => 120,
        ParagraphStyleKind::Normal => 105,
    };
    let default_bold = !matches!(style, ParagraphStyleKind::Normal);
    let snap_to_grid = eff_ppr.snap_to_grid.unwrap_or(true);

    // 按 ECMA-376 优先级叠层解析默认字体：内置兜底 -> styles.xml/docDefaults（走缓存）-> 段落 mark 直接属性
    let style_rpr = style_cache.resolve_para_rpr(doc, p.style_id());
    let hardcoded_fallback = DocFontSettings {
        east_asia_font: "SimSun".to_string(),
        ascii_font: "Calibri".to_string(),
        bold: default_bold,
        italic: false,
        font_size_tenth_pt: default_size,
        text_color: None,
        underline_kind: DocUnderlineKind::None,
        highlight_color: DocHighlightColor::None,
        strikethrough: false,
        double_strikethrough: false,
        superscript: false,
        subscript: false,
        small_caps: false,
        all_caps: false,
        hidden: false,
        width_scale_pct: 100,
        char_spacing_pt: 0.0,
        char_position_pt: 0.0,
        kerning_enabled: false,
        kerning_min_pt: 1.0,
        snap_to_grid,
    };
    let mut para_default_font = extract_effective_rpr_font(style_rpr, &hardcoded_fallback);
    if let Some(f) = mark.font_name() {
        para_default_font.east_asia_font = f.to_string();
        para_default_font.ascii_font = f.to_string();
    }
    if let Some(pt) = mark.size() {
        para_default_font.font_size_tenth_pt = (pt * 10.0).round() as u16;
    }
    if let Some(b) = mark.bold_value() {
        para_default_font.bold = b;
    }
    if let Some(i) = mark.italic_value() {
        para_default_font.italic = i;
    }
    if let Some(c) = mark.color().and_then(ColorRgb::from_hex) {
        para_default_font.text_color = Some(c);
    }
    if let Some(u) = mark.underline_value() {
        para_default_font.underline_kind = if u {
            DocUnderlineKind::Single
        } else {
            DocUnderlineKind::None
        };
    }
    if let Some(s) = mark.strike_value() {
        para_default_font.strikethrough = s;
    }

    // 按完整 OOXML 继承链逐 Run 提取富文本样式、内嵌/锚定图片以及行内硬分页符 `<w:br w:type="page"/>`
    let para_text = extract_paragraph_text_with_math(p);
    let mut note_ref_markers = Vec::new();
    if let Some(ct_p) = raw_ct_p {
        let mut fn_seq = 0u32;
        let mut en_seq = 0u32;
        for ct_r in &ct_p.runs {
            for c in &ct_r.content {
                match c {
                    OxmlRunContent::FootnoteRef { id, custom_mark } if *id > 0 => {
                        fn_seq += 1;
                        let m = custom_mark
                            .clone()
                            .unwrap_or_else(|| fn_seq.to_string());
                        note_ref_markers.push(m);
                    }
                    OxmlRunContent::EndnoteRef { id, custom_mark } if *id > 0 => {
                        en_seq += 1;
                        let m = custom_mark
                            .clone()
                            .unwrap_or_else(|| to_roman(en_seq).to_ascii_lowercase());
                        note_ref_markers.push(m);
                    }
                    _ => {}
                }
            }
        }
    }
    let mut raw_runs = Vec::new();
    let mut assembled = String::with_capacity(para_text.len());
    let mut cursor_b = 0usize;
    let mut images = Vec::new();
    let mut inline_break_before = false;
    let mut inline_break_after = false;

    for (run_idx, r) in p.runs().enumerate() {
        let mut run_has_text = false;
        for item in r.items() {
            match item {
                RunItemRef::Text(t) if !t.is_empty() => {
                    run_has_text = true;
                }
                RunItemRef::Break(BreakKind::Page) => {
                    if assembled.is_empty() && !run_has_text && !para_text.is_empty() {
                        inline_break_before = true;
                    } else {
                        inline_break_after = true;
                    }
                }
                RunItemRef::Drawing(d) => {
                    // 全页/页面绝对定位的锚定背景图已提升至 `floating_boxes` 按真实页面坐标渲染，此处仅保留流式内嵌/段落级图片
                    let promoted_to_floating = d.is_anchor()
                        && d.width().is_some_and(|w| (w.to_inches() as f32) * 96.0 > 700.0)
                        && d.height().is_some_and(|h| (h.to_inches() as f32) * 96.0 > 600.0);
                    if !promoted_to_floating
                        && let Some(rel_id) = d.relationship_id()
                        && let Some((img_id, fmt, bytes)) = img_cache.load(doc, rel_id)
                        && fmt != DocImageFormat::Unknown
                    {
                        let w_px = d
                            .width()
                            .map(|l| (l.to_inches() as f32) * 96.0)
                            .filter(|&v| v >= 4.0)
                            .unwrap_or(320.0);
                        let h_px = d
                            .height()
                            .map(|l| (l.to_inches() as f32) * 96.0)
                            .filter(|&v| v >= 4.0)
                            .unwrap_or(200.0);
                        let alt_text = d
                            .description()
                            .or_else(|| d.name())
                            .unwrap_or("")
                            .to_string();
                        images.push(DocImageView {
                            id: img_id,
                            rel_id: rel_id.to_string(),
                            run_index: run_idx,
                            width_px: w_px,
                            height_px: h_px,
                            alt_text,
                            bytes,
                            format: fmt,
                        });
                    }
                }
                _ => {}
            }
        }
        let rt = r.text();
        if rt.is_empty() {
            continue;
        }
        let eff_rpr = doc.effective_run_properties(p, &r);
        let rf = extract_effective_rpr_font(&eff_rpr, &para_default_font);
        let next_b = cursor_b + rt.len();
        assembled.push_str(&rt);
        raw_runs.push(TextRunView {
            byte_start: cursor_b,
            byte_end: next_b,
            text: rt,
            font: rf,
        });
        cursor_b = next_b;
    }

    // 提取自动多级编号 / 项目符号（同时支持直接 `<w:numPr>` 与经由样式继承的标题编号）
    let (list_marker, list_marker_is_bullet, list_left_pt, list_hang_pt) =
        if let Some(tracker) = num_tracker
            && let Some(num_id) = eff_ppr.num_id
            && num_id > 0
            && (!para_text.trim().is_empty() || !images.is_empty())
        {
            let ilvl = eff_ppr.num_ilvl.unwrap_or(0);
            match tracker.next_marker(doc, num_id, ilvl) {
                Some((m, is_b, lpt, hpt)) => (Some(m), is_b, lpt, hpt),
                None => (None, false, None, None),
            }
        } else {
            (None, false, None, None)
        };

    // 提取段落四周边框与底纹填充（优先取有效样式继承链 `eff_ppr`）
    let border_left = eff_ppr
        .borders
        .as_deref()
        .and_then(|b| b.left.as_ref())
        .and_then(|e| parse_p_border_parts(e.val.to_str(), e.sz, e.color.as_deref()))
        .or_else(|| {
            p.border(ParagraphBorderEdge::Left)
                .and_then(|b| parse_p_border_parts(b.style(), b.size_eighths_pt(), b.color()))
        });
    let border_right = eff_ppr
        .borders
        .as_deref()
        .and_then(|b| b.right.as_ref())
        .and_then(|e| parse_p_border_parts(e.val.to_str(), e.sz, e.color.as_deref()));
    let border_top = eff_ppr
        .borders
        .as_deref()
        .and_then(|b| b.top.as_ref())
        .and_then(|e| parse_p_border_parts(e.val.to_str(), e.sz, e.color.as_deref()));
    let border_bottom = eff_ppr
        .borders
        .as_deref()
        .and_then(|b| b.bottom.as_ref())
        .and_then(|e| parse_p_border_parts(e.val.to_str(), e.sz, e.color.as_deref()));
    let shading_fill = eff_ppr
        .shading
        .as_deref()
        .and_then(|s| s.fill.as_deref())
        .and_then(ColorRgb::from_hex)
        .filter(|c| *c != ColorRgb::WHITE);

    let hyperlink_ranges: Vec<(usize, usize)> = p
        .hyperlink_spans()
        .into_iter()
        .filter(|(s, e, _)| s < e && *e <= para_text.len())
        .map(|(s, e, _)| (s, e))
        .collect();

    let lead_font = raw_runs
        .first()
        .map(|r| r.font.clone())
        .unwrap_or_else(|| para_default_font.clone());

    let font_family = lead_font.east_asia_font.clone();
    let ascii_font_family = lead_font.ascii_font.clone();
    let font_size_tenth_pt = lead_font.font_size_tenth_pt;
    let bold = lead_font.bold;
    let italic = lead_font.italic;
    let underline_kind = lead_font.underline_kind;
    let underline = underline_kind != DocUnderlineKind::None;
    let text_color = lead_font.text_color;
    let highlight_color = lead_font.highlight_color;
    let strikethrough = lead_font.strikethrough;
    let double_strikethrough = lead_font.double_strikethrough;
    let superscript = lead_font.superscript;
    let subscript = lead_font.subscript;
    let small_caps = lead_font.small_caps;
    let all_caps = lead_font.all_caps;
    let hidden = lead_font.hidden;
    let char_scale_pct = lead_font.width_scale_pct;
    let char_spacing_pt = lead_font.char_spacing_pt;
    let char_position_pt = lead_font.char_position_pt;
    let char_kerning_pt = lead_font.kerning_enabled.then_some(lead_font.kerning_min_pt);

    let eff_font_pt = (font_size_tenth_pt as f32 / 10.0).clamp(5.0, 72.0);
    let pitch_for_lines = grid_pitch_pt.unwrap_or(eff_font_pt * 1.24);

    // 行距：严格区分 auto 倍距、exact 固定值与 atLeast 最小值（均走 styles.xml 继承链）
    let (line_spacing_exact_pt, line_spacing_at_least, line_spacing_multiple) =
        if let Some(tw) = eff_ppr.line_spacing {
            match eff_ppr.line_rule.as_deref() {
                Some("exact") => (Some(tw.0 as f32 / 20.0), false, 1.0),
                Some("atLeast") => (Some(tw.0 as f32 / 20.0), true, 1.0),
                _ => (None, false, (tw.0 as f32 / 240.0).clamp(0.5, 6.0)),
            }
        } else {
            (None, false, 1.0)
        };

    // 缩进与段间距：按 ECMA-376 优先使用字符/行网格单位（firstLineChars / hangingChars / beforeLines / afterLines）按当前实际字号换算，
    // 若段落未显式设置左缩进且属于列表项，继承列表级别缩进
    let grid_u = eff_ppr.grid_units.as_deref();
    let indent_left_pt = if let Some(ch) = grid_u.and_then(|g| g.left_chars)
        && ch > 0
        && eff_ppr.ind_left != Some(rdocx::Twips(0))
    {
        (ch as f32 / 100.0) * eff_font_pt
    } else {
        eff_ppr
            .ind_left
            .or(eff_ppr.ind_start)
            .map(|tw| (tw.0 as f32 / 20.0).max(0.0))
            .or_else(|| list_left_pt.map(|l| (l - list_hang_pt.unwrap_or(0.0)).max(0.0)))
            .unwrap_or(0.0)
    };
    let indent_right_pt = if let Some(ch) = grid_u.and_then(|g| g.right_chars)
        && ch > 0
        && eff_ppr.ind_right != Some(rdocx::Twips(0))
    {
        (ch as f32 / 100.0) * eff_font_pt
    } else {
        eff_ppr
            .ind_right
            .or(eff_ppr.ind_end)
            .map(|tw| (tw.0 as f32 / 20.0).max(0.0))
            .unwrap_or(0.0)
    };
    let first_line_indent_pt = if eff_ppr.ind_first_line == Some(rdocx::Twips(0)) {
        0.0
    } else if let Some(ch) = grid_u.and_then(|g| g.first_line_chars)
        && ch > 0
    {
        (ch as f32 / 100.0) * eff_font_pt
    } else {
        eff_ppr
            .ind_first_line
            .map(|tw| (tw.0 as f32 / 20.0).max(0.0))
            .unwrap_or(0.0)
    };
    let hanging_indent_pt = if eff_ppr.ind_hanging == Some(rdocx::Twips(0)) {
        0.0
    } else if let Some(ch) = grid_u.and_then(|g| g.hanging_chars)
        && ch > 0
    {
        (ch as f32 / 100.0) * eff_font_pt
    } else {
        eff_ppr
            .ind_hanging
            .map(|tw| (tw.0 as f32 / 20.0).max(0.0))
            .unwrap_or(0.0)
    };

    let adjust_right_indent = eff_ppr.adjust_right_ind.unwrap_or(true);
    let space_before_pt = if let Some(lines) = grid_u.and_then(|g| g.before_lines)
        && lines > 0
        && eff_ppr.space_before != Some(rdocx::Twips(0))
    {
        (lines as f32 / 100.0) * pitch_for_lines
    } else {
        eff_ppr
            .space_before
            .map(|tw| (tw.0 as f32 / 20.0).max(0.0))
            .unwrap_or(0.0)
    };
    let space_after_pt = if let Some(lines) = grid_u.and_then(|g| g.after_lines)
        && lines > 0
        && eff_ppr.space_after != Some(rdocx::Twips(0))
    {
        (lines as f32 / 100.0) * pitch_for_lines
    } else {
        eff_ppr
            .space_after
            .map(|tw| (tw.0 as f32 / 20.0).max(0.0))
            .unwrap_or(0.0)
    };

    let widow_control = eff_ppr.widow_control.unwrap_or(false);
    let keep_with_next = eff_ppr.keep_next.unwrap_or(false);
    let keep_together = eff_ppr.keep_lines.unwrap_or(false);
    let section_page_break = eff_ppr
        .sect_pr
        .as_ref()
        .or_else(|| raw_ct_p.and_then(|cp| cp.properties.as_ref()).and_then(|p| p.sect_pr.as_ref()))
        .is_some_and(|sp| {
            !matches!(
                sp.section_type.map(|st| st.to_str()),
                Some("continuous")
            )
        });
    let page_break_before = eff_ppr.page_break_before.unwrap_or(false) || inline_break_before;
    let page_break_after = inline_break_after || section_page_break;
    let kinsoku = eff_ppr.kinsoku.unwrap_or(true);
    let allow_latin_mid_word_wrap = !eff_ppr.word_wrap.unwrap_or(true);
    let overflow_punct = eff_ppr.overflow_punct.unwrap_or(true);
    let top_line_punct = eff_ppr.top_line_punct.unwrap_or(false);
    let auto_space_de = eff_ppr.auto_space_de.unwrap_or(true);
    let auto_space_dn = eff_ppr.auto_space_dn.unwrap_or(true);
    let outline_level = eff_ppr.outline_lvl.map(|lvl| lvl as u8);
    let right_to_left = eff_ppr.bidi.unwrap_or(false);

    let runs = if !raw_runs.is_empty() && assembled == para_text {
        raw_runs
    } else if !para_text.is_empty() {
        vec![TextRunView {
            byte_start: 0,
            byte_end: para_text.len(),
            text: para_text.clone(),
            font: lead_font,
        }]
    } else {
        Vec::new()
    };

    ParagraphView {
        index,
        body_slot,
        text: para_text,
        runs,
        style,
        outline_level,
        alignment,
        right_to_left,
        font_family,
        ascii_font_family,
        font_size_tenth_pt,
        bold,
        italic,
        underline,
        underline_kind,
        text_color,
        highlight_color,
        strikethrough,
        double_strikethrough,
        superscript,
        subscript,
        small_caps,
        all_caps,
        hidden,
        char_scale_pct,
        char_spacing_pt,
        char_position_pt,
        char_kerning_pt,
        line_spacing_multiple,
        line_spacing_exact_pt,
        line_spacing_at_least,
        indent_left_pt,
        indent_right_pt,
        first_line_indent_pt,
        hanging_indent_pt,
        adjust_right_indent,
        space_before_pt,
        space_after_pt,
        snap_to_grid,
        widow_control,
        keep_with_next,
        keep_together,
        page_break_before,
        page_break_after,
        list_marker,
        list_marker_is_bullet,
        images,
        border_left,
        border_right,
        border_top,
        border_bottom,
        shading_fill,
        hyperlink_ranges,
        note_ref_markers,
        kinsoku,
        allow_latin_mid_word_wrap,
        overflow_punct,
        top_line_punct,
        auto_space_de,
        auto_space_dn,
    }
}

/// 从 `rdocx::TableRef` 提取包含列宽、单元格合并（`gridSpan`/`vMerge`）、真实底纹、边框、字号对齐与内嵌图片的 [`TableView`] 快照。
fn build_table_view(
    doc: &RdocxDoc,
    table_index: usize,
    body_slot: usize,
    t: &TableRef<'_>,
    img_cache: &mut ImageBytesCache,
) -> TableView {
    let col_widths_pt: Vec<f32> = t
        .grid_widths()
        .into_iter()
        .map(|l| (l.to_inches() as f32) * 72.0)
        .filter(|&pt| pt > 1.0)
        .collect();

    let ([st_top, st_bottom, st_left, st_right, st_in_h, st_in_v], st_shading) =
        resolve_table_style_borders_and_shading(doc, t.style_id());
    let resolve_tbl_edge = |edge: TableBorderEdge, fallback: BorderEdge| {
        if let Some(b) = t.border(edge) {
            parse_table_border_ref(Some(b))
        } else {
            fallback
        }
    };
    let tbl_top = resolve_tbl_edge(TableBorderEdge::Top, st_top);
    let tbl_bottom = resolve_tbl_edge(TableBorderEdge::Bottom, st_bottom);
    let tbl_left = resolve_tbl_edge(TableBorderEdge::Left, st_left);
    let tbl_right = resolve_tbl_edge(TableBorderEdge::Right, st_right);
    let tbl_inside_h = resolve_tbl_edge(TableBorderEdge::InsideHorizontal, st_in_h);
    let tbl_inside_v = resolve_tbl_edge(TableBorderEdge::InsideVertical, st_in_v);
    let tbl_shading = t
        .shading_fill()
        .and_then(ColorRgb::from_hex)
        .filter(|c| *c != ColorRgb::WHITE)
        .or(st_shading);

    let mut has_explicit_borders = tbl_top.style != BorderLineStyle::None
        || tbl_bottom.style != BorderLineStyle::None
        || tbl_left.style != BorderLineStyle::None
        || tbl_right.style != BorderLineStyle::None
        || tbl_inside_h.style != BorderLineStyle::None
        || tbl_inside_v.style != BorderLineStyle::None;

    let row_count = t.row_count();
    let mut rows = Vec::with_capacity(row_count);
    let mut cell_styles = Vec::with_capacity(row_count);

    for r in 0..row_count {
        let mut cols = Vec::new();
        let mut styles_row = Vec::new();
        if let Some(row_ref) = t.row(r) {
            let cell_count = row_ref.cell_count();
            for c in 0..cell_count {
                if let Some(cell) = row_ref.cell(c) {
                    let text = cell.text();
                    let grid_span = cell.grid_span().unwrap_or(1).max(1);
                    let v_merge_continue = matches!(cell.v_merge(), Some(VMerge::Continue));
                    let width_pt = cell
                        .width()
                        .map(|l| (l.to_inches() as f32) * 72.0)
                        .filter(|&w| w > 1.0);
                    let shading_fill = cell
                        .shading_fill()
                        .and_then(ColorRgb::from_hex)
                        .filter(|col| *col != ColorRgb::WHITE)
                        .or(tbl_shading);

                    let pick_edge = |cell_edge: CellBorderEdge, tbl_fallback: BorderEdge| {
                        let ce = parse_table_border_ref(cell.border(cell_edge));
                        if ce.style != BorderLineStyle::None {
                            ce
                        } else if cell.border(cell_edge).is_some() {
                            // 单元格显式声明 none 边框
                            BorderEdge::default()
                        } else {
                            tbl_fallback
                        }
                    };
                    let borders = Borders {
                        top: pick_edge(
                            CellBorderEdge::Top,
                            if r == 0 { tbl_top } else { tbl_inside_h },
                        ),
                        bottom: pick_edge(
                            CellBorderEdge::Bottom,
                            if r + 1 == row_count {
                                tbl_bottom
                            } else {
                                tbl_inside_h
                            },
                        ),
                        left: pick_edge(
                            CellBorderEdge::Left,
                            if c == 0 { tbl_left } else { tbl_inside_v },
                        ),
                        right: pick_edge(
                            CellBorderEdge::Right,
                            if c + 1 == cell_count {
                                tbl_right
                            } else {
                                tbl_inside_v
                            },
                        ),
                    };
                    if !borders.is_empty() {
                        has_explicit_borders = true;
                    }

                    // 提取单元格首段对齐/字号/粗细/颜色以及单元格内嵌图片（如表格校徽/照片）
                    let mut alignment = TextAlignKind::Left;
                    let mut bold = false;
                    let mut font_size_pt = 10.0f32;
                    let mut text_color = None;
                    let mut cell_images = Vec::new();
                    let mut first_para_seen = false;
                    for cp in cell.paragraphs() {
                        if !first_para_seen {
                            first_para_seen = true;
                            if let Some(al) = cp.alignment() {
                                alignment = match al {
                                    RdocxAlign::Center => TextAlignKind::Center,
                                    RdocxAlign::Right => TextAlignKind::Right,
                                    RdocxAlign::Justify => TextAlignKind::Justify,
                                    _ => TextAlignKind::Left,
                                };
                            }
                            if let Some(first_run) = cp.runs().find(|rr| !rr.text().trim().is_empty()) {
                                let rpr = doc.effective_run_properties(&cp, &first_run);
                                bold = rpr.bold.unwrap_or(false);
                                if let Some(sz) = rpr.sz.filter(|s| s.0 > 0) {
                                    font_size_pt = (sz.0 as f32 / 2.0).clamp(6.0, 36.0);
                                }
                                text_color = rpr.color.as_deref().and_then(ColorRgb::from_hex);
                            }
                        }
                        for rr in cp.runs() {
                            for it in rr.items() {
                                if let RunItemRef::Drawing(d) = it
                                    && let Some(rel_id) = d.relationship_id()
                                    && let Some((img_id, fmt, bytes)) = img_cache.load(doc, rel_id)
                                    && fmt != DocImageFormat::Unknown
                                {
                                    let w_px = d
                                        .width()
                                        .map(|l| (l.to_inches() as f32) * 96.0)
                                        .filter(|&v| v >= 4.0)
                                        .unwrap_or(96.0);
                                    let h_px = d
                                        .height()
                                        .map(|l| (l.to_inches() as f32) * 96.0)
                                        .filter(|&v| v >= 4.0)
                                        .unwrap_or(96.0);
                                    cell_images.push(DocImageView {
                                        id: img_id,
                                        rel_id: rel_id.to_string(),
                                        run_index: 0,
                                        width_px: w_px,
                                        height_px: h_px,
                                        alt_text: d.description().unwrap_or("").to_string(),
                                        bytes,
                                        format: fmt,
                                    });
                                }
                            }
                        }
                    }

                    cols.push(text);
                    styles_row.push(TableCellView {
                        grid_span,
                        v_merge_continue,
                        width_pt,
                        shading_fill,
                        borders,
                        alignment,
                        bold,
                        font_size_pt,
                        text_color,
                        images: cell_images,
                    });
                } else {
                    cols.push(String::new());
                    styles_row.push(TableCellView::default());
                }
            }
        }
        rows.push(cols);
        cell_styles.push(styles_row);
    }

    TableView {
        table_index,
        body_slot,
        rows,
        col_widths_pt,
        cell_styles,
        has_explicit_borders,
    }
}

/// 96 DPI 下每逻辑像素对应的 EMU 数量（`914,400 EMU / 96 px = 9,525 EMU/px`）。
const EMU_PER_PX: f64 = 9_525.0;

/// 从主题色板解析 DrawingML `a:schemeClr` / `srgbClr` 颜色为 [`ColorRgb`]。
fn resolve_theme_scheme_color(
    scheme_name: &str,
    theme: Option<&CT_OfficeStyleSheet>,
) -> Option<ColorRgb> {
    let cs = &theme?.theme_elements.color_scheme;
    let choice = match scheme_name {
        "dk1" | "tx1" => &cs.dark1,
        "lt1" | "bg1" => &cs.light1,
        "dk2" | "tx2" => &cs.dark2,
        "lt2" | "bg2" => &cs.light2,
        "accent1" => &cs.accent1,
        "accent2" => &cs.accent2,
        "accent3" => &cs.accent3,
        "accent4" => &cs.accent4,
        "accent5" => &cs.accent5,
        "accent6" => &cs.accent6,
        "hlink" => &cs.hyperlink,
        "folHlink" => &cs.followed_hyperlink,
        _ => return None,
    };
    match choice {
        DrawColorChoice::Srgb { value, .. } => {
            let [r, g, b] = value.components();
            Some(ColorRgb::rgb(r, g, b))
        }
        DrawColorChoice::System {
            last_color: Some(c),
            ..
        } => {
            let [r, g, b] = c.components();
            Some(ColorRgb::rgb(r, g, b))
        }
        _ => None,
    }
}

/// 解析形状填充或边框颜色（同时支持直写 6 位 HEX 与主题方案色 `schemeClr`）。
fn resolve_shape_color(
    direct_hex: Option<&str>,
    spec: Option<&CT_ShapeColor>,
    theme: Option<&CT_OfficeStyleSheet>,
) -> Option<ColorRgb> {
    if let Some(col) = direct_hex.and_then(ColorRgb::from_hex) {
        return Some(col);
    }
    let spec = spec?;
    if let Some(col) = spec.srgb.as_deref().and_then(ColorRgb::from_hex) {
        return Some(col);
    }
    if let Some(scheme) = spec.scheme.as_deref() {
        return resolve_theme_scheme_color(scheme, theme);
    }
    None
}

/// 从单个 `wp:anchor` 构造页面级绝对定位 [`DocFloatingBox`]（支持全页背景图、装饰边框形状与 `<w:txbxContent>` 富文本文本框）。
fn build_floating_box_from_anchor(
    doc: &RdocxDoc,
    anchor: &CT_Anchor,
    setup: &PageSetup,
    theme: Option<&CT_OfficeStyleSheet>,
    collect_shapes: bool,
    style_cache: &mut StyleResolveCache,
    img_cache: &mut ImageBytesCache,
) -> Option<DocFloatingBox> {
    let is_shape = anchor.shape.is_some();
    let is_page_anchored_image = !anchor.embed_id.is_empty()
        && (anchor.behind_doc
            || (matches!(
                anchor.pos_h_relative_from,
                ST_RelativeFromH::Page | ST_RelativeFromH::LeftMargin
            ) && matches!(
                anchor.pos_v_relative_from,
                ST_RelativeFromV::Page | ST_RelativeFromV::TopMargin
            )));

    if (!is_shape || !collect_shapes) && !is_page_anchored_image {
        return None;
    }

    let width_px = (anchor.extent_cx.0 as f64 / EMU_PER_PX).max(2.0) as f32;
    let mut height_px = (anchor.extent_cy.0 as f64 / EMU_PER_PX).max(2.0) as f32;

    let (base_x, ref_w) = match anchor.pos_h_relative_from {
        ST_RelativeFromH::Page | ST_RelativeFromH::LeftMargin => (0.0, setup.width_px),
        ST_RelativeFromH::RightMargin => (
            setup.width_px - setup.margins.right_px,
            setup.margins.right_px.max(24.0),
        ),
        _ => (
            setup.margins.left_px,
            (setup.width_px - setup.margins.left_px - setup.margins.right_px).max(100.0),
        ),
    };
    let x_px = match anchor.pos_h_align {
        Some(AnchorAlignH::Left | AnchorAlignH::Inside) => base_x,
        Some(AnchorAlignH::Center) => base_x + (ref_w - width_px) * 0.5,
        Some(AnchorAlignH::Right | AnchorAlignH::Outside) => base_x + ref_w - width_px,
        None => base_x + (anchor.pos_h_offset.0 as f64 / EMU_PER_PX) as f32,
    };

    let (base_y, ref_h) = match anchor.pos_v_relative_from {
        ST_RelativeFromV::Page | ST_RelativeFromV::TopMargin => (0.0, setup.height_px),
        ST_RelativeFromV::BottomMargin => (
            setup.height_px - setup.margins.bottom_px,
            setup.margins.bottom_px.max(24.0),
        ),
        _ => (
            setup.margins.top_px,
            (setup.height_px - setup.margins.top_px - setup.margins.bottom_px).max(100.0),
        ),
    };
    let y_px = match anchor.pos_v_align {
        Some(AnchorAlignV::Top | AnchorAlignV::Inside) => base_y,
        Some(AnchorAlignV::Center) => base_y + (ref_h - height_px) * 0.5,
        Some(AnchorAlignV::Bottom | AnchorAlignV::Outside) => base_y + ref_h - height_px,
        None => base_y + (anchor.pos_v_offset.0 as f64 / EMU_PER_PX) as f32,
    };

    let mut fill_color = None;
    let mut stroke = None;
    let mut insets_px = (0.0, 0.0, 0.0, 0.0);
    let mut v_align = 0u8;
    let mut image = None;
    let mut paragraphs = Vec::new();

    if let Some(shape) = &anchor.shape {
        if !shape.explicit_no_fill {
            fill_color = resolve_shape_color(
                shape.solid_fill.as_deref(),
                shape.fill_color.as_ref(),
                theme,
            );
        }
        if !shape.explicit_no_stroke
            && let Some(sc) = resolve_shape_color(
                shape.stroke_color.as_deref(),
                shape.stroke_color_spec.as_ref(),
                theme,
            )
        {
            let sw = ((shape.stroke_width_emu.unwrap_or(9_525) as f64) / EMU_PER_PX)
                .clamp(0.75, 12.0) as f32;
            stroke = Some((sw, sc));
        }
        if let Some(ref bpr) = shape.body_pr {
            insets_px = (
                (bpr.l_ins_emu as f64 / EMU_PER_PX).max(0.0) as f32,
                (bpr.t_ins_emu as f64 / EMU_PER_PX).max(0.0) as f32,
                (bpr.r_ins_emu as f64 / EMU_PER_PX).max(0.0) as f32,
                (bpr.b_ins_emu as f64 / EMU_PER_PX).max(0.0) as f32,
            );
            v_align = match bpr.anchor.as_deref() {
                Some("ctr") => 1,
                Some("b") => 2,
                _ => 0,
            };
        } else {
            insets_px = (7.2, 3.6, 7.2, 3.6);
        }
        if let Some(ref fill_rel) = shape.image_fill_embed_id
            && let Some((img_id, fmt, bytes)) = img_cache.load(doc, fill_rel)
            && fmt != DocImageFormat::Unknown
        {
            image = Some(DocImageView {
                id: img_id,
                rel_id: fill_rel.clone(),
                run_index: 0,
                width_px,
                height_px,
                alt_text: anchor.name.clone().unwrap_or_default(),
                bytes,
                format: fmt,
            });
        }

        let ct_paras: Vec<&CT_P> = if !shape.text.is_empty() {
            shape.text.iter().collect()
        } else if let Some(ref tb) = shape.text_body {
            tb.content
                .iter()
                .filter_map(|item| match item.as_ref() {
                    OxmlBodyContent::Paragraph(p) => Some(p.as_ref()),
                    _ => None,
                })
                .collect()
        } else {
            Vec::new()
        };

        for (pi, ct_p) in ct_paras.into_iter().enumerate() {
            paragraphs.push(build_ct_paragraph_view(
                doc,
                pi,
                ct_p,
                setup.doc_grid_line_pitch_pt,
                style_cache,
                img_cache,
                false,
            ));
        }

        // 遵循 `<a:spAutoFit/>`：按文本框内实际段落行数自动收缩高度（避免如 05_small_text_box.docx 虚高 3 倍）
        if shape.body_pr.as_ref().is_some_and(|b| b.sp_auto_fit)
            && image.is_none()
            && !paragraphs.is_empty()
        {
            let inner_w = (width_px - insets_px.0 - insets_px.2).max(24.0);
            let mut est_content_h = insets_px.1 + insets_px.3 + 4.0;
            for p in &paragraphs {
                let font_px = (p.font_size_tenth_pt as f32 / 10.0 * (96.0 / 72.0)).clamp(10.0, 72.0);
                let chars_per_line = (inner_w / (font_px * 0.56)).max(1.0);
                let lines = (p.text.chars().count() as f32 / chars_per_line)
                    .ceil()
                    .max(1.0);
                let lh = font_px * 1.28 * p.line_spacing_multiple.max(1.0);
                est_content_h += lines * lh
                    + (p.space_before_pt + p.space_after_pt) * (96.0 / 72.0);
            }
            height_px = est_content_h.clamp(28.0, height_px.max(28.0));
        }
    }

    // `pic:pic` 锚定图片可能同时携带 `<pic:spPr>` 构造的 `CT_Shape` 与 `anchor.embed_id`，因此无论 `shape` 是否存在均补充提取图片载荷
    if image.is_none()
        && !anchor.embed_id.is_empty()
        && let Some((img_id, fmt, bytes)) = img_cache.load(doc, &anchor.embed_id)
        && fmt != DocImageFormat::Unknown
    {
        image = Some(DocImageView {
            id: img_id,
            rel_id: anchor.embed_id.clone(),
            run_index: 0,
            width_px,
            height_px,
            alt_text: anchor
                .description
                .clone()
                .or_else(|| anchor.name.clone())
                .unwrap_or_default(),
            bytes,
            format: fmt,
        });
    }

    // 若浮动锚点既无填充、无边框、无图片又无非空内容段落，忽略空占位锚点
    let has_content = fill_color.is_some()
        || stroke.is_some()
        || image.is_some()
        || paragraphs
            .iter()
            .any(|p| !p.text.trim().is_empty() || !p.images.is_empty());
    if !has_content {
        return None;
    }

    Some(DocFloatingBox {
        x_px,
        y_px,
        width_px,
        height_px,
        behind_doc: anchor.behind_doc,
        z_order: anchor.relative_height,
        fill_color,
        stroke,
        insets_px,
        v_align,
        image,
        paragraphs,
    })
}

/// 从 `CT_P`（如浮动文本框 `<w:txbxContent>` 或 `<w:sdt>` 内容控件内段落）走完整 `styles.xml` 样式继承链提取 [`ParagraphView`]。
fn build_ct_paragraph_view(
    doc: &RdocxDoc,
    index: usize,
    ct_p: &CT_P,
    grid_pitch_pt: Option<f32>,
    style_cache: &mut StyleResolveCache,
    img_cache: &mut ImageBytesCache,
    preserve_tab: bool,
) -> ParagraphView {
    let p_style_id = ct_p.properties.as_ref().and_then(|p| p.style_id.as_deref());
    let mut eff_ppr = doc.resolve_paragraph_properties(p_style_id);
    if let Some(ref direct) = ct_p.properties {
        eff_ppr.merge_from(direct);
    }

    let style = ParagraphStyleKind::from_oxml_style_id(p_style_id);
    let alignment = match eff_ppr.jc.map(|jc| jc.to_str()) {
        Some("center") => TextAlignKind::Center,
        Some("right") | Some("end") => TextAlignKind::Right,
        Some("both") | Some("distribute") => TextAlignKind::Justify,
        _ => TextAlignKind::Left,
    };

    let snap_to_grid = eff_ppr.snap_to_grid.unwrap_or(false);
    let style_rpr = style_cache.resolve_para_rpr(doc, p_style_id);
    let base_fallback = DocFontSettings {
        east_asia_font: "SimSun".to_string(),
        ascii_font: "Calibri".to_string(),
        font_size_tenth_pt: 105,
        snap_to_grid,
        ..DocFontSettings::default()
    };
    let mut para_default_font = extract_effective_rpr_font(style_rpr, &base_fallback);
    if let Some(ref p_rpr) = eff_ppr.rpr {
        let mut merged = style_rpr.clone();
        merged.merge_from(p_rpr);
        para_default_font = extract_effective_rpr_font(&merged, &para_default_font);
    }

    let mut full_text = String::new();
    let mut raw_runs = Vec::new();
    let mut images = Vec::new();
    let mut ct_page_break_after = eff_ppr
        .sect_pr
        .as_ref()
        .or_else(|| ct_p.properties.as_ref().and_then(|p| p.sect_pr.as_ref()))
        .is_some_and(|sp| {
            !matches!(
                sp.section_type.map(|st| st.to_str()),
                Some("continuous")
            )
        });

    for ct_r in &ct_p.runs {
        let mut run_txt = String::new();
        let mut field_segments: Vec<(String, Option<CT_RPr>)> = Vec::new();
        for item in &ct_r.content {
            match item {
                OxmlRunContent::Text(t) => run_txt.push_str(&t.text),
                OxmlRunContent::Tab => {
                    if preserve_tab {
                        run_txt.push('\t');
                    } else {
                        run_txt.push_str("    ");
                    }
                }
                OxmlRunContent::Break(bt) => {
                    if matches!(bt, OxmlBreakType::Page) {
                        ct_page_break_after = true;
                    } else {
                        run_txt.push('\n');
                    }
                }
                OxmlRunContent::Field(f) => {
                    let segs = f.cached_display_segments();
                    if !segs.is_empty() {
                        for (stxt, srpr) in segs {
                            if !stxt.is_empty() {
                                field_segments.push((stxt.to_string(), srpr.cloned()));
                            }
                        }
                    } else if !f.cached_result.is_empty() {
                        field_segments.push((f.cached_result.clone(), None));
                    }
                }
                OxmlRunContent::Drawing(d) => {
                    if let Some(im) = extract_drawing_image(doc, d, img_cache) {
                        images.push(im);
                    }
                }
                _ => {}
            }
        }
        for d in &ct_r.alt_drawings {
            if let Some(im) = extract_drawing_image(doc, d, img_cache) {
                images.push(im);
            }
        }
        let r_style_id = ct_r.properties.as_ref().and_then(|r| r.style_id.as_deref());
        let mut base_eff_rpr = doc.resolve_run_properties(p_style_id, r_style_id);
        if let Some(ref direct_r) = ct_r.properties {
            base_eff_rpr.merge_from(direct_r);
        }
        if !run_txt.is_empty() {
            let rf = extract_effective_rpr_font(&base_eff_rpr, &para_default_font);
            let byte_start = full_text.len();
            full_text.push_str(&run_txt);
            let byte_end = full_text.len();
            raw_runs.push(TextRunView {
                byte_start,
                byte_end,
                text: run_txt,
                font: rf,
            });
        }
        for (stxt, seg_rpr) in field_segments {
            let seg_style = seg_rpr.as_ref().and_then(|r| r.style_id.as_deref()).or(r_style_id);
            let mut eff_rpr = doc.resolve_run_properties(p_style_id, seg_style);
            if let Some(ref direct_r) = ct_r.properties {
                eff_rpr.merge_from(direct_r);
            }
            if let Some(ref sr) = seg_rpr {
                eff_rpr.merge_from(sr);
            }
            let rf = extract_effective_rpr_font(&eff_rpr, &para_default_font);
            let byte_start = full_text.len();
            full_text.push_str(&stxt);
            let byte_end = full_text.len();
            raw_runs.push(TextRunView {
                byte_start,
                byte_end,
                text: stxt,
                font: rf,
            });
        }
    }

    let border_left = eff_ppr
        .borders
        .as_deref()
        .and_then(|b| b.left.as_ref())
        .and_then(|e| parse_p_border_parts(e.val.to_str(), e.sz, e.color.as_deref()));
    let border_right = eff_ppr
        .borders
        .as_deref()
        .and_then(|b| b.right.as_ref())
        .and_then(|e| parse_p_border_parts(e.val.to_str(), e.sz, e.color.as_deref()));
    let border_top = eff_ppr
        .borders
        .as_deref()
        .and_then(|b| b.top.as_ref())
        .and_then(|e| parse_p_border_parts(e.val.to_str(), e.sz, e.color.as_deref()));
    let border_bottom = eff_ppr
        .borders
        .as_deref()
        .and_then(|b| b.bottom.as_ref())
        .and_then(|e| parse_p_border_parts(e.val.to_str(), e.sz, e.color.as_deref()));
    let shading_fill = eff_ppr
        .shading
        .as_deref()
        .and_then(|s| s.fill.as_deref())
        .and_then(ColorRgb::from_hex)
        .filter(|c| *c != ColorRgb::WHITE);

    let lead_font = raw_runs
        .first()
        .map(|r| r.font.clone())
        .unwrap_or_else(|| para_default_font.clone());

    let eff_font_pt = (lead_font.font_size_tenth_pt as f32 / 10.0).clamp(5.0, 96.0);
    let pitch_for_lines = grid_pitch_pt.unwrap_or(eff_font_pt * 1.24);
    let (line_spacing_exact_pt, line_spacing_at_least, line_spacing_multiple) =
        if let Some(tw) = eff_ppr.line_spacing {
            match eff_ppr.line_rule.as_deref() {
                Some("exact") => (Some(tw.0 as f32 / 20.0), false, 1.0),
                Some("atLeast") => (Some(tw.0 as f32 / 20.0), true, 1.0),
                _ => (None, false, (tw.0 as f32 / 240.0).clamp(0.5, 6.0)),
            }
        } else {
            (None, false, 1.0)
        };
    let space_before_pt = eff_ppr
        .space_before
        .map(|tw| (tw.0 as f32 / 20.0).max(0.0))
        .unwrap_or(0.0);
    let space_after_pt = eff_ppr
        .space_after
        .map(|tw| (tw.0 as f32 / 20.0).max(0.0))
        .unwrap_or(0.0);
    let _ = pitch_for_lines;

    ParagraphView {
        index,
        body_slot: index,
        text: full_text,
        runs: raw_runs,
        style,
        outline_level: eff_ppr.outline_lvl.map(|l| l as u8),
        alignment,
        right_to_left: eff_ppr.bidi.unwrap_or(false),
        font_family: lead_font.east_asia_font,
        ascii_font_family: lead_font.ascii_font,
        font_size_tenth_pt: lead_font.font_size_tenth_pt,
        bold: lead_font.bold,
        italic: lead_font.italic,
        underline: lead_font.underline_kind != DocUnderlineKind::None,
        underline_kind: lead_font.underline_kind,
        text_color: lead_font.text_color,
        highlight_color: lead_font.highlight_color,
        strikethrough: lead_font.strikethrough,
        double_strikethrough: lead_font.double_strikethrough,
        superscript: lead_font.superscript,
        subscript: lead_font.subscript,
        small_caps: lead_font.small_caps,
        all_caps: lead_font.all_caps,
        hidden: lead_font.hidden,
        char_scale_pct: lead_font.width_scale_pct,
        char_spacing_pt: lead_font.char_spacing_pt,
        char_position_pt: lead_font.char_position_pt,
        char_kerning_pt: lead_font.kerning_enabled.then_some(lead_font.kerning_min_pt),
        line_spacing_multiple,
        line_spacing_exact_pt,
        line_spacing_at_least,
        indent_left_pt: eff_ppr
            .ind_left
            .map(|tw| (tw.0 as f32 / 20.0).max(0.0))
            .unwrap_or(0.0),
        indent_right_pt: eff_ppr
            .ind_right
            .map(|tw| (tw.0 as f32 / 20.0).max(0.0))
            .unwrap_or(0.0),
        first_line_indent_pt: eff_ppr
            .ind_first_line
            .map(|tw| (tw.0 as f32 / 20.0).max(0.0))
            .unwrap_or(0.0),
        hanging_indent_pt: eff_ppr
            .ind_hanging
            .map(|tw| (tw.0 as f32 / 20.0).max(0.0))
            .unwrap_or(0.0),
        adjust_right_indent: true,
        space_before_pt,
        space_after_pt,
        snap_to_grid,
        widow_control: false,
        keep_with_next: false,
        keep_together: false,
        page_break_before: eff_ppr.page_break_before.unwrap_or(false),
        page_break_after: ct_page_break_after,
        list_marker: None,
        list_marker_is_bullet: false,
        images,
        border_left,
        border_right,
        border_top,
        border_bottom,
        shading_fill,
        hyperlink_ranges: Vec::new(),
        note_ref_markers: Vec::new(),
        kinsoku: true,
        allow_latin_mid_word_wrap: false,
        overflow_punct: true,
        top_line_punct: false,
        auto_space_de: true,
        auto_space_dn: true,
    }
}

/// 从 `CT_Drawing` 提取内嵌/锚定图片快照（供 `<w:txbxContent>` 内图片提取使用）。
fn extract_drawing_image(
    doc: &RdocxDoc,
    d: &CT_Drawing,
    img_cache: &mut ImageBytesCache,
) -> Option<DocImageView> {
    let (rel_id, cx, cy, alt) = if let Some(ref inl) = d.inline {
        if inl.embed_id.is_empty() {
            return None;
        }
        (
            inl.embed_id.as_str(),
            inl.extent_cx.0,
            inl.extent_cy.0,
            inl.description
                .as_deref()
                .or(inl.name.as_deref())
                .unwrap_or(""),
        )
    } else if let Some(ref anc) = d.anchor {
        if anc.embed_id.is_empty() {
            return None;
        }
        (
            anc.embed_id.as_str(),
            anc.extent_cx.0,
            anc.extent_cy.0,
            anc.description
                .as_deref()
                .or(anc.name.as_deref())
                .unwrap_or(""),
        )
    } else {
        return None;
    };
    let (img_id, fmt, bytes) = img_cache.load(doc, rel_id)?;
    if fmt == DocImageFormat::Unknown {
        return None;
    }
    let width_px = ((cx as f64) / EMU_PER_PX).clamp(8.0, 1600.0) as f32;
    let height_px = ((cy as f64) / EMU_PER_PX).clamp(8.0, 1600.0) as f32;
    Some(DocImageView {
        id: img_id,
        rel_id: rel_id.to_string(),
        run_index: 0,
        width_px,
        height_px,
        alt_text: alt.to_string(),
        bytes,
        format: fmt,
    })
}

/// 判断字符是否属于中日韩表意文字或全角中文标点（与 WPS / Word 中文「字数」统计口径一致）。
#[inline]
fn is_cjk_or_fullwidth_punct(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x303F
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF01..=0xFF65
            | 0x20000..=0x2A6DF
    ) || matches!(ch, '‘' | '’' | '“' | '”' | '—' | '…' | '·')
}
