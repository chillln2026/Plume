//! 基于 `rdocx` 的 Word 文档底层状态、富文本段落属性、嵌入式表格与查找替换模型（严禁向 UI 层暴露第三方类型）。

use std::fmt;
use std::path::Path;

use plume_core::{ColorRgb, PlumeError, PlumeResult};
use plume_io::{RdocxCodec, WordCodec};
use rdocx::{
    Alignment as RdocxAlign, BodyItemRef, BorderStyle as RdocxBorderStyle, Document as RdocxDoc,
    Length as RdocxLength, ParagraphRef, TableRef,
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

/// 面向 GPU 纸张画布的段落只读渲染快照。
#[derive(Debug, Clone, PartialEq)]
pub struct ParagraphView {
    /// 段落序号（从 0 开始，与 `WordState::paragraph_mut` 一致）。
    pub index: usize,
    /// 在文档正文子项中的槽位序号。
    pub body_slot: usize,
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
    /// 行距倍数（如 `1.0` / `1.5` / `2.0`）。
    pub line_spacing_multiple: f32,
    /// 左缩进（磅）。
    pub indent_left_pt: f32,
    /// 首行缩进（磅，中文两字符约 `21.0pt`）。
    pub first_line_indent_pt: f32,
    /// 段前间距（磅）。
    pub space_before_pt: f32,
    /// 段后间距（磅）。
    pub space_after_pt: f32,
    /// 是否段前强制分页。
    pub page_break_before: bool,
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

/// 段落格式快照（用于将加粗、字体、字号、颜色、对齐、缩进、行距与样式切换纳入原子撤销栈）。
#[derive(Debug, Clone, PartialEq)]
pub struct ParagraphFormatSnapshot {
    pub style: ParagraphStyleKind,
    pub alignment: TextAlignKind,
    pub font_family: String,
    pub font_size_tenth_pt: u16,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub text_color: Option<ColorRgb>,
    pub line_spacing_multiple: f32,
    pub indent_left_pt: f32,
    pub first_line_indent_pt: f32,
    pub page_break_before: bool,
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

    /// 更新指定段落文本内容（自动同步沿用段落原有字体/字号/加粗等样式标记）。
    pub fn set_paragraph_text(&mut self, index: usize, text: &str) -> PlumeResult<()> {
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.set_text(text)
                .map_err(|e| PlumeError::Document(format!("更新段落文本失败: {e}")))?;
        } else {
            self.inner.add_paragraph(text);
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

    /// 采集指定段落完整排版格式快照（供原子撤销/重做使用）。
    pub fn capture_paragraph_format(&self, index: usize) -> Option<ParagraphFormatSnapshot> {
        let v = self.paragraph_view(index)?;
        Some(ParagraphFormatSnapshot {
            style: v.style,
            alignment: v.alignment,
            font_family: v.font_family,
            font_size_tenth_pt: v.font_size_tenth_pt,
            bold: v.bold,
            italic: v.italic,
            underline: v.underline,
            text_color: v.text_color,
            line_spacing_multiple: v.line_spacing_multiple,
            indent_left_pt: v.indent_left_pt,
            first_line_indent_pt: v.first_line_indent_pt,
            page_break_before: v.page_break_before,
        })
    }

    /// 将指定段落还原至给定的格式快照。
    pub fn restore_paragraph_format(&mut self, index: usize, snap: &ParagraphFormatSnapshot) {
        if let Some(mut para) = self.inner.paragraph_mut(index) {
            para.set_style(snap.style.to_oxml_style_id());
            let r_align = match snap.alignment {
                TextAlignKind::Left => RdocxAlign::Left,
                TextAlignKind::Center => RdocxAlign::Center,
                TextAlignKind::Right => RdocxAlign::Right,
                TextAlignKind::Justify => RdocxAlign::Justify,
            };
            para.set_alignment(r_align);
            let pt = snap.font_size_tenth_pt as f64 / 10.0;
            let hex = snap
                .text_color
                .map(|c| format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b));
            para.mark().set_font(&snap.font_family);
            para.mark().set_size(pt);
            para.mark().set_bold(snap.bold);
            para.mark().set_italic(snap.italic);
            para.mark().set_underline(snap.underline);
            para.mark().set_color_value(hex.as_deref());
            apply_run_props(&mut para, |r| {
                r.set_font(&snap.font_family);
                r.set_size(pt);
                r.set_bold(snap.bold);
                r.set_italic(snap.italic);
                r.set_underline(snap.underline);
                r.set_color_value(hex.as_deref());
            });
            para.set_line_spacing_multiple(snap.line_spacing_multiple.clamp(1.0, 3.0) as f64);
            if snap.indent_left_pt <= 0.1 {
                para.set_indent_left_value(None);
            } else {
                para.set_indent_left(RdocxLength::pt(snap.indent_left_pt as f64));
            }
            if snap.first_line_indent_pt <= 0.1 {
                para.set_signed_first_line_indent_value(None);
            } else {
                para.set_first_line_indent(RdocxLength::pt(snap.first_line_indent_pt as f64));
            }
            para.set_page_break_before(snap.page_break_before);
        }
    }

    /// 清除段落自定义格式并恢复为标准中文正文（宋体五号、左对齐、无加粗斜体下划线）。
    pub fn clear_paragraph_format(&mut self, index: usize) {
        let default_snap = ParagraphFormatSnapshot {
            style: ParagraphStyleKind::Normal,
            alignment: TextAlignKind::Left,
            font_family: "SimSun".to_string(),
            font_size_tenth_pt: 105,
            bold: false,
            italic: false,
            underline: false,
            text_color: None,
            line_spacing_multiple: 1.5,
            indent_left_pt: 0.0,
            first_line_indent_pt: 0.0,
            page_break_before: false,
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
        .and_then(|r| r.font_name())
        .or_else(|| mark.font_name())
        .map(str::to_string)
        .unwrap_or_else(|| "SimSun".to_string());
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
    let underline = first_run
        .as_ref()
        .and_then(|r| r.underline_code_value())
        .map(|v| v != 0)
        .or_else(|| mark.underline_value())
        .unwrap_or(false);
    let text_color = first_run
        .as_ref()
        .and_then(|r| r.color())
        .or_else(|| mark.color())
        .and_then(ColorRgb::from_hex);

    let line_spacing_multiple = p
        .line_spacing_multiple()
        .map(|m| m as f32)
        .unwrap_or(1.5);
    let indent_left_pt = p.indent_left().map(|l| l.to_pt() as f32).unwrap_or(0.0);
    let first_line_indent_pt = p
        .first_line_indent()
        .map(|l| l.to_pt() as f32)
        .unwrap_or(0.0);
    let space_before_pt = p.space_before().map(|l| l.to_pt() as f32).unwrap_or(0.0);
    let space_after_pt = p.space_after().map(|l| l.to_pt() as f32).unwrap_or(4.0);
    let page_break_before = p.page_break_before_value().unwrap_or(false);

    ParagraphView {
        index,
        body_slot,
        text: p.text(),
        style,
        alignment,
        font_family,
        font_size_tenth_pt,
        bold,
        italic,
        underline,
        text_color,
        line_spacing_multiple,
        indent_left_pt,
        first_line_indent_pt,
        space_before_pt,
        space_after_pt,
        page_break_before,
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
