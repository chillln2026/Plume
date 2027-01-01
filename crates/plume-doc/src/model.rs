//! 基于 `rdocx` 的 Word 文档底层状态、富文本段落属性、嵌入式表格与查找替换模型（严禁向 UI 层暴露第三方类型）。

use std::fmt;
use std::path::Path;

use plume_core::{ColorRgb, PlumeError, PlumeResult};
use plume_io::{RdocxCodec, WordCodec};
use rdocx::{
    Alignment as RdocxAlign, BodyItemRef, BorderStyle as RdocxBorderStyle, Document as RdocxDoc,
    Length as RdocxLength, ParagraphRef, RunFontSlot as RdocxFontSlot, TableRef,
    UnderlineStyle as RdocxUnderlineStyle,
};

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

    fn from_code(code: i32) -> Self {
        match code {
            0 => Self::None,
            3 => Self::Double,
            4 | 20 => Self::Dotted,
            6 => Self::Thick,
            7 | 9 | 10 | 23 | 25 | 26 | 39 | 55 => Self::Dash,
            11 | 27 | 43 => Self::Wave,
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
            space_after_pt: 4.0,
            line_spacing_kind: DocLineSpacingKind::OneAndHalf,
            line_spacing_value: 1.5,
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

/// 页面页边距预设配置（96 DPI 逻辑像素）。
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
    /// 常规页边距（上下 2.54cm / 左右 2.0cm 风格，兼顾 WPS 视觉比例）。
    pub const NORMAL: Self = Self {
        label: "常规",
        top_px: 72.0,
        bottom_px: 72.0,
        left_px: 76.0,
        right_px: 76.0,
    };

    /// 窄页边距（更大正文版心，适合宽表格与密集文档）。
    pub const NARROW: Self = Self {
        label: "窄边距",
        top_px: 48.0,
        bottom_px: 48.0,
        left_px: 48.0,
        right_px: 48.0,
    };

    /// 宽页边距（适合公文与阅读排版）。
    pub const WIDE: Self = Self {
        label: "宽边距",
        top_px: 88.0,
        bottom_px: 88.0,
        left_px: 108.0,
        right_px: 108.0,
    };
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
    /// 固定行距（磅，`Some` 时优先于倍距）。
    pub line_spacing_exact_pt: Option<f32>,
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

/// 面向 GPU 纸张画布的嵌入式 Word 表格只读渲染快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableView {
    /// 表格序号（从 0 开始，与 `WordState::table_mut` 一致）。
    pub table_index: usize,
    /// 在文档正文子项中的槽位序号。
    pub body_slot: usize,
    /// 二维单元格文本矩阵（行 × 列）。
    pub rows: Vec<Vec<String>>,
}

/// 文档正文有序流块（精确保持段落与表格在原 `.docx` 中的穿插顺序）。
#[derive(Debug, Clone, PartialEq)]
pub enum BodyBlockView {
    /// 文本段落块。
    Paragraph(ParagraphView),
    /// 嵌入式表格块。
    Table(TableView),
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
    /// 底层 `rdocx` 文档实例。
    inner: RdocxDoc,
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
    /// 创建包含单个空段落的空白文档。
    pub fn new_blank() -> Self {
        let mut inner = RdocxDoc::new();
        inner.add_paragraph("");
        Self { inner }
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
        Self { inner }
    }

    /// 通过 `plume-io` 适配层打开本地 `.docx` 文档。
    pub fn open_file(path: &Path) -> PlumeResult<Self> {
        let mut inner = RdocxCodec.open_file(path)?;
        if inner.paragraph_count() == 0 {
            inner.add_paragraph("");
        }
        Ok(Self { inner })
    }

    /// 通过 `plume-io` 适配层从字节流加载 `.docx` 文档。
    pub fn open_bytes(bytes: &[u8]) -> PlumeResult<Self> {
        let mut inner = RdocxCodec.open_bytes(bytes)?;
        if inner.paragraph_count() == 0 {
            inner.add_paragraph("");
        }
        Ok(Self { inner })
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

    /// 读取指定段落纯文本。
    pub fn paragraph_text(&self, index: usize) -> String {
        self.inner
            .paragraph(index)
            .map(|p| p.text())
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

    /// 设置段落首行缩进（磅，`0.0` 表示取消首行缩进，中文两字符约 `21.0pt`）。
    pub fn set_paragraph_first_line_indent(&mut self, index: usize, pt: f32) {
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            if pt <= 0.1 {
                para.set_signed_first_line_indent_value(None);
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

    /// 读取单个段落的渲染视图快照。
    pub fn paragraph_view(&self, para_index: usize) -> Option<ParagraphView> {
        let slot = self.body_slot_for_paragraph(para_index).unwrap_or(para_index);
        self.inner
            .paragraph(para_index)
            .map(|p| build_paragraph_view(para_index, slot, &p))
    }

    /// 生成全部段落的只读渲染视图快照列表。
    pub fn paragraphs_view(&self) -> Vec<ParagraphView> {
        let mut out = Vec::new();
        let mut p_idx = 0usize;
        for (slot, item) in self.inner.body_items().enumerate() {
            if let BodyItemRef::Paragraph(p) = item {
                out.push(build_paragraph_view(p_idx, slot, &p));
                p_idx += 1;
            }
        }
        out
    }

    /// 按原始 `.docx` 正文出现顺序生成段落与表格混合渲染块序列。
    pub fn body_blocks_view(&self) -> Vec<BodyBlockView> {
        let mut out = Vec::new();
        let mut p_idx = 0usize;
        let mut t_idx = 0usize;
        for (slot, item) in self.inner.body_items().enumerate() {
            match item {
                BodyItemRef::Paragraph(p) => {
                    out.push(BodyBlockView::Paragraph(build_paragraph_view(
                        p_idx, slot, &p,
                    )));
                    p_idx += 1;
                }
                BodyItemRef::Table(t) => {
                    out.push(BodyBlockView::Table(build_table_view(t_idx, slot, &t)));
                    t_idx += 1;
                }
                _ => {}
            }
        }
        out
    }

    /// 计算实时中英文字数、段落数、表格数与页数估算。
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
                if is_cjk(ch) {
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

/// 从单个 `rdocx::RunRef` 提取完整 `DocFontSettings`（缺失属性继承自段落默认值）。
fn extract_run_font_settings(r: &rdocx::RunRef<'_>, fallback: &DocFontSettings) -> DocFontSettings {
    let east_asia_font = r
        .slot_font(RdocxFontSlot::EastAsia)
        .or_else(|| r.font_name())
        .map(str::to_string)
        .unwrap_or_else(|| fallback.east_asia_font.clone());
    let ascii_font = r
        .slot_font(RdocxFontSlot::Ascii)
        .or_else(|| r.font_name())
        .map(str::to_string)
        .unwrap_or_else(|| fallback.ascii_font.clone());
    let font_size_tenth_pt = r
        .size()
        .map(|pt| (pt * 10.0).round() as u16)
        .unwrap_or(fallback.font_size_tenth_pt);
    let bold = r.bold_value().unwrap_or(fallback.bold);
    let italic = r.italic_value().unwrap_or(fallback.italic);
    let underline_kind = r
        .underline_code_value()
        .map(DocUnderlineKind::from_code)
        .unwrap_or(fallback.underline_kind);
    let text_color = r
        .color()
        .and_then(ColorRgb::from_hex)
        .or(fallback.text_color);
    let highlight_color = r
        .highlight_color()
        .map(|s| DocHighlightColor::from_oxml(Some(s)))
        .unwrap_or(DocHighlightColor::None);
    let strikethrough = r.strike_value().unwrap_or(fallback.strikethrough);
    let double_strikethrough = r.double_strike_value().unwrap_or(false);
    let vert = r.vert_align();
    let superscript = vert == Some("superscript");
    let subscript = vert == Some("subscript");
    let small_caps = r.small_caps_value().unwrap_or(false);
    let all_caps = r.all_caps_value().unwrap_or(false);
    let hidden = r.hidden_value().unwrap_or(false);
    let char_spacing_pt = r
        .character_spacing()
        .map(|tw| tw.0 as f32 / 20.0)
        .unwrap_or(0.0);
    let char_position_pt = r.position().map(|hp| hp as f32 / 2.0).unwrap_or(0.0);
    let kern = r.kern().map(|k| k as f32);
    let snap_to_grid = r.snap_to_grid_value().unwrap_or(fallback.snap_to_grid);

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
        width_scale_pct: 100,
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

/// 从 `rdocx::ParagraphRef` 提取内部隔离的 [`ParagraphView`] 快照。
fn build_paragraph_view(index: usize, body_slot: usize, p: &ParagraphRef<'_>) -> ParagraphView {
    let style = ParagraphStyleKind::from_oxml_style_id(p.style_id());
    let alignment = match p.alignment() {
        Some(RdocxAlign::Center) => TextAlignKind::Center,
        Some(RdocxAlign::Right) => TextAlignKind::Right,
        Some(RdocxAlign::Justify) => TextAlignKind::Justify,
        _ => TextAlignKind::Left,
    };

    let first_run = p.runs().next();
    let mark = p.mark();
    let default_size = match style {
        ParagraphStyleKind::Heading1 => 180,
        ParagraphStyleKind::Heading2 => 140,
        ParagraphStyleKind::Heading3 => 120,
        ParagraphStyleKind::Normal => 105,
    };
    let default_bold = !matches!(style, ParagraphStyleKind::Normal);

    let font_family = first_run
        .as_ref()
        .and_then(|r| r.slot_font(RdocxFontSlot::EastAsia).or_else(|| r.font_name()))
        .or_else(|| mark.font_name())
        .map(str::to_string)
        .unwrap_or_else(|| "SimSun".to_string());
    let ascii_font_family = first_run
        .as_ref()
        .and_then(|r| r.slot_font(RdocxFontSlot::Ascii).or_else(|| r.font_name()))
        .map(str::to_string)
        .unwrap_or_else(|| "Calibri".to_string());
    let font_size_tenth_pt = first_run
        .as_ref()
        .and_then(|r| r.size())
        .or_else(|| mark.size())
        .map(|pt| (pt * 10.0).round() as u16)
        .unwrap_or(default_size);
    let bold = first_run
        .as_ref()
        .and_then(|r| r.bold_value())
        .or_else(|| mark.bold_value())
        .unwrap_or(default_bold);
    let italic = first_run
        .as_ref()
        .and_then(|r| r.italic_value())
        .or_else(|| mark.italic_value())
        .unwrap_or(false);
    let underline_kind = first_run
        .as_ref()
        .and_then(|r| r.underline_code_value())
        .map(DocUnderlineKind::from_code)
        .unwrap_or_else(|| {
            if mark.underline_value().unwrap_or(false) {
                DocUnderlineKind::Single
            } else {
                DocUnderlineKind::None
            }
        });
    let underline = underline_kind != DocUnderlineKind::None;
    let text_color = first_run
        .as_ref()
        .and_then(|r| r.color())
        .or_else(|| mark.color())
        .and_then(ColorRgb::from_hex);
    let highlight_color = first_run
        .as_ref()
        .and_then(|r| r.highlight_color())
        .map(|s| DocHighlightColor::from_oxml(Some(s)))
        .unwrap_or(DocHighlightColor::None);
    let strikethrough = first_run
        .as_ref()
        .and_then(|r| r.strike_value())
        .or_else(|| mark.strike_value())
        .unwrap_or(false);
    let double_strikethrough = first_run
        .as_ref()
        .and_then(|r| r.double_strike_value())
        .unwrap_or(false);
    let vert_align = first_run.as_ref().and_then(|r| r.vert_align());
    let superscript = vert_align == Some("superscript");
    let subscript = vert_align == Some("subscript");
    let small_caps = first_run
        .as_ref()
        .and_then(|r| r.small_caps_value())
        .unwrap_or(false);
    let all_caps = first_run
        .as_ref()
        .and_then(|r| r.all_caps_value())
        .unwrap_or(false);
    let hidden = first_run
        .as_ref()
        .and_then(|r| r.hidden_value())
        .unwrap_or(false);
    let char_scale_pct = 100u16;
    let char_spacing_pt = first_run
        .as_ref()
        .and_then(|r| r.character_spacing())
        .map(|tw| tw.0 as f32 / 20.0)
        .unwrap_or(0.0);
    let char_position_pt = first_run
        .as_ref()
        .and_then(|r| r.position())
        .map(|hp| hp as f32 / 2.0)
        .unwrap_or(0.0);
    let char_kerning_pt = first_run
        .as_ref()
        .and_then(|r| r.kern())
        .map(|k| k as f32);

    let line_spacing_exact_pt = p.line_spacing().map(|l| l.to_pt() as f32);
    let line_spacing_multiple = p
        .line_spacing_multiple()
        .map(|m| m as f32)
        .unwrap_or(1.5);
    let indent_left_pt = p.indent_left().map(|l| l.to_pt() as f32).unwrap_or(0.0);
    let indent_right_pt = p.indent_right().map(|l| l.to_pt() as f32).unwrap_or(0.0);
    let first_line_indent_pt = p
        .first_line_indent()
        .map(|l| l.to_pt() as f32)
        .unwrap_or(0.0);
    let hanging_indent_pt = p
        .hanging_indent()
        .map(|l| l.to_pt() as f32)
        .unwrap_or(0.0);
    let adjust_right_indent = p.adjust_right_indent_value().unwrap_or(true);
    let space_before_pt = p.space_before().map(|l| l.to_pt() as f32).unwrap_or(0.0);
    let space_after_pt = p.space_after().map(|l| l.to_pt() as f32).unwrap_or(4.0);
    let snap_to_grid = p.snap_to_grid_value().unwrap_or(true);
    let widow_control = p.widow_control_value().unwrap_or(false);
    let keep_with_next = p.keep_with_next_value().unwrap_or(false);
    let keep_together = p.keep_together_value().unwrap_or(false);
    let page_break_before = p.page_break_before_value().unwrap_or(false);
    let kinsoku = p.kinsoku_value().unwrap_or(true);
    let allow_latin_mid_word_wrap = !p.word_wrap_value().unwrap_or(true);
    let overflow_punct = p.overflow_punct_value().unwrap_or(true);
    let top_line_punct = p.top_line_punct_value().unwrap_or(false);
    let auto_space_de = p.auto_space_de_value().unwrap_or(true);
    let auto_space_dn = p.auto_space_dn_value().unwrap_or(true);
    let outline_level = p.outline_level().map(|lvl| lvl as u8);
    let right_to_left = p.right_to_left_value().unwrap_or(false);

    let para_text = p.text();
    let para_default_font = DocFontSettings {
        east_asia_font: mark
            .font_name()
            .map(str::to_string)
            .unwrap_or_else(|| "SimSun".to_string()),
        ascii_font: mark
            .font_name()
            .map(str::to_string)
            .unwrap_or_else(|| "Calibri".to_string()),
        bold: mark.bold_value().unwrap_or(default_bold),
        italic: mark.italic_value().unwrap_or(false),
        font_size_tenth_pt: mark
            .size()
            .map(|pt| (pt * 10.0).round() as u16)
            .unwrap_or(default_size),
        text_color: mark.color().and_then(ColorRgb::from_hex),
        underline_kind: if mark.underline_value().unwrap_or(false) {
            DocUnderlineKind::Single
        } else {
            DocUnderlineKind::None
        },
        highlight_color: DocHighlightColor::None,
        strikethrough: mark.strike_value().unwrap_or(false),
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

    // 提取段落内所有 Run 快照；仅当各 Run 拼接后与段落完整文本字节完全一致时按多 Run 渲染，否则回退为单 Run 保底安全
    let mut raw_runs = Vec::new();
    let mut assembled = String::with_capacity(para_text.len());
    let mut cursor_b = 0usize;
    for r in p.runs() {
        let rt = r.text();
        if rt.is_empty() {
            continue;
        }
        let rf = extract_run_font_settings(&r, &para_default_font);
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

    let runs = if !raw_runs.is_empty() && assembled == para_text {
        raw_runs
    } else if !para_text.is_empty() {
        vec![TextRunView {
            byte_start: 0,
            byte_end: para_text.len(),
            text: para_text.clone(),
            font: DocFontSettings {
                east_asia_font: font_family.clone(),
                ascii_font: ascii_font_family.clone(),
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
                width_scale_pct: char_scale_pct,
                char_spacing_pt,
                char_position_pt,
                kerning_enabled: char_kerning_pt.is_some(),
                kerning_min_pt: char_kerning_pt.unwrap_or(1.0),
                snap_to_grid,
            },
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
        kinsoku,
        allow_latin_mid_word_wrap,
        overflow_punct,
        top_line_punct,
        auto_space_de,
        auto_space_dn,
    }
}

/// 从 `rdocx::TableRef` 提取内部隔离的 [`TableView`] 快照。
fn build_table_view(table_index: usize, body_slot: usize, t: &TableRef<'_>) -> TableView {
    let mut rows = Vec::with_capacity(t.row_count());
    for r in 0..t.row_count() {
        let mut cols = Vec::new();
        if let Some(row_ref) = t.row(r) {
            for c in 0..row_ref.cell_count() {
                let text = row_ref.cell(c).map(|cell| cell.text()).unwrap_or_default();
                cols.push(text);
            }
        }
        rows.push(cols);
    }
    TableView {
        table_index,
        body_slot,
        rows,
    }
}

/// 判断字符是否属于中日韩表意文字区间。
#[inline]
fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF | 0x20000..=0x2A6DF
    )
}
