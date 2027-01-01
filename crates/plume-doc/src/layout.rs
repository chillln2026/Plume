//! Word 中文排版断行与按需懒分页引擎（支持中西文混排、中文标点避头尾与 A4 多页排版）。

use crate::model::{BodyBlockView, PageMargins, PageSetup, ParagraphView, TableView};

/// 标准 A4 逻辑像素宽度（96 DPI：210mm ≈ 794px）。
pub const A4_WIDTH_PX: f32 = 794.0;

/// 标准 A4 逻辑像素高度（96 DPI：297mm ≈ 1123px）。
pub const A4_HEIGHT_PX: f32 = 1123.0;

/// 单条断行后的可见文本行。
#[derive(Debug, Clone, PartialEq)]
pub struct WrappedLine {
    /// 当前行渲染文本。
    pub text: String,
    /// 当前行是否为段落首行（用于应用首行缩进）。
    pub is_first_line: bool,
    /// 行内文本在原段落中的起始字节偏移。
    pub byte_start: usize,
    /// 行内文本在原段落中的结束字节偏移。
    pub byte_end: usize,
}

/// 单个分页后落入某一页的内容块。
#[derive(Debug, Clone, PartialEq)]
pub enum PageBlock {
    /// 已完成中西文混排与避头尾断行的段落块。
    Paragraph {
        /// 段落渲染快照。
        para: ParagraphView,
        /// 断行结果列表。
        lines: Vec<WrappedLine>,
        /// 该段首行在整篇文档中的 1 起始视觉行号。
        start_line_in_doc: usize,
        /// 段落占据的视觉高度（逻辑像素）。
        height_px: f32,
    },
    /// 嵌入式表格块。
    Table {
        /// 表格渲染快照。
        table: TableView,
        /// 表格占据的视觉高度（逻辑像素）。
        height_px: f32,
    },
}

/// 单页 A4 排版结果。
#[derive(Debug, Clone, PartialEq)]
pub struct DocPage {
    /// 1 起始页码。
    pub page_number: usize,
    /// 本页包含的段落与表格块序列。
    pub blocks: Vec<PageBlock>,
    /// 本页已使用的正文区高度（像素）。
    pub used_height_px: f32,
}

/// 按需懒分页排版输出。
#[derive(Debug, Clone, PartialEq)]
pub struct LazyPageLayout {
    /// 已完成排版的页面列表（首屏优先，按需向后延伸）。
    pub pages: Vec<DocPage>,
    /// 是否仍有尚未排版的后续内容块（供滚动或点击时按需续排）。
    pub has_more_pages: bool,
    /// 估算总页数（当 `has_more_pages == false` 时为精确页数）。
    pub estimated_total_pages: usize,
    /// 文档已排版段落的总视觉行数。
    pub total_lines: usize,
}

/// 文档光标所在位置的精细状态栏坐标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorLocation {
    /// 当前所在页码（1 起始）。
    pub page: usize,
    /// 估算总页数（至少为 1）。
    pub total_pages: usize,
    /// 当前节号（1 起始）。
    pub section: usize,
    /// 文档视觉行号（1 起始）。
    pub line: usize,
    /// 段内字符列号（1 起始）。
    pub col: usize,
}

/// 判断字符是否属于“行首禁则（避头标点）”，不可孤立出现在行首（参考 GB/T 15834）。
#[inline]
pub fn is_kinsoku_no_start(ch: char) -> bool {
    matches!(
        ch,
        '，' | '。'
            | '、'
            | '；'
            | '：'
            | '？'
            | '！'
            | '》'
            | '」'
            | '』'
            | '】'
            | '〕'
            | '）'
            | '｝'
            | '”'
            | '’'
            | '…'
            | '—'
            | '·'
            | '％'
            | '℃'
            | ','
            | '.'
            | ';'
            | ':'
            | '?'
            | '!'
            | ')'
            | ']'
            | '}'
            | '%'
    )
}

/// 判断字符是否属于“行尾禁则（避尾标点）”，不可孤立留在行尾。
#[inline]
pub fn is_kinsoku_no_end(ch: char) -> bool {
    matches!(
        ch,
        '《' | '「' | '『' | '【' | '〔' | '（' | '｛' | '“' | '‘' | '(' | '[' | '{' | '¥' | '$'
    )
}

/// 估算单个字符在给定字号（像素）下的水平排印宽度（区分全角汉字/标点与半角拉丁字符）。
#[inline]
pub fn estimate_char_width_px(ch: char, font_px: f32) -> f32 {
    if ch == '\t' {
        return font_px * 2.0;
    }
    if ch == ' ' {
        return font_px * 0.30;
    }
    if is_fullwidth_or_cjk(ch) {
        return font_px;
    }
    if ch.is_ascii_uppercase() {
        return font_px * 0.66;
    }
    if matches!(ch, 'i' | 'l' | 'I' | '1' | '.' | ',' | ':' | ';' | '\'' | '!' | '|') {
        return font_px * 0.34;
    }
    if matches!(ch, 'm' | 'w' | 'M' | 'W') {
        return font_px * 0.82;
    }
    font_px * 0.58
}

/// 判断字符是否为 CJK 汉字或全角中文标点。
#[inline]
fn is_fullwidth_or_cjk(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x2E80..=0x2EFF
            | 0x3000..=0x303F
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFFEF
            | 0x20000..=0x2A6DF
    ) || matches!(ch, '“' | '”' | '‘' | '’' | '—' | '…' | '·')
}

/// 对单段文本执行中西文混排与中文标点避头尾断行。
///
/// - `max_width_px`：正文区域可用行宽（已扣除页边距与段落左缩进）。
/// - `font_px`：当前段落基准字号（逻辑像素）。
/// - `first_line_indent_px`：首行缩进（正数表示首行右移，如 2 字符缩进）。
pub fn wrap_cjk_mixed_lines(
    text: &str,
    max_width_px: f32,
    font_px: f32,
    first_line_indent_px: f32,
) -> Vec<WrappedLine> {
    if text.is_empty() {
        return vec![WrappedLine {
            text: String::new(),
            is_first_line: true,
            byte_start: 0,
            byte_end: 0,
        }];
    }

    let safe_max = max_width_px.max(font_px * 4.0);
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let total_bytes = text.len();

    let mut lines = Vec::new();
    let mut start_ci = 0usize;
    let mut is_first_line = true;

    while start_ci < chars.len() {
        let indent = if is_first_line {
            first_line_indent_px.max(0.0).min(safe_max * 0.4)
        } else {
            0.0
        };
        let avail = (safe_max - indent).max(font_px * 3.0);

        let mut width = 0.0f32;
        let mut end_ci = start_ci;
        let mut hit_newline = false;

        while end_ci < chars.len() {
            let ch = chars[end_ci].1;
            if ch == '\n' {
                hit_newline = true;
                break;
            }
            let cw = estimate_char_width_px(ch, font_px);
            if end_ci > start_ci && width + cw > avail {
                break;
            }
            width += cw;
            end_ci += 1;
        }

        if hit_newline {
            let b_start = chars[start_ci].0;
            let b_end = chars[end_ci].0;
            lines.push(WrappedLine {
                text: text[b_start..b_end].to_string(),
                is_first_line,
                byte_start: b_start,
                byte_end: b_end,
            });
            start_ci = end_ci + 1;
            is_first_line = false;
            continue;
        }

        // 若尚未到达段尾，应用西文单词完整性与中文标点避头尾禁则
        if end_ci < chars.len() && end_ci > start_ci {
            // 1. 避头标点（如 ，。！？》」”）：尽量挤压入当前行尾，或将前一字顺延至下行
            if is_kinsoku_no_start(chars[end_ci].1) {
                let punct_w = estimate_char_width_px(chars[end_ci].1, font_px);
                if width + punct_w <= avail + font_px * 0.95 {
                    // 悬挂/微挤压纳入当前行尾（经典中文排版优先策略）
                    end_ci += 1;
                } else if end_ci - start_ci > 1 {
                    // 退回一字符，使其伴随避头标点一起落入下一行首
                    end_ci -= 1;
                }
            }

            // 2. 避尾标点（如 《「（“）：禁止孤立留在行尾，移至下一行首
            while end_ci > start_ci + 1 && is_kinsoku_no_end(chars[end_ci - 1].1) {
                end_ci -= 1;
            }

            // 3. 西文单词完整性：避免将连续英文/数字单词从中间硬切断
            if end_ci < chars.len()
                && end_ci > start_ci + 1
                && chars[end_ci].1.is_ascii_alphanumeric()
                && chars[end_ci - 1].1.is_ascii_alphanumeric()
            {
                let mut word_start = end_ci - 1;
                while word_start > start_ci && chars[word_start - 1].1.is_ascii_alphanumeric() {
                    word_start -= 1;
                }
                if word_start > start_ci {
                    end_ci = word_start;
                }
            }
        }

        // 保底推进至少 1 个字符防止极端窄宽下死循环
        if end_ci <= start_ci {
            end_ci = (start_ci + 1).min(chars.len());
        }

        let b_start = chars[start_ci].0;
        let b_end = if end_ci < chars.len() {
            chars[end_ci].0
        } else {
            total_bytes
        };
        lines.push(WrappedLine {
            text: text[b_start..b_end].to_string(),
            is_first_line,
            byte_start: b_start,
            byte_end: b_end,
        });

        start_ci = end_ci;
        is_first_line = false;
    }

    lines
}

/// 按 Word / WPS 中文排版规则计算单行视觉高度（逻辑像素，96 DPI）：
/// - `exact` 固定值行距严格按指定磅值渲染（不贴齐网格）；
/// - `atLeast` 最小值行距取自然行高与最小值之较大者；
/// - `auto` 倍距行距按字体自然行高（约 `1.24 × 字号`）乘倍距；若段落启用 `snap_to_grid` 且文档定义了
///   `w:docGrid w:linePitch`（如中文 Word/WPS A4 默认 `15.6pt`），向上取整贴齐文档网格行距整数倍。
#[inline]
pub fn compute_word_line_height_px(
    font_pt: f32,
    line_spacing_multiple: f32,
    line_spacing_exact_pt: Option<f32>,
    line_spacing_at_least: bool,
    snap_to_grid: bool,
    doc_grid_line_pitch_pt: Option<f32>,
) -> f32 {
    let safe_font_pt = font_pt.clamp(5.0, 72.0);
    let natural_single_pt = safe_font_pt * 1.24;

    if let Some(val_pt) = line_spacing_exact_pt {
        let pt = if line_spacing_at_least {
            val_pt.max(natural_single_pt)
        } else {
            val_pt.max(safe_font_pt * 0.9)
        };
        return (pt * 96.0 / 72.0).clamp(12.0, 200.0);
    }

    let mult = if line_spacing_multiple > 0.4 {
        line_spacing_multiple
    } else {
        1.0
    };
    let raw_pt = natural_single_pt * mult;
    let final_pt = if snap_to_grid
        && let Some(pitch) = doc_grid_line_pitch_pt
        && pitch >= 8.0
    {
        (raw_pt / pitch).ceil().max(1.0) * pitch
    } else {
        raw_pt
    };
    (final_pt * 96.0 / 72.0).max(safe_font_pt * 96.0 / 72.0 + 3.0)
}

/// 计算单段文本的字体像素高度与单行行高（逻辑像素，支持倍距、固定值/最小值与中文文档网格对齐）。
#[inline]
pub fn paragraph_metrics_px_with_grid(
    para: &ParagraphView,
    doc_grid_line_pitch_pt: Option<f32>,
) -> (f32, f32) {
    let max_run_tenth = para
        .runs
        .iter()
        .map(|r| r.font.font_size_tenth_pt)
        .max()
        .unwrap_or(para.font_size_tenth_pt);
    let pt = para.font_size_tenth_pt.max(max_run_tenth) as f32 / 10.0;
    let font_px = (pt * 96.0 / 72.0).clamp(10.0, 96.0);
    let line_h = compute_word_line_height_px(
        pt,
        para.line_spacing_multiple,
        para.line_spacing_exact_pt,
        para.line_spacing_at_least,
        para.snap_to_grid,
        doc_grid_line_pitch_pt,
    );
    (font_px, line_h)
}

/// 计算单段文本的字体像素高度与单行行高（无文档网格快捷封装）。
#[inline]
pub fn paragraph_metrics_px(para: &ParagraphView) -> (f32, f32) {
    paragraph_metrics_px_with_grid(para, None)
}

/// 估算嵌入式表格在页面中的逻辑像素高度。
#[inline]
pub fn estimate_table_height_px(table: &TableView) -> f32 {
    let rows = table.rows.len().max(1);
    let mut total = 16.0f32;
    for row in &table.rows {
        let max_chars = row.iter().map(|c| c.chars().count()).max().unwrap_or(0);
        let est_lines = (max_chars / 18 + 1).min(6);
        total += (est_lines as f32 * 22.0 + 10.0).max(32.0);
    }
    if table.rows.is_empty() {
        total += rows as f32 * 32.0;
    }
    total
}

/// 按完整页面配置（真实 `.docx` 纸张尺寸、页边距与 `w:docGrid` 文档网格）执行按需懒分页。
pub fn paginate_lazy_with_setup(
    blocks: &[BodyBlockView],
    setup: PageSetup,
    max_pages: usize,
) -> LazyPageLayout {
    let margins = setup.margins;
    let content_w = (setup.width_px - margins.left_px - margins.right_px).max(220.0);
    let content_h = (setup.height_px - margins.top_px - margins.bottom_px).max(320.0);
    let limit = max_pages.max(1);

    let mut pages = vec![DocPage {
        page_number: 1,
        blocks: Vec::new(),
        used_height_px: 0.0,
    }];
    let mut total_lines = 0usize;
    let mut processed_blocks = 0usize;
    let mut has_more_pages = false;

    for block in blocks {
        match block {
            BodyBlockView::Paragraph(para) => {
                let (font_px, line_h) =
                    paragraph_metrics_px_with_grid(para, setup.doc_grid_line_pitch_pt);
                let left_indent_px = (para.indent_left_pt + para.hanging_indent_pt) * (96.0 / 72.0);
                let right_indent_px = para.indent_right_pt * (96.0 / 72.0);
                let first_indent_px = para.first_line_indent_pt * (96.0 / 72.0);
                let space_before_px = para.space_before_pt * (96.0 / 72.0);
                let space_after_px = para.space_after_pt * (96.0 / 72.0);
                let avail_w = (content_w - left_indent_px - right_indent_px).max(120.0);

                let lines = wrap_cjk_mixed_lines(&para.text, avail_w, font_px, first_indent_px);
                let block_h = space_before_px + lines.len() as f32 * line_h + space_after_px;

                let cur_page = pages.last().unwrap();
                let need_break = (para.page_break_before && !cur_page.blocks.is_empty())
                    || (!cur_page.blocks.is_empty() && cur_page.used_height_px + block_h > content_h);

                if need_break {
                    if pages.len() >= limit {
                        has_more_pages = true;
                        break;
                    }
                    let next_no = pages.len() + 1;
                    pages.push(DocPage {
                        page_number: next_no,
                        blocks: Vec::new(),
                        used_height_px: 0.0,
                    });
                }

                let start_line_in_doc = total_lines + 1;
                total_lines += lines.len();

                let page = pages.last_mut().unwrap();
                page.used_height_px += block_h;
                page.blocks.push(PageBlock::Paragraph {
                    para: para.clone(),
                    lines,
                    start_line_in_doc,
                    height_px: block_h,
                });
            }
            BodyBlockView::Table(table) => {
                let block_h = estimate_table_height_px(table) + 12.0;
                let cur_page = pages.last().unwrap();
                if !cur_page.blocks.is_empty() && cur_page.used_height_px + block_h > content_h {
                    if pages.len() >= limit {
                        has_more_pages = true;
                        break;
                    }
                    let next_no = pages.len() + 1;
                    pages.push(DocPage {
                        page_number: next_no,
                        blocks: Vec::new(),
                        used_height_px: 0.0,
                    });
                }
                let page = pages.last_mut().unwrap();
                page.used_height_px += block_h;
                page.blocks.push(PageBlock::Table {
                    table: table.clone(),
                    height_px: block_h,
                });
            }
        }
        processed_blocks += 1;
    }

    let estimated_total_pages = if has_more_pages && processed_blocks > 0 {
        let ratio = blocks.len() as f32 / processed_blocks as f32;
        ((pages.len() as f32 * ratio).ceil() as usize).max(pages.len() + 1)
    } else {
        pages.len()
    };

    LazyPageLayout {
        pages,
        has_more_pages,
        estimated_total_pages,
        total_lines: total_lines.max(1),
    }
}

/// 对有序文档正文块执行按需懒分页（默认 A4 尺寸快捷入口，兼容既有调用）。
pub fn paginate_lazy(
    blocks: &[BodyBlockView],
    margins: PageMargins,
    max_pages: usize,
) -> LazyPageLayout {
    paginate_lazy_with_setup(
        blocks,
        PageSetup {
            width_px: A4_WIDTH_PX,
            height_px: A4_HEIGHT_PX,
            margins,
            doc_grid_line_pitch_pt: None,
        },
        max_pages,
    )
}

/// 根据已排版结果反查指定活动段落与列偏移对应的精确页码、行号与列号。
pub fn locate_paragraph_cursor(
    layout: &LazyPageLayout,
    active_para: usize,
    char_col: usize,
) -> CursorLocation {
    for page in &layout.pages {
        for block in &page.blocks {
            if let PageBlock::Paragraph {
                para,
                start_line_in_doc,
                ..
            } = block
                && para.index == active_para
            {
                return CursorLocation {
                    page: page.page_number,
                    total_pages: layout.estimated_total_pages,
                    section: 1,
                    line: *start_line_in_doc,
                    col: char_col + 1,
                };
            }
        }
    }
    CursorLocation {
        page: layout.pages.len().max(1),
        total_pages: layout.estimated_total_pages.max(1),
        section: 1,
        line: layout.total_lines.max(1),
        col: char_col + 1,
    }
}
