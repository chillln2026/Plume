use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

/// Compact 32-bit handle into the global deduplicated [`StylePool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct StyleId(pub u32);

impl StyleId {
    pub const DEFAULT: Self = Self(0);
}

/// Exact sRGB(+alpha) color value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ColorRgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl ColorRgb {
    pub const BLACK: Self = Self::rgb(0x00, 0x00, 0x00);
    pub const WHITE: Self = Self::rgb(0xFF, 0xFF, 0xFF);
    pub const EXCEL_GREEN: Self = Self::rgb(0x1D, 0x6F, 0x42);
    pub const WORD_BLUE: Self = Self::rgb(0x2B, 0x57, 0x9A);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn from_u32_rgb(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
            a: 255,
        }
    }

    pub const fn to_u32_rgb(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    /// Parses `#RRGGBB`, `RRGGBB`, `#AARRGGBB`, or `AARRGGBB`.
    pub fn from_hex(s: &str) -> Option<Self> {
        let hex = s.trim().trim_start_matches('#');
        match hex.len() {
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(Self::rgb(r, g, b))
            }
            8 => {
                let a = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let r = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let g = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let b = u8::from_str_radix(&hex[6..8], 16).ok()?;
                Some(Self::rgba(r, g, b, a))
            }
            _ => None,
        }
    }

    pub fn to_argb_hex(self) -> String {
        format!("{:02X}{:02X}{:02X}{:02X}", self.a, self.r, self.g, self.b)
    }

    pub fn to_hex_rgb(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum HorizontalAlign {
    #[default]
    General,
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum VerticalAlign {
    Top,
    #[default]
    Middle,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum BorderLineStyle {
    #[default]
    None,
    Thin,
    Medium,
    Thick,
    Dashed,
    Dotted,
    Double,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct BorderEdge {
    pub style: BorderLineStyle,
    pub color: Option<ColorRgb>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Borders {
    pub top: BorderEdge,
    pub right: BorderEdge,
    pub bottom: BorderEdge,
    pub left: BorderEdge,
}

impl Borders {
    pub fn all_thin(color: ColorRgb) -> Self {
        let edge = BorderEdge {
            style: BorderLineStyle::Thin,
            color: Some(color),
        };
        Self {
            top: edge,
            right: edge,
            bottom: edge,
            left: edge,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.top.style == BorderLineStyle::None
            && self.right.style == BorderLineStyle::None
            && self.bottom.style == BorderLineStyle::None
            && self.left.style == BorderLineStyle::None
    }
}

/// Complete visual and formatting style for a spreadsheet cell or text run.
/// Font size is stored in tenths of a point (e.g. `110` = 11.0pt, `105` = 10.5pt / 五号)
/// to ensure exact `Eq + Hash` deduplication.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CellStyle {
    pub font_family: String,
    pub font_size_tenth_pt: u16,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub text_color: Option<ColorRgb>,
    pub fill_color: Option<ColorRgb>,
    pub h_align: HorizontalAlign,
    pub v_align: VerticalAlign,
    pub wrap_text: bool,
    pub borders: Borders,
    pub number_format: Option<String>,
}

impl Default for CellStyle {
    fn default() -> Self {
        Self {
            font_family: "SimSun".to_string(),
            font_size_tenth_pt: 110, // 宋体 11pt
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            text_color: None,
            fill_color: None,
            h_align: HorizontalAlign::General,
            v_align: VerticalAlign::Middle,
            wrap_text: false,
            borders: Borders::default(),
            number_format: None,
        }
    }
}

impl CellStyle {
    #[inline]
    pub fn font_size_pt(&self) -> f32 {
        self.font_size_tenth_pt as f32 / 10.0
    }

    #[inline]
    pub fn set_font_size_pt(&mut self, pt: f32) {
        self.font_size_tenth_pt = (pt * 10.0).round().clamp(50.0, 1440.0) as u16;
    }
}

/// Deduplicating pool mapping [`CellStyle`] instances to compact [`StyleId`] handles.
#[derive(Debug, Clone)]
pub struct StylePool {
    styles: Vec<CellStyle>,
    index: FxHashMap<CellStyle, StyleId>,
}

impl Default for StylePool {
    fn default() -> Self {
        Self::new()
    }
}

impl StylePool {
    pub fn new() -> Self {
        let mut pool = Self {
            styles: Vec::with_capacity(64),
            index: FxHashMap::default(),
        };
        let default_id = pool.intern(CellStyle::default());
        debug_assert_eq!(default_id, StyleId::DEFAULT);
        pool
    }

    pub fn intern(&mut self, style: CellStyle) -> StyleId {
        if let Some(&existing) = self.index.get(&style) {
            return existing;
        }
        let id = StyleId(self.styles.len() as u32);
        self.index.insert(style.clone(), id);
        self.styles.push(style);
        id
    }

    #[inline]
    pub fn get(&self, id: StyleId) -> &CellStyle {
        self.styles
            .get(id.0 as usize)
            .unwrap_or(&self.styles[StyleId::DEFAULT.0 as usize])
    }

    pub fn modify(&mut self, base: StyleId, mutate: impl FnOnce(&mut CellStyle)) -> StyleId {
        let mut next = self.get(base).clone();
        mutate(&mut next);
        self.intern(next)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.styles.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.styles.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (StyleId, &CellStyle)> {
        self.styles
            .iter()
            .enumerate()
            .map(|(i, s)| (StyleId(i as u32), s))
    }
}

/// Standard Chinese typographic font sizes mapped to tenths of a point.
pub const CHINESE_FONT_SIZES: &[(&str, u16)] = &[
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
];

/// Resolves a Chinese font size label (e.g. `"小四"`, `"五号"`) to tenths of a point.
pub fn chinese_font_size_to_tenth_pt(name: &str) -> Option<u16> {
    let trimmed = name.trim();
    CHINESE_FONT_SIZES
        .iter()
        .find(|(label, _)| *label == trimmed)
        .map(|(_, size)| *size)
}

/// Formats a size in tenths of a point as a Chinese label when exact, or numeric points otherwise.
pub fn format_font_size_label(tenth_pt: u16, prefer_chinese: bool) -> String {
    if prefer_chinese
        && let Some((label, _)) = CHINESE_FONT_SIZES.iter().find(|(_, sz)| *sz == tenth_pt)
    {
        return (*label).to_string();
    }
    if tenth_pt % 10 == 0 {
        format!("{}", tenth_pt / 10)
    } else {
        format!("{:.1}", tenth_pt as f32 / 10.0)
    }
}
