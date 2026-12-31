//! 标准 `.docx` OOXML 基础读写模块（Phase 3 将继续扩展复杂排版节点），支持未解析条目透传。

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, Write};
use std::path::Path;

use plume_core::{PlumeError, PlumeResult};
use quick_xml::events::{BytesDecl, BytesEnd, BytesRef, BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// `.docx` 段落中间表示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocxParagraph {
    /// 段落样式 ID（如 `"Heading1"`、`"Heading2"`）。
    pub style_id: Option<String>,
    /// 段落纯文本内容。
    pub text: String,
    /// 是否加粗。
    pub bold: bool,
    /// 是否斜体。
    pub italic: bool,
    /// 字号（以 0.1 磅为单位，如 `105` 表示五号 10.5pt）。
    pub font_size_tenth_pt: Option<u16>,
}

/// `.docx` 文档中间表示，附带未改写 ZIP 条目透传数据。
#[derive(Debug, Clone, Default)]
pub struct DocxDocument {
    /// 段落列表。
    pub paragraphs: Vec<DocxParagraph>,
    /// 原样保留的其他 ZIP 条目（样式表、页眉页脚、图片等）。
    pub passthrough_entries: Vec<(String, Vec<u8>)>,
}

/// 从本地路径读取 `.docx` 文件。
pub fn read_docx_file(path: impl AsRef<Path>) -> PlumeResult<DocxDocument> {
    let file = File::open(path)?;
    read_docx_from_reader(BufReader::new(file))
}

/// 将文档写入本地 `.docx` 文件。
pub fn write_docx_file(path: impl AsRef<Path>, doc: &DocxDocument) -> PlumeResult<()> {
    let file = File::create(path)?;
    write_docx_to_writer(BufWriter::new(file), doc)
}

/// 从任意可读可定位流解析 `.docx` 文档。
pub fn read_docx_from_reader<R: Read + Seek>(reader: R) -> PlumeResult<DocxDocument> {
    let mut archive = ZipArchive::new(reader)
        .map_err(|e| PlumeError::Ooxml(format!("无效的 DOCX ZIP 容器: {e}")))?;

    let mut paragraphs = Vec::new();
    if let Ok(mut entry) = archive.by_name("word/document.xml") {
        let mut xml = Vec::new();
        entry.read_to_end(&mut xml)?;
        paragraphs = parse_document_xml(&xml)?;
    }

    let mut passthrough_entries = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| PlumeError::Ooxml(format!("读取 DOCX 条目失败: {e}")))?;
        let name = entry
            .name()
            .map_err(|e| PlumeError::Ooxml(format!("解析 DOCX 条目路径失败: {e}")))?
            .into_owned();
        if entry.is_dir()
            || matches!(
                name.as_str(),
                "[Content_Types].xml" | "_rels/.rels" | "word/document.xml"
            )
        {
            continue;
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        passthrough_entries.push((name, data));
    }

    Ok(DocxDocument {
        paragraphs,
        passthrough_entries,
    })
}

fn parse_document_xml(xml: &[u8]) -> PlumeResult<Vec<DocxParagraph>> {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut paragraphs = Vec::new();
    let mut in_p = false;
    let mut in_t = false;
    let mut cur = DocxParagraph {
        style_id: None,
        text: String::new(),
        bold: false,
        italic: false,
        font_size_tenth_pt: None,
    };

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                "p" => {
                    in_p = true;
                    cur = DocxParagraph {
                        style_id: None,
                        text: String::new(),
                        bold: false,
                        italic: false,
                        font_size_tenth_pt: None,
                    };
                }
                "t" if in_p => in_t = true,
                _ => {}
            },
            Ok(Event::Empty(e)) if in_p => match local_name(e.name().as_ref()) {
                "pStyle" => {
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == "val" {
                            cur.style_id = attr
                                .normalized_value(quick_xml::XmlVersion::default())
                                .ok()
                                .map(|v| v.into_owned());
                        }
                    }
                }
                "b" => cur.bold = true,
                "i" => cur.italic = true,
                "sz" => {
                    for attr in e.attributes().flatten() {
                        if local_name(attr.key.as_ref()) == "val"
                            && let Ok(val) = attr.normalized_value(quick_xml::XmlVersion::default())
                            && let Ok(half_pt) = val.parse::<u16>()
                        {
                            cur.font_size_tenth_pt = Some(half_pt * 5);
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Text(t)) if in_p && in_t => {
                cur.text.push_str(&t.xml10_content());
            }
            Ok(Event::GeneralRef(r)) if in_p && in_t => {
                append_general_ref(&mut cur.text, &r);
            }
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                "t" => in_t = false,
                "p" if in_p => {
                    in_p = false;
                    in_t = false;
                    paragraphs.push(cur.clone());
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => return Err(PlumeError::Ooxml(format!("解析 document.xml 失败: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(paragraphs)
}

/// 将文档写入目标 ZIP 输出流。
pub fn write_docx_to_writer<W: Write + Seek>(writer: W, doc: &DocxDocument) -> PlumeResult<()> {
    let mut zip = ZipWriter::new(writer);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    zip.start_file("[Content_Types].xml", opts)
        .map_err(|e| PlumeError::Ooxml(e.to_string()))?;
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#,
    )?;

    zip.start_file("_rels/.rels", opts)
        .map_err(|e| PlumeError::Ooxml(e.to_string()))?;
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
    )?;

    let mut w = Writer::new(Vec::new());
    let _ = w.write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), Some("yes"))));
    let mut root = BytesStart::new("w:document");
    root.push_attribute((
        "xmlns:w",
        "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
    ));
    let _ = w.write_event(Event::Start(root));
    let _ = w.write_event(Event::Start(BytesStart::new("w:body")));
    for p in &doc.paragraphs {
        let _ = w.write_event(Event::Start(BytesStart::new("w:p")));
        if let Some(ref sid) = p.style_id {
            let _ = w.write_event(Event::Start(BytesStart::new("w:pPr")));
            let mut ps = BytesStart::new("w:pStyle");
            ps.push_attribute(("w:val", sid.as_str()));
            let _ = w.write_event(Event::Empty(ps));
            let _ = w.write_event(Event::End(BytesEnd::new("w:pPr")));
        }
        let _ = w.write_event(Event::Start(BytesStart::new("w:r")));
        if p.bold || p.italic || p.font_size_tenth_pt.is_some() {
            let _ = w.write_event(Event::Start(BytesStart::new("w:rPr")));
            if p.bold {
                let _ = w.write_event(Event::Empty(BytesStart::new("w:b")));
            }
            if p.italic {
                let _ = w.write_event(Event::Empty(BytesStart::new("w:i")));
            }
            if let Some(sz) = p.font_size_tenth_pt {
                let mut el = BytesStart::new("w:sz");
                let half_pt = (sz / 5).to_string();
                el.push_attribute(("w:val", half_pt.as_str()));
                let _ = w.write_event(Event::Empty(el));
            }
            let _ = w.write_event(Event::End(BytesEnd::new("w:rPr")));
        }
        let mut t = BytesStart::new("w:t");
        t.push_attribute(("xml:space", "preserve"));
        let _ = w.write_event(Event::Start(t));
        let _ = w.write_event(Event::Text(BytesText::new(&p.text)));
        let _ = w.write_event(Event::End(BytesEnd::new("w:t")));
        let _ = w.write_event(Event::End(BytesEnd::new("w:r")));
        let _ = w.write_event(Event::End(BytesEnd::new("w:p")));
    }
    let _ = w.write_event(Event::End(BytesEnd::new("w:body")));
    let _ = w.write_event(Event::End(BytesEnd::new("w:document")));

    zip.start_file("word/document.xml", opts)
        .map_err(|e| PlumeError::Ooxml(e.to_string()))?;
    zip.write_all(&w.into_inner())?;

    for (name, data) in &doc.passthrough_entries {
        zip.start_file(name, opts)
            .map_err(|e| PlumeError::Ooxml(e.to_string()))?;
        zip.write_all(data)?;
    }

    zip.finish()
        .map_err(|e| PlumeError::Ooxml(e.to_string()))?;
    Ok(())
}

#[inline]
fn local_name(raw: &str) -> &str {
    if let Some(pos) = raw.rfind(':') {
        &raw[pos + 1..]
    } else {
        raw
    }
}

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
