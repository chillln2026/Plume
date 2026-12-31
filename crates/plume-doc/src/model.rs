//! 基于 `rdocx` 的 Word 文档底层状态与段落渲染视图模型（不向 UI 层暴露第三方类型）。

use std::fmt;
use std::path::Path;

use plume_core::{ColorRgb, PlumeError, PlumeResult};
use plume_io::{RdocxCodec, WordCodec};
use rdocx::{Alignment as RdocxAlign, Document as RdocxDoc};

/// Word 段落内置样式类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParagraphStyleKind {
    /// 正文样式（默认宋体五号 10.5pt）。
    #[default]
    Normal,
    /// 一级标题（黑体二号/三号加粗）。
    Heading1,
    /// 二级标题（黑体四号加粗）。
    Heading2,
    /// 三级标题（小四加粗）。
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

/// 面向 GPU 纸张画布的段落只读渲染快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParagraphView {
    /// 段落索引（从 0 开始）。
    pub index: usize,
    /// 段落完整文本内容。
    pub text: String,
    /// 段落样式级别。
    pub style: ParagraphStyleKind,
    /// 水平对齐方式。
    pub alignment: TextAlignKind,
    /// 字体族名称。
    pub font_family: String,
    /// 字号（以 0.1 磅为单位，如 `105` = 五号，`120` = 小四）。
    pub font_size_tenth_pt: u16,
    /// 是否加粗。
    pub bold: bool,
    /// 是否斜体。
    pub italic: bool,
    /// 是否下划线。
    pub underline: bool,
    /// 文本颜色。
    pub text_color: Option<ColorRgb>,
}

/// 文档实时统计指标（供状态栏显示页码、节、行/列与字数）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DocStats {
    /// 估算总页数（至少为 1）。
    pub page_count: usize,
    /// 段落总数。
    pub paragraph_count: usize,
    /// 非空白字符统计（中文字按字计，英文按词计）。
    pub word_count: usize,
    /// 含标点字符总数。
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

    /// 创建中文排版演示文档，展示标题样式、中文字号与无损 `.docx` 能力。
    pub fn new_welcome_sample() -> Self {
        let mut inner = RdocxDoc::new();
        {
            let mut p = inner.add_paragraph("Plume Office 技术架构白皮书");
            p.set_style("Heading1");
            p.set_alignment(RdocxAlign::Center);
            p.mark().set_bold(true);
            p.mark().set_size(18.0);
        }
        {
            let mut p = inner.add_paragraph("一、项目概述");
            p.set_style("Heading2");
            p.mark().set_bold(true);
            p.mark().set_size(14.0);
        }
        {
            let mut p = inner.add_paragraph(
                "Plume Office 是一款纯 Rust 打造的 Windows 原生高性能办公套件，单窗口无缝集成电子表格（.xlsx）与文字处理（.docx）双引擎，采用 GPUI Direct3D 11 硬件加速渲染与 mimalloc 全局内存分配器，彻底告别 Electron 的高内存占用。",
            );
            p.mark().set_size(10.5);
        }
        {
            let mut p = inner.add_paragraph("二、核心架构亮点");
            p.set_style("Heading2");
            p.mark().set_bold(true);
            p.mark().set_size(14.0);
        }
        {
            let mut p = inner.add_paragraph(
                "1. 电子表格引擎复用 IronCalc 计算内核，支持稀疏行列存储、RoaringBitmap 隐藏行位图与依赖图增量公式重算。",
            );
            p.mark().set_size(10.5);
        }
        {
            let mut p = inner.add_paragraph(
                "2. 文字处理引擎复用 rdocx 完整 OOXML 文档树，编辑并保存既有 .docx 文档时无损透传批注、修订、页眉页脚与绘图节点。",
            );
            p.mark().set_size(10.5);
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

    /// 读取指定段落纯文本。
    pub fn paragraph_text(&self, index: usize) -> String {
        self.inner
            .paragraph(index)
            .map(|p| p.text())
            .unwrap_or_default()
    }

    /// 更新指定段落文本内容。
    pub fn set_paragraph_text(&mut self, index: usize, text: &str) -> PlumeResult<()> {
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.set_text(text)
                .map_err(|e| PlumeError::Document(format!("更新段落文本失败: {e}")))?;
        } else {
            self.inner.add_paragraph(text);
        }
        Ok(())
    }

    /// 在指定索引处插入新段落。
    pub fn insert_paragraph(&mut self, index: usize, text: &str) {
        let clamped = index.min(self.inner.paragraph_count());
        let _ = self.inner.insert_paragraph(clamped, text);
    }

    /// 设置段落样式（正文 / 标题 1 / 标题 2 / 标题 3）。
    pub fn set_paragraph_style(&mut self, index: usize, style: ParagraphStyleKind) {
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.set_style(style.to_oxml_style_id());
            match style {
                ParagraphStyleKind::Normal => {
                    para.mark().set_bold(false);
                    para.mark().set_size(10.5);
                }
                ParagraphStyleKind::Heading1 => {
                    para.mark().set_bold(true);
                    para.mark().set_size(18.0);
                }
                ParagraphStyleKind::Heading2 => {
                    para.mark().set_bold(true);
                    para.mark().set_size(14.0);
                }
                ParagraphStyleKind::Heading3 => {
                    para.mark().set_bold(true);
                    para.mark().set_size(12.0);
                }
            }
        }
    }

    /// 设置段落对齐方式。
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

    /// 切换段落默认加粗属性。
    pub fn toggle_paragraph_bold(&mut self, index: usize) {
        let cur = self
            .paragraphs_view()
            .get(index)
            .map(|p| p.bold)
            .unwrap_or(false);
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.mark().set_bold(!cur);
        }
    }

    /// 切换段落默认斜体属性。
    pub fn toggle_paragraph_italic(&mut self, index: usize) {
        let cur = self
            .paragraphs_view()
            .get(index)
            .map(|p| p.italic)
            .unwrap_or(false);
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.mark().set_italic(!cur);
        }
    }

    /// 切换段落默认下划线属性。
    pub fn toggle_paragraph_underline(&mut self, index: usize) {
        let cur = self
            .paragraphs_view()
            .get(index)
            .map(|p| p.underline)
            .unwrap_or(false);
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.mark().set_underline(!cur);
        }
    }

    /// 设置段落字号（0.1 磅为单位，支持中文字号如五号 `105`、小四 `120`）。
    pub fn set_paragraph_font_size(&mut self, index: usize, tenth_pt: u16) {
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.mark().set_size(tenth_pt as f64 / 10.0);
        }
    }

    /// 全局文本查找替换，返回替换次数。
    pub fn replace_all(&mut self, needle: &str, replacement: &str) -> usize {
        if needle.is_empty() {
            return 0;
        }
        self.inner.replace_text(needle, replacement)
    }

    /// 生成供 UI 渲染的段落视图快照列表。
    pub fn paragraphs_view(&self) -> Vec<ParagraphView> {
        self.inner
            .paragraphs()
            .into_iter()
            .enumerate()
            .map(|(index, p)| {
                let style = ParagraphStyleKind::from_oxml_style_id(p.style_id());
                let alignment = match p.alignment() {
                    Some(RdocxAlign::Center) => TextAlignKind::Center,
                    Some(RdocxAlign::Right) => TextAlignKind::Right,
                    Some(RdocxAlign::Justify) => TextAlignKind::Justify,
                    _ => TextAlignKind::Left,
                };

                let first_run = p.runs().next();
                let default_size = match style {
                    ParagraphStyleKind::Heading1 => 180,
                    ParagraphStyleKind::Heading2 => 140,
                    ParagraphStyleKind::Heading3 => 120,
                    ParagraphStyleKind::Normal => 105,
                };
                let default_bold = !matches!(style, ParagraphStyleKind::Normal);

                let font_family = first_run
                    .as_ref()
                    .and_then(|r| r.font_name())
                    .map(str::to_string)
                    .unwrap_or_else(|| "SimSun".to_string());
                let font_size_tenth_pt = first_run
                    .as_ref()
                    .and_then(|r| r.size())
                    .map(|pt| (pt * 10.0).round() as u16)
                    .unwrap_or(default_size);
                let bold = first_run
                    .as_ref()
                    .and_then(|r| r.bold_value())
                    .unwrap_or(default_bold);
                let italic = first_run
                    .as_ref()
                    .and_then(|r| r.italic_value())
                    .unwrap_or(false);
                let underline = first_run
                    .as_ref()
                    .and_then(|r| r.underline_code_value())
                    .is_some_and(|v| v != 0);
                let text_color = first_run
                    .as_ref()
                    .and_then(|r| r.color())
                    .and_then(ColorRgb::from_hex);

                ParagraphView {
                    index,
                    text: p.text(),
                    style,
                    alignment,
                    font_family,
                    font_size_tenth_pt,
                    bold,
                    italic,
                    underline,
                    text_color,
                }
            })
            .collect()
    }

    /// 计算实时中英文字数、段落数与页数估算。
    pub fn stats(&self) -> DocStats {
        let paras = self.inner.paragraphs();
        let mut word_count = 0usize;
        let mut char_count = 0usize;

        for p in &paras {
            let text = p.text();
            let mut in_ascii_word = false;
            for ch in text.chars() {
                if !ch.is_whitespace() {
                    char_count += 1;
                }
                if is_cjk(ch) {
                    if in_ascii_word {
                        in_ascii_word = false;
                    }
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
        }

        let estimated_lines: usize = paras
            .iter()
            .map(|p| (p.text().chars().count() / 42).max(1))
            .sum();
        let page_count = (estimated_lines / 38 + 1).max(1);

        DocStats {
            page_count,
            paragraph_count: paras.len(),
            word_count,
            char_count,
        }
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
