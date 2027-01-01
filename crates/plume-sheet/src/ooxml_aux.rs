//! 电子表格（`.xlsx` / `.ods`）辅助资源单遍提取器：
//! 1. 解析 `xl/workbook.xml` 的 `<workbookView activeTab="N"/>` 与隐藏工作表状态，确定初始激活工作表；
//! 2. 提取 `.xlsx` `xl/drawings/drawing*.xml` 中的浮动图片（支持 PNG/JPEG/GIF/WebP/BMP/WMF/EMF）与 OOXML 图表（渲染为矢量 SVG）；
//! 3. 支持 Excel 365 单元格内嵌图片（`xl/richData/richValueRel.xml` + `vm` 属性）；
//! 4. 提取 `.xlsx` 超级表（`xl/tables/table*.xml`）与数据透视表（`xl/pivotTables/pivotTable*.xml`）区域及 Office 主题样式信息；
//! 5. 提取 `.ods` `content.xml` 中的 `<draw:frame>` 图片与 `<draw:object>` 图表（并回读工作簿单元格数值生成矢量 SVG）。

use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek};
use std::path::Path;
use std::sync::Arc;

use ironcalc::base::Model;
use ironcalc::base::cell::CellValue as IcCellValue;
use plume_core::{
    ChartGrouping, ChartKind, ChartSeries, ChartSpec, ColorRgb, is_metafile_bytes,
    parse_ods_chart_xml, parse_ooxml_chart_xml, rasterize_metafile_to_png, render_chart_to_svg,
};
use plume_io::{parse_cell_ref, parse_range_ref};
use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};
use rustc_hash::FxHashMap;
use zip::ZipArchive;

use crate::types::{DEFAULT_COL_WIDTH_PX, DEFAULT_ROW_HEIGHT_PX};

/// 1 像素（96 DPI）对应的 OOXML EMU 单位数（914400 / 96 = 9525）。
const EMU_PER_PX: f64 = 9525.0;

/// 电子表格浮动图片/图表格式标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetImageFormat {
    Png,
    Jpeg,
    Gif,
    Webp,
    Bmp,
    Svg,
}

/// 电子表格单个浮动图片或矢量图表对象。
#[derive(Debug, Clone)]
pub struct SheetDrawingItem {
    /// 基于内容字节的稳定 FNV-1a 指纹（用于 GPUI 纹理/SVG 缓存命中）。
    pub id: u64,
    /// 锚点起始列（0 起始）。
    pub from_col: u32,
    /// 锚点起始行（0 起始）。
    pub from_row: u32,
    /// 相对起始列左边缘的像素偏移（96 DPI 基准，缩放前）。
    pub from_col_off_px: f32,
    /// 相对起始行上边缘的像素偏移（96 DPI 基准，缩放前）。
    pub from_row_off_px: f32,
    /// 可选结束锚点列（`twoCellAnchor`），用于随列宽精确拉伸。
    pub to_col: Option<u32>,
    /// 可选结束锚点行（`twoCellAnchor`），用于随行高精确拉伸。
    pub to_row: Option<u32>,
    /// 相对结束列左边缘的像素偏移（96 DPI 基准）。
    pub to_col_off_px: f32,
    /// 相对结束行上边缘的像素偏移（96 DPI 基准）。
    pub to_row_off_px: f32,
    /// 备用显式宽度（`oneCellAnchor` / `absoluteAnchor` / ODS `svg:width`）。
    pub fallback_width_px: f32,
    /// 备用显式高度（`oneCellAnchor` / `absoluteAnchor` / ODS `svg:height`）。
    pub fallback_height_px: f32,
    /// 是否由图表引擎渲染为矢量 SVG。
    pub is_chart: bool,
    /// 图像或 SVG 字节流。
    pub bytes: Arc<Vec<u8>>,
    /// 图像编码格式。
    pub format: SheetImageFormat,
}

/// Excel 超级表（`Table`）或数据透视表（`PivotTable`）的样式区域定义。
#[derive(Debug, Clone)]
pub struct SheetTableRegion {
    pub start_row: u32,
    pub start_col: u32,
    pub end_row: u32,
    pub end_col: u32,
    /// 表头占用行数（通常为 1）。
    pub header_rows: u32,
    /// 是否包含底端汇总行。
    pub has_totals_row: bool,
    /// 是否开启交替斑马行底色。
    pub show_row_stripes: bool,
    /// 是否属于数据透视表。
    pub is_pivot: bool,
    /// 表头背景填充色。
    pub header_fill: ColorRgb,
    /// 表头文字颜色。
    pub header_text: ColorRgb,
    /// 斑马条纹浅填充色。
    pub stripe_fill: ColorRgb,
    /// 水平/表头分隔线颜色。
    pub border_color: ColorRgb,
}

impl SheetTableRegion {
    /// 判断指定单元格坐标是否落入该表区域内。
    #[inline]
    pub fn contains(&self, row: u32, col: u32) -> bool {
        row >= self.start_row && row <= self.end_row && col >= self.start_col && col <= self.end_col
    }
}

/// 整本工作簿提取出的辅助资源集合（按工作表索引对齐）。
#[derive(Debug, Default)]
pub struct WorkbookAuxAssets {
    /// 初始打开时应默认激活的工作表索引。
    pub initial_active_sheet: usize,
    /// 各工作表的浮动图片与图表列表。
    pub sheet_drawings: Vec<Vec<SheetDrawingItem>>,
    /// 各工作表的超级表与数据透视表样式区域列表。
    pub sheet_tables: Vec<Vec<SheetTableRegion>>,
}

/// 从本地 `.xlsx` / `.ods` 文件提取工作簿辅助资源（单遍按需读取 ZIP，对纯数据大表零额外负担）。
pub fn load_workbook_aux_from_path(path: &Path, model: &Model<'_>) -> WorkbookAuxAssets {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "xls" {
        let sheet_count = model.workbook.worksheets.len().max(1);
        let mut sheet_drawings = vec![Vec::new(); sheet_count];
        let mut active = 0usize;
        if let Some((tab, per_sheet)) = plume_io::biff8_active_tab_and_drawings_from_path(path) {
            active = tab.min(sheet_count - 1);
            for (s_idx, list) in per_sheet.into_iter().enumerate() {
                if s_idx >= sheet_count {
                    break;
                }
                for (i, d) in list.into_iter().enumerate() {
                    if let Some((bytes, format)) = decode_sheet_image_bytes(d.bytes, "biff8.img") {
                        let id = fnv1a_64(&bytes, 0xB1FF + ((s_idx as u64) << 16) + i as u64);
                        sheet_drawings[s_idx].push(SheetDrawingItem {
                            id,
                            from_col: d.from_col,
                            from_row: d.from_row,
                            from_col_off_px: 0.0,
                            from_row_off_px: 0.0,
                            to_col: Some(d.to_col),
                            to_row: Some(d.to_row),
                            to_col_off_px: 0.0,
                            to_row_off_px: 0.0,
                            fallback_width_px: 320.0,
                            fallback_height_px: 240.0,
                            is_chart: false,
                            bytes: Arc::new(bytes),
                            format,
                        });
                    }
                }
            }
        }
        return WorkbookAuxAssets {
            initial_active_sheet: active,
            sheet_drawings,
            sheet_tables: vec![Vec::new(); sheet_count],
        };
    }
    let Ok(file) = File::open(path) else {
        return WorkbookAuxAssets::default();
    };
    let Ok(mut archive) = ZipArchive::new(BufReader::new(file)) else {
        return WorkbookAuxAssets::default();
    };
    match ext.as_str() {
        "xlsx" | "xlsm" => load_xlsx_aux(&mut archive, model),
        "ods" => load_ods_aux(&mut archive, model),
        _ => WorkbookAuxAssets::default(),
    }
}

/// 从内存 `.xlsx` 字节流提取工作簿辅助资源。
pub fn load_xlsx_aux_from_bytes(bytes: &[u8], model: &Model<'_>) -> WorkbookAuxAssets {
    let Ok(mut archive) = ZipArchive::new(Cursor::new(bytes)) else {
        return WorkbookAuxAssets::default();
    };
    load_xlsx_aux(&mut archive, model)
}

/// 仅供紧凑大表引擎调用：仅从 `.xlsx` 提取初始工作表索引、超级表/透视表区域（不依赖 IronCalc 模型，零大文件扫描开销）。
pub fn load_xlsx_aux_tables_only(path: &Path, sheet_count: usize) -> WorkbookAuxAssets {
    let count = sheet_count.max(1);
    let mut assets = WorkbookAuxAssets {
        initial_active_sheet: 0,
        sheet_drawings: vec![Vec::new(); count],
        sheet_tables: vec![Vec::new(); count],
    };
    let Ok(file) = File::open(path) else {
        return assets;
    };
    let Ok(mut archive) = ZipArchive::new(BufReader::new(file)) else {
        return assets;
    };
    let Some(wb_xml) = read_zip_string(&mut archive, "xl/workbook.xml") else {
        return assets;
    };
    let (active_tab_attr, wb_sheets) = parse_workbook_xml(&wb_xml);
    if let Some(tab) = active_tab_attr
        && tab < count
    {
        assets.initial_active_sheet = tab;
    } else if let Some(first_vis) = wb_sheets.iter().position(|s| !s.hidden)
        && first_vis < count
    {
        assets.initial_active_sheet = first_vis;
    }
    let wb_rels = read_zip_string(&mut archive, "xl/_rels/workbook.xml.rels")
        .map(|s| parse_rels_xml(&s))
        .unwrap_or_default();

    for (sheet_idx, meta) in wb_sheets.iter().enumerate() {
        if sheet_idx >= count {
            break;
        }
        let Some((_, target)) = wb_rels.get(&meta.r_id) else {
            continue;
        };
        let sheet_path = resolve_ooxml_path("xl", target);
        let sheet_dir = sheet_path
            .rsplit_once('/')
            .map(|(d, _)| d)
            .unwrap_or("xl/worksheets");
        let sheet_file = sheet_path
            .rsplit_once('/')
            .map(|(_, f)| f)
            .unwrap_or(&sheet_path);
        let rels_path = format!("{sheet_dir}/_rels/{sheet_file}.rels");
        let Some(rels_xml) = read_zip_string(&mut archive, &rels_path) else {
            continue;
        };
        let rels = parse_rels_xml(&rels_xml);
        for (_, (rtype, rel_target)) in rels {
            let resolved = resolve_ooxml_path(sheet_dir, &rel_target);
            if rtype.ends_with("/table")
                && let Some(xml) = read_zip_string(&mut archive, &resolved)
                && let Some(reg) = parse_xlsx_table_xml(&xml)
            {
                assets.sheet_tables[sheet_idx].push(reg);
            } else if rtype.ends_with("/pivotTable")
                && let Some(xml) = read_zip_string(&mut archive, &resolved)
                && let Some(reg) = parse_xlsx_pivot_xml(&xml)
            {
                assets.sheet_tables[sheet_idx].push(reg);
            }
        }
    }
    assets
}

// ==================== 通用工具函数 ====================

#[inline]
fn local_name(full: &str) -> &str {
    match full.rsplit_once(':') {
        Some((_, r)) => r,
        None => full,
    }
}

fn attr_val(e: &quick_xml::events::BytesStart<'_>, target: &str) -> Option<String> {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == target {
            return attr
                .normalized_value(XmlVersion::default())
                .ok()
                .map(|v| v.into_owned());
        }
    }
    None
}

fn read_zip_string<R: Read + Seek>(archive: &mut ZipArchive<R>, name: &str) -> Option<String> {
    let mut entry = archive.by_name(name).ok()?;
    let mut out = String::new();
    entry.read_to_string(&mut out).ok()?;
    Some(out)
}

fn read_zip_bytes<R: Read + Seek>(archive: &mut ZipArchive<R>, name: &str) -> Option<Vec<u8>> {
    let mut entry = archive.by_name(name).ok()?;
    let mut out = Vec::new();
    entry.read_to_end(&mut out).ok()?;
    Some(out)
}

fn resolve_ooxml_path(base_dir: &str, target: &str) -> String {
    let clean = target.replace('\\', "/");
    if let Some(abs) = clean.strip_prefix('/') {
        return abs.to_string();
    }
    let mut parts: Vec<&str> = base_dir
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    for seg in clean.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn fnv1a_64(bytes: &[u8], salt: u64) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325 ^ salt;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// 识别常见图片格式，若为 WMF/EMF 矢量图元文件则通过 Windows GDI+ 光栅化为 PNG。
fn decode_sheet_image_bytes(
    raw: Vec<u8>,
    hint_path: &str,
) -> Option<(Vec<u8>, SheetImageFormat)> {
    if raw.len() < 8 {
        return None;
    }
    if is_metafile_bytes(&raw)
        || hint_path.to_ascii_lowercase().ends_with(".wmf")
        || hint_path.to_ascii_lowercase().ends_with(".emf")
    {
        let png = rasterize_metafile_to_png(&raw)?;
        return Some((png, SheetImageFormat::Png));
    }
    if raw.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some((raw, SheetImageFormat::Png));
    }
    if raw.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some((raw, SheetImageFormat::Jpeg));
    }
    if raw.starts_with(b"GIF87a") || raw.starts_with(b"GIF89a") {
        return Some((raw, SheetImageFormat::Gif));
    }
    if raw.len() >= 12 && &raw[0..4] == b"RIFF" && &raw[8..12] == b"WEBP" {
        return Some((raw, SheetImageFormat::Webp));
    }
    if raw.starts_with(b"BM") {
        return Some((raw, SheetImageFormat::Bmp));
    }
    let head = std::str::from_utf8(&raw[..raw.len().min(256)]).unwrap_or("");
    if head.contains("<svg") || hint_path.to_ascii_lowercase().ends_with(".svg") {
        return Some((raw, SheetImageFormat::Svg));
    }
    None
}

/// 解析 `.rels` 关系表，返回 `rId -> (Type, Target)`。
fn parse_rels_xml(xml: &str) -> FxHashMap<String, (String, String)> {
    let mut map = FxHashMap::default();
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                if local_name(e.name().as_ref()) == "Relationship" {
                    if let (Some(id), Some(target)) = (attr_val(e, "Id"), attr_val(e, "Target")) {
                        let rtype = attr_val(e, "Type").unwrap_or_default();
                        map.insert(id, (rtype, target));
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    map
}

/// 计算工作表列宽累计像素（用于估算图表锚点尺寸）。
fn estimate_col_x_px(model: &Model<'_>, sheet_idx: usize, target_col: u32) -> f32 {
    let Ok(ws) = model.workbook.worksheet(sheet_idx as u32) else {
        return target_col as f32 * DEFAULT_COL_WIDTH_PX;
    };
    let mut col_w: FxHashMap<u32, f32> = FxHashMap::default();
    for c in &ws.cols {
        let px = if c.hidden {
            0.0
        } else if c.width > 0.0 {
            (c.width * 9.0).clamp(12.0, 1200.0) as f32
        } else {
            DEFAULT_COL_WIDTH_PX
        };
        let s = c.min.saturating_sub(1) as u32;
        let e = (c.max.saturating_sub(1) as u32).min(target_col);
        for i in s..=e {
            col_w.insert(i, px);
        }
    }
    let mut sum = 0.0f32;
    for c in 0..target_col {
        sum += col_w.get(&c).copied().unwrap_or(DEFAULT_COL_WIDTH_PX);
    }
    sum
}

/// 计算工作表行高累计像素（用于估算图表锚点尺寸）。
fn estimate_row_y_px(model: &Model<'_>, sheet_idx: usize, target_row: u32) -> f32 {
    let Ok(ws) = model.workbook.worksheet(sheet_idx as u32) else {
        return target_row as f32 * DEFAULT_ROW_HEIGHT_PX;
    };
    let mut row_h: FxHashMap<u32, f32> = FxHashMap::default();
    for r in &ws.rows {
        let idx = r.r.saturating_sub(1) as u32;
        if idx >= target_row {
            continue;
        }
        let px = if r.hidden {
            0.0
        } else if r.height > 0.0 {
            (r.height * 1.5625).clamp(16.0, 600.0) as f32
        } else {
            DEFAULT_ROW_HEIGHT_PX
        };
        row_h.insert(idx, px);
    }
    let mut sum = 0.0f32;
    for r in 0..target_row {
        sum += row_h.get(&r).copied().unwrap_or(DEFAULT_ROW_HEIGHT_PX);
    }
    sum
}

// ==================== XLSX 辅助资源提取 ====================

#[derive(Debug, Clone)]
struct WorkbookSheetMeta {
    r_id: String,
    hidden: bool,
}

fn parse_workbook_xml(xml: &str) -> (Option<usize>, Vec<WorkbookSheetMeta>) {
    let mut active_tab: Option<usize> = None;
    let mut sheets = Vec::new();
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                match local_name(e.name().as_ref()) {
                    "workbookView" => {
                        if active_tab.is_none()
                            && let Some(v) = attr_val(e, "activeTab")
                            && let Ok(idx) = v.parse::<usize>()
                        {
                            active_tab = Some(idx);
                        }
                    }
                    "sheet" => {
                        if let Some(r_id) = attr_val(e, "id") {
                            let hidden = attr_val(e, "state")
                                .is_some_and(|s| s == "hidden" || s == "veryHidden");
                            sheets.push(WorkbookSheetMeta { r_id, hidden });
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    (active_tab, sheets)
}

fn load_xlsx_aux<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    model: &Model<'_>,
) -> WorkbookAuxAssets {
    let sheet_count = model.workbook.worksheets.len().max(1);
    let mut assets = WorkbookAuxAssets {
        initial_active_sheet: 0,
        sheet_drawings: vec![Vec::new(); sheet_count],
        sheet_tables: vec![Vec::new(); sheet_count],
    };

    let Some(wb_xml) = read_zip_string(archive, "xl/workbook.xml") else {
        return assets;
    };
    let (active_tab_attr, wb_sheets) = parse_workbook_xml(&wb_xml);

    // 决定初始激活工作表：优先遵循 `activeTab`，否则取首个非隐藏工作表
    if let Some(tab) = active_tab_attr
        && tab < sheet_count
    {
        assets.initial_active_sheet = tab;
    } else if let Some(first_vis) = wb_sheets.iter().position(|s| !s.hidden)
        && first_vis < sheet_count
    {
        assets.initial_active_sheet = first_vis;
    }

    let wb_rels = read_zip_string(archive, "xl/_rels/workbook.xml.rels")
        .map(|s| parse_rels_xml(&s))
        .unwrap_or_default();

    // 预先探测 Excel 365 Place-in-Cell 图片（仅当 ZIP 中存在 `xl/richData/richValueRel.xml` 时启用）
    let rich_images = load_xlsx_richdata_images(archive);

    for (sheet_idx, meta) in wb_sheets.iter().enumerate() {
        if sheet_idx >= sheet_count {
            break;
        }
        let Some((_, target)) = wb_rels.get(&meta.r_id) else {
            continue;
        };
        let sheet_path = resolve_ooxml_path("xl", target);
        let sheet_dir = sheet_path
            .rsplit_once('/')
            .map(|(d, _)| d)
            .unwrap_or("xl/worksheets");
        let sheet_file = sheet_path
            .rsplit_once('/')
            .map(|(_, f)| f)
            .unwrap_or(&sheet_path);
        let rels_path = format!("{sheet_dir}/_rels/{sheet_file}.rels");

        if let Some(rels_xml) = read_zip_string(archive, &rels_path) {
            let rels = parse_rels_xml(&rels_xml);
            let mut drawing_targets = Vec::new();
            let mut table_targets = Vec::new();
            let mut pivot_targets = Vec::new();
            for (_, (rtype, rel_target)) in rels {
                let resolved = resolve_ooxml_path(sheet_dir, &rel_target);
                if rtype.ends_with("/drawing") {
                    drawing_targets.push(resolved);
                } else if rtype.ends_with("/table") {
                    table_targets.push(resolved);
                } else if rtype.ends_with("/pivotTable") {
                    pivot_targets.push(resolved);
                }
            }
            drawing_targets.sort();
            table_targets.sort();
            pivot_targets.sort();

            for dp in drawing_targets {
                let items = load_xlsx_drawing_file(archive, &dp, sheet_idx, model);
                assets.sheet_drawings[sheet_idx].extend(items);
            }
            for tp in table_targets {
                if let Some(xml) = read_zip_string(archive, &tp)
                    && let Some(reg) = parse_xlsx_table_xml(&xml)
                {
                    assets.sheet_tables[sheet_idx].push(reg);
                }
            }
            for pp in pivot_targets {
                if let Some(xml) = read_zip_string(archive, &pp)
                    && let Some(reg) = parse_xlsx_pivot_xml(&xml)
                {
                    assets.sheet_tables[sheet_idx].push(reg);
                }
            }
        }

        // 若工作簿含 Excel 365 Place-in-Cell 图片，仅扫描中小型工作表 XML（< 4 MB）定位 `vm="..."` 单元格
        if !rich_images.is_empty() {
            let is_small_sheet = archive
                .by_name(&sheet_path)
                .ok()
                .is_some_and(|f| f.size() <= 4 * 1024 * 1024);
            if is_small_sheet
                && let Some(sheet_xml) = read_zip_string(archive, &sheet_path)
            {
                let cell_pics = extract_richdata_cell_drawings(&sheet_xml, &rich_images);
                assets.sheet_drawings[sheet_idx].extend(cell_pics);
            }
        }
    }

    assets
}

/// 解析 Excel 365 `xl/richData/richValueRel.xml` 及关系表，返回按 0 起始索引对齐的图片 `(bytes, format)` 列表。
fn load_xlsx_richdata_images<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
) -> Vec<Option<(Arc<Vec<u8>>, SheetImageFormat, u64)>> {
    let Some(rel_xml) = read_zip_string(archive, "xl/richData/richValueRel.xml") else {
        return Vec::new();
    };
    let Some(rels_xml) = read_zip_string(archive, "xl/richData/_rels/richValueRel.xml.rels") else {
        return Vec::new();
    };
    let rels = parse_rels_xml(&rels_xml);
    let mut r_ids = Vec::new();
    let mut reader = Reader::from_str(&rel_xml);
    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                if local_name(e.name().as_ref()) == "rel"
                    && let Some(id) = attr_val(e, "id")
                {
                    r_ids.push(id);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    let mut out = Vec::with_capacity(r_ids.len());
    for (idx, rid) in r_ids.into_iter().enumerate() {
        let item = rels.get(&rid).and_then(|(_, target)| {
            let path = resolve_ooxml_path("xl/richData", target);
            let raw = read_zip_bytes(archive, &path)?;
            let (bytes, fmt) = decode_sheet_image_bytes(raw, &path)?;
            let id = fnv1a_64(&bytes, 0x3650 + idx as u64);
            Some((Arc::new(bytes), fmt, id))
        });
        out.push(item);
    }
    out
}

/// 扫描工作表 XML 中带 `vm="..."` 的单元格，将 Excel 365 Place-in-Cell 图片锚定至该单元格内部。
fn extract_richdata_cell_drawings(
    sheet_xml: &str,
    rich_images: &[Option<(Arc<Vec<u8>>, SheetImageFormat, u64)>],
) -> Vec<SheetDrawingItem> {
    let mut items = Vec::new();
    let mut reader = Reader::from_str(sheet_xml);
    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                if local_name(e.name().as_ref()) == "c"
                    && let Some(vm_str) = attr_val(e, "vm")
                    && let Ok(vm_idx_1) = vm_str.parse::<usize>()
                    && vm_idx_1 >= 1
                    && let Some(ref_str) = attr_val(e, "r")
                    && let Some((row, col)) = parse_cell_ref(&ref_str)
                {
                    let img_idx = (vm_idx_1 - 1).min(rich_images.len().saturating_sub(1));
                    if let Some(Some((bytes, format, id))) = rich_images.get(img_idx) {
                        items.push(SheetDrawingItem {
                            id: id.wrapping_add(((row as u64) << 16) ^ (col as u64)),
                            from_col: col,
                            from_row: row,
                            from_col_off_px: 2.0,
                            from_row_off_px: 2.0,
                            to_col: Some(col + 1),
                            to_row: Some(row + 1),
                            to_col_off_px: -2.0,
                            to_row_off_px: -2.0,
                            fallback_width_px: 96.0,
                            fallback_height_px: 72.0,
                            is_chart: false,
                            bytes: bytes.clone(),
                            format: *format,
                        });
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    items
}

#[derive(Debug, Default)]
struct RawDrawingAnchor {
    from_col: u32,
    from_row: u32,
    from_col_off: f64,
    from_row_off: f64,
    has_to: bool,
    to_col: u32,
    to_row: u32,
    to_col_off: f64,
    to_row_off: f64,
    ext_cx: f64,
    ext_cy: f64,
    blip_rid: Option<String>,
    chart_rid: Option<String>,
}

/// 解析单个 `xl/drawings/drawing*.xml` 及其关系文件，生成图片与图表对象列表。
fn load_xlsx_drawing_file<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    drawing_path: &str,
    sheet_idx: usize,
    model: &Model<'_>,
) -> Vec<SheetDrawingItem> {
    let Some(xml) = read_zip_string(archive, drawing_path) else {
        return Vec::new();
    };
    let dir = drawing_path
        .rsplit_once('/')
        .map(|(d, _)| d)
        .unwrap_or("xl/drawings");
    let file = drawing_path
        .rsplit_once('/')
        .map(|(_, f)| f)
        .unwrap_or(drawing_path);
    let rels_path = format!("{dir}/_rels/{file}.rels");
    let rels = read_zip_string(archive, &rels_path)
        .map(|s| parse_rels_xml(&s))
        .unwrap_or_default();

    let anchors = parse_xlsx_drawing_anchors(&xml);
    let mut items = Vec::with_capacity(anchors.len());

    for (idx, a) in anchors.into_iter().enumerate() {
        let from_col_off_px = (a.from_col_off / EMU_PER_PX) as f32;
        let from_row_off_px = (a.from_row_off / EMU_PER_PX) as f32;
        let to_col_off_px = (a.to_col_off / EMU_PER_PX) as f32;
        let to_row_off_px = (a.to_row_off / EMU_PER_PX) as f32;

        let (est_w, est_h) = if a.has_to {
            let x0 = estimate_col_x_px(model, sheet_idx, a.from_col) + from_col_off_px;
            let x1 = estimate_col_x_px(model, sheet_idx, a.to_col) + to_col_off_px;
            let y0 = estimate_row_y_px(model, sheet_idx, a.from_row) + from_row_off_px;
            let y1 = estimate_row_y_px(model, sheet_idx, a.to_row) + to_row_off_px;
            ((x1 - x0).max(48.0), (y1 - y0).max(36.0))
        } else {
            let w = if a.ext_cx > 0.0 {
                (a.ext_cx / EMU_PER_PX) as f32
            } else {
                360.0
            };
            let h = if a.ext_cy > 0.0 {
                (a.ext_cy / EMU_PER_PX) as f32
            } else {
                240.0
            };
            (w.max(32.0), h.max(24.0))
        };

        if let Some(chart_rid) = a.chart_rid {
            if let Some((_, target)) = rels.get(&chart_rid) {
                let chart_path = resolve_ooxml_path(dir, target);
                if let Some(chart_xml) = read_zip_string(archive, &chart_path) {
                    let mut spec = parse_ooxml_chart_xml(&chart_xml).unwrap_or_default();
                    if spec.series.is_empty()
                        || spec.series.iter().all(|s| s.values.is_empty())
                    {
                        hydrate_ooxml_chart_from_model(&chart_xml, model, &mut spec);
                    }
                    if !spec.series.is_empty() {
                        let svg_w = est_w.clamp(220.0, 960.0);
                        let svg_h = est_h.clamp(160.0, 640.0);
                        let bytes = render_chart_to_svg(&spec, svg_w, svg_h);
                        let id = fnv1a_64(&bytes, (sheet_idx as u64) << 24 | idx as u64);
                        items.push(SheetDrawingItem {
                            id,
                            from_col: a.from_col,
                            from_row: a.from_row,
                            from_col_off_px,
                            from_row_off_px,
                            to_col: a.has_to.then_some(a.to_col),
                            to_row: a.has_to.then_some(a.to_row),
                            to_col_off_px,
                            to_row_off_px,
                            fallback_width_px: est_w,
                            fallback_height_px: est_h,
                            is_chart: true,
                            bytes: Arc::new(bytes),
                            format: SheetImageFormat::Svg,
                        });
                    }
                }
            }
        } else if let Some(blip_rid) = a.blip_rid {
            if let Some((_, target)) = rels.get(&blip_rid) {
                let media_path = resolve_ooxml_path(dir, target);
                if let Some(raw) = read_zip_bytes(archive, &media_path)
                    && let Some((bytes, format)) = decode_sheet_image_bytes(raw, &media_path)
                {
                    let id = fnv1a_64(&bytes, 0x5100 + ((sheet_idx as u64) << 16) + idx as u64);
                    items.push(SheetDrawingItem {
                        id,
                        from_col: a.from_col,
                        from_row: a.from_row,
                        from_col_off_px,
                        from_row_off_px,
                        to_col: a.has_to.then_some(a.to_col),
                        to_row: a.has_to.then_some(a.to_row),
                        to_col_off_px,
                        to_row_off_px,
                        fallback_width_px: est_w,
                        fallback_height_px: est_h,
                        is_chart: false,
                        bytes: Arc::new(bytes),
                        format,
                    });
                }
            }
        }
    }

    items
}

fn parse_xlsx_drawing_anchors(xml: &str) -> Vec<RawDrawingAnchor> {
    let mut out = Vec::new();
    let mut reader = Reader::from_str(xml);
    let mut cur: Option<RawDrawingAnchor> = None;
    let mut in_from = false;
    let mut in_to = false;
    let mut text_tag: Option<String> = None;
    let mut text_buf = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => {
                let qn = e.name();
                let ln = local_name(qn.as_ref());
                match ln {
                    "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor" => {
                        cur = Some(RawDrawingAnchor::default());
                        in_from = false;
                        in_to = false;
                    }
                    "from" if cur.is_some() => in_from = true,
                    "to" if cur.is_some() => {
                        in_to = true;
                        if let Some(a) = cur.as_mut() {
                            a.has_to = true;
                        }
                    }
                    "col" | "colOff" | "row" | "rowOff" if in_from || in_to => {
                        text_tag = Some(ln.to_string());
                        text_buf.clear();
                    }
                    "pos" if cur.is_some() => {
                        if let Some(a) = cur.as_mut() {
                            if let Some(x) = attr_val(e, "x").and_then(|v| v.parse::<f64>().ok()) {
                                a.from_col_off = x;
                            }
                            if let Some(y) = attr_val(e, "y").and_then(|v| v.parse::<f64>().ok()) {
                                a.from_row_off = y;
                            }
                        }
                    }
                    "ext" if cur.is_some() => {
                        if let Some(a) = cur.as_mut()
                            && a.ext_cx == 0.0
                        {
                            if let Some(cx) = attr_val(e, "cx").and_then(|v| v.parse::<f64>().ok()) {
                                a.ext_cx = cx;
                            }
                            if let Some(cy) = attr_val(e, "cy").and_then(|v| v.parse::<f64>().ok()) {
                                a.ext_cy = cy;
                            }
                        }
                    }
                    "blip" if cur.is_some() => {
                        if let Some(a) = cur.as_mut()
                            && a.blip_rid.is_none()
                        {
                            a.blip_rid = attr_val(e, "embed").or_else(|| attr_val(e, "link"));
                        }
                    }
                    "chart" if cur.is_some() => {
                        if let Some(a) = cur.as_mut()
                            && a.chart_rid.is_none()
                        {
                            a.chart_rid = attr_val(e, "id");
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(ref e)) => {
                let qn = e.name();
                let ln = local_name(qn.as_ref());
                if let Some(a) = cur.as_mut() {
                    match ln {
                        "pos" => {
                            if let Some(x) = attr_val(e, "x").and_then(|v| v.parse::<f64>().ok()) {
                                a.from_col_off = x;
                            }
                            if let Some(y) = attr_val(e, "y").and_then(|v| v.parse::<f64>().ok()) {
                                a.from_row_off = y;
                            }
                        }
                        "ext" if a.ext_cx == 0.0 => {
                            if let Some(cx) = attr_val(e, "cx").and_then(|v| v.parse::<f64>().ok()) {
                                a.ext_cx = cx;
                            }
                            if let Some(cy) = attr_val(e, "cy").and_then(|v| v.parse::<f64>().ok()) {
                                a.ext_cy = cy;
                            }
                        }
                        "blip" if a.blip_rid.is_none() => {
                            a.blip_rid = attr_val(e, "embed").or_else(|| attr_val(e, "link"));
                        }
                        "chart" if a.chart_rid.is_none() => {
                            a.chart_rid = attr_val(e, "id");
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::Text(ref t)) => {
                if text_tag.is_some() {
                    let s = t.xml_content(XmlVersion::default());
                    text_buf.push_str(&s);
                }
            }
            Ok(Event::End(ref e)) => {
                let qn = e.name();
                let ln = local_name(qn.as_ref());
                match ln {
                    "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor" => {
                        if let Some(a) = cur.take()
                            && (a.blip_rid.is_some() || a.chart_rid.is_some())
                        {
                            out.push(a);
                        }
                        in_from = false;
                        in_to = false;
                    }
                    "from" => in_from = false,
                    "to" => in_to = false,
                    "col" | "colOff" | "row" | "rowOff" => {
                        if let (Some(tag), Some(a)) = (text_tag.take(), cur.as_mut()) {
                            let val = text_buf.trim();
                            if in_from {
                                match tag.as_str() {
                                    "col" => a.from_col = val.parse().unwrap_or(0),
                                    "row" => a.from_row = val.parse().unwrap_or(0),
                                    "colOff" => a.from_col_off = val.parse().unwrap_or(0.0),
                                    "rowOff" => a.from_row_off = val.parse().unwrap_or(0.0),
                                    _ => {}
                                }
                            } else if in_to {
                                match tag.as_str() {
                                    "col" => a.to_col = val.parse().unwrap_or(0),
                                    "row" => a.to_row = val.parse().unwrap_or(0),
                                    "colOff" => a.to_col_off = val.parse().unwrap_or(0.0),
                                    "rowOff" => a.to_row_off = val.parse().unwrap_or(0.0),
                                    _ => {}
                                }
                            }
                        }
                        text_buf.clear();
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

/// 当 OOXML 图表缺少 `<c:numCache>` 缓存时，按 `<c:f>` 工作表区域公式从 IronCalc 模型回读数值与类目。
fn hydrate_ooxml_chart_from_model(xml: &str, model: &Model<'_>, spec: &mut ChartSpec) {
    let mut reader = Reader::from_str(xml);
    let mut in_ser = false;
    let mut section = "";
    let mut in_f = false;
    let mut f_buf = String::new();
    let mut cur_name = String::new();
    let mut cur_vals: Vec<f64> = Vec::new();
    let mut cur_x_vals: Vec<f64> = Vec::new();
    let mut new_series = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => match local_name(e.name().as_ref()) {
                "ser" => {
                    in_ser = true;
                    cur_name.clear();
                    cur_vals.clear();
                    cur_x_vals.clear();
                }
                "tx" if in_ser => section = "tx",
                "cat" if in_ser => section = "cat",
                "val" | "yVal" if in_ser => section = "val",
                "xVal" if in_ser => section = "xVal",
                "f" if in_ser && !section.is_empty() => {
                    in_f = true;
                    f_buf.clear();
                }
                _ => {}
            },
            Ok(Event::Text(ref t)) => {
                if in_f {
                    let s = t.xml_content(XmlVersion::default());
                    f_buf.push_str(&s);
                }
            }
            Ok(Event::End(ref e)) => match local_name(e.name().as_ref()) {
                "f" if in_f => {
                    in_f = false;
                    let formula = f_buf.trim().to_string();
                    match section {
                        "tx" => {
                            let texts = eval_excel_ref_texts(model, &formula);
                            if let Some(first) = texts.into_iter().find(|s| !s.is_empty()) {
                                cur_name = first;
                            }
                        }
                        "cat" => {
                            if spec.categories.is_empty() {
                                spec.categories = eval_excel_ref_texts(model, &formula);
                            }
                        }
                        "val" => {
                            cur_vals = eval_excel_ref_numbers(model, &formula);
                        }
                        "xVal" => {
                            cur_x_vals = eval_excel_ref_numbers(model, &formula);
                        }
                        _ => {}
                    }
                }
                "tx" | "cat" | "val" | "yVal" | "xVal" => section = "",
                "ser" if in_ser => {
                    in_ser = false;
                    if !cur_vals.is_empty() {
                        let name = if cur_name.is_empty() {
                            format!("系列 {}", new_series.len() + 1)
                        } else {
                            cur_name.clone()
                        };
                        new_series.push(ChartSeries {
                            name,
                            values: cur_vals.clone(),
                            x_values: cur_x_vals.clone(),
                            color_hex: None,
                        });
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    if !new_series.is_empty() {
        spec.series = new_series;
    }
}

fn resolve_sheet_and_range(
    model: &Model<'_>,
    expr: &str,
    sep: char,
) -> Option<(u32, (u32, u32), (u32, u32))> {
    let cleaned = expr.trim().replace('$', "");
    let (sheet_part, range_part) = if let Some((s, r)) = cleaned.rsplit_once(sep) {
        (s.trim().trim_matches('\''), r.trim())
    } else {
        ("", cleaned.as_str())
    };
    let sheet_idx = if sheet_part.is_empty() {
        0u32
    } else {
        model
            .workbook
            .worksheets
            .iter()
            .position(|ws| ws.name == sheet_part)
            .unwrap_or(0) as u32
    };
    let ((r0, c0), (r1, c1)) = if let Some((a, b)) = range_part.split_once(':') {
        let b_clean = b.rsplit_once(sep).map(|(_, x)| x).unwrap_or(b);
        let p0 = parse_cell_ref(a)?;
        let p1 = parse_cell_ref(b_clean)?;
        ((p0.0.min(p1.0), p0.1.min(p1.1)), (p0.0.max(p1.0), p0.1.max(p1.1)))
    } else {
        let p = parse_cell_ref(range_part)?;
        (p, p)
    };
    Some((sheet_idx, (r0, c0), (r1, c1)))
}

fn eval_excel_ref_texts(model: &Model<'_>, expr: &str) -> Vec<String> {
    let Some((s, (r0, c0), (r1, c1))) = resolve_sheet_and_range(model, expr, '!') else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for r in r0..=r1.min(r0 + 256) {
        for c in c0..=c1.min(c0 + 64) {
            let txt = model
                .get_formatted_cell_value(s, (r + 1) as i32, (c + 1) as i32)
                .unwrap_or_default();
            out.push(txt);
        }
    }
    out
}

fn eval_excel_ref_numbers(model: &Model<'_>, expr: &str) -> Vec<f64> {
    let Some((s, (r0, c0), (r1, c1))) = resolve_sheet_and_range(model, expr, '!') else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for r in r0..=r1.min(r0 + 256) {
        for c in c0..=c1.min(c0 + 64) {
            let v = match model.get_cell_value_by_index(s, (r + 1) as i32, (c + 1) as i32) {
                Ok(IcCellValue::Number(n)) => n,
                _ => 0.0,
            };
            out.push(v);
        }
    }
    out
}

/// 根据 Excel `TableStyle*` / `PivotStyle*` 样式名映射标准 Office/WPS 配色板。
fn table_style_palette(style_name: &str, is_pivot: bool) -> (ColorRgb, ColorRgb, ColorRgb, ColorRgb) {
    let lower = style_name.to_ascii_lowercase();
    if is_pivot {
        if lower.contains("dark") {
            return (
                ColorRgb::from_u32_rgb(0x2F5597),
                ColorRgb::from_u32_rgb(0xFFFFFF),
                ColorRgb::from_u32_rgb(0xEDF2F8),
                ColorRgb::from_u32_rgb(0x8EA9DB),
            );
        }
        // PivotStyleLight16（WPS/Excel 默认数据透视表浅蓝主题）
        return (
            ColorRgb::from_u32_rgb(0xD9E1F2),
            ColorRgb::from_u32_rgb(0x1F2937),
            ColorRgb::from_u32_rgb(0xF2F5FA),
            ColorRgb::from_u32_rgb(0x8EA9DB),
        );
    }

    // Excel 超级表颜色族判定
    if lower.contains("medium7") || lower.contains("medium14") || lower.contains("light14") {
        // 绿色系
        (
            ColorRgb::from_u32_rgb(0x70AD47),
            ColorRgb::from_u32_rgb(0xFFFFFF),
            ColorRgb::from_u32_rgb(0xE2EFDA),
            ColorRgb::from_u32_rgb(0xA9D08E),
        )
    } else if lower.contains("medium3") || lower.contains("medium10") || lower.contains("light10") {
        // 橙红系
        (
            ColorRgb::from_u32_rgb(0xED7D31),
            ColorRgb::from_u32_rgb(0xFFFFFF),
            ColorRgb::from_u32_rgb(0xFCE4D6),
            ColorRgb::from_u32_rgb(0xF4B084),
        )
    } else if lower.contains("medium4") || lower.contains("medium11") || lower.contains("light11") {
        // 灰色系
        (
            ColorRgb::from_u32_rgb(0x7F7F7F),
            ColorRgb::from_u32_rgb(0xFFFFFF),
            ColorRgb::from_u32_rgb(0xEDEDED),
            ColorRgb::from_u32_rgb(0xBFBFBF),
        )
    } else if lower.contains("light") {
        // 浅色超级表
        (
            ColorRgb::from_u32_rgb(0xD9E1F2),
            ColorRgb::from_u32_rgb(0x1F2937),
            ColorRgb::from_u32_rgb(0xEDF2F8),
            ColorRgb::from_u32_rgb(0x8EA9DB),
        )
    } else {
        // 默认经典蓝色系（TableStyleMedium9 / Medium2 等）
        (
            ColorRgb::from_u32_rgb(0x4472C4),
            ColorRgb::from_u32_rgb(0xFFFFFF),
            ColorRgb::from_u32_rgb(0xD9E1F2),
            ColorRgb::from_u32_rgb(0x8EA9DB),
        )
    }
}

/// 解析 `xl/tables/table*.xml` 超级表定义。
fn parse_xlsx_table_xml(xml: &str) -> Option<SheetTableRegion> {
    let mut reader = Reader::from_str(xml);
    let mut range: Option<((u32, u32), (u32, u32))> = None;
    let mut header_rows = 1u32;
    let mut has_totals_row = false;
    let mut style_name = String::from("TableStyleMedium9");
    let mut show_row_stripes = true;

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                match local_name(e.name().as_ref()) {
                    "table" => {
                        if let Some(ref_str) = attr_val(e, "ref") {
                            range = parse_range_ref(&ref_str);
                        }
                        if let Some(hc) = attr_val(e, "headerRowCount")
                            && let Ok(n) = hc.parse::<u32>()
                        {
                            header_rows = n;
                        }
                        if attr_val(e, "totalsRowCount")
                            .and_then(|v| v.parse::<u32>().ok())
                            .unwrap_or(0)
                            > 0
                        {
                            has_totals_row = true;
                        }
                    }
                    "tableStyleInfo" => {
                        if let Some(name) = attr_val(e, "name")
                            && !name.is_empty()
                        {
                            style_name = name;
                        }
                        if let Some(sr) = attr_val(e, "showRowStripes") {
                            show_row_stripes = sr != "0" && sr != "false";
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    let ((r0, c0), (r1, c1)) = range?;
    let (header_fill, header_text, stripe_fill, border_color) =
        table_style_palette(&style_name, false);
    Some(SheetTableRegion {
        start_row: r0,
        start_col: c0,
        end_row: r1,
        end_col: c1,
        header_rows,
        has_totals_row,
        show_row_stripes,
        is_pivot: false,
        header_fill,
        header_text,
        stripe_fill,
        border_color,
    })
}

/// 解析 `xl/pivotTables/pivotTable*.xml` 数据透视表定义。
fn parse_xlsx_pivot_xml(xml: &str) -> Option<SheetTableRegion> {
    let mut reader = Reader::from_str(xml);
    let mut range: Option<((u32, u32), (u32, u32))> = None;
    let mut header_rows = 1u32;
    let mut style_name = String::from("PivotStyleLight16");
    let mut show_row_stripes = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                match local_name(e.name().as_ref()) {
                    "location" => {
                        if let Some(ref_str) = attr_val(e, "ref") {
                            range = parse_range_ref(&ref_str);
                        }
                        if let Some(fdr) = attr_val(e, "firstDataRow")
                            && let Ok(n) = fdr.parse::<u32>()
                        {
                            header_rows = n.clamp(1, 3);
                        }
                    }
                    "pivotTableStyleInfo" => {
                        if let Some(name) = attr_val(e, "name")
                            && !name.is_empty()
                        {
                            style_name = name;
                        }
                        if let Some(sr) = attr_val(e, "showRowStripes") {
                            show_row_stripes = sr == "1" || sr == "true";
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    let ((r0, c0), (r1, c1)) = range?;
    let (header_fill, header_text, stripe_fill, border_color) =
        table_style_palette(&style_name, true);
    Some(SheetTableRegion {
        start_row: r0,
        start_col: c0,
        end_row: r1,
        end_col: c1,
        header_rows,
        has_totals_row: true,
        show_row_stripes,
        is_pivot: true,
        header_fill,
        header_text,
        stripe_fill,
        border_color,
    })
}

// ==================== ODS 图片与图表提取 ====================

/// 将 CSS/SVG 长度（`cm`/`mm`/`in`/`pt`/`px`）转换为 96 DPI 像素。
fn parse_svg_len_px(raw: &str) -> Option<f32> {
    let s = raw.trim();
    if let Some(v) = s.strip_suffix("cm") {
        v.trim().parse::<f32>().ok().map(|n| n * 96.0 / 2.54)
    } else if let Some(v) = s.strip_suffix("mm") {
        v.trim().parse::<f32>().ok().map(|n| n * 96.0 / 25.4)
    } else if let Some(v) = s.strip_suffix("in") {
        v.trim().parse::<f32>().ok().map(|n| n * 96.0)
    } else if let Some(v) = s.strip_suffix("pt") {
        v.trim().parse::<f32>().ok().map(|n| n * 96.0 / 72.0)
    } else if let Some(v) = s.strip_suffix("px") {
        v.trim().parse::<f32>().ok()
    } else {
        s.parse::<f32>().ok()
    }
}

#[derive(Debug, Default)]
struct PendingOdsFrame {
    sheet_idx: usize,
    from_col: u32,
    from_row: u32,
    x_px: f32,
    y_px: f32,
    w_px: f32,
    h_px: f32,
    object_href: Option<String>,
    image_href: Option<String>,
}

/// 从 `.ods` 压缩包的 `content.xml` 单遍扫描所有工作表的图片与图表对象。
fn load_ods_aux<R: Read + Seek>(archive: &mut ZipArchive<R>, model: &Model<'_>) -> WorkbookAuxAssets {
    let sheet_count = model.workbook.worksheets.len().max(1);
    let mut assets = WorkbookAuxAssets {
        initial_active_sheet: 0,
        sheet_drawings: vec![Vec::new(); sheet_count],
        sheet_tables: vec![Vec::new(); sheet_count],
    };

    let Some(content_xml) = read_zip_string(archive, "content.xml") else {
        return assets;
    };

    let mut name_to_idx: FxHashMap<String, usize> = FxHashMap::default();
    for (i, ws) in model.workbook.worksheets.iter().enumerate() {
        name_to_idx.insert(ws.name.clone(), i);
    }

    let mut frames: Vec<PendingOdsFrame> = Vec::new();
    let mut reader = Reader::from_str(&content_xml);
    let mut cur_sheet: Option<usize> = None;
    let mut cur_row: u32 = 0;
    let mut cur_col: u32 = 0;
    let mut row_repeat: u32 = 1;
    let mut in_shapes = false;
    let mut in_cell = false;
    let mut cur_frame: Option<PendingOdsFrame> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                "table:table" => {
                    cur_sheet = attr_val(e, "name").and_then(|n| name_to_idx.get(&n).copied());
                    cur_row = 0;
                    cur_col = 0;
                }
                "table:shapes" => in_shapes = true,
                "table:table-row" => {
                    cur_col = 0;
                    row_repeat = attr_val(e, "number-rows-repeated")
                        .and_then(|v| v.parse::<u32>().ok())
                        .unwrap_or(1)
                        .min(100_000);
                }
                "table:table-cell" | "table:covered-table-cell" => {
                    in_cell = true;
                    let rep = attr_val(e, "number-columns-repeated")
                        .and_then(|v| v.parse::<u32>().ok())
                        .unwrap_or(1)
                        .min(16_384);
                    // 记录当前单元格起点供嵌套 `<draw:frame>` 使用；`End` 时推进 `cur_col`
                    if rep > 1 {
                        // 有重复时稍后在 End 里推进；单格则先保持 `cur_col` 不变，End 再 +1
                        let _ = rep;
                    }
                }
                "draw:frame" => {
                    if let Some(s_idx) = cur_sheet {
                        let x_px = attr_val(e, "x")
                            .and_then(|v| parse_svg_len_px(&v))
                            .unwrap_or(0.0);
                        let y_px = attr_val(e, "y")
                            .and_then(|v| parse_svg_len_px(&v))
                            .unwrap_or(0.0);
                        let w_px = attr_val(e, "width")
                            .and_then(|v| parse_svg_len_px(&v))
                            .unwrap_or(320.0);
                        let h_px = attr_val(e, "height")
                            .and_then(|v| parse_svg_len_px(&v))
                            .unwrap_or(200.0);
                        let (fc, fr) = if in_cell && !in_shapes {
                            (cur_col, cur_row)
                        } else {
                            (0, 0)
                        };
                        cur_frame = Some(PendingOdsFrame {
                            sheet_idx: s_idx,
                            from_col: fc,
                            from_row: fr,
                            x_px,
                            y_px,
                            w_px: w_px.max(24.0),
                            h_px: h_px.max(24.0),
                            object_href: None,
                            image_href: None,
                        });
                    }
                }
                "draw:object" => {
                    if let Some(f) = cur_frame.as_mut()
                        && let Some(href) = attr_val(e, "href")
                    {
                        f.object_href = Some(href);
                    }
                }
                "draw:image" => {
                    if let Some(f) = cur_frame.as_mut()
                        && f.image_href.is_none()
                        && let Some(href) = attr_val(e, "href")
                    {
                        f.image_href = Some(href);
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(ref e)) => match e.name().as_ref() {
                "table:table-row" => {
                    let rep = attr_val(e, "number-rows-repeated")
                        .and_then(|v| v.parse::<u32>().ok())
                        .unwrap_or(1)
                        .min(100_000);
                    cur_row = cur_row.saturating_add(rep);
                }
                "table:table-cell" | "table:covered-table-cell" => {
                    let rep = attr_val(e, "number-columns-repeated")
                        .and_then(|v| v.parse::<u32>().ok())
                        .unwrap_or(1)
                        .min(16_384);
                    cur_col = cur_col.saturating_add(rep);
                }
                "draw:object" => {
                    if let Some(f) = cur_frame.as_mut()
                        && let Some(href) = attr_val(e, "href")
                    {
                        f.object_href = Some(href);
                    }
                }
                "draw:image" => {
                    if let Some(f) = cur_frame.as_mut()
                        && f.image_href.is_none()
                        && let Some(href) = attr_val(e, "href")
                    {
                        f.image_href = Some(href);
                    }
                }
                _ => {}
            },
            Ok(Event::End(ref e)) => match e.name().as_ref() {
                "draw:frame" => {
                    if let Some(f) = cur_frame.take() {
                        frames.push(f);
                    }
                }
                "table:table-cell" | "table:covered-table-cell" => {
                    in_cell = false;
                    cur_col = cur_col.saturating_add(1);
                }
                "table:table-row" => {
                    cur_row = cur_row.saturating_add(row_repeat);
                    row_repeat = 1;
                }
                "table:shapes" => in_shapes = false,
                "table:table" => cur_sheet = None,
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    for (idx, f) in frames.into_iter().enumerate() {
        if f.sheet_idx >= sheet_count {
            continue;
        }
        // 1. 优先解析 `<draw:object xlink:href="./Object N"/>` 指向的 ODS 图表
        if let Some(ref obj_href) = f.object_href {
            let obj_dir = obj_href
                .trim_start_matches("./")
                .trim_start_matches('/')
                .trim_end_matches('/');
            let obj_content = format!("{obj_dir}/content.xml");
            if let Some(obj_xml) = read_zip_string(archive, &obj_content) {
                let mut spec = parse_ods_chart_with_model(&obj_xml, model);
                if spec.series.is_empty()
                    && let Some(fallback) = parse_ods_chart_xml(&obj_xml)
                {
                    spec = fallback;
                }
                if !spec.series.is_empty() {
                    let svg_w = f.w_px.clamp(220.0, 960.0);
                    let svg_h = f.h_px.clamp(140.0, 640.0);
                    let bytes = render_chart_to_svg(&spec, svg_w, svg_h);
                    let id = fnv1a_64(&bytes, 0x0D5C + idx as u64);
                    assets.sheet_drawings[f.sheet_idx].push(SheetDrawingItem {
                        id,
                        from_col: f.from_col,
                        from_row: f.from_row,
                        from_col_off_px: f.x_px,
                        from_row_off_px: f.y_px,
                        to_col: None,
                        to_row: None,
                        to_col_off_px: 0.0,
                        to_row_off_px: 0.0,
                        fallback_width_px: f.w_px,
                        fallback_height_px: f.h_px,
                        is_chart: true,
                        bytes: Arc::new(bytes),
                        format: SheetImageFormat::Svg,
                    });
                    continue;
                }
            }
        }

        // 2. 解析 `<draw:image xlink:href="Pictures/..."/>` 嵌入图片
        if let Some(ref img_href) = f.image_href {
            let img_path = img_href.trim_start_matches("./").trim_start_matches('/');
            if let Some(raw) = read_zip_bytes(archive, img_path)
                && let Some((bytes, format)) = decode_sheet_image_bytes(raw, img_path)
            {
                let id = fnv1a_64(&bytes, 0x0D51 + idx as u64);
                assets.sheet_drawings[f.sheet_idx].push(SheetDrawingItem {
                    id,
                    from_col: f.from_col,
                    from_row: f.from_row,
                    from_col_off_px: f.x_px,
                    from_row_off_px: f.y_px,
                    to_col: None,
                    to_row: None,
                    to_col_off_px: 0.0,
                    to_row_off_px: 0.0,
                    fallback_width_px: f.w_px,
                    fallback_height_px: f.h_px,
                    is_chart: false,
                    bytes: Arc::new(bytes),
                    format,
                });
            }
        }
    }

    assets
}

/// 解析 ODS 嵌入图表对象（`Object N/content.xml`），直接从主工作簿 `model` 回读引用的类目与系列数据。
fn parse_ods_chart_with_model(xml: &str, model: &Model<'_>) -> ChartSpec {
    let mut spec = ChartSpec {
        kind: ChartKind::Column,
        grouping: ChartGrouping::Clustered,
        show_legend: false,
        ..ChartSpec::default()
    };

    let mut reader = Reader::from_str(xml);
    let mut in_title = false;
    let mut title_buf = String::new();
    let mut is_vertical_bar = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                let qn = e.name();
                let ln = local_name(qn.as_ref());
                match ln {
                    "chart" => {
                        if let Some(cls) = attr_val(e, "class") {
                            spec.kind = map_ods_chart_class(&cls);
                        }
                    }
                    "chart-properties" => {
                        if attr_val(e, "vertical").as_deref() == Some("true") {
                            is_vertical_bar = true;
                        }
                        if attr_val(e, "percentage").as_deref() == Some("true") {
                            spec.grouping = ChartGrouping::PercentStacked;
                        } else if attr_val(e, "stacked").as_deref() == Some("true") {
                            spec.grouping = ChartGrouping::Stacked;
                        }
                    }
                    "legend" => {
                        spec.show_legend = true;
                    }
                    "title" => {
                        in_title = true;
                        title_buf.clear();
                    }
                    "categories" => {
                        if let Some(addr) = attr_val(e, "cell-range-address") {
                            spec.categories = eval_ods_range_texts(model, &addr);
                        }
                    }
                    "series" => {
                        if let Some(cls) = attr_val(e, "class")
                            && spec.series.is_empty()
                        {
                            spec.kind = map_ods_chart_class(&cls);
                        }
                        if let Some(val_addr) = attr_val(e, "values-cell-range-address") {
                            let values = eval_ods_range_numbers(model, &val_addr);
                            let name = attr_val(e, "label-cell-address")
                                .and_then(|a| {
                                    eval_ods_range_texts(model, &a)
                                        .into_iter()
                                        .find(|s| !s.is_empty())
                                })
                                .unwrap_or_else(|| format!("系列 {}", spec.series.len() + 1));
                            if !values.is_empty() {
                                spec.series.push(ChartSeries {
                                    name,
                                    values,
                                    x_values: Vec::new(),
                                    color_hex: None,
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(ref t)) => {
                if in_title {
                    let s = t.xml_content(XmlVersion::default());
                    title_buf.push_str(&s);
                }
            }
            Ok(Event::End(ref e)) => {
                if local_name(e.name().as_ref()) == "title" {
                    in_title = false;
                    let t = title_buf.trim();
                    if !t.is_empty() {
                        spec.title = Some(t.to_string());
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    if is_vertical_bar && spec.kind == ChartKind::Column {
        spec.kind = ChartKind::Bar;
    }
    if spec.series.len() > 1 {
        spec.show_legend = true;
    }
    spec
}

fn map_ods_chart_class(cls: &str) -> ChartKind {
    match cls.rsplit_once(':').map(|(_, r)| r).unwrap_or(cls) {
        "line" => ChartKind::Line,
        "area" => ChartKind::Area,
        "circle" => ChartKind::Pie,
        "ring" => ChartKind::Doughnut,
        "scatter" | "bubble" => ChartKind::Scatter,
        "radar" | "filled-radar" => ChartKind::Radar,
        _ => ChartKind::Column,
    }
}

fn eval_ods_range_texts(model: &Model<'_>, addr: &str) -> Vec<String> {
    let first = addr.split_whitespace().next().unwrap_or(addr);
    let Some((s, (r0, c0), (r1, c1))) = resolve_sheet_and_range(model, first, '.') else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for r in r0..=r1.min(r0 + 256) {
        for c in c0..=c1.min(c0 + 64) {
            let txt = model
                .get_formatted_cell_value(s, (r + 1) as i32, (c + 1) as i32)
                .unwrap_or_default();
            out.push(txt);
        }
    }
    out
}

fn eval_ods_range_numbers(model: &Model<'_>, addr: &str) -> Vec<f64> {
    let first = addr.split_whitespace().next().unwrap_or(addr);
    let Some((s, (r0, c0), (r1, c1))) = resolve_sheet_and_range(model, first, '.') else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for r in r0..=r1.min(r0 + 256) {
        for c in c0..=c1.min(c0 + 64) {
            let v = match model.get_cell_value_by_index(s, (r + 1) as i32, (c + 1) as i32) {
                Ok(IcCellValue::Number(n)) => n,
                _ => 0.0,
            };
            out.push(v);
        }
    }
    out
}
