//! `.docx` 辅助 OOXML 部件轻量化读取（页眉/页脚富图文与对齐、脚注超链接标记，后续扩展 VML 与图表）。
//!
//! 仅在打开磁盘 `.docx` 时单次扫描 ZIP 归档并缓存只读视图，完全不干扰 `rdocx` 的无损写回链路。

use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use plume_core::{
    is_metafile_bytes, parse_ooxml_chart_xml, rasterize_metafile_to_png, render_chart_to_svg,
};
use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};
use rustc_hash::FxHashMap;
use zip::ZipArchive;

use crate::model::{DocImageFormat, DocImageView, TextAlignKind, WordState};

/// 96 DPI 下每像素对应的 EMU 数。
const EMU_PER_PX: f64 = 9_525.0;

/// 页眉或页脚富内容渲染视图（支持纯文本对齐与内嵌图片横排展示）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DocHeaderFooterView {
    /// 纯文本内容（去除首尾空白）。
    pub text: Option<String>,
    /// 段落水平对齐方式（左/中/右）。
    pub alignment: TextAlignKind,
    /// 页眉或页脚中包含的图片列表（按出现顺序排列）。
    pub images: Vec<DocImageView>,
}

impl DocHeaderFooterView {
    /// 判断页眉/页脚是否存在任意可见文本或图片。
    pub fn is_empty(&self) -> bool {
        self.text.as_deref().is_none_or(|t| t.trim().is_empty()) && self.images.is_empty()
    }
}

/// 从 `.docx` 压缩包中一次性提取的只读辅助渲染资源集合。
#[derive(Debug, Clone, Default)]
pub struct DocAuxAssets {
    /// 主节默认页眉富视图（含文字、对齐与页眉内嵌图片）。
    pub header: Option<DocHeaderFooterView>,
    /// 主节默认页脚富视图（含文字、对齐与页脚内嵌图片）。
    pub footer: Option<DocHeaderFooterView>,
    /// 脚注中是否包含超链接（用于以蓝色下划线突出展示脚注链接，如 `04_small_footnotes_hyperlink.docx`）。
    pub footnote_has_hyperlink: FxHashMap<i32, bool>,
    /// 正文各顶层段落附加的辅助图形列表（VML `<w:pict>` 图片、OOXML `<c:chart>` 矢量 SVG、以及 `chartEx` `<mc:Fallback>` 回退图片）。
    pub para_extras: FxHashMap<usize, Vec<DocImageView>>,
}

impl DocAuxAssets {
    /// 从本地 `.docx` 路径轻量解析页眉/页脚图文与脚注超链接元数据（非 ZIP 或解析异常时静默返回空集，不阻断打开）。
    pub fn load_from_path(path: &Path) -> Self {
        let Ok(file) = File::open(path) else {
            return Self::default();
        };
        let Ok(mut archive) = ZipArchive::new(file) else {
            return Self::default();
        };
        Self::load_from_archive(&mut archive)
    }

    /// 从内存 `.docx` 字节流轻量解析辅助渲染资源。
    pub fn load_from_bytes(bytes: &[u8]) -> Self {
        let cursor = std::io::Cursor::new(bytes);
        let Ok(mut archive) = ZipArchive::new(cursor) else {
            return Self::default();
        };
        Self::load_from_archive(&mut archive)
    }

    fn load_from_archive<R: Read + std::io::Seek>(archive: &mut ZipArchive<R>) -> Self {
        let mut assets = Self::default();

        // 1. 解析 word/_rels/document.xml.rels 定位页眉与页脚部件路径
        let doc_rels = read_rels(archive, "word/_rels/document.xml.rels");
        let (hdr_part, ftr_part) = resolve_header_footer_parts(archive, &doc_rels);

        if let Some(hp) = hdr_part {
            let hf = parse_header_footer_part(archive, &hp);
            if !hf.is_empty() {
                assets.header = Some(hf);
            }
        }
        if let Some(fp) = ftr_part {
            let hf = parse_header_footer_part(archive, &fp);
            if !hf.is_empty() {
                assets.footer = Some(hf);
            }
        }

        // 2. 扫描 word/footnotes.xml 标记哪些脚注含 <w:hyperlink>
        if let Some(fn_xml) = read_zip_text(archive, "word/footnotes.xml") {
            assets.footnote_has_hyperlink = scan_footnote_hyperlinks(&fn_xml);
        }

        // 3. 扫描 word/document.xml 顶层段落提取 VML <w:pict>、OOXML <c:chart> 与 chartEx <mc:Fallback> 图片
        assets.para_extras = extract_body_para_vml_and_charts(archive, &doc_rels);

        assets
    }
}

/// 读取 ZIP 内指定路径的 UTF-8 XML 文本。
fn read_zip_text<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
) -> Option<String> {
    let mut entry = archive.by_name(name).ok()?;
    let mut s = String::new();
    entry.read_to_string(&mut s).ok()?;
    Some(s)
}

/// 读取 ZIP 内指定路径的原始字节。
fn read_zip_bytes<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
) -> Option<Vec<u8>> {
    let mut entry = archive.by_name(name).ok()?;
    let mut buf = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// 解析 `.rels` 文件为 `Id -> Target` 映射。
fn read_rels<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    rels_path: &str,
) -> FxHashMap<String, String> {
    let mut map = FxHashMap::default();
    let Some(xml) = read_zip_text(archive, rels_path) else {
        return map;
    };
    let mut reader = Reader::from_str(&xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e))
                if local_name(e.name().as_ref()) == "Relationship" =>
            {
                let mut id = None;
                let mut target = None;
                for attr in e.attributes().flatten() {
                    match attr.key.as_ref() {
                        "Id" => {
                            id = attr
                                .normalized_value(XmlVersion::default())
                                .ok()
                                .map(|v| v.into_owned());
                        }
                        "Target" => {
                            target = attr
                                .normalized_value(XmlVersion::default())
                                .ok()
                                .map(|v| v.into_owned());
                        }
                        _ => {}
                    }
                }
                if let (Some(k), Some(v)) = (id, target) {
                    map.insert(k, v);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    map
}

/// 将相对于 `word/` 的关系 Target 规范化为 ZIP 归档路径。
fn resolve_word_target(target: &str) -> String {
    let clean = target.trim_start_matches('/');
    if clean.starts_with("word/") {
        clean.to_string()
    } else if let Some(rest) = clean.strip_prefix("../") {
        rest.to_string()
    } else {
        format!("word/{clean}")
    }
}

/// 解析 `word/document.xml` 中的 `<w:headerReference>` / `<w:footerReference>`（优先 `default`，其次 `first`）。
fn resolve_header_footer_parts<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    doc_rels: &FxHashMap<String, String>,
) -> (Option<String>, Option<String>) {
    let mut hdr_default: Option<String> = None;
    let mut hdr_first: Option<String> = None;
    let mut ftr_default: Option<String> = None;
    let mut ftr_first: Option<String> = None;

    if let Some(doc_xml) = read_zip_text(archive, "word/document.xml") {
        let mut reader = Reader::from_str(&doc_xml);
        let mut buf = Vec::new();
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                    let ename = e.name();
                    let lname = local_name(ename.as_ref());
                    if lname == "headerReference" || lname == "footerReference" {
                        let is_hdr = lname == "headerReference";
                        let mut kind = String::new();
                        let mut rid = None;
                        for attr in e.attributes().flatten() {
                            let ak = local_name(attr.key.as_ref());
                            if ak == "type" {
                                if let Ok(v) = attr.normalized_value(XmlVersion::default()) {
                                    kind = v.into_owned();
                                }
                            } else if ak == "id" {
                                rid = attr
                                    .normalized_value(XmlVersion::default())
                                    .ok()
                                    .map(|v| v.into_owned());
                            }
                        }
                        if let Some(rid) = rid
                            && let Some(target) = doc_rels.get(&rid)
                        {
                            let part = resolve_word_target(target);
                            if is_hdr {
                                if kind == "default" && hdr_default.is_none() {
                                    hdr_default = Some(part);
                                } else if hdr_first.is_none() {
                                    hdr_first = Some(part);
                                }
                            } else if kind == "default" && ftr_default.is_none() {
                                ftr_default = Some(part);
                            } else if ftr_first.is_none() {
                                ftr_first = Some(part);
                            }
                        }
                    }
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
            buf.clear();
        }
    }

    (hdr_default.or(hdr_first), ftr_default.or(ftr_first))
}

/// 解析单个页眉/页脚 XML 部件，提取文本、水平对齐方式以及全部内嵌/浮动图片。
fn parse_header_footer_part<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    part_path: &str,
) -> DocHeaderFooterView {
    let Some(xml) = read_zip_text(archive, part_path) else {
        return DocHeaderFooterView::default();
    };
    let file_name = part_path.rsplit('/').next().unwrap_or(part_path);
    let rels_path = format!("word/_rels/{file_name}.rels");
    let part_rels = read_rels(archive, &rels_path);

    let mut text_parts: Vec<String> = Vec::new();
    let mut cur_para_text = String::new();
    let mut first_align: Option<TextAlignKind> = None;
    let mut in_text = false;
    let mut pending_cx_emu: Option<i64> = None;
    let mut pending_cy_emu: Option<i64> = None;
    let mut img_specs: Vec<(String, Option<i64>, Option<i64>)> = Vec::new();

    let mut reader = Reader::from_str(&xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let ename = e.name();
                let lname = local_name(ename.as_ref());
                match lname {
                    "p" => {
                        cur_para_text.clear();
                    }
                    "t" => in_text = true,
                    "jc" => {
                        if first_align.is_none() {
                            first_align = parse_jc_attr(e);
                        }
                    }
                    "extent" => {
                        let (cx, cy) = parse_cx_cy_attrs(e);
                        if cx.is_some() {
                            pending_cx_emu = cx;
                            pending_cy_emu = cy;
                        }
                    }
                    "blip" => {
                        if let Some(rid) = find_attr_local(e, "embed") {
                            img_specs.push((rid, pending_cx_emu.take(), pending_cy_emu.take()));
                        }
                    }
                    "imagedata" => {
                        if let Some(rid) = find_attr_local(e, "id") {
                            img_specs.push((rid, None, None));
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(ref e)) => {
                let ename = e.name();
                let lname = local_name(ename.as_ref());
                match lname {
                    "jc" => {
                        if first_align.is_none() {
                            first_align = parse_jc_attr(e);
                        }
                    }
                    "tab" => cur_para_text.push_str("    "),
                    "extent" => {
                        let (cx, cy) = parse_cx_cy_attrs(e);
                        if cx.is_some() {
                            pending_cx_emu = cx;
                            pending_cy_emu = cy;
                        }
                    }
                    "blip" => {
                        if let Some(rid) = find_attr_local(e, "embed") {
                            img_specs.push((rid, pending_cx_emu.take(), pending_cy_emu.take()));
                        }
                    }
                    "imagedata" => {
                        if let Some(rid) = find_attr_local(e, "id") {
                            img_specs.push((rid, None, None));
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(ref t)) if in_text => {
                cur_para_text.push_str(&t.xml_content(XmlVersion::default()));
            }
            Ok(Event::End(ref e)) => {
                let ename = e.name();
                let lname = local_name(ename.as_ref());
                if lname == "t" {
                    in_text = false;
                } else if lname == "p" {
                    let trimmed = cur_para_text.trim();
                    if !trimmed.is_empty() {
                        text_parts.push(trimmed.to_string());
                    }
                    cur_para_text.clear();
                } else if lname == "drawing" {
                    pending_cx_emu = None;
                    pending_cy_emu = None;
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    let mut images = Vec::new();
    for (idx, (rid, cx_opt, cy_opt)) in img_specs.into_iter().enumerate() {
        let Some(target) = part_rels.get(&rid) else {
            continue;
        };
        let media_path = resolve_word_target(target);
        let Some(raw) = read_zip_bytes(archive, &media_path) else {
            continue;
        };
        let (fmt, final_bytes) = decode_or_rasterize_image(raw);
        if fmt == DocImageFormat::Unknown {
            continue;
        }
        let (nat_w, nat_h) = WordState::probe_image_dimensions_px(&final_bytes);
        let w_px = cx_opt
            .filter(|&v| v > 0)
            .map(|v| (v as f64 / EMU_PER_PX) as f32)
            .unwrap_or(nat_w)
            .clamp(12.0, 640.0);
        let h_px = cy_opt
            .filter(|&v| v > 0)
            .map(|v| (v as f64 / EMU_PER_PX) as f32)
            .unwrap_or(nat_h)
            .clamp(12.0, 260.0);

        let mut hasher = rustc_hash::FxHasher::default();
        part_path.hash(&mut hasher);
        rid.hash(&mut hasher);
        idx.hash(&mut hasher);
        final_bytes.len().hash(&mut hasher);
        let id = hasher.finish().max(1);

        images.push(DocImageView {
            id,
            rel_id: rid,
            run_index: idx,
            width_px: w_px,
            height_px: h_px,
            alt_text: String::new(),
            bytes: Arc::new(final_bytes),
            format: fmt,
        });
    }

    let text = if text_parts.is_empty() {
        None
    } else {
        Some(text_parts.join(" "))
    };
    let alignment = first_align.unwrap_or(TextAlignKind::Left);

    DocHeaderFooterView {
        text,
        alignment,
        images,
    }
}

/// 扫描 `word/footnotes.xml` 判断各脚注编号是否包含 `<w:hyperlink>`。
fn scan_footnote_hyperlinks(xml: &str) -> FxHashMap<i32, bool> {
    let mut map = FxHashMap::default();
    let mut cur_id: Option<i32> = None;
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let ename = e.name();
                let lname = local_name(ename.as_ref());
                if lname == "footnote" {
                    cur_id = find_attr_local(e, "id").and_then(|s| s.parse::<i32>().ok());
                } else if lname == "hyperlink"
                    && let Some(id) = cur_id
                {
                    map.insert(id, true);
                }
            }
            Ok(Event::End(ref e)) if local_name(e.name().as_ref()) == "footnote" => {
                cur_id = None;
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    map
}

#[inline]
fn local_name(full: &str) -> &str {
    match full.rsplit_once(':') {
        Some((_, rest)) => rest,
        None => full,
    }
}

fn find_attr_local(e: &quick_xml::events::BytesStart<'_>, local: &str) -> Option<String> {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == local {
            return attr
                .normalized_value(XmlVersion::default())
                .ok()
                .map(|v| v.into_owned());
        }
    }
    None
}

fn parse_jc_attr(e: &quick_xml::events::BytesStart<'_>) -> Option<TextAlignKind> {
    let v = find_attr_local(e, "val")?;
    Some(match v.as_str() {
        "center" => TextAlignKind::Center,
        "right" | "end" => TextAlignKind::Right,
        "both" | "distribute" => TextAlignKind::Justify,
        _ => TextAlignKind::Left,
    })
}

fn parse_cx_cy_attrs(e: &quick_xml::events::BytesStart<'_>) -> (Option<i64>, Option<i64>) {
    let cx = find_attr_local(e, "cx").and_then(|s| s.parse::<i64>().ok());
    let cy = find_attr_local(e, "cy").and_then(|s| s.parse::<i64>().ok());
    (cx, cy)
}

/// 识别图片格式；若为 Windows WMF/EMF 矢量图元则自动调用 GDI+ 光栅化为透明 PNG。
pub(crate) fn decode_or_rasterize_image(raw: Vec<u8>) -> (DocImageFormat, Vec<u8>) {
    let fmt = DocImageFormat::sniff(&raw);
    if fmt != DocImageFormat::Unknown {
        return (fmt, raw);
    }
    if is_metafile_bytes(&raw)
        && let Some(png) = rasterize_metafile_to_png(&raw)
    {
        return (DocImageFormat::Png, png);
    }
    (DocImageFormat::Unknown, raw)
}

/// 解析 VML `<v:shape style="width:415.2pt;height:293.4pt">` 中的 CSS 尺寸为 96 DPI 像素。
fn parse_vml_style_dims(style: &str) -> (Option<f32>, Option<f32>) {
    let mut w = None;
    let mut h = None;
    for decl in style.split(';') {
        let Some((k, v)) = decl.split_once(':') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim().to_ascii_lowercase();
        let parsed = if let Some(num) = val.strip_suffix("pt") {
            num.trim().parse::<f32>().ok().map(|pt| pt * (96.0 / 72.0))
        } else if let Some(num) = val.strip_suffix("in") {
            num.trim().parse::<f32>().ok().map(|inch| inch * 96.0)
        } else if let Some(num) = val.strip_suffix("cm") {
            num.trim().parse::<f32>().ok().map(|cm| cm * (96.0 / 2.54))
        } else if let Some(num) = val.strip_suffix("mm") {
            num.trim().parse::<f32>().ok().map(|mm| mm * (96.0 / 25.4))
        } else if let Some(num) = val.strip_suffix("px") {
            num.trim().parse::<f32>().ok()
        } else {
            val.parse::<f32>().ok()
        };
        if key == "width" {
            w = parsed;
        } else if key == "height" {
            h = parsed;
        }
    }
    (w, h)
}

enum ExtraGraphicSpec {
    VmlImage {
        rel_id: String,
        width_px: Option<f32>,
        height_px: Option<f32>,
    },
    OoxmlChart {
        rel_id: String,
        width_px: f32,
        height_px: f32,
    },
    ChartExFallbackImage {
        rel_id: String,
        width_px: f32,
        height_px: f32,
    },
}

/// 单遍扫描 `word/document.xml` 顶层正文段落，提取 VML `<w:pict>` 图片、OOXML `<c:chart>` 与 `chartEx` 回退 PNG。
fn extract_body_para_vml_and_charts<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    doc_rels: &FxHashMap<String, String>,
) -> FxHashMap<usize, Vec<DocImageView>> {
    let Some(doc_xml) = read_zip_text(archive, "word/document.xml") else {
        return FxHashMap::default();
    };
    // 快速短路：文档既无 VML pict 也无图表时直接返回
    if !doc_xml.contains("imagedata")
        && !doc_xml.contains(":chart")
        && !doc_xml.contains("chartEx")
        && !doc_xml.contains("chartex")
    {
        return FxHashMap::default();
    }

    let mut pending_specs: Vec<(usize, ExtraGraphicSpec)> = Vec::new();
    let mut in_body = false;
    let mut body_depth = 0usize; // body 直接子元素深度为 1
    let mut cur_top_para: Option<usize> = None;
    let mut top_para_count = 0usize;

    let mut in_pict = false;
    let mut vml_dims: (Option<f32>, Option<f32>) = (None, None);
    let mut drawing_dims: (f32, f32) = (520.0, 310.0);
    let mut alt_depth = 0usize;
    let mut alt_has_chartex = false;
    let mut in_fallback = false;
    let mut in_txbx = 0usize;

    let mut reader = Reader::from_str(&doc_xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let ename = e.name();
                let lname = local_name(ename.as_ref());
                if !in_body {
                    if lname == "body" {
                        in_body = true;
                        body_depth = 0;
                    }
                    buf.clear();
                    continue;
                }
                body_depth += 1;
                if body_depth == 1 && lname == "p" {
                    cur_top_para = Some(top_para_count);
                    top_para_count += 1;
                }
                if lname == "txbxContent" {
                    in_txbx += 1;
                }
                if let Some(p_idx) = cur_top_para
                    && in_txbx == 0
                {
                    match lname {
                        "AlternateContent" => {
                            alt_depth += 1;
                            if alt_depth == 1 {
                                alt_has_chartex = false;
                                in_fallback = false;
                            }
                        }
                        "Fallback" if alt_depth > 0 => in_fallback = true,
                        "pict" => {
                            in_pict = true;
                            vml_dims = (None, None);
                        }
                        "shape" if in_pict => {
                            if let Some(st) = find_attr_local(e, "style") {
                                vml_dims = parse_vml_style_dims(&st);
                            }
                        }
                        "imagedata" if in_pict => {
                            if let Some(rid) = find_attr_local(e, "id") {
                                pending_specs.push((
                                    p_idx,
                                    ExtraGraphicSpec::VmlImage {
                                        rel_id: rid,
                                        width_px: vml_dims.0,
                                        height_px: vml_dims.1,
                                    },
                                ));
                            }
                        }
                        "drawing" => {
                            drawing_dims = (520.0, 310.0);
                        }
                        "extent" => {
                            let (cx, cy) = parse_cx_cy_attrs(e);
                            if let (Some(cx), Some(cy)) = (cx, cy)
                                && cx > 0
                                && cy > 0
                            {
                                drawing_dims = (
                                    (cx as f64 / EMU_PER_PX).clamp(80.0, 820.0) as f32,
                                    (cy as f64 / EMU_PER_PX).clamp(60.0, 620.0) as f32,
                                );
                            }
                        }
                        "chart" => {
                            let raw_name = ename.as_ref();
                            if raw_name.starts_with("cx:") {
                                alt_has_chartex = true;
                            } else if let Some(rid) = find_attr_local(e, "id") {
                                pending_specs.push((
                                    p_idx,
                                    ExtraGraphicSpec::OoxmlChart {
                                        rel_id: rid,
                                        width_px: drawing_dims.0,
                                        height_px: drawing_dims.1,
                                    },
                                ));
                            }
                        }
                        "blip" if in_fallback && alt_has_chartex => {
                            if let Some(rid) = find_attr_local(e, "embed") {
                                pending_specs.push((
                                    p_idx,
                                    ExtraGraphicSpec::ChartExFallbackImage {
                                        rel_id: rid,
                                        width_px: drawing_dims.0,
                                        height_px: drawing_dims.1,
                                    },
                                ));
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::Empty(ref e)) if in_body => {
                let ename = e.name();
                let lname = local_name(ename.as_ref());
                if body_depth == 0 && lname == "p" {
                    top_para_count += 1;
                    buf.clear();
                    continue;
                }
                if let Some(p_idx) = cur_top_para
                    && in_txbx == 0
                {
                    match lname {
                        "imagedata" if in_pict => {
                            if let Some(rid) = find_attr_local(e, "id") {
                                pending_specs.push((
                                    p_idx,
                                    ExtraGraphicSpec::VmlImage {
                                        rel_id: rid,
                                        width_px: vml_dims.0,
                                        height_px: vml_dims.1,
                                    },
                                ));
                            }
                        }
                        "extent" => {
                            let (cx, cy) = parse_cx_cy_attrs(e);
                            if let (Some(cx), Some(cy)) = (cx, cy)
                                && cx > 0
                                && cy > 0
                            {
                                drawing_dims = (
                                    (cx as f64 / EMU_PER_PX).clamp(80.0, 820.0) as f32,
                                    (cy as f64 / EMU_PER_PX).clamp(60.0, 620.0) as f32,
                                );
                            }
                        }
                        "chart" => {
                            let raw_name = ename.as_ref();
                            if raw_name.starts_with("cx:") {
                                alt_has_chartex = true;
                            } else if let Some(rid) = find_attr_local(e, "id") {
                                pending_specs.push((
                                    p_idx,
                                    ExtraGraphicSpec::OoxmlChart {
                                        rel_id: rid,
                                        width_px: drawing_dims.0,
                                        height_px: drawing_dims.1,
                                    },
                                ));
                            }
                        }
                        "blip" if in_fallback && alt_has_chartex => {
                            if let Some(rid) = find_attr_local(e, "embed") {
                                pending_specs.push((
                                    p_idx,
                                    ExtraGraphicSpec::ChartExFallbackImage {
                                        rel_id: rid,
                                        width_px: drawing_dims.0,
                                        height_px: drawing_dims.1,
                                    },
                                ));
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::End(ref e)) if in_body => {
                let ename = e.name();
                let lname = local_name(ename.as_ref());
                if lname == "txbxContent" {
                    in_txbx = in_txbx.saturating_sub(1);
                } else if lname == "pict" {
                    in_pict = false;
                } else if lname == "Fallback" {
                    in_fallback = false;
                } else if lname == "AlternateContent" {
                    alt_depth = alt_depth.saturating_sub(1);
                    if alt_depth == 0 {
                        alt_has_chartex = false;
                        in_fallback = false;
                    }
                }
                if body_depth == 1 && lname == "p" {
                    cur_top_para = None;
                }
                if body_depth == 0 && lname == "body" {
                    in_body = false;
                } else {
                    body_depth = body_depth.saturating_sub(1);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    let mut out: FxHashMap<usize, Vec<DocImageView>> = FxHashMap::default();
    for (seq, (p_idx, spec)) in pending_specs.into_iter().enumerate() {
        match spec {
            ExtraGraphicSpec::VmlImage {
                rel_id,
                width_px,
                height_px,
            } => {
                let Some(target) = doc_rels.get(&rel_id) else {
                    continue;
                };
                let media_path = resolve_word_target(target);
                let Some(raw) = read_zip_bytes(archive, &media_path) else {
                    continue;
                };
                let (fmt, final_bytes) = decode_or_rasterize_image(raw);
                if fmt == DocImageFormat::Unknown {
                    continue;
                }
                let (nat_w, nat_h) = WordState::probe_image_dimensions_px(&final_bytes);
                let w = width_px.unwrap_or(nat_w).clamp(16.0, 760.0);
                let h = height_px.unwrap_or(nat_h).clamp(16.0, 960.0);
                let id = hash_image_key("vml", &rel_id, seq, final_bytes.len());
                out.entry(p_idx).or_default().push(DocImageView {
                    id,
                    rel_id,
                    run_index: 0,
                    width_px: w,
                    height_px: h,
                    alt_text: String::new(),
                    bytes: Arc::new(final_bytes),
                    format: fmt,
                });
            }
            ExtraGraphicSpec::OoxmlChart {
                rel_id,
                width_px,
                height_px,
            } => {
                let Some(target) = doc_rels.get(&rel_id) else {
                    continue;
                };
                let chart_path = resolve_word_target(target);
                let Some(chart_xml) = read_zip_text(archive, &chart_path) else {
                    continue;
                };
                let Some(chart_spec) = parse_ooxml_chart_xml(&chart_xml) else {
                    continue;
                };
                let svg_bytes = render_chart_to_svg(&chart_spec, width_px, height_px);
                let id = hash_image_key("chart", &rel_id, seq, svg_bytes.len());
                out.entry(p_idx).or_default().push(DocImageView {
                    id,
                    rel_id: format!("chart:{rel_id}"),
                    run_index: 0,
                    width_px,
                    height_px,
                    alt_text: chart_spec.title.unwrap_or_else(|| "图表".to_string()),
                    bytes: Arc::new(svg_bytes),
                    format: DocImageFormat::Svg,
                });
            }
            ExtraGraphicSpec::ChartExFallbackImage {
                rel_id,
                width_px,
                height_px,
            } => {
                let Some(target) = doc_rels.get(&rel_id) else {
                    continue;
                };
                let media_path = resolve_word_target(target);
                let Some(raw) = read_zip_bytes(archive, &media_path) else {
                    continue;
                };
                let (fmt, final_bytes) = decode_or_rasterize_image(raw);
                if fmt == DocImageFormat::Unknown {
                    continue;
                }
                let id = hash_image_key("chartex_fb", &rel_id, seq, final_bytes.len());
                out.entry(p_idx).or_default().push(DocImageView {
                    id,
                    rel_id,
                    run_index: 0,
                    width_px,
                    height_px,
                    alt_text: "扩展图表".to_string(),
                    bytes: Arc::new(final_bytes),
                    format: fmt,
                });
            }
        }
    }
    out
}

fn hash_image_key(tag: &str, rel_id: &str, seq: usize, len: usize) -> u64 {
    let mut hasher = rustc_hash::FxHasher::default();
    tag.hash(&mut hasher);
    rel_id.hash(&mut hasher);
    seq.hash(&mut hasher);
    len.hash(&mut hasher);
    hasher.finish().max(1)
}
