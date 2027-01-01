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
    /// 嵌入式表格块（支持长表格跨页按行拆分，通过 `row_range` 指定本页渲染行区间）。
    Table {
        /// 表格渲染快照。
        table: TableView,
        /// 本页包含的行范围（半开区间 `start..end`）。
        row_range: std::ops::Range<usize>,
        /// 本表格片段占据的视觉高度（逻辑像素）。
        height_px: f32,
    },
    /// 浮动文本框块。
    TextBox {
        /// 文本框正文。
        text: String,
        /// 文本框占据的视觉高度（逻辑像素）。
        height_px: f32,
    },
    /// 结构化内容控件块（如 `<w:sdt>` 自动目录 TOC 等，保持只读富文本展示与真实分页）。
    ContentControl {
        /// 内容控件内部的只读富文本段落列表。
        paragraphs: Vec<ParagraphView>,
        /// 占据的视觉高度（逻辑像素）。
        height_px: f32,
    },
}

/// 单页 A4 排版结果。
#[derive(Debug, Clone, PartialEq)]
pub struct DocPage {
    /// 1 起始页码。
    pub page_number: usize,
    /// 本页包含的段落、表格与文本框块序列。
    pub blocks: Vec<PageBlock>,
    /// 多栏排版时各后续栏在 `blocks` 中的起始下标（单栏为空）。
    pub column_breaks: Vec<usize>,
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
    // Word / WPS 中文文档网格规则：先确定 1 倍单行自然行高占据的网格整数倍，再乘以多倍行距系数
    // （例如 12pt 小四在 15.6pt 网格下：单倍 = 15.6pt，1.5 倍 = 23.4pt，避免先乘 1.5 再向上取整膨胀到 31.2pt）
    let single_pt = if snap_to_grid
        && let Some(pitch) = doc_grid_line_pitch_pt
        && pitch >= 8.0
    {
        (natural_single_pt / pitch).ceil().max(1.0) * pitch
    } else {
        natural_single_pt
    };
    let final_pt = single_pt * mult;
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

/// 估算嵌入式表格单行在给定可用宽度下的逻辑像素高度（按真实中西文字符宽度与紧凑行内距估算，避免长表过度分页）。
#[inline]
pub fn estimate_table_row_height_px(table: &TableView, row_idx: usize, avail_w: f32) -> f32 {
    let Some(row) = table.rows.get(row_idx) else {
        return 20.0;
    };
    let styles = table.cell_styles.get(row_idx);
    let col_count = row.len().max(1);
    let total_grid_pt: f32 = table.col_widths_pt.iter().copied().sum();
    let mut max_h = 14.0f32;
    let mut grid_cursor = 0usize;

    for (c_idx, text) in row.iter().enumerate() {
        let cell_st = styles.and_then(|s| s.get(c_idx));
        let span = cell_st.map(|s| s.grid_span as usize).unwrap_or(1).max(1);
        let font_pt = cell_st.map(|s| s.font_size_pt).unwrap_or(10.0);
        let font_px = (font_pt * 96.0 / 72.0).clamp(9.0, 26.0);
        let cell_w = if total_grid_pt > 10.0 && grid_cursor < table.col_widths_pt.len() {
            let span_pt: f32 = table
                .col_widths_pt
                .iter()
                .skip(grid_cursor)
                .take(span)
                .copied()
                .sum();
            (avail_w * (span_pt / total_grid_pt)).max(32.0)
        } else {
            (avail_w * (span as f32 / col_count as f32)).max(36.0)
        };
        grid_cursor += span;

        let inner_w = (cell_w - 6.0).max(24.0);
        let mut lines = 0usize;
        for part in text.split('\n') {
            let line_w: f32 = part
                .chars()
                .map(|ch| estimate_char_width_px(ch, font_px))
                .sum();
            lines += (line_w / inner_w).ceil().max(1.0) as usize;
        }
        let text_h = lines.max(1) as f32 * (font_px * 1.12) + 3.0;
        let img_h: f32 = cell_st
            .map(|s| {
                s.images
                    .iter()
                    .map(|im| {
                        let scale = if im.width_px > inner_w && im.width_px > 1.0 {
                            inner_w / im.width_px
                        } else {
                            1.0
                        };
                        (im.height_px * scale).clamp(16.0, 200.0) + 4.0
                    })
                    .sum()
            })
            .unwrap_or(0.0);
        max_h = max_h.max(text_h + img_h);
    }
    max_h.min(440.0)
}

/// 估算嵌入式表格在页面中的总逻辑像素高度。
#[inline]
pub fn estimate_table_height_px(table: &TableView) -> f32 {
    if table.rows.is_empty() {
        return 36.0;
    }
    let mut total = 12.0f32;
    for r in 0..table.rows.len() {
        total += estimate_table_row_height_px(table, r, 540.0);
    }
    total
}

/// 按完整页面配置（真实 `.docx` 纸张尺寸、页边距、多栏布局、行内分页符、内嵌图片与 `w:docGrid` 文档网格）执行按需懒分页。
pub fn paginate_lazy_with_setup(
    blocks: &[BodyBlockView],
    setup: PageSetup,
    max_pages: usize,
) -> LazyPageLayout {
    let margins = setup.margins;
    let total_content_w = (setup.width_px - margins.left_px - margins.right_px).max(220.0);
    let col_count = setup.column_count.clamp(1, 4) as usize;
    let col_w = if col_count > 1 {
        ((total_content_w - setup.column_space_px * (col_count - 1) as f32) / col_count as f32)
            .max(140.0)
    } else {
        total_content_w
    };
    let content_h = (setup.height_px - margins.top_px - margins.bottom_px).max(260.0);
    let limit = max_pages.max(1);

    let mut pages = vec![DocPage {
        page_number: 1,
        blocks: Vec::new(),
        column_breaks: Vec::new(),
        used_height_px: 0.0,
    }];
    let mut cur_col_idx = 0usize;
    let mut cur_col_h = 0.0f32;
    let mut total_lines = 0usize;
    let mut processed_blocks = 0usize;
    let mut has_more_pages = false;
    let mut pending_hard_page_break = false;

    // 尝试前进至下一栏（多栏）或下一页；若触及懒分页页数上限则返回 false
    let advance_slot = |pages: &mut Vec<DocPage>,
                        cur_col_idx: &mut usize,
                        cur_col_h: &mut f32,
                        force_new_page: bool|
     -> bool {
        if !force_new_page && *cur_col_idx + 1 < col_count {
            *cur_col_idx += 1;
            *cur_col_h = 0.0;
            if let Some(page) = pages.last_mut() {
                page.column_breaks.push(page.blocks.len());
            }
            return true;
        }
        if pages.len() >= limit {
            return false;
        }
        let next_no = pages.len() + 1;
        pages.push(DocPage {
            page_number: next_no,
            blocks: Vec::new(),
            column_breaks: Vec::new(),
            used_height_px: 0.0,
        });
        *cur_col_idx = 0;
        *cur_col_h = 0.0;
        true
    };

    for block in blocks {
        if pending_hard_page_break {
            pending_hard_page_break = false;
            if !pages.last().unwrap().blocks.is_empty()
                && !advance_slot(&mut pages, &mut cur_col_idx, &mut cur_col_h, true)
            {
                has_more_pages = true;
                break;
            }
        }

        match block {
            BodyBlockView::Paragraph(para) => {
                let (font_px, line_h) =
                    paragraph_metrics_px_with_grid(para, setup.doc_grid_line_pitch_pt);
                let left_indent_px = (para.indent_left_pt + para.hanging_indent_pt) * (96.0 / 72.0);
                let right_indent_px = para.indent_right_pt * (96.0 / 72.0);
                let first_indent_px = para.first_line_indent_pt * (96.0 / 72.0);
                let space_before_px = para.space_before_pt * (96.0 / 72.0);
                let space_after_px = para.space_after_pt * (96.0 / 72.0);
                let marker_w = para
                    .list_marker
                    .as_ref()
                    .map(|m| (m.chars().count() as f32 * font_px * 0.65).clamp(14.0, 64.0))
                    .unwrap_or(0.0);
                let avail_w = (col_w - left_indent_px - right_indent_px - marker_w).max(100.0);

                let lines = wrap_cjk_mixed_lines(&para.text, avail_w, font_px, first_indent_px);
                let text_h = if para.text.is_empty() && !para.images.is_empty() {
                    0.0
                } else {
                    lines.len() as f32 * line_h
                };
                let max_img_h = (content_h * 0.82).max(180.0);
                // 按 flex-wrap 横排换行精确累加段内多图高度（避免同段横排多图被误算成竖排叠加溢出至下一页）
                let mut images_h = 0.0f32;
                let mut img_row_w = 0.0f32;
                let mut img_row_h = 0.0f32;
                let img_gap = 8.0f32;
                for im in &para.images {
                    let scale = (avail_w / im.width_px.max(1.0))
                        .min(max_img_h / im.height_px.max(1.0))
                        .min(1.0);
                    let dw = (im.width_px * scale).max(16.0);
                    let dh = (im.height_px * scale).max(16.0);
                    if img_row_w > 0.5 && img_row_w + img_gap + dw > avail_w {
                        images_h += img_row_h + img_gap;
                        img_row_w = dw;
                        img_row_h = dh;
                    } else {
                        img_row_w += if img_row_w > 0.5 { img_gap + dw } else { dw };
                        img_row_h = img_row_h.max(dh);
                    }
                }
                if img_row_h > 0.0 {
                    images_h += img_row_h + 8.0;
                }
                let block_h = space_before_px + text_h + images_h + space_after_px;

                let page_has_blocks = !pages.last().unwrap().blocks.is_empty();
                let col_has_blocks = cur_col_h > 0.5;
                // Word / WPS 排版规则：位于页首/栏首的段落自动折叠 `space_before`（避免首段远离上页边距）
                let eff_space_before = if col_has_blocks { space_before_px } else { 0.0 };
                let eff_block_h = eff_space_before + text_h + images_h + space_after_px;
                if para.page_break_before && page_has_blocks {
                    if !advance_slot(&mut pages, &mut cur_col_idx, &mut cur_col_h, true) {
                        has_more_pages = true;
                        break;
                    }
                } else if col_has_blocks && cur_col_h + eff_block_h > content_h {
                    if !advance_slot(&mut pages, &mut cur_col_idx, &mut cur_col_h, false) {
                        has_more_pages = true;
                        break;
                    }
                }

                let placed_h = if cur_col_h > 0.5 {
                    block_h
                } else {
                    text_h + images_h + space_after_px
                };
                let start_line_in_doc = total_lines + 1;
                total_lines += lines.len();

                cur_col_h += placed_h;
                let page = pages.last_mut().unwrap();
                page.used_height_px = page.used_height_px.max(cur_col_h);
                page.blocks.push(PageBlock::Paragraph {
                    para: para.clone(),
                    lines,
                    start_line_in_doc,
                    height_px: placed_h,
                });

                if para.page_break_after {
                    pending_hard_page_break = true;
                }
            }
            BodyBlockView::Table(table) => {
                let total_rows = table.rows.len();
                if total_rows == 0 {
                    let page = pages.last_mut().unwrap();
                    page.blocks.push(PageBlock::Table {
                        table: table.clone(),
                        row_range: 0..0,
                        height_px: 28.0,
                    });
                    cur_col_h += 28.0;
                    page.used_height_px = page.used_height_px.max(cur_col_h);
                } else {
                    // 按行精确估算高度并自动跨栏/跨页拆分长表格，彻底消除表格页底裁切
                    let mut row_start = 0usize;
                    let mut hit_limit = false;
                    while row_start < total_rows {
                        let mut chunk_h = 4.0f32;
                        let mut row_end = row_start;
                        while row_end < total_rows {
                            let rh = estimate_table_row_height_px(table, row_end, col_w);
                            if row_end > row_start && cur_col_h + chunk_h + rh > content_h {
                                break;
                            }
                            if row_end == row_start
                                && cur_col_h > 0.5
                                && cur_col_h + chunk_h + rh > content_h
                            {
                                break;
                            }
                            chunk_h += rh;
                            row_end += 1;
                        }

                        if row_end == row_start {
                            // 当前栏/页剩余空间连表首行也放不下：先切到下一栏/页
                            if !advance_slot(&mut pages, &mut cur_col_idx, &mut cur_col_h, false) {
                                hit_limit = true;
                                break;
                            }
                            continue;
                        }

                        cur_col_h += chunk_h;
                        let page = pages.last_mut().unwrap();
                        page.used_height_px = page.used_height_px.max(cur_col_h);
                        page.blocks.push(PageBlock::Table {
                            table: table.clone(),
                            row_range: row_start..row_end,
                            height_px: chunk_h,
                        });
                        row_start = row_end;

                        if row_start < total_rows
                            && !advance_slot(&mut pages, &mut cur_col_idx, &mut cur_col_h, false)
                        {
                            hit_limit = true;
                            break;
                        }
                    }
                    if hit_limit {
                        has_more_pages = true;
                        break;
                    }
                }
            }
            BodyBlockView::TextBox { text } => {
                let lines = wrap_cjk_mixed_lines(text, (col_w - 24.0).max(100.0), 14.0, 0.0);
                let block_h = lines.len().max(1) as f32 * 22.0 + 24.0;
                if cur_col_h > 0.5 && cur_col_h + block_h > content_h {
                    if !advance_slot(&mut pages, &mut cur_col_idx, &mut cur_col_h, false) {
                        has_more_pages = true;
                        break;
                    }
                }
                cur_col_h += block_h;
                let page = pages.last_mut().unwrap();
                page.used_height_px = page.used_height_px.max(cur_col_h);
                page.blocks.push(PageBlock::TextBox {
                    text: text.clone(),
                    height_px: block_h,
                });
            }
            BodyBlockView::ContentControl { paragraphs } => {
                let mut block_h = 4.0f32;
                let mut triggers_break_after = false;
                for p in paragraphs {
                    let (font_px, line_h) =
                        paragraph_metrics_px_with_grid(p, setup.doc_grid_line_pitch_pt);
                    let lines = wrap_cjk_mixed_lines(&p.text, col_w.max(100.0), font_px, 0.0);
                    block_h += p.space_before_pt * (96.0 / 72.0)
                        + lines.len().max(1) as f32 * line_h
                        + p.space_after_pt * (96.0 / 72.0);
                    if p.page_break_after {
                        triggers_break_after = true;
                    }
                }
                if cur_col_h > 0.5 && cur_col_h + block_h > content_h {
                    if !advance_slot(&mut pages, &mut cur_col_idx, &mut cur_col_h, false) {
                        has_more_pages = true;
                        break;
                    }
                }
                cur_col_h += block_h;
                let page = pages.last_mut().unwrap();
                page.used_height_px = page.used_height_px.max(cur_col_h);
                page.blocks.push(PageBlock::ContentControl {
                    paragraphs: paragraphs.clone(),
                    height_px: block_h,
                });
                if triggers_break_after {
                    pending_hard_page_break = true;
                }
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
            column_count: 1,
            column_space_px: 24.0,
            show_line_numbers: false,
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
    // 若活动段落尚未落入已渲染页（或文档以表格开头而尚未点击正文），优先回退到第 1 页而非末页
    CursorLocation {
        page: 1,
        total_pages: layout.estimated_total_pages.max(1),
        section: 1,
        line: 1,
        col: char_col + 1,
    }
}
