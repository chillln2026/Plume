//! 标准 `.xlsx` OOXML 流式编解码模块，支持未知 XML 节点与 ZIP 条目原样透传。

use std::fs::File;
use std::io::{BufReader, BufWriter, Cursor, Read, Seek, Write};
use std::path::Path;

use plume_core::{
    BorderEdge, BorderLineStyle, Borders, CellStyle, ColorRgb, HorizontalAlign, PlumeError,
    PlumeResult, StyleId, StylePool, VerticalAlign,
};
use quick_xml::events::{BytesDecl, BytesEnd, BytesRef, BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer};
use rustc_hash::FxHashMap;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::coords::{format_cell_ref, format_range_ref, parse_cell_ref, parse_range_ref};

/// XLSX 单元格值类型。
#[derive(Debug, Clone, PartialEq)]
pub enum XlsxCellValue {
    /// 空单元格。
    Empty,
    /// IEEE 754 双精度数值。
    Number(f64),
    /// 文本字符串。
    Text(String),
    /// 布尔值。
    Bool(bool),
    /// 公式错误码（如 `#DIV/0!`）。
    Error(String),
}

/// XLSX 稀疏单元格记录。
#[derive(Debug, Clone, PartialEq)]
pub struct XlsxCell {
    /// 从 0 开始的行号。
    pub row: u32,
    /// 从 0 开始的列号。
    pub col: u32,
    /// 单元格缓存值。
    pub value: XlsxCellValue,
    /// 公式字符串（不含前导 `=`）。
    pub formula: Option<String>,
    /// 全局样式池中的样式句柄。
    pub style_id: StyleId,
}

/// 合并单元格区域（闭区间，0 起始）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XlsxMergeRange {
    pub start_row: u32,
    pub start_col: u32,
    pub end_row: u32,
    pub end_col: u32,
}

/// 单个工作表的 OOXML 中间表示。
#[derive(Debug, Clone)]
pub struct XlsxSheet {
    /// 工作表名称。
    pub name: String,
    /// 工作表 ID（从 1 开始）。
    pub sheet_id: u32,
    /// 非空单元格稀疏列表。
    pub cells: Vec<XlsxCell>,
    /// 自定义列宽列表（列索引 -> Excel 字符宽度）。
    pub col_widths: Vec<(u32, f64)>,
    /// 自定义行高列表（行索引 -> 磅值 pt）。
    pub row_heights: Vec<(u32, f64)>,
    /// 合并单元格列表。
    pub merges: Vec<XlsxMergeRange>,
    /// 冻结行数。
    pub frozen_rows: u32,
    /// 冻结列数。
    pub frozen_cols: u32,
    /// 未解析的工作表子节点原始 XML 字节，保存时原样透传防止丢失格式。
    pub passthrough_xml: Vec<u8>,
}

impl XlsxSheet {
    /// 创建空白工作表结构。
    pub fn new(name: impl Into<String>, sheet_id: u32) -> Self {
        Self {
            name: name.into(),
            sheet_id,
            cells: Vec::new(),
            col_widths: Vec::new(),
            row_heights: Vec::new(),
            merges: Vec::new(),
            frozen_rows: 0,
            frozen_cols: 0,
            passthrough_xml: Vec::new(),
        }
    }
}

/// 完整工作簿的 OOXML 中间表示。
#[derive(Debug, Clone)]
pub struct XlsxWorkbook {
    /// 工作表集合。
    pub sheets: Vec<XlsxSheet>,
    /// 去重样式池。
    pub styles: StylePool,
    /// 未直接改写的 ZIP 条目（如主题、图表、绘图、媒体资源等），保存时原样透传。
    pub passthrough_entries: Vec<(String, Vec<u8>)>,
}

impl Default for XlsxWorkbook {
    fn default() -> Self {
        Self {
            sheets: vec![XlsxSheet::new("Sheet1", 1)],
            styles: StylePool::new(),
            passthrough_entries: Vec::new(),
        }
    }
}

/// 从本地路径流式读取 `.xlsx` 文件。
pub fn read_xlsx_file(path: impl AsRef<Path>) -> PlumeResult<XlsxWorkbook> {
    let file = File::open(path)?;
    read_xlsx_from_reader(BufReader::new(file))
}

/// 将工作簿流式写入本地 `.xlsx` 文件。
pub fn write_xlsx_file(path: impl AsRef<Path>, wb: &XlsxWorkbook) -> PlumeResult<()> {
    let file = File::create(path)?;
    write_xlsx_to_writer(BufWriter::new(file), wb)
}

/// 从内存字节切片读取 `.xlsx` 工作簿。
pub fn read_xlsx_bytes(bytes: &[u8]) -> PlumeResult<XlsxWorkbook> {
    read_xlsx_from_reader(Cursor::new(bytes))
}

/// 将工作簿序列化为 `.xlsx` 字节缓冲区。
pub fn write_xlsx_bytes(wb: &XlsxWorkbook) -> PlumeResult<Vec<u8>> {
    let mut buf = Cursor::new(Vec::new());
    write_xlsx_to_writer(&mut buf, wb)?;
    Ok(buf.into_inner())
}

/// 从任意可读可定位流解析 `.xlsx` 工作簿。
pub fn read_xlsx_from_reader<R: Read + Seek>(reader: R) -> PlumeResult<XlsxWorkbook> {
    let mut archive =
        ZipArchive::new(reader).map_err(|e| PlumeError::Ooxml(format!("无效的 ZIP 容器: {e}")))?;

    let shared_strings = if let Some(xml) = read_zip_entry_opt(&mut archive, "xl/sharedStrings.xml")?
    {
        parse_shared_strings(&xml)?
    } else {
        Vec::new()
    };

    let mut styles = StylePool::new();
    let xf_style_map = if let Some(xml) = read_zip_entry_opt(&mut archive, "xl/styles.xml")? {
        parse_styles(&xml, &mut styles)?
    } else {
        vec![StyleId::DEFAULT]
    };

    let rels = if let Some(xml) = read_zip_entry_opt(&mut archive, "xl/_rels/workbook.xml.rels")? {
        parse_rels(&xml)?
    } else {
        FxHashMap::default()
    };

    let wb_xml = read_zip_entry_opt(&mut archive, "xl/workbook.xml")?
        .ok_or_else(|| PlumeError::Ooxml("缺少核心文件 xl/workbook.xml".to_string()))?;
    let sheet_metas = parse_workbook_sheets(&wb_xml)?;

    let mut managed_paths: FxHashMap<String, ()> = FxHashMap::default();
    for p in [
        "[Content_Types].xml",
        "_rels/.rels",
        "xl/workbook.xml",
        "xl/_rels/workbook.xml.rels",
        "xl/styles.xml",
        "xl/sharedStrings.xml",
    ] {
        managed_paths.insert(p.to_string(), ());
    }

    let mut sheets = Vec::with_capacity(sheet_metas.len());
    for (idx, meta) in sheet_metas.into_iter().enumerate() {
        let target = rels
            .get(&meta.rel_id)
            .cloned()
            .unwrap_or_else(|| format!("worksheets/sheet{}.xml", idx + 1));
        let full_path = normalize_xl_target(&target);
        managed_paths.insert(full_path.clone(), ());

        let mut sheet = XlsxSheet::new(meta.name, meta.sheet_id);
        if let Some(sheet_xml) = read_zip_entry_opt(&mut archive, &full_path)? {
            parse_worksheet(&sheet_xml, &shared_strings, &xf_style_map, &mut sheet)?;
        }
        sheets.push(sheet);
    }

    if sheets.is_empty() {
        sheets.push(XlsxSheet::new("Sheet1", 1));
    }

    // 收集其余未托管 ZIP 条目，确保保存时原样透传
    let mut passthrough_entries = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| PlumeError::Ooxml(format!("读取 ZIP 条目失败: {e}")))?;
        let name = entry
            .name()
            .map_err(|e| PlumeError::Ooxml(format!("解析 ZIP 条目路径失败: {e}")))?
            .into_owned();
        if entry.is_dir() || managed_paths.contains_key(&name) {
            continue;
        }
        let mut data = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut data)?;
        passthrough_entries.push((name, data));
    }

    Ok(XlsxWorkbook {
        sheets,
        styles,
        passthrough_entries,
    })
}

fn read_zip_entry_opt<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
) -> PlumeResult<Option<Vec<u8>>> {
    match archive.by_name(name) {
        Ok(mut entry) => {
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf)?;
            Ok(Some(buf))
        }
        Err(zip::result::ZipError::FileNotFound) => Ok(None),
        Err(e) => Err(PlumeError::Ooxml(format!("读取 ZIP 条目 {name} 失败: {e}"))),
    }
}

fn normalize_xl_target(target: &str) -> String {
    let trimmed = target.trim_start_matches('/');
    if trimmed.starts_with("xl/") {
        trimmed.to_string()
    } else {
        format!("xl/{trimmed}")
    }
}

struct SheetMeta {
    name: String,
    sheet_id: u32,
    rel_id: String,
}

fn parse_rels(xml: &[u8]) -> PlumeResult<FxHashMap<String, String>> {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut map = FxHashMap::default();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                if local_name(e.name().as_ref()) == "Relationship" {
                    let mut id = String::new();
                    let mut target = String::new();
                    for attr in e.attributes().flatten() {
                        match local_name(attr.key.as_ref()) {
                            "Id" => id = attr_str(&attr),
                            "Target" => target = attr_str(&attr),
                            _ => {}
                        }
                    }
                    if !id.is_empty() && !target.is_empty() {
                        map.insert(id, target);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(PlumeError::Ooxml(format!("解析关系文件 XML 失败: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(map)
}

fn parse_workbook_sheets(xml: &[u8]) -> PlumeResult<Vec<SheetMeta>> {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut sheets = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                if local_name(e.name().as_ref()) == "sheet" {
                    let mut name = String::new();
                    let mut sheet_id = (sheets.len() + 1) as u32;
                    let mut rel_id = String::new();
                    for attr in e.attributes().flatten() {
                        match local_name(attr.key.as_ref()) {
                            "name" => name = attr_str(&attr),
                            "sheetId" => {
                                if let Ok(v) = attr_str(&attr).parse::<u32>() {
                                    sheet_id = v;
                                }
                            }
                            "id" => rel_id = attr_str(&attr),
                            _ => {}
                        }
                    }
                    if !name.is_empty() {
                        sheets.push(SheetMeta {
                            name,
                            sheet_id,
                            rel_id,
                        });
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(PlumeError::Ooxml(format!("解析 workbook.xml 失败: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(sheets)
}

fn parse_shared_strings(xml: &[u8]) -> PlumeResult<Vec<String>> {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut strings = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut current = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                "si" => {
                    in_si = true;
                    current.clear();
                }
                "t" if in_si => in_t = true,
                _ => {}
            },
            Ok(Event::Empty(e)) => {
                if local_name(e.name().as_ref()) == "si" {
                    strings.push(String::new());
                }
            }
            Ok(Event::Text(t)) if in_si && in_t => {
                current.push_str(&t.xml10_content());
            }
            Ok(Event::GeneralRef(r)) if in_si && in_t => {
                append_general_ref(&mut current, &r);
            }
            Ok(Event::CData(c)) if in_si && in_t => {
                current.push_str(&c.xml10_content());
            }
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                "t" => in_t = false,
                "si" => {
                    in_si = false;
                    in_t = false;
                    strings.push(std::mem::take(&mut current));
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => return Err(PlumeError::Ooxml(format!("解析 sharedStrings.xml 失败: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(strings)
}

#[derive(Default, Clone)]
struct ParsedFont {
    family: Option<String>,
    size_tenth_pt: Option<u16>,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    color: Option<ColorRgb>,
}

/// 映射 Excel 内置数字格式 ID 到格式字符串。
fn builtin_num_fmt(id: u32) -> Option<&'static str> {
    match id {
        0 => None,
        1 => Some("0"),
        2 => Some("0.00"),
        3 => Some("#,##0"),
        4 => Some("#,##0.00"),
        9 => Some("0%"),
        10 => Some("0.00%"),
        11 => Some("0.00E+00"),
        14 => Some("yyyy-mm-dd"),
        15 => Some("d-mmm-yy"),
        22 => Some("yyyy-mm-dd hh:mm"),
        _ => None,
    }
}

fn parse_styles(xml: &[u8], pool: &mut StylePool) -> PlumeResult<Vec<StyleId>> {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();

    let mut num_fmts: FxHashMap<u32, String> = FxHashMap::default();
    let mut fonts: Vec<ParsedFont> = Vec::new();
    let mut fills: Vec<Option<ColorRgb>> = Vec::new();
    let mut borders: Vec<Borders> = Vec::new();
    let mut xfs: Vec<StyleId> = Vec::new();

    let mut section = "";
    let mut cur_font: Option<ParsedFont> = None;
    let mut cur_fill: Option<Option<ColorRgb>> = None;
    let mut cur_fill_is_solid = false;
    let mut cur_border: Option<Borders> = None;
    let mut cur_border_side = "";
    let mut cur_xf: Option<(usize, usize, usize, u32, HorizontalAlign, VerticalAlign, bool)> = None;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let qname = e.name();
                let name = local_name(qname.as_ref());
                match name {
                    "numFmts" => section = "numFmts",
                    "fonts" => section = "fonts",
                    "fills" => section = "fills",
                    "borders" => section = "borders",
                    "cellXfs" => section = "cellXfs",
                    "font" if section == "fonts" => cur_font = Some(ParsedFont::default()),
                    "fill" if section == "fills" => {
                        cur_fill = Some(None);
                        cur_fill_is_solid = false;
                    }
                    "patternFill" if cur_fill.is_some() => {
                        for attr in e.attributes().flatten() {
                            if local_name(attr.key.as_ref()) == "patternType"
                                && attr_str(&attr) == "solid"
                            {
                                cur_fill_is_solid = true;
                            }
                        }
                    }
                    "border" if section == "borders" => cur_border = Some(Borders::default()),
                    "left" | "right" | "top" | "bottom" if cur_border.is_some() => {
                        cur_border_side = match name {
                            "left" => "left",
                            "right" => "right",
                            "top" => "top",
                            _ => "bottom",
                        };
                        let style = parse_border_style_attr(&e);
                        if let Some(b) = cur_border.as_mut() {
                            set_border_side_style(b, cur_border_side, style);
                        }
                    }
                    "xf" if section == "cellXfs" => {
                        cur_xf = Some(parse_xf_attrs(&e));
                    }
                    "alignment" => {
                        if let Some(xf) = cur_xf.as_mut() {
                            apply_alignment_attrs(&e, xf);
                        }
                    }
                    _ => handle_style_leaf(
                        &e,
                        section,
                        &mut num_fmts,
                        &mut cur_font,
                        &mut cur_fill,
                        cur_fill_is_solid,
                        &mut cur_border,
                        cur_border_side,
                    ),
                }
            }
            Ok(Event::Empty(e)) => {
                let qname = e.name();
                let name = local_name(qname.as_ref());
                match name {
                    "xf" if section == "cellXfs" => {
                        let xf = parse_xf_attrs(&e);
                        xfs.push(materialize_xf(xf, &fonts, &fills, &borders, &num_fmts, pool));
                    }
                    "alignment" => {
                        if let Some(xf) = cur_xf.as_mut() {
                            apply_alignment_attrs(&e, xf);
                        }
                    }
                    "font" if section == "fonts" => fonts.push(ParsedFont::default()),
                    "fill" if section == "fills" => fills.push(None),
                    "border" if section == "borders" => borders.push(Borders::default()),
                    "left" | "right" | "top" | "bottom" if cur_border.is_some() => {
                        let side = match name {
                            "left" => "left",
                            "right" => "right",
                            "top" => "top",
                            _ => "bottom",
                        };
                        let style = parse_border_style_attr(&e);
                        if let Some(b) = cur_border.as_mut() {
                            set_border_side_style(b, side, style);
                        }
                    }
                    _ => handle_style_leaf(
                        &e,
                        section,
                        &mut num_fmts,
                        &mut cur_font,
                        &mut cur_fill,
                        cur_fill_is_solid,
                        &mut cur_border,
                        cur_border_side,
                    ),
                }
            }
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                "numFmts" | "fonts" | "fills" | "borders" | "cellXfs" => section = "",
                "font" => {
                    if let Some(f) = cur_font.take() {
                        fonts.push(f);
                    }
                }
                "fill" => {
                    if let Some(f) = cur_fill.take() {
                        fills.push(if cur_fill_is_solid { f } else { None });
                    }
                    cur_fill_is_solid = false;
                }
                "border" => {
                    if let Some(b) = cur_border.take() {
                        borders.push(b);
                    }
                    cur_border_side = "";
                }
                "left" | "right" | "top" | "bottom" => cur_border_side = "",
                "xf" if section == "cellXfs" => {
                    if let Some(xf) = cur_xf.take() {
                        xfs.push(materialize_xf(xf, &fonts, &fills, &borders, &num_fmts, pool));
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => return Err(PlumeError::Ooxml(format!("解析 styles.xml 失败: {e}"))),
            _ => {}
        }
        buf.clear();
    }

    if xfs.is_empty() {
        xfs.push(StyleId::DEFAULT);
    }
    Ok(xfs)
}

#[allow(clippy::too_many_arguments)]
fn handle_style_leaf(
    e: &BytesStart<'_>,
    section: &str,
    num_fmts: &mut FxHashMap<u32, String>,
    cur_font: &mut Option<ParsedFont>,
    cur_fill: &mut Option<Option<ColorRgb>>,
    cur_fill_is_solid: bool,
    cur_border: &mut Option<Borders>,
    cur_border_side: &str,
) {
    let qname = e.name();
    let name = local_name(qname.as_ref());
    if section == "numFmts" && name == "numFmt" {
        let mut id = None;
        let mut code = None;
        for attr in e.attributes().flatten() {
            match local_name(attr.key.as_ref()) {
                "numFmtId" => id = attr_str(&attr).parse().ok(),
                "formatCode" => code = Some(attr_str(&attr)),
                _ => {}
            }
        }
        if let (Some(id), Some(code)) = (id, code) {
            num_fmts.insert(id, code);
        }
        return;
    }

    if let Some(font) = cur_font.as_mut() {
        match name {
            "b" => font.bold = true,
            "i" => font.italic = true,
            "u" => font.underline = true,
            "strike" => font.strike = true,
            "name" => {
                for attr in e.attributes().flatten() {
                    if local_name(attr.key.as_ref()) == "val" {
                        font.family = Some(attr_str(&attr));
                    }
                }
            }
            "sz" => {
                for attr in e.attributes().flatten() {
                    if local_name(attr.key.as_ref()) == "val"
                        && let Ok(pt) = attr_str(&attr).parse::<f32>()
                    {
                        font.size_tenth_pt = Some((pt * 10.0).round() as u16);
                    }
                }
            }
            "color" => {
                font.color = parse_rgb_attr(e);
            }
            _ => {}
        }
        return;
    }

    if let Some(fill) = cur_fill.as_mut() {
        if cur_fill_is_solid && name == "fgColor" {
            *fill = parse_rgb_attr(e);
        }
        return;
    }

    if let Some(border) = cur_border.as_mut()
        && name == "color"
        && let Some(c) = parse_rgb_attr(e)
    {
        set_border_side_color(border, cur_border_side, c);
    }
}

fn parse_rgb_attr(e: &BytesStart<'_>) -> Option<ColorRgb> {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == "rgb" {
            return ColorRgb::from_hex(&attr_str(&attr));
        }
    }
    None
}

fn parse_border_style_attr(e: &BytesStart<'_>) -> BorderLineStyle {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == "style" {
            return match attr_str(&attr).as_str() {
                "thin" => BorderLineStyle::Thin,
                "medium" => BorderLineStyle::Medium,
                "thick" => BorderLineStyle::Thick,
                "dashed" => BorderLineStyle::Dashed,
                "dotted" => BorderLineStyle::Dotted,
                "double" => BorderLineStyle::Double,
                _ => BorderLineStyle::None,
            };
        }
    }
    BorderLineStyle::None
}

fn set_border_side_style(b: &mut Borders, side: &str, style: BorderLineStyle) {
    match side {
        "left" => b.left.style = style,
        "right" => b.right.style = style,
        "top" => b.top.style = style,
        "bottom" => b.bottom.style = style,
        _ => {}
    }
}

fn set_border_side_color(b: &mut Borders, side: &str, color: ColorRgb) {
    match side {
        "left" => b.left.color = Some(color),
        "right" => b.right.color = Some(color),
        "top" => b.top.color = Some(color),
        "bottom" => b.bottom.color = Some(color),
        _ => {}
    }
}

fn parse_xf_attrs(
    e: &BytesStart<'_>,
) -> (usize, usize, usize, u32, HorizontalAlign, VerticalAlign, bool) {
    let mut font_id = 0usize;
    let mut fill_id = 0usize;
    let mut border_id = 0usize;
    let mut num_fmt_id = 0u32;
    for attr in e.attributes().flatten() {
        let val = attr_str(&attr);
        match local_name(attr.key.as_ref()) {
            "fontId" => font_id = val.parse().unwrap_or(0),
            "fillId" => fill_id = val.parse().unwrap_or(0),
            "borderId" => border_id = val.parse().unwrap_or(0),
            "numFmtId" => num_fmt_id = val.parse().unwrap_or(0),
            _ => {}
        }
    }
    (
        font_id,
        fill_id,
        border_id,
        num_fmt_id,
        HorizontalAlign::General,
        VerticalAlign::Middle,
        false,
    )
}

fn apply_alignment_attrs(
    e: &BytesStart<'_>,
    xf: &mut (usize, usize, usize, u32, HorizontalAlign, VerticalAlign, bool),
) {
    for attr in e.attributes().flatten() {
        let val = attr_str(&attr);
        match local_name(attr.key.as_ref()) {
            "horizontal" => {
                xf.4 = match val.as_str() {
                    "left" => HorizontalAlign::Left,
                    "center" => HorizontalAlign::Center,
                    "right" => HorizontalAlign::Right,
                    "justify" => HorizontalAlign::Justify,
                    _ => HorizontalAlign::General,
                };
            }
            "vertical" => {
                xf.5 = match val.as_str() {
                    "top" => VerticalAlign::Top,
                    "bottom" => VerticalAlign::Bottom,
                    _ => VerticalAlign::Middle,
                };
            }
            "wrapText" => xf.6 = val == "1" || val.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }
}

fn materialize_xf(
    xf: (usize, usize, usize, u32, HorizontalAlign, VerticalAlign, bool),
    fonts: &[ParsedFont],
    fills: &[Option<ColorRgb>],
    borders: &[Borders],
    num_fmts: &FxHashMap<u32, String>,
    pool: &mut StylePool,
) -> StyleId {
    let mut style = CellStyle::default();
    if let Some(f) = fonts.get(xf.0) {
        if let Some(fam) = &f.family {
            style.font_family = fam.clone();
        }
        if let Some(sz) = f.size_tenth_pt {
            style.font_size_tenth_pt = sz;
        }
        style.bold = f.bold;
        style.italic = f.italic;
        style.underline = f.underline;
        style.strikethrough = f.strike;
        style.text_color = f.color;
    }
    if let Some(fill) = fills.get(xf.1) {
        style.fill_color = *fill;
    }
    if let Some(border) = borders.get(xf.2) {
        style.borders = *border;
    }
    style.number_format = num_fmts
        .get(&xf.3)
        .cloned()
        .or_else(|| builtin_num_fmt(xf.3).map(str::to_string));
    style.h_align = xf.4;
    style.v_align = xf.5;
    style.wrap_text = xf.6;
    pool.intern(style)
}

fn parse_worksheet(
    xml: &[u8],
    shared_strings: &[String],
    xf_style_map: &[StyleId],
    sheet: &mut XlsxSheet,
) -> PlumeResult<()> {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();

    let mut depth = 0usize;
    let mut current_row: u32 = 0;
    let mut current_col: u32 = 0;
    let mut in_cell = false;
    let mut cell_type = String::new();
    let mut cell_style = StyleId::DEFAULT;
    let mut cell_formula: Option<String> = None;
    let mut cell_raw_val: Option<String> = None;
    let mut cell_inline_str = String::new();
    let mut in_f = false;
    let mut in_v = false;
    let mut in_is_t = false;

    // 捕获工作表中尚未解析的扩展节点，保存时原样回写
    let mut passthrough_depth: usize = 0;
    let mut passthrough_writer = Writer::new(Vec::new());

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                if passthrough_depth > 0 {
                    passthrough_depth += 1;
                    let _ = passthrough_writer.write_event(Event::Start(e.to_owned()));
                    buf.clear();
                    continue;
                }

                depth += 1;
                let qname = e.name();
                let lname = local_name(qname.as_ref());
                if depth == 2
                    && !matches!(
                        lname,
                        "dimension"
                            | "sheetViews"
                            | "sheetFormatPr"
                            | "cols"
                            | "sheetData"
                            | "mergeCells"
                    )
                {
                    passthrough_depth = 1;
                    let _ = passthrough_writer.write_event(Event::Start(e.to_owned()));
                    buf.clear();
                    continue;
                }

                match lname {
                    "pane" => parse_pane_attrs(&e, sheet),
                    "col" => parse_col_attrs(&e, sheet),
                    "row" => {
                        let mut r_num = current_row + 1;
                        let mut height = None;
                        for attr in e.attributes().flatten() {
                            let val = attr_str(&attr);
                            match local_name(attr.key.as_ref()) {
                                "r" => {
                                    if let Ok(r) = val.parse::<u32>() {
                                        r_num = r;
                                    }
                                }
                                "ht" => height = val.parse::<f64>().ok(),
                                _ => {}
                            }
                        }
                        current_row = r_num.saturating_sub(1);
                        current_col = 0;
                        if let Some(h) = height {
                            sheet.row_heights.push((current_row, h));
                        }
                    }
                    "c" => {
                        in_cell = true;
                        cell_type.clear();
                        cell_style = StyleId::DEFAULT;
                        cell_formula = None;
                        cell_raw_val = None;
                        cell_inline_str.clear();

                        let mut parsed_coord = None;
                        for attr in e.attributes().flatten() {
                            let val = attr_str(&attr);
                            match local_name(attr.key.as_ref()) {
                                "r" => parsed_coord = parse_cell_ref(&val),
                                "t" => cell_type = val,
                                "s" => {
                                    if let Ok(idx) = val.parse::<usize>() {
                                        cell_style = xf_style_map
                                            .get(idx)
                                            .copied()
                                            .unwrap_or(StyleId::DEFAULT);
                                    }
                                }
                                _ => {}
                            }
                        }
                        if let Some((r, c)) = parsed_coord {
                            current_row = r;
                            current_col = c;
                        }
                    }
                    "f" if in_cell => {
                        in_f = true;
                        cell_formula = Some(String::new());
                    }
                    "v" if in_cell => {
                        in_v = true;
                        cell_raw_val = Some(String::new());
                    }
                    "t" if in_cell => in_is_t = true,
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                if passthrough_depth > 0 {
                    let _ = passthrough_writer.write_event(Event::Empty(e.to_owned()));
                    buf.clear();
                    continue;
                }
                let qname = e.name();
                let lname = local_name(qname.as_ref());
                if depth == 1
                    && !matches!(
                        lname,
                        "dimension"
                            | "sheetViews"
                            | "sheetFormatPr"
                            | "cols"
                            | "sheetData"
                            | "mergeCells"
                    )
                {
                    let _ = passthrough_writer.write_event(Event::Empty(e.to_owned()));
                    buf.clear();
                    continue;
                }
                match lname {
                    "pane" => parse_pane_attrs(&e, sheet),
                    "col" => parse_col_attrs(&e, sheet),
                    "mergeCell" => {
                        for attr in e.attributes().flatten() {
                            if local_name(attr.key.as_ref()) == "ref"
                                && let Some(((r1, c1), (r2, c2))) =
                                    parse_range_ref(&attr_str(&attr))
                            {
                                sheet.merges.push(XlsxMergeRange {
                                    start_row: r1,
                                    start_col: c1,
                                    end_row: r2,
                                    end_col: c2,
                                });
                            }
                        }
                    }
                    "c" => {
                        let mut parsed_coord = None;
                        let mut style = StyleId::DEFAULT;
                        for attr in e.attributes().flatten() {
                            let val = attr_str(&attr);
                            match local_name(attr.key.as_ref()) {
                                "r" => parsed_coord = parse_cell_ref(&val),
                                "s" => {
                                    if let Ok(idx) = val.parse::<usize>() {
                                        style = xf_style_map
                                            .get(idx)
                                            .copied()
                                            .unwrap_or(StyleId::DEFAULT);
                                    }
                                }
                                _ => {}
                            }
                        }
                        let (r, c) = parsed_coord.unwrap_or((current_row, current_col));
                        current_row = r;
                        current_col = c + 1;
                        if style != StyleId::DEFAULT {
                            sheet.cells.push(XlsxCell {
                                row: r,
                                col: c,
                                value: XlsxCellValue::Empty,
                                formula: None,
                                style_id: style,
                            });
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(t)) => {
                if passthrough_depth > 0 {
                    let _ = passthrough_writer.write_event(Event::Text(t.to_owned()));
                    buf.clear();
                    continue;
                }
                let text = t.xml10_content();
                if in_f {
                    if let Some(f) = cell_formula.as_mut() {
                        f.push_str(&text);
                    }
                } else if in_v {
                    if let Some(v) = cell_raw_val.as_mut() {
                        v.push_str(&text);
                    }
                } else if in_is_t {
                    cell_inline_str.push_str(&text);
                }
            }
            Ok(Event::GeneralRef(r)) => {
                if passthrough_depth > 0 {
                    let _ = passthrough_writer.write_event(Event::GeneralRef(r.to_owned()));
                    buf.clear();
                    continue;
                }
                if in_f {
                    if let Some(f) = cell_formula.as_mut() {
                        append_general_ref(f, &r);
                    }
                } else if in_v {
                    if let Some(v) = cell_raw_val.as_mut() {
                        append_general_ref(v, &r);
                    }
                } else if in_is_t {
                    append_general_ref(&mut cell_inline_str, &r);
                }
            }
            Ok(Event::End(e)) => {
                if passthrough_depth > 0 {
                    passthrough_depth -= 1;
                    let _ = passthrough_writer.write_event(Event::End(e.to_owned()));
                    if passthrough_depth == 0 {
                        depth = depth.saturating_sub(1);
                    }
                    buf.clear();
                    continue;
                }
                let qname = e.name();
                let lname = local_name(qname.as_ref());
                match lname {
                    "f" => in_f = false,
                    "v" => in_v = false,
                    "t" => in_is_t = false,
                    "c" if in_cell => {
                        in_cell = false;
                        let value = decode_cell_value(
                            &cell_type,
                            cell_raw_val.as_deref(),
                            &cell_inline_str,
                            shared_strings,
                        );
                        if value != XlsxCellValue::Empty
                            || cell_formula.is_some()
                            || cell_style != StyleId::DEFAULT
                        {
                            sheet.cells.push(XlsxCell {
                                row: current_row,
                                col: current_col,
                                value,
                                formula: cell_formula.take().filter(|f| !f.is_empty()),
                                style_id: cell_style,
                            });
                        }
                        current_col += 1;
                    }
                    _ => {}
                }
                depth = depth.saturating_sub(1);
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(PlumeError::Ooxml(format!("解析工作表 XML 失败: {e}"))),
            _ => {}
        }
        buf.clear();
    }

    sheet.passthrough_xml = passthrough_writer.into_inner();
    Ok(())
}

fn parse_pane_attrs(e: &BytesStart<'_>, sheet: &mut XlsxSheet) {
    let mut is_frozen = false;
    let mut x_split = 0u32;
    let mut y_split = 0u32;
    for attr in e.attributes().flatten() {
        let val = attr_str(&attr);
        match local_name(attr.key.as_ref()) {
            "state" => is_frozen = val == "frozen" || val == "frozenSplit",
            "xSplit" => x_split = val.parse::<f64>().unwrap_or(0.0).round() as u32,
            "ySplit" => y_split = val.parse::<f64>().unwrap_or(0.0).round() as u32,
            _ => {}
        }
    }
    if is_frozen {
        sheet.frozen_cols = x_split;
        sheet.frozen_rows = y_split;
    }
}

fn parse_col_attrs(e: &BytesStart<'_>, sheet: &mut XlsxSheet) {
    let mut min_col = None;
    let mut max_col = None;
    let mut width = None;
    for attr in e.attributes().flatten() {
        let val = attr_str(&attr);
        match local_name(attr.key.as_ref()) {
            "min" => min_col = val.parse::<u32>().ok(),
            "max" => max_col = val.parse::<u32>().ok(),
            "width" => width = val.parse::<f64>().ok(),
            _ => {}
        }
    }
    if let (Some(min_c), Some(max_c), Some(w)) = (min_col, max_col, width) {
        let start = min_c.saturating_sub(1);
        let end = max_c.saturating_sub(1).min(start + 1024);
        for c in start..=end {
            sheet.col_widths.push((c, w));
        }
    }
}

fn decode_cell_value(
    cell_type: &str,
    raw_val: Option<&str>,
    inline_str: &str,
    shared_strings: &[String],
) -> XlsxCellValue {
    match cell_type {
        "s" => {
            if let Some(idx) = raw_val.and_then(|v| v.parse::<usize>().ok()) {
                XlsxCellValue::Text(shared_strings.get(idx).cloned().unwrap_or_default())
            } else {
                XlsxCellValue::Empty
            }
        }
        "inlineStr" => XlsxCellValue::Text(inline_str.to_string()),
        "str" => XlsxCellValue::Text(raw_val.unwrap_or_default().to_string()),
        "b" => XlsxCellValue::Bool(raw_val == Some("1")),
        "e" => XlsxCellValue::Error(raw_val.unwrap_or("#ERROR!").to_string()),
        _ => match raw_val {
            Some(v) if !v.is_empty() => {
                if let Ok(num) = v.parse::<f64>() {
                    XlsxCellValue::Number(num)
                } else {
                    XlsxCellValue::Text(v.to_string())
                }
            }
            _ => XlsxCellValue::Empty,
        },
    }
}

/// 将工作簿流式写入目标 ZIP 输出流。
pub fn write_xlsx_to_writer<W: Write + Seek>(writer: W, wb: &XlsxWorkbook) -> PlumeResult<()> {
    let mut zip = ZipWriter::new(writer);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    // 汇总跨表共享字符串表（去重）
    let mut sst: Vec<String> = Vec::new();
    let mut sst_map: FxHashMap<String, usize> = FxHashMap::default();
    for sheet in &wb.sheets {
        for cell in &sheet.cells {
            if cell.formula.is_none()
                && let XlsxCellValue::Text(ref text) = cell.value
                && !sst_map.contains_key(text)
            {
                let idx = sst.len();
                sst_map.insert(text.clone(), idx);
                sst.push(text.clone());
            }
        }
    }

    write_zip_entry(&mut zip, "[Content_Types].xml", opts, &build_content_types(wb))?;
    write_zip_entry(&mut zip, "_rels/.rels", opts, build_root_rels().as_bytes())?;
    write_zip_entry(&mut zip, "xl/workbook.xml", opts, &build_workbook_xml(wb))?;
    write_zip_entry(
        &mut zip,
        "xl/_rels/workbook.xml.rels",
        opts,
        &build_workbook_rels(wb),
    )?;
    write_zip_entry(&mut zip, "xl/styles.xml", opts, &build_styles_xml(&wb.styles))?;
    write_zip_entry(
        &mut zip,
        "xl/sharedStrings.xml",
        opts,
        &build_shared_strings_xml(&sst),
    )?;

    for (idx, sheet) in wb.sheets.iter().enumerate() {
        let path = format!("xl/worksheets/sheet{}.xml", idx + 1);
        let bytes = build_worksheet_xml(sheet, &sst_map);
        write_zip_entry(&mut zip, &path, opts, &bytes)?;
    }

    // 原样写回透传的未知 ZIP 资源
    for (name, data) in &wb.passthrough_entries {
        write_zip_entry(&mut zip, name, opts, data)?;
    }

    zip.finish()
        .map_err(|e| PlumeError::Ooxml(format!("封包 ZIP 失败: {e}")))?;
    Ok(())
}

fn write_zip_entry<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    name: &str,
    opts: SimpleFileOptions,
    data: &[u8],
) -> PlumeResult<()> {
    zip.start_file(name, opts)
        .map_err(|e| PlumeError::Ooxml(format!("创建 ZIP 条目 {name} 失败: {e}")))?;
    zip.write_all(data)?;
    Ok(())
}

fn build_content_types(wb: &XlsxWorkbook) -> Vec<u8> {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>
<Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>"#,
    );
    for idx in 0..wb.sheets.len() {
        xml.push_str(&format!(
            "\n<Override PartName=\"/xl/worksheets/sheet{}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>",
            idx + 1
        ));
    }
    xml.push_str("\n</Types>");
    xml.into_bytes()
}

fn build_root_rels() -> &'static str {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#
}

fn build_workbook_xml(wb: &XlsxWorkbook) -> Vec<u8> {
    let mut w = Writer::new(Vec::new());
    let _ = w.write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), Some("yes"))));
    let mut root = BytesStart::new("workbook");
    root.push_attribute((
        "xmlns",
        "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
    ));
    root.push_attribute((
        "xmlns:r",
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
    ));
    let _ = w.write_event(Event::Start(root));
    let _ = w.write_event(Event::Start(BytesStart::new("sheets")));
    for (idx, sheet) in wb.sheets.iter().enumerate() {
        let mut s = BytesStart::new("sheet");
        let sid = sheet.sheet_id.max(1).to_string();
        let rid = format!("rId{}", idx + 1);
        s.push_attribute(("name", sheet.name.as_str()));
        s.push_attribute(("sheetId", sid.as_str()));
        s.push_attribute(("r:id", rid.as_str()));
        let _ = w.write_event(Event::Empty(s));
    }
    let _ = w.write_event(Event::End(BytesEnd::new("sheets")));
    let _ = w.write_event(Event::End(BytesEnd::new("workbook")));
    w.into_inner()
}

fn build_workbook_rels(wb: &XlsxWorkbook) -> Vec<u8> {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    );
    for idx in 0..wb.sheets.len() {
        xml.push_str(&format!(
            "\n<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{}.xml\"/>",
            idx + 1,
            idx + 1
        ));
    }
    let styles_rid = wb.sheets.len() + 1;
    let sst_rid = wb.sheets.len() + 2;
    xml.push_str(&format!(
        "\n<Relationship Id=\"rId{styles_rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>"
    ));
    xml.push_str(&format!(
        "\n<Relationship Id=\"rId{sst_rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings\" Target=\"sharedStrings.xml\"/>"
    ));
    xml.push_str("\n</Relationships>");
    xml.into_bytes()
}

fn build_shared_strings_xml(sst: &[String]) -> Vec<u8> {
    let mut w = Writer::new(Vec::new());
    let _ = w.write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), Some("yes"))));
    let mut root = BytesStart::new("sst");
    let count = sst.len().to_string();
    root.push_attribute((
        "xmlns",
        "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
    ));
    root.push_attribute(("count", count.as_str()));
    root.push_attribute(("uniqueCount", count.as_str()));
    let _ = w.write_event(Event::Start(root));
    for s in sst {
        let _ = w.write_event(Event::Start(BytesStart::new("si")));
        let mut t = BytesStart::new("t");
        if s.starts_with(' ') || s.ends_with(' ') || s.contains('\n') {
            t.push_attribute(("xml:space", "preserve"));
        }
        let _ = w.write_event(Event::Start(t));
        let _ = w.write_event(Event::Text(BytesText::new(s)));
        let _ = w.write_event(Event::End(BytesEnd::new("t")));
        let _ = w.write_event(Event::End(BytesEnd::new("si")));
    }
    let _ = w.write_event(Event::End(BytesEnd::new("sst")));
    w.into_inner()
}

fn build_styles_xml(pool: &StylePool) -> Vec<u8> {
    let mut custom_num_fmts: Vec<(u32, String)> = Vec::new();
    let mut num_fmt_ids: FxHashMap<String, u32> = FxHashMap::default();
    let mut next_num_fmt_id = 164u32;

    // 按 OOXML 规范预留索引 0（无填充）与索引 1（gray125）
    let mut fills: Vec<Option<ColorRgb>> = vec![None, None];
    let mut fill_map: FxHashMap<ColorRgb, usize> = FxHashMap::default();

    let mut borders_vec: Vec<Borders> = vec![Borders::default()];
    let mut border_map: FxHashMap<Borders, usize> = FxHashMap::default();
    border_map.insert(Borders::default(), 0);

    let all_styles: Vec<&CellStyle> = pool.iter().map(|(_, s)| s).collect();

    let mut xfs_entries = Vec::with_capacity(all_styles.len());
    for (font_idx, st) in all_styles.iter().enumerate() {
        let num_fmt_id = if let Some(ref fmt) = st.number_format {
            if let Some(&existing) = num_fmt_ids.get(fmt) {
                existing
            } else {
                let id = next_num_fmt_id;
                next_num_fmt_id += 1;
                num_fmt_ids.insert(fmt.clone(), id);
                custom_num_fmts.push((id, fmt.clone()));
                id
            }
        } else {
            0
        };

        let fill_idx = if let Some(c) = st.fill_color {
            *fill_map.entry(c).or_insert_with(|| {
                let idx = fills.len();
                fills.push(Some(c));
                idx
            })
        } else {
            0
        };

        let border_idx = *border_map.entry(st.borders).or_insert_with(|| {
            let idx = borders_vec.len();
            borders_vec.push(st.borders);
            idx
        });

        xfs_entries.push((font_idx, fill_idx, border_idx, num_fmt_id, *st));
    }

    let mut w = Writer::new(Vec::new());
    let _ = w.write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), Some("yes"))));
    let mut root = BytesStart::new("styleSheet");
    root.push_attribute((
        "xmlns",
        "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
    ));
    let _ = w.write_event(Event::Start(root));

    if !custom_num_fmts.is_empty() {
        let mut nf = BytesStart::new("numFmts");
        let cnt = custom_num_fmts.len().to_string();
        nf.push_attribute(("count", cnt.as_str()));
        let _ = w.write_event(Event::Start(nf));
        for (id, code) in &custom_num_fmts {
            let mut item = BytesStart::new("numFmt");
            let id_s = id.to_string();
            item.push_attribute(("numFmtId", id_s.as_str()));
            item.push_attribute(("formatCode", code.as_str()));
            let _ = w.write_event(Event::Empty(item));
        }
        let _ = w.write_event(Event::End(BytesEnd::new("numFmts")));
    }

    // 写入字体表
    let mut fonts_el = BytesStart::new("fonts");
    let font_cnt = all_styles.len().to_string();
    fonts_el.push_attribute(("count", font_cnt.as_str()));
    let _ = w.write_event(Event::Start(fonts_el));
    for st in &all_styles {
        let _ = w.write_event(Event::Start(BytesStart::new("font")));
        if st.bold {
            let _ = w.write_event(Event::Empty(BytesStart::new("b")));
        }
        if st.italic {
            let _ = w.write_event(Event::Empty(BytesStart::new("i")));
        }
        if st.underline {
            let _ = w.write_event(Event::Empty(BytesStart::new("u")));
        }
        if st.strikethrough {
            let _ = w.write_event(Event::Empty(BytesStart::new("strike")));
        }
        let mut sz = BytesStart::new("sz");
        let sz_s = format!("{}", st.font_size_pt());
        sz.push_attribute(("val", sz_s.as_str()));
        let _ = w.write_event(Event::Empty(sz));
        if let Some(color) = st.text_color {
            let mut c = BytesStart::new("color");
            let argb = color.to_argb_hex();
            c.push_attribute(("rgb", argb.as_str()));
            let _ = w.write_event(Event::Empty(c));
        }
        let mut name = BytesStart::new("name");
        name.push_attribute(("val", st.font_family.as_str()));
        let _ = w.write_event(Event::Empty(name));
        let _ = w.write_event(Event::End(BytesEnd::new("font")));
    }
    let _ = w.write_event(Event::End(BytesEnd::new("fonts")));

    // 写入填充表
    let mut fills_el = BytesStart::new("fills");
    let fill_cnt = fills.len().to_string();
    fills_el.push_attribute(("count", fill_cnt.as_str()));
    let _ = w.write_event(Event::Start(fills_el));
    for (idx, fill) in fills.iter().enumerate() {
        let _ = w.write_event(Event::Start(BytesStart::new("fill")));
        match (idx, fill) {
            (0, _) => {
                let mut pf = BytesStart::new("patternFill");
                pf.push_attribute(("patternType", "none"));
                let _ = w.write_event(Event::Empty(pf));
            }
            (1, _) => {
                let mut pf = BytesStart::new("patternFill");
                pf.push_attribute(("patternType", "gray125"));
                let _ = w.write_event(Event::Empty(pf));
            }
            (_, Some(color)) => {
                let mut pf = BytesStart::new("patternFill");
                pf.push_attribute(("patternType", "solid"));
                let _ = w.write_event(Event::Start(pf));
                let mut fg = BytesStart::new("fgColor");
                let argb = color.to_argb_hex();
                fg.push_attribute(("rgb", argb.as_str()));
                let _ = w.write_event(Event::Empty(fg));
                let _ = w.write_event(Event::End(BytesEnd::new("patternFill")));
            }
            _ => {}
        }
        let _ = w.write_event(Event::End(BytesEnd::new("fill")));
    }
    let _ = w.write_event(Event::End(BytesEnd::new("fills")));

    // 写入边框表
    let mut borders_el = BytesStart::new("borders");
    let border_cnt = borders_vec.len().to_string();
    borders_el.push_attribute(("count", border_cnt.as_str()));
    let _ = w.write_event(Event::Start(borders_el));
    for b in &borders_vec {
        let _ = w.write_event(Event::Start(BytesStart::new("border")));
        write_border_edge(&mut w, "left", b.left);
        write_border_edge(&mut w, "right", b.right);
        write_border_edge(&mut w, "top", b.top);
        write_border_edge(&mut w, "bottom", b.bottom);
        let _ = w.write_event(Event::Empty(BytesStart::new("diagonal")));
        let _ = w.write_event(Event::End(BytesEnd::new("border")));
    }
    let _ = w.write_event(Event::End(BytesEnd::new("borders")));

    // 写入单元格组合样式表（cellXfs）
    let mut xfs_el = BytesStart::new("cellXfs");
    let xf_cnt = xfs_entries.len().to_string();
    xfs_el.push_attribute(("count", xf_cnt.as_str()));
    let _ = w.write_event(Event::Start(xfs_el));
    for (font_idx, fill_idx, border_idx, num_fmt_id, st) in xfs_entries {
        let mut xf = BytesStart::new("xf");
        let nf_s = num_fmt_id.to_string();
        let f_s = font_idx.to_string();
        let fi_s = fill_idx.to_string();
        let b_s = border_idx.to_string();
        xf.push_attribute(("numFmtId", nf_s.as_str()));
        xf.push_attribute(("fontId", f_s.as_str()));
        xf.push_attribute(("fillId", fi_s.as_str()));
        xf.push_attribute(("borderId", b_s.as_str()));
        if num_fmt_id > 0 {
            xf.push_attribute(("applyNumberFormat", "1"));
        }
        if fill_idx > 0 {
            xf.push_attribute(("applyFill", "1"));
        }
        if border_idx > 0 {
            xf.push_attribute(("applyBorder", "1"));
        }
        let has_align = st.h_align != HorizontalAlign::General
            || st.v_align != VerticalAlign::Middle
            || st.wrap_text;
        if has_align {
            xf.push_attribute(("applyAlignment", "1"));
            let _ = w.write_event(Event::Start(xf));
            let mut al = BytesStart::new("alignment");
            match st.h_align {
                HorizontalAlign::Left => al.push_attribute(("horizontal", "left")),
                HorizontalAlign::Center => al.push_attribute(("horizontal", "center")),
                HorizontalAlign::Right => al.push_attribute(("horizontal", "right")),
                HorizontalAlign::Justify => al.push_attribute(("horizontal", "justify")),
                HorizontalAlign::General => {}
            }
            match st.v_align {
                VerticalAlign::Top => al.push_attribute(("vertical", "top")),
                VerticalAlign::Bottom => al.push_attribute(("vertical", "bottom")),
                VerticalAlign::Middle => al.push_attribute(("vertical", "center")),
            }
            if st.wrap_text {
                al.push_attribute(("wrapText", "1"));
            }
            let _ = w.write_event(Event::Empty(al));
            let _ = w.write_event(Event::End(BytesEnd::new("xf")));
        } else {
            let _ = w.write_event(Event::Empty(xf));
        }
    }
    let _ = w.write_event(Event::End(BytesEnd::new("cellXfs")));

    let _ = w.write_event(Event::End(BytesEnd::new("styleSheet")));
    w.into_inner()
}

fn write_border_edge(w: &mut Writer<Vec<u8>>, tag: &str, edge: BorderEdge) {
    let style_str = match edge.style {
        BorderLineStyle::None => {
            let _ = w.write_event(Event::Empty(BytesStart::new(tag)));
            return;
        }
        BorderLineStyle::Thin => "thin",
        BorderLineStyle::Medium => "medium",
        BorderLineStyle::Thick => "thick",
        BorderLineStyle::Dashed => "dashed",
        BorderLineStyle::Dotted => "dotted",
        BorderLineStyle::Double => "double",
    };
    let mut el = BytesStart::new(tag);
    el.push_attribute(("style", style_str));
    if let Some(color) = edge.color {
        let _ = w.write_event(Event::Start(el));
        let mut c = BytesStart::new("color");
        let argb = color.to_argb_hex();
        c.push_attribute(("rgb", argb.as_str()));
        let _ = w.write_event(Event::Empty(c));
        let _ = w.write_event(Event::End(BytesEnd::new(tag)));
    } else {
        let _ = w.write_event(Event::Empty(el));
    }
}

fn build_worksheet_xml(sheet: &XlsxSheet, sst_map: &FxHashMap<String, usize>) -> Vec<u8> {
    let mut w = Writer::new(Vec::new());
    let _ = w.write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), Some("yes"))));
    let mut root = BytesStart::new("worksheet");
    root.push_attribute((
        "xmlns",
        "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
    ));
    let _ = w.write_event(Event::Start(root));

    // 视图与冻结窗格配置
    let _ = w.write_event(Event::Start(BytesStart::new("sheetViews")));
    let mut sv = BytesStart::new("sheetView");
    sv.push_attribute(("workbookViewId", "0"));
    if sheet.frozen_rows > 0 || sheet.frozen_cols > 0 {
        let _ = w.write_event(Event::Start(sv));
        let mut pane = BytesStart::new("pane");
        let xs = sheet.frozen_cols.to_string();
        let ys = sheet.frozen_rows.to_string();
        let tl = format_cell_ref(sheet.frozen_rows, sheet.frozen_cols);
        if sheet.frozen_cols > 0 {
            pane.push_attribute(("xSplit", xs.as_str()));
        }
        if sheet.frozen_rows > 0 {
            pane.push_attribute(("ySplit", ys.as_str()));
        }
        pane.push_attribute(("topLeftCell", tl.as_str()));
        pane.push_attribute(("state", "frozen"));
        let _ = w.write_event(Event::Empty(pane));
        let _ = w.write_event(Event::End(BytesEnd::new("sheetView")));
    } else {
        let _ = w.write_event(Event::Empty(sv));
    }
    let _ = w.write_event(Event::End(BytesEnd::new("sheetViews")));

    // 自定义列宽
    if !sheet.col_widths.is_empty() {
        let mut cols = sheet.col_widths.clone();
        cols.sort_by_key(|(c, _)| *c);
        let _ = w.write_event(Event::Start(BytesStart::new("cols")));
        for (col, width) in cols {
            let mut c_el = BytesStart::new("col");
            let c1 = (col + 1).to_string();
            let w_s = format!("{width:.2}");
            c_el.push_attribute(("min", c1.as_str()));
            c_el.push_attribute(("max", c1.as_str()));
            c_el.push_attribute(("width", w_s.as_str()));
            c_el.push_attribute(("customWidth", "1"));
            let _ = w.write_event(Event::Empty(c_el));
        }
        let _ = w.write_event(Event::End(BytesEnd::new("cols")));
    }

    // 单元格数据行
    let mut row_heights_map: FxHashMap<u32, f64> = FxHashMap::default();
    for &(r, h) in &sheet.row_heights {
        row_heights_map.insert(r, h);
    }

    let mut cells: Vec<&XlsxCell> = sheet.cells.iter().collect();
    cells.sort_by_key(|c| (c.row, c.col));

    let _ = w.write_event(Event::Start(BytesStart::new("sheetData")));
    let mut idx = 0usize;
    while idx < cells.len() {
        let row = cells[idx].row;
        let mut row_el = BytesStart::new("row");
        let r1 = (row + 1).to_string();
        row_el.push_attribute(("r", r1.as_str()));
        let ht_str;
        if let Some(&h) = row_heights_map.get(&row) {
            ht_str = format!("{h:.2}");
            row_el.push_attribute(("ht", ht_str.as_str()));
            row_el.push_attribute(("customHeight", "1"));
        }
        let _ = w.write_event(Event::Start(row_el));

        while idx < cells.len() && cells[idx].row == row {
            let cell = cells[idx];
            let mut c_el = BytesStart::new("c");
            let coord = format_cell_ref(cell.row, cell.col);
            let s_str = cell.style_id.0.to_string();
            c_el.push_attribute(("r", coord.as_str()));
            if cell.style_id != StyleId::DEFAULT {
                c_el.push_attribute(("s", s_str.as_str()));
            }

            if let Some(ref formula) = cell.formula {
                if matches!(cell.value, XlsxCellValue::Text(_)) {
                    c_el.push_attribute(("t", "str"));
                } else if matches!(cell.value, XlsxCellValue::Bool(_)) {
                    c_el.push_attribute(("t", "b"));
                } else if matches!(cell.value, XlsxCellValue::Error(_)) {
                    c_el.push_attribute(("t", "e"));
                }
                let _ = w.write_event(Event::Start(c_el));
                let _ = w.write_event(Event::Start(BytesStart::new("f")));
                let clean_f = formula.strip_prefix('=').unwrap_or(formula);
                let _ = w.write_event(Event::Text(BytesText::new(clean_f)));
                let _ = w.write_event(Event::End(BytesEnd::new("f")));
                write_cached_value_tag(&mut w, &cell.value);
                let _ = w.write_event(Event::End(BytesEnd::new("c")));
            } else {
                match &cell.value {
                    XlsxCellValue::Empty => {
                        let _ = w.write_event(Event::Empty(c_el));
                    }
                    XlsxCellValue::Number(n) => {
                        let _ = w.write_event(Event::Start(c_el));
                        let _ = w.write_event(Event::Start(BytesStart::new("v")));
                        let _ = w.write_event(Event::Text(BytesText::new(&n.to_string())));
                        let _ = w.write_event(Event::End(BytesEnd::new("v")));
                        let _ = w.write_event(Event::End(BytesEnd::new("c")));
                    }
                    XlsxCellValue::Text(s) => {
                        if let Some(&sst_idx) = sst_map.get(s) {
                            c_el.push_attribute(("t", "s"));
                            let _ = w.write_event(Event::Start(c_el));
                            let _ = w.write_event(Event::Start(BytesStart::new("v")));
                            let _ =
                                w.write_event(Event::Text(BytesText::new(&sst_idx.to_string())));
                            let _ = w.write_event(Event::End(BytesEnd::new("v")));
                            let _ = w.write_event(Event::End(BytesEnd::new("c")));
                        } else {
                            c_el.push_attribute(("t", "inlineStr"));
                            let _ = w.write_event(Event::Start(c_el));
                            let _ = w.write_event(Event::Start(BytesStart::new("is")));
                            let _ = w.write_event(Event::Start(BytesStart::new("t")));
                            let _ = w.write_event(Event::Text(BytesText::new(s)));
                            let _ = w.write_event(Event::End(BytesEnd::new("t")));
                            let _ = w.write_event(Event::End(BytesEnd::new("is")));
                            let _ = w.write_event(Event::End(BytesEnd::new("c")));
                        }
                    }
                    XlsxCellValue::Bool(b) => {
                        c_el.push_attribute(("t", "b"));
                        let _ = w.write_event(Event::Start(c_el));
                        let _ = w.write_event(Event::Start(BytesStart::new("v")));
                        let _ = w.write_event(Event::Text(BytesText::new(if *b { "1" } else { "0" })));
                        let _ = w.write_event(Event::End(BytesEnd::new("v")));
                        let _ = w.write_event(Event::End(BytesEnd::new("c")));
                    }
                    XlsxCellValue::Error(err) => {
                        c_el.push_attribute(("t", "e"));
                        let _ = w.write_event(Event::Start(c_el));
                        let _ = w.write_event(Event::Start(BytesStart::new("v")));
                        let _ = w.write_event(Event::Text(BytesText::new(err)));
                        let _ = w.write_event(Event::End(BytesEnd::new("v")));
                        let _ = w.write_event(Event::End(BytesEnd::new("c")));
                    }
                }
            }
            idx += 1;
        }
        let _ = w.write_event(Event::End(BytesEnd::new("row")));
    }
    let _ = w.write_event(Event::End(BytesEnd::new("sheetData")));

    // 合并单元格区域
    if !sheet.merges.is_empty() {
        let mut mc = BytesStart::new("mergeCells");
        let cnt = sheet.merges.len().to_string();
        mc.push_attribute(("count", cnt.as_str()));
        let _ = w.write_event(Event::Start(mc));
        for m in &sheet.merges {
            let mut item = BytesStart::new("mergeCell");
            let range = format_range_ref(m.start_row, m.start_col, m.end_row, m.end_col);
            item.push_attribute(("ref", range.as_str()));
            let _ = w.write_event(Event::Empty(item));
        }
        let _ = w.write_event(Event::End(BytesEnd::new("mergeCells")));
    }

    let mut out = w.into_inner();
    if !sheet.passthrough_xml.is_empty() {
        out.extend_from_slice(&sheet.passthrough_xml);
    }
    out.extend_from_slice(b"</worksheet>");
    out
}

fn write_cached_value_tag(w: &mut Writer<Vec<u8>>, val: &XlsxCellValue) {
    let text = match val {
        XlsxCellValue::Empty => return,
        XlsxCellValue::Number(n) => n.to_string(),
        XlsxCellValue::Text(s) => s.clone(),
        XlsxCellValue::Bool(b) => if *b { "1" } else { "0" }.to_string(),
        XlsxCellValue::Error(e) => e.clone(),
    };
    let _ = w.write_event(Event::Start(BytesStart::new("v")));
    let _ = w.write_event(Event::Text(BytesText::new(&text)));
    let _ = w.write_event(Event::End(BytesEnd::new("v")));
}

/// 去除 XML 命名空间前缀，提取本地标签或属性名。
#[inline]
fn local_name(raw: &str) -> &str {
    if let Some(pos) = raw.rfind(':') {
        &raw[pos + 1..]
    } else {
        raw
    }
}

/// 提取并反转义 XML 属性文本值。
#[inline]
fn attr_str(attr: &quick_xml::events::attributes::Attribute<'_>) -> String {
    attr.normalized_value(quick_xml::XmlVersion::default())
        .unwrap_or_default()
        .into_owned()
}

/// 将 XML 实体或字符引用（如 `&amp;`、`&#10;`）追加到目标字符串。
fn append_general_ref(dst: &mut String, r: &BytesRef<'_>) {
    if let Ok(Some(ch)) = r.resolve_char_ref() {
        dst.push(ch);
    } else if let Some(resolved) = quick_xml::escape::resolve_xml_entity(r) {
        dst.push_str(resolved);
    } else {
        dst.push('&');
        dst.push_str(r);
        dst.push(';');
    }
}
