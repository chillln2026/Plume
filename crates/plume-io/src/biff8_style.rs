//! 旧版 Excel 97-2003（`.xls` BIFF8）二进制样式、列宽、行高、数字格式与初始活跃工作表提取器。
//!
//! `calamine` 仅提取 `.xls` 单元格的值、公式与合并区域，不包含字体、填充底色、边框、对齐、列宽行高与 `WINDOW1.activeTab`。
//! 本模块直接读取 OLE2 复合文档中的 `Workbook` 流，单遍解析标准 `[MS-XLS]` BIFF8 记录，
//! 为 Plume Office 还原完整的 `.xls` 视觉排版效果。

use std::io::Read;
use std::path::Path;

use plume_core::{
    BorderEdge, BorderLineStyle, Borders, CellStyle, ColorRgb, HorizontalAlign, VerticalAlign,
};
use rustc_hash::FxHashMap;

/// 单条列宽定义（来自 BIFF8 `COLINFO` 记录）。
#[derive(Debug, Clone, Copy)]
pub struct Biff8ColWidth {
    pub min_col: u32,
    pub max_col: u32,
    /// Excel 字符宽单位（`coldx / 256.0`）。
    pub width_chars: f64,
    pub hidden: bool,
}

/// 单条行高定义（来自 BIFF8 `ROW` 记录）。
#[derive(Debug, Clone, Copy)]
pub struct Biff8RowHeight {
    pub row: u32,
    /// 行高磅值（`twips / 20.0`）。
    pub height_pt: f64,
    pub custom: bool,
    pub hidden: bool,
}

/// 单个 `.xls` BIFF8 内嵌浮动图片（来自 `MSODRAWINGGROUP` BLIP 池与工作表 `MSODRAWING` `ClientAnchor`）。
#[derive(Debug, Clone)]
pub struct Biff8DrawingItem {
    pub from_col: u32,
    pub from_row: u32,
    pub to_col: u32,
    pub to_row: u32,
    /// 原始图片字节（PNG / JPEG / WMF / EMF 等）。
    pub bytes: Vec<u8>,
}

/// 单个工作表提取出的 BIFF8 样式与几何信息。
#[derive(Debug, Clone, Default)]
pub struct Biff8SheetStyles {
    pub name: String,
    pub col_widths: Vec<Biff8ColWidth>,
    pub row_heights: Vec<Biff8RowHeight>,
    /// 非默认样式的单元格 `(row, col, xf_index)` 稀疏列表。
    pub cell_xfs: Vec<(u32, u32, u16)>,
    /// 工作表内嵌浮动图片列表。
    pub drawings: Vec<Biff8DrawingItem>,
}

/// 整本 `.xls` 工作簿的 BIFF8 样式解析结果。
#[derive(Debug, Clone, Default)]
pub struct Biff8WorkbookStyles {
    /// 初始打开时应默认激活的工作表索引（来自 `WINDOW1.itabCur`）。
    pub active_tab: usize,
    /// 按 `xf_index` 对齐的内部 [`CellStyle`] 样式池。
    pub xfs: Vec<CellStyle>,
    /// 标记每个 `xf_index` 是否包含任意非默认视觉/数字格式属性。
    pub xf_has_visual: Vec<bool>,
    /// 各工作表对应的列宽、行高与单元格样式映射。
    pub sheets: Vec<Biff8SheetStyles>,
}

/// 仅快速读取 `.xls` 的初始激活工作表索引（`WINDOW1.itabCur`）与各工作表内嵌图片（用于 UI 辅助层装载）。
pub fn biff8_active_tab_and_drawings_from_path(
    path: &Path,
) -> Option<(usize, Vec<Vec<Biff8DrawingItem>>)> {
    let stream = read_workbook_stream(path)?;
    let mut pos = 0usize;
    let mut active_tab: Option<usize> = None;
    let mut bound_sheets: Vec<RawBoundSheet> = Vec::new();
    let mut dgg_buf: Vec<u8> = Vec::new();
    let mut last_was_dgg = false;

    while pos + 4 <= stream.len() {
        let rec_id = u16::from_le_bytes([stream[pos], stream[pos + 1]]);
        let rec_len = u16::from_le_bytes([stream[pos + 2], stream[pos + 3]]) as usize;
        pos += 4;
        if pos + rec_len > stream.len() {
            break;
        }
        let data = &stream[pos..pos + rec_len];
        pos += rec_len;

        match rec_id {
            0x003D if data.len() >= 12 => {
                active_tab = Some(u16::from_le_bytes([data[10], data[11]]) as usize);
                last_was_dgg = false;
            }
            0x0085 if data.len() >= 8 => {
                let offset = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize;
                let hidden = data[4] != 0;
                let dt = data[5];
                if dt == 0 {
                    let cch = data[6] as usize;
                    let name = decode_biff8_short_string(&data[7..], cch)
                        .unwrap_or_else(|| format!("Sheet{}", bound_sheets.len() + 1));
                    bound_sheets.push(RawBoundSheet {
                        offset,
                        hidden,
                        name,
                    });
                }
                last_was_dgg = false;
            }
            0x00EB => {
                // MSODRAWINGGROUP
                dgg_buf.extend_from_slice(data);
                last_was_dgg = true;
            }
            0x003C if last_was_dgg => {
                // CONTINUE following MSODRAWINGGROUP
                dgg_buf.extend_from_slice(data);
            }
            0x000A => break,
            _ => last_was_dgg = false,
        }
    }

    let first_visible = bound_sheets.iter().position(|s| !s.hidden).unwrap_or(0);
    let resolved_active = active_tab
        .filter(|&i| i < bound_sheets.len())
        .unwrap_or(first_visible);

    let blips = if dgg_buf.is_empty() {
        Vec::new()
    } else {
        extract_escher_blips(&dgg_buf)
    };

    let mut per_sheet_drawings = Vec::with_capacity(bound_sheets.len());
    for bs in &bound_sheets {
        if blips.is_empty() {
            per_sheet_drawings.push(Vec::new());
        } else {
            per_sheet_drawings.push(extract_sheet_biff8_drawings(&stream, bs.offset, &blips));
        }
    }
    Some((resolved_active, per_sheet_drawings))
}

/// 仅快速读取 `.xls` 的初始激活工作表索引（`WINDOW1.itabCur`）。
pub fn biff8_active_tab_from_path(path: &Path) -> Option<usize> {
    biff8_active_tab_and_drawings_from_path(path).map(|(tab, _)| tab)
}

/// 解析 `.xls` BIFF8 完整样式表、调色板、字体、数字格式、列宽、行高及单元格样式索引。
pub fn parse_biff8_styles_from_path(path: &Path) -> Option<Biff8WorkbookStyles> {
    let stream = read_workbook_stream(path)?;
    parse_biff8_workbook_stream(&stream)
}

fn read_workbook_stream(path: &Path) -> Option<Vec<u8>> {
    let mut comp = cfb::open(path).ok()?;
    let stream_name = if comp.exists("/Workbook") {
        "/Workbook"
    } else if comp.exists("/WORKBOOK") {
        "/WORKBOOK"
    } else if comp.exists("/Book") {
        "/Book"
    } else {
        return None;
    };
    let mut s = comp.open_stream(stream_name).ok()?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).ok()?;
    if buf.len() < 16 {
        return None;
    }
    Some(buf)
}

#[derive(Debug, Clone)]
struct Biff8Font {
    name: String,
    height_tenth_pt: u16,
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    color_idx: u16,
}

impl Default for Biff8Font {
    fn default() -> Self {
        Self {
            name: "SimSun".to_string(),
            height_tenth_pt: 110,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            color_idx: 0x7FFF,
        }
    }
}

#[derive(Debug, Clone)]
struct RawBoundSheet {
    offset: usize,
    hidden: bool,
    name: String,
}

#[derive(Debug, Clone)]
struct RawXf {
    font_idx: u16,
    fmt_idx: u16,
    h_align: u8,
    wrap: bool,
    v_align: u8,
    left_style: u8,
    right_style: u8,
    top_style: u8,
    bottom_style: u8,
    left_color: u16,
    right_color: u16,
    top_color: u16,
    bottom_color: u16,
    fill_pattern: u8,
    fill_fg_color: u16,
    fill_bg_color: u16,
}

fn parse_biff8_workbook_stream(stream: &[u8]) -> Option<Biff8WorkbookStyles> {
    let mut palette = default_biff8_palette();
    let mut fonts: Vec<Biff8Font> = Vec::new();
    let mut formats: FxHashMap<u16, String> = FxHashMap::default();
    let mut raw_xfs: Vec<RawXf> = Vec::new();
    let mut bound_sheets: Vec<RawBoundSheet> = Vec::new();
    let mut active_tab: Option<usize> = None;

    // 1. 解析 Workbook Globals 子流
    let mut pos = 0usize;
    let mut seen_bof = false;
    while pos + 4 <= stream.len() {
        let rec_id = u16::from_le_bytes([stream[pos], stream[pos + 1]]);
        let rec_len = u16::from_le_bytes([stream[pos + 2], stream[pos + 3]]) as usize;
        pos += 4;
        if pos + rec_len > stream.len() {
            break;
        }
        let data = &stream[pos..pos + rec_len];
        pos += rec_len;

        match rec_id {
            0x0809 => {
                // BOF: 仅接受 BIFF8 (vers == 0x0600)
                if !seen_bof {
                    if data.len() >= 2 {
                        let vers = u16::from_le_bytes([data[0], data[1]]);
                        if vers != 0x0600 {
                            return None;
                        }
                    }
                    seen_bof = true;
                }
            }
            0x003D if data.len() >= 12 => {
                // WINDOW1
                active_tab = Some(u16::from_le_bytes([data[10], data[11]]) as usize);
            }
            0x0092 if data.len() >= 2 => {
                // PALETTE
                let count = u16::from_le_bytes([data[0], data[1]]) as usize;
                for i in 0..count {
                    let off = 2 + i * 4;
                    if off + 3 <= data.len() && 8 + i < palette.len() {
                        palette[8 + i] = ColorRgb::rgb(data[off], data[off + 1], data[off + 2]);
                    }
                }
            }
            0x0031 if data.len() >= 16 => {
                // FONT（BIFF8 规范：索引 4 永久跳过，第 5 条 FONT 记录索引为 5）
                if fonts.len() == 4 {
                    fonts.push(Biff8Font::default());
                }
                let dy_height = u16::from_le_bytes([data[0], data[1]]);
                let grbit = u16::from_le_bytes([data[2], data[3]]);
                let icv = u16::from_le_bytes([data[4], data[5]]);
                let bls = u16::from_le_bytes([data[6], data[7]]);
                let uls = data[10];
                let cch = data[14] as usize;
                let name = decode_biff8_short_string(&data[15..], cch)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "SimSun".to_string());
                fonts.push(Biff8Font {
                    name,
                    height_tenth_pt: ((dy_height as u32 * 10) / 20).clamp(60, 720) as u16,
                    bold: bls >= 600,
                    italic: (grbit & 0x0002) != 0,
                    underline: uls != 0,
                    strikethrough: (grbit & 0x0008) != 0,
                    color_idx: icv,
                });
            }
            0x041E if data.len() >= 5 => {
                // FORMAT
                let ifmt = u16::from_le_bytes([data[0], data[1]]);
                let cch = u16::from_le_bytes([data[2], data[3]]) as usize;
                if let Some(fmt_str) = decode_biff8_unicode_string(&data[4..], cch) {
                    formats.insert(ifmt, fmt_str);
                }
            }
            0x00E0 if data.len() >= 20 => {
                // XF (BIFF8 20 bytes)
                let font_idx = u16::from_le_bytes([data[0], data[1]]);
                let fmt_idx = u16::from_le_bytes([data[2], data[3]]);
                let align = u16::from_le_bytes([data[6], data[7]]);
                let border1 = u32::from_le_bytes([data[10], data[11], data[12], data[13]]);
                let border2 = u32::from_le_bytes([data[14], data[15], data[16], data[17]]);
                let fill_colors = u16::from_le_bytes([data[18], data[19]]);

                raw_xfs.push(RawXf {
                    font_idx,
                    fmt_idx,
                    h_align: (align & 0x0007) as u8,
                    wrap: (align & 0x0008) != 0,
                    v_align: ((align >> 4) & 0x0007) as u8,
                    left_style: (border1 & 0x0F) as u8,
                    right_style: ((border1 >> 4) & 0x0F) as u8,
                    top_style: ((border1 >> 8) & 0x0F) as u8,
                    bottom_style: ((border1 >> 12) & 0x0F) as u8,
                    left_color: ((border1 >> 16) & 0x7F) as u16,
                    right_color: ((border1 >> 23) & 0x7F) as u16,
                    top_color: (border2 & 0x7F) as u16,
                    bottom_color: ((border2 >> 7) & 0x7F) as u16,
                    fill_pattern: ((border2 >> 26) & 0x3F) as u8,
                    fill_fg_color: fill_colors & 0x7F,
                    fill_bg_color: (fill_colors >> 7) & 0x7F,
                });
            }
            0x0085 if data.len() >= 8 => {
                // BOUNDSHEET
                let offset = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize;
                let hidden = data[4] != 0;
                let dt = data[5];
                if dt == 0 {
                    let cch = data[6] as usize;
                    let name = decode_biff8_short_string(&data[7..], cch)
                        .unwrap_or_else(|| format!("Sheet{}", bound_sheets.len() + 1));
                    bound_sheets.push(RawBoundSheet {
                        offset,
                        hidden,
                        name,
                    });
                }
            }
            0x000A => break, // EOF
            _ => {}
        }
    }

    if !seen_bof || bound_sheets.is_empty() {
        return None;
    }

    // 2. 将全部 RawXf 映射为 CellStyle 池，并标注哪些 XF 携带可见样式或非 General 数字格式
    let mut xfs = Vec::with_capacity(raw_xfs.len());
    let mut xf_has_visual = Vec::with_capacity(raw_xfs.len());

    let default_font_height = fonts.first().map(|f| f.height_tenth_pt).unwrap_or(110);
    for rxf in &raw_xfs {
        let fnt = fonts.get(rxf.font_idx as usize).cloned().unwrap_or_default();
        let text_color = resolve_biff8_color(rxf.font_idx_color(&fnt), &palette);

        let fill_color = if rxf.fill_pattern == 1 {
            // Solid 实心填充使用 icvFore
            resolve_biff8_fill_color(rxf.fill_fg_color, &palette)
        } else if rxf.fill_pattern > 1 {
            // 网格/阴影图案优先取背景色或前景色
            resolve_biff8_fill_color(rxf.fill_bg_color, &palette)
                .or_else(|| resolve_biff8_fill_color(rxf.fill_fg_color, &palette))
        } else {
            None
        };

        let borders = Borders {
            top: biff8_border_edge(rxf.top_style, rxf.top_color, &palette),
            bottom: biff8_border_edge(rxf.bottom_style, rxf.bottom_color, &palette),
            left: biff8_border_edge(rxf.left_style, rxf.left_color, &palette),
            right: biff8_border_edge(rxf.right_style, rxf.right_color, &palette),
        };

        let h_align = match rxf.h_align {
            1 => HorizontalAlign::Left,
            2 | 6 => HorizontalAlign::Center,
            3 => HorizontalAlign::Right,
            5 | 7 => HorizontalAlign::Justify,
            _ => HorizontalAlign::General,
        };
        let v_align = match rxf.v_align {
            0 => VerticalAlign::Top,
            2 => VerticalAlign::Bottom,
            _ => VerticalAlign::Middle,
        };

        let number_format = resolve_biff8_numfmt(rxf.fmt_idx, &formats);

        let has_visual = fill_color.is_some()
            || !borders.is_empty()
            || fnt.bold
            || fnt.italic
            || fnt.underline
            || fnt.strikethrough
            || text_color.is_some()
            || fnt.height_tenth_pt != default_font_height
            || h_align != HorizontalAlign::General
            || rxf.wrap
            || number_format.is_some();

        xfs.push(CellStyle {
            font_family: fnt.name,
            font_size_tenth_pt: fnt.height_tenth_pt,
            bold: fnt.bold,
            italic: fnt.italic,
            underline: fnt.underline,
            strikethrough: fnt.strikethrough,
            text_color,
            fill_color,
            h_align,
            v_align,
            wrap_text: rxf.wrap,
            borders,
            number_format,
        });
        xf_has_visual.push(has_visual);
    }

    // 3. 逐工作表子流解析 COLINFO / ROW / 单元格 XF 索引
    let mut sheets = Vec::with_capacity(bound_sheets.len());
    for bs in &bound_sheets {
        let sheet_style = parse_biff8_sheet_substream(stream, bs, &xf_has_visual);
        sheets.push(sheet_style);
    }

    let first_visible = bound_sheets.iter().position(|s| !s.hidden).unwrap_or(0);
    let resolved_active = active_tab
        .filter(|&i| i < sheets.len())
        .unwrap_or(first_visible);

    Some(Biff8WorkbookStyles {
        active_tab: resolved_active,
        xfs,
        xf_has_visual,
        sheets,
    })
}

impl RawXf {
    #[inline]
    fn font_idx_color(&self, fnt: &Biff8Font) -> u16 {
        let _ = self;
        fnt.color_idx
    }
}

fn parse_biff8_sheet_substream(
    stream: &[u8],
    bs: &RawBoundSheet,
    xf_has_visual: &[bool],
) -> Biff8SheetStyles {
    const MAX_STYLED_CELLS_PER_SHEET: usize = 120_000;
    let mut out = Biff8SheetStyles {
        name: bs.name.clone(),
        ..Biff8SheetStyles::default()
    };
    if bs.offset + 4 > stream.len() {
        return out;
    }

    let mut pos = bs.offset;
    let mut bof_depth = 0u32;

    while pos + 4 <= stream.len() {
        let rec_id = u16::from_le_bytes([stream[pos], stream[pos + 1]]);
        let rec_len = u16::from_le_bytes([stream[pos + 2], stream[pos + 3]]) as usize;
        pos += 4;
        if pos + rec_len > stream.len() {
            break;
        }
        let data = &stream[pos..pos + rec_len];
        pos += rec_len;

        if rec_id == 0x0809 {
            bof_depth += 1;
            continue;
        }
        if rec_id == 0x000A {
            if bof_depth <= 1 {
                break;
            }
            bof_depth -= 1;
            continue;
        }
        if bof_depth != 1 {
            continue;
        }

        match rec_id {
            0x007D if data.len() >= 10 => {
                // COLINFO
                let col_first = u16::from_le_bytes([data[0], data[1]]) as u32;
                let col_last = (u16::from_le_bytes([data[2], data[3]]) as u32)
                    .min(col_first.saturating_add(255));
                let coldx = u16::from_le_bytes([data[4], data[5]]);
                let grbit = u16::from_le_bytes([data[8], data[9]]);
                let hidden = (grbit & 0x0001) != 0;
                let width_chars = (coldx as f64 / 256.0).clamp(1.0, 255.0);
                out.col_widths.push(Biff8ColWidth {
                    min_col: col_first,
                    max_col: col_last,
                    width_chars,
                    hidden,
                });
            }
            0x0208 if data.len() >= 14 => {
                // ROW
                let rw = u16::from_le_bytes([data[0], data[1]]) as u32;
                let miy_rw = u16::from_le_bytes([data[6], data[7]]);
                let grbit = u16::from_le_bytes([data[12], data[13]]);
                let is_default_h = (miy_rw & 0x8000) != 0;
                let height_pt = (miy_rw & 0x7FFF) as f64 / 20.0;
                let hidden = (grbit & 0x0020) != 0;
                let custom = (grbit & 0x0040) != 0;
                if hidden || (!is_default_h && height_pt > 0.5 && (custom || (height_pt - 15.0).abs() > 0.8)) {
                    out.row_heights.push(Biff8RowHeight {
                        row: rw,
                        height_pt,
                        custom,
                        hidden,
                    });
                }
            }
            // 单单元格记录：NUMBER(0x0203) RK(0x027E) LABELSST(0x00FD) LABEL(0x0204) FORMULA(0x0006) BOOLERR(0x0205) BLANK(0x0201)
            0x0203 | 0x027E | 0x00FD | 0x0204 | 0x0006 | 0x0205 | 0x0201 if data.len() >= 6 => {
                if out.cell_xfs.len() < MAX_STYLED_CELLS_PER_SHEET {
                    let rw = u16::from_le_bytes([data[0], data[1]]) as u32;
                    let col = u16::from_le_bytes([data[2], data[3]]) as u32;
                    let ixfe = u16::from_le_bytes([data[4], data[5]]);
                    if xf_has_visual.get(ixfe as usize).copied().unwrap_or(false) {
                        out.cell_xfs.push((rw, col, ixfe));
                    }
                }
            }
            // MULRK (0x00BD): rw(2) + colFirst(2) + N * [ixfe(2) + rk(4)] + colLast(2)
            0x00BD if data.len() >= 12 => {
                let rw = u16::from_le_bytes([data[0], data[1]]) as u32;
                let col_first = u16::from_le_bytes([data[2], data[3]]) as u32;
                let col_last =
                    u16::from_le_bytes([data[data.len() - 2], data[data.len() - 1]]) as u32;
                let count = col_last.saturating_sub(col_first) + 1;
                for i in 0..count {
                    let off = 4 + (i as usize) * 6;
                    if off + 6 > data.len() - 2 || out.cell_xfs.len() >= MAX_STYLED_CELLS_PER_SHEET
                    {
                        break;
                    }
                    let ixfe = u16::from_le_bytes([data[off], data[off + 1]]);
                    if xf_has_visual.get(ixfe as usize).copied().unwrap_or(false) {
                        out.cell_xfs.push((rw, col_first + i, ixfe));
                    }
                }
            }
            // MULBLANK (0x00BE): rw(2) + colFirst(2) + N * [ixfe(2)] + colLast(2)
            0x00BE if data.len() >= 8 => {
                let rw = u16::from_le_bytes([data[0], data[1]]) as u32;
                let col_first = u16::from_le_bytes([data[2], data[3]]) as u32;
                let col_last =
                    u16::from_le_bytes([data[data.len() - 2], data[data.len() - 1]]) as u32;
                let count = col_last.saturating_sub(col_first) + 1;
                for i in 0..count {
                    let off = 4 + (i as usize) * 2;
                    if off + 2 > data.len() - 2 || out.cell_xfs.len() >= MAX_STYLED_CELLS_PER_SHEET
                    {
                        break;
                    }
                    let ixfe = u16::from_le_bytes([data[off], data[off + 1]]);
                    if xf_has_visual.get(ixfe as usize).copied().unwrap_or(false) {
                        out.cell_xfs.push((rw, col_first + i, ixfe));
                    }
                }
            }
            _ => {}
        }
    }

    out
}

/// 解码 BIFF8 ShortXLUnicodeString（`flags` 字节 + Latin1 或 UTF-16LE 字符序列）。
fn decode_biff8_short_string(slice: &[u8], cch: usize) -> Option<String> {
    if slice.is_empty() || cch == 0 {
        return None;
    }
    let is_utf16 = (slice[0] & 0x01) != 0;
    let body = &slice[1..];
    if is_utf16 {
        if body.len() < cch * 2 {
            return None;
        }
        let u16s: Vec<u16> = body[..cch * 2]
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect();
        Some(String::from_utf16_lossy(&u16s))
    } else {
        if body.len() < cch {
            return None;
        }
        Some(body[..cch].iter().map(|&b| b as char).collect())
    }
}

/// 解码 BIFF8 XLUnicodeString（含可选 `fRichSt` / `fExtSt` 偏移头）。
fn decode_biff8_unicode_string(slice: &[u8], cch: usize) -> Option<String> {
    if slice.is_empty() || cch == 0 {
        return None;
    }
    let flags = slice[0];
    let is_utf16 = (flags & 0x01) != 0;
    let has_ext = (flags & 0x04) != 0;
    let has_rich = (flags & 0x08) != 0;
    let mut off = 1usize;
    if has_rich {
        off += 2;
    }
    if has_ext {
        off += 4;
    }
    if off >= slice.len() {
        return None;
    }
    let body = &slice[off..];
    if is_utf16 {
        if body.len() < cch * 2 {
            return None;
        }
        let u16s: Vec<u16> = body[..cch * 2]
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect();
        Some(String::from_utf16_lossy(&u16s))
    } else {
        if body.len() < cch {
            return None;
        }
        Some(body[..cch].iter().map(|&b| b as char).collect())
    }
}

fn biff8_border_edge(style_code: u8, color_idx: u16, palette: &[ColorRgb; 64]) -> BorderEdge {
    let style = match style_code {
        0 => return BorderEdge::default(),
        1 | 7 => BorderLineStyle::Thin,
        2 => BorderLineStyle::Medium,
        3 | 8..=13 => BorderLineStyle::Dashed,
        4 => BorderLineStyle::Dotted,
        5 => BorderLineStyle::Thick,
        6 => BorderLineStyle::Double,
        _ => BorderLineStyle::Thin,
    };
    let color = resolve_biff8_color(color_idx, palette);
    BorderEdge { style, color }
}

fn resolve_biff8_color(idx: u16, palette: &[ColorRgb; 64]) -> Option<ColorRgb> {
    if idx >= 64 {
        return None;
    }
    Some(palette[idx as usize])
}

fn resolve_biff8_fill_color(idx: u16, palette: &[ColorRgb; 64]) -> Option<ColorRgb> {
    if idx >= 64 {
        return None;
    }
    Some(palette[idx as usize])
}

/// 映射 BIFF8 内置与自定义数字格式码（返回 `None` 表示标准 General），并清洗 IronCalc 不支持的 `[DBNum*]` / `[$-LCID]` 前缀与悬空 `_`。
fn resolve_biff8_numfmt(fmt_idx: u16, custom: &FxHashMap<u16, String>) -> Option<String> {
    if let Some(s) = custom.get(&fmt_idx) {
        let cleaned = sanitize_biff8_numfmt(s);
        if !cleaned.is_empty() && !cleaned.eq_ignore_ascii_case("general") {
            return Some(cleaned);
        }
        return None;
    }
    let builtin = match fmt_idx {
        0 => return None,
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 => "$#,##0;($#,##0)",
        6 => "$#,##0;[Red]($#,##0)",
        7 => "$#,##0.00;($#,##0.00)",
        8 => "$#,##0.00;[Red]($#,##0.00)",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 => "yyyy-mm-dd",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 => "yyyy-mm-dd h:mm",
        37 => "#,##0;(#,##0)",
        38 => "#,##0;[Red](#,##0)",
        39 => "#,##0.00;(#,##0.00)",
        40 => "#,##0.00;[Red](#,##0.00)",
        44 => "_($* #,##0.00_);_($* (#,##0.00);_($* \"-\"??_);_(@_)",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mm:ss.0",
        49 => "@",
        _ => return None,
    };
    Some(builtin.to_string())
}

/// 清洗 BIFF8 数字格式字符串中 IronCalc 不支持的 `[DBNum*]` / `[$-LCID]` 本地化指令与末尾悬空 `_`。
fn sanitize_biff8_numfmt(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.trim().chars().collect();
    let mut i = 0usize;
    let mut in_quotes = false;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            in_quotes = !in_quotes;
            out.push(ch);
            i += 1;
            continue;
        }
        if !in_quotes && ch == '[' {
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == ']') {
                let inner: String = chars[i + 1..i + 1 + rel_end].iter().collect();
                let lower = inner.to_ascii_lowercase();
                let drop_bracket = lower.starts_with("dbnum")
                    || lower.starts_with("$-")
                    || lower.starts_with("$");
                if !drop_bracket {
                    out.push('[');
                    out.push_str(&inner);
                    out.push(']');
                }
                i += rel_end + 2;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    // 清理末尾悬空无占位字符的 `_`（如 `0.00_`）以及 `上午/下午` 为 `AM/PM`
    let mut cleaned = out.trim().trim_end_matches('_').to_string();
    if cleaned.contains("上午/下午") {
        cleaned = cleaned.replace("上午/下午", "AM/PM");
    }
    cleaned
}

/// 标准 `[MS-XLS]` BIFF8 64 色默认调色板（索引 0..7 EGA + 8..63 Excel 56 色盘）。
fn default_biff8_palette() -> [ColorRgb; 64] {
    const HEX: [u32; 64] = [
        0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, // 0..7
        0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, // 8..15
        0x800000, 0x008000, 0x000080, 0x808000, 0x800080, 0x008080, 0xC0C0C0, 0x808080, // 16..23
        0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, // 24..31
        0x000080, 0xFF00FF, 0xFFFF00, 0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF, // 32..39
        0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99, 0x99CCFF, 0xFF99CC, 0xCC99FF, 0xFFCC99, // 40..47
        0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600, 0x666699, 0x969696, // 48..55
        0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399, 0x333333, // 56..63
    ];
    let mut out = [ColorRgb::BLACK; 64];
    for (i, &c) in HEX.iter().enumerate() {
        out[i] = ColorRgb::from_u32_rgb(c);
    }
    out
}

// ==================== OfficeArt Escher 图片提取（MSODRAWINGGROUP + MSODRAWING） ====================

/// 从 `MSODRAWINGGROUP` 拼接的 Escher 字节流中按顺序提取 `BStoreContainer` 内的全部图像 BLIP（1 起始索引对应 `blips[pib - 1]`）。
fn extract_escher_blips(buf: &[u8]) -> Vec<Option<Vec<u8>>> {
    let mut blips = Vec::new();
    walk_escher_for_bstore(buf, &mut blips);
    blips
}

fn walk_escher_for_bstore(buf: &[u8], out: &mut Vec<Option<Vec<u8>>>) {
    let mut pos = 0usize;
    while pos + 8 <= buf.len() {
        let ver_inst = u16::from_le_bytes([buf[pos], buf[pos + 1]]);
        let rec_ver = ver_inst & 0x000F;
        let rec_type = u16::from_le_bytes([buf[pos + 2], buf[pos + 3]]);
        let rec_len = u32::from_le_bytes([buf[pos + 4], buf[pos + 5], buf[pos + 6], buf[pos + 7]])
            as usize;
        pos += 8;
        if pos + rec_len > buf.len() {
            break;
        }
        let payload = &buf[pos..pos + rec_len];
        pos += rec_len;

        match rec_type {
            0xF000 | 0xF001 => {
                // DggContainer / BStoreContainer
                walk_escher_for_bstore(payload, out);
            }
            0xF007 => {
                // OfficeArtFBSE: 36 字节固定头 + 可选名称 + 内嵌 OfficeArtBlip 记录
                if payload.len() > 36 {
                    let cb_name = payload[33] as usize;
                    let blip_off = 36 + cb_name;
                    let img = if blip_off + 8 <= payload.len() {
                        extract_single_blip(&payload[blip_off..])
                    } else {
                        None
                    };
                    out.push(img);
                } else {
                    out.push(None);
                }
            }
            _ if rec_ver == 0x0F => {
                walk_escher_for_bstore(payload, out);
            }
            _ => {}
        }
    }
}

fn extract_single_blip(buf: &[u8]) -> Option<Vec<u8>> {
    if buf.len() < 8 {
        return None;
    }
    let ver_inst = u16::from_le_bytes([buf[0], buf[1]]);
    let inst = ver_inst >> 4;
    let rec_type = u16::from_le_bytes([buf[2], buf[3]]);
    let rec_len = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as usize;
    let payload = buf.get(8..8 + rec_len.min(buf.len() - 8))?;

    match rec_type {
        // JPEG (0xF01D / 0xF02A) / PNG (0xF01E) / DIB (0xF01F)
        0xF01D | 0xF01E | 0xF02A => {
            let has_two_uids = matches!(inst, 0x46B | 0x6E1 | 0x6E3 | 0x46D);
            let skip = if has_two_uids { 33 } else { 17 };
            if payload.len() > skip + 8 {
                let slice = &payload[skip..];
                if slice.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
                    || slice.starts_with(&[0xFF, 0xD8, 0xFF])
                {
                    return Some(slice.to_vec());
                }
            }
            // 在前 64 字节头部内精确扫描 PNG / JPEG 魔数，彻底规避不同版本 OfficeArt UID 长度变体
            let scan_end = payload.len().min(96);
            if let Some(p) = payload[..scan_end]
                .windows(8)
                .position(|w| w == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
            {
                return Some(payload[p..].to_vec());
            }
            if let Some(p) = payload[..scan_end]
                .windows(3)
                .position(|w| w == [0xFF, 0xD8, 0xFF])
            {
                return Some(payload[p..].to_vec());
            }
            None
        }
        _ => None,
    }
}

/// 从工作表子流的全部 `MSODRAWING`（`0x00EC`）+ `CONTINUE` 记录中提取图片形状锚点并匹配 BLIP 字节流。
fn extract_sheet_biff8_drawings(
    stream: &[u8],
    sheet_offset: usize,
    blips: &[Option<Vec<u8>>],
) -> Vec<Biff8DrawingItem> {
    if sheet_offset + 4 > stream.len() {
        return Vec::new();
    }
    let mut dg_buf = Vec::new();
    let mut pos = sheet_offset;
    let mut bof_depth = 0u32;
    let mut last_was_dg = false;

    while pos + 4 <= stream.len() {
        let rec_id = u16::from_le_bytes([stream[pos], stream[pos + 1]]);
        let rec_len = u16::from_le_bytes([stream[pos + 2], stream[pos + 3]]) as usize;
        pos += 4;
        if pos + rec_len > stream.len() {
            break;
        }
        let data = &stream[pos..pos + rec_len];
        pos += rec_len;

        if rec_id == 0x0809 {
            bof_depth += 1;
            last_was_dg = false;
            continue;
        }
        if rec_id == 0x000A {
            if bof_depth <= 1 {
                break;
            }
            bof_depth -= 1;
            last_was_dg = false;
            continue;
        }
        if bof_depth != 1 {
            continue;
        }

        match rec_id {
            0x00EC => {
                dg_buf.extend_from_slice(data);
                last_was_dg = true;
            }
            0x003C if last_was_dg => {
                dg_buf.extend_from_slice(data);
            }
            _ => last_was_dg = false,
        }
    }

    if dg_buf.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    walk_escher_for_shapes(&dg_buf, blips, &mut out);
    out
}

fn walk_escher_for_shapes(
    buf: &[u8],
    blips: &[Option<Vec<u8>>],
    out: &mut Vec<Biff8DrawingItem>,
) {
    let mut pos = 0usize;
    while pos + 8 <= buf.len() {
        let ver_inst = u16::from_le_bytes([buf[pos], buf[pos + 1]]);
        let rec_ver = ver_inst & 0x000F;
        let rec_type = u16::from_le_bytes([buf[pos + 2], buf[pos + 3]]);
        let rec_len = u32::from_le_bytes([buf[pos + 4], buf[pos + 5], buf[pos + 6], buf[pos + 7]])
            as usize;
        pos += 8;
        if pos + rec_len > buf.len() {
            break;
        }
        let payload = &buf[pos..pos + rec_len];
        pos += rec_len;

        if rec_type == 0xF004 {
            // OfficeArtSpContainer：提取 FOPT 中的 pib（属性 ID 0x0104）与 ClientAnchor（0xF010）
            let mut pib: Option<u32> = None;
            let mut anchor: Option<(u32, u32, u32, u32)> = None;
            let mut sp_pos = 0usize;
            while sp_pos + 8 <= payload.len() {
                let s_vi = u16::from_le_bytes([payload[sp_pos], payload[sp_pos + 1]]);
                let s_inst = s_vi >> 4;
                let s_type = u16::from_le_bytes([payload[sp_pos + 2], payload[sp_pos + 3]]);
                let s_len = u32::from_le_bytes([
                    payload[sp_pos + 4],
                    payload[sp_pos + 5],
                    payload[sp_pos + 6],
                    payload[sp_pos + 7],
                ]) as usize;
                sp_pos += 8;
                if sp_pos + s_len > payload.len() {
                    break;
                }
                let s_data = &payload[sp_pos..sp_pos + s_len];
                sp_pos += s_len;

                match s_type {
                    0xF00B | 0xF121 => {
                        // FOPT / SecondaryFOPT: s_inst 条 6 字节属性
                        let count = (s_inst as usize).min(s_data.len() / 6);
                        for i in 0..count {
                            let off = i * 6;
                            let pid = u16::from_le_bytes([s_data[off], s_data[off + 1]]) & 0x3FFF;
                            let val = u32::from_le_bytes([
                                s_data[off + 2],
                                s_data[off + 3],
                                s_data[off + 4],
                                s_data[off + 5],
                            ]);
                            if pid == 0x0104 && val >= 1 {
                                pib = Some(val);
                            }
                        }
                    }
                    0xF010 if s_data.len() >= 18 => {
                        // Excel ClientAnchor (18 bytes)
                        let c1 = u16::from_le_bytes([s_data[2], s_data[3]]) as u32;
                        let r1 = u16::from_le_bytes([s_data[6], s_data[7]]) as u32;
                        let c2 = u16::from_le_bytes([s_data[10], s_data[11]]) as u32;
                        let r2 = u16::from_le_bytes([s_data[14], s_data[15]]) as u32;
                        anchor = Some((c1, r1, c2.max(c1 + 1), r2.max(r1 + 1)));
                    }
                    _ => {}
                }
            }
            if let (Some(p_idx), Some((c1, r1, c2, r2))) = (pib, anchor)
                && let Some(Some(img_bytes)) = blips.get((p_idx - 1) as usize)
            {
                out.push(Biff8DrawingItem {
                    from_col: c1,
                    from_row: r1,
                    to_col: c2,
                    to_row: r2,
                    bytes: img_bytes.clone(),
                });
            }
        } else if rec_ver == 0x0F || matches!(rec_type, 0xF002 | 0xF003) {
            walk_escher_for_shapes(payload, blips, out);
        }
    }
}
