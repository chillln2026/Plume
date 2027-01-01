//! Word 文档 I/O 适配器：基于 `rdocx` 实现 `.docx` 打开、编辑、无损透传保存与非严格 ZIP 容错恢复。

use std::io::{Cursor, Write};
use std::path::Path;

use plume_core::{PlumeError, PlumeResult};
use rdocx::Document;

use crate::traits::WordCodec;

/// 基于 `rdocx` 的 `.docx` 文档编解码适配器。
#[derive(Debug, Default, Clone, Copy)]
pub struct RdocxCodec;

impl RdocxCodec {
    /// 针对尾部含垃圾字节或 EOCD 偏移损坏的非严格 `.docx` ZIP 包（如模糊/旧工具导出文件），
    /// 尝试定位真实中央目录（`PK\x01\x02`）修正 EOCD 偏移后重新打开。
    fn try_recover_malformed_zip(bytes: &[u8]) -> Option<Document> {
        if bytes.len() < 30 || !bytes.starts_with(b"PK\x03\x04") {
            return None;
        }
        // 1. 搜索最后一个 EOCD 签名 `PK\x05\x06`
        let eocd_pos = (0..=bytes.len().saturating_sub(22))
            .rev()
            .find(|&i| &bytes[i..i + 4] == b"PK\x05\x06")?;

        // 方案 A：仅截断 EOCD 之后的尾部垃圾字节并修正 `comment_len = 0`
        let mut repaired = bytes[..eocd_pos + 22].to_vec();
        repaired[eocd_pos + 20] = 0;
        repaired[eocd_pos + 21] = 0;
        if let Ok(doc) = Document::from_bytes(&repaired) {
            return Some(doc);
        }

        // 方案 B：若 EOCD 中 `cd_offset` 越界或偏移错位，定位真实 `PK\x01\x02` 起始位置回写 EOCD
        let cd_size = u32::from_le_bytes([
            repaired[eocd_pos + 12],
            repaired[eocd_pos + 13],
            repaired[eocd_pos + 14],
            repaired[eocd_pos + 15],
        ]) as usize;
        if cd_size > 0 && cd_size <= eocd_pos {
            let guess_cd_start = eocd_pos - cd_size;
            if repaired.get(guess_cd_start..guess_cd_start + 4) == Some(b"PK\x01\x02") {
                let off_bytes = (guess_cd_start as u32).to_le_bytes();
                repaired[eocd_pos + 16..eocd_pos + 20].copy_from_slice(&off_bytes);
                if let Ok(doc) = Document::from_bytes(&repaired) {
                    return Some(doc);
                }
            }
        }

        // 方案 C：遍历有效局部文件头 `PK\x03\x04` 经 `zip` 清洗重打包为规范 OPC ZIP（兼容 WPS 容错逻辑）
        if let Some(cd_start) = (0..eocd_pos).find(|&i| &repaired[i..i + 4] == b"PK\x01\x02") {
            let off_bytes = (cd_start as u32).to_le_bytes();
            let sz_bytes = ((eocd_pos - cd_start) as u32).to_le_bytes();
            repaired[eocd_pos + 12..eocd_pos + 16].copy_from_slice(&sz_bytes);
            repaired[eocd_pos + 16..eocd_pos + 20].copy_from_slice(&off_bytes);
            if let Ok(doc) = Document::from_bytes(&repaired) {
                return Some(doc);
            }
            // 使用 zip crate 过滤坏条目并重打包可读 XML 部件
            if let Ok(mut src) = zip::ZipArchive::new(Cursor::new(&repaired)) {
                let mut out_buf = Cursor::new(Vec::new());
                let mut ok_entries = 0usize;
                {
                    let mut dst = zip::ZipWriter::new(&mut out_buf);
                    let opts = zip::write::SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated);
                    for idx in 0..src.len() {
                        if let Ok(mut entry) = src.by_index(idx)
                            && !entry.is_dir()
                            && let Ok(name_cow) = entry.name()
                        {
                            let name = name_cow.into_owned();
                            let mut payload = Vec::new();
                            if std::io::Read::read_to_end(&mut entry, &mut payload).is_ok()
                                && dst.start_file(&name, opts).is_ok()
                                && dst.write_all(&payload).is_ok()
                            {
                                ok_entries += 1;
                            }
                        }
                    }
                    let _ = dst.finish();
                }
                if ok_entries > 0
                    && let Ok(doc) = Document::from_bytes(&out_buf.into_inner())
                {
                    return Some(doc);
                }
            }
        }
        // 方案 D：绕过损坏的中央目录，使用流式本地文件头扫描 (`PK\x03\x04`) 提取全部可读 XML 部件并重建规范 OPC 包
        // （针对模糊测试/旧版导出工具损坏 CD 偏移但保留局部压缩流的 `.docx`，与 WPS 容错策略对齐）
        {
            let mut cursor = Cursor::new(bytes);
            let mut out_buf = Cursor::new(Vec::new());
            let mut ok_entries = 0usize;
            let mut seen_names = rustc_hash::FxHashSet::default();
            {
                let mut dst = zip::ZipWriter::new(&mut out_buf);
                let opts = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated);
                while let Ok(Some(mut entry)) = zip::read::read_zipfile_from_stream(&mut cursor) {
                    if entry.is_dir() {
                        continue;
                    }
                    let Ok(name_cow) = entry.name() else {
                        continue;
                    };
                    let name = name_cow.into_owned();
                    if name.is_empty() || !seen_names.insert(name.clone()) {
                        continue;
                    }
                    let mut payload = Vec::new();
                    if std::io::Read::read_to_end(&mut entry, &mut payload).is_ok()
                        && dst.start_file(&name, opts).is_ok()
                        && dst.write_all(&payload).is_ok()
                    {
                        ok_entries += 1;
                    }
                }
                let _ = dst.finish();
            }
            if ok_entries > 0
                && let Ok(doc) = Document::from_bytes(&out_buf.into_inner())
            {
                return Some(doc);
            }
        }
        None
    }
}

impl WordCodec for RdocxCodec {
    type Document = Document;

    fn open_file(&self, path: &Path) -> PlumeResult<Self::Document> {
        match Document::open(path) {
            Ok(doc) => Ok(doc),
            Err(first_err) => {
                if let Ok(bytes) = std::fs::read(path)
                    && let Some(recovered) = Self::try_recover_malformed_zip(&bytes)
                {
                    return Ok(recovered);
                }
                Err(PlumeError::Ooxml(format!("rdocx 打开 DOCX 失败: {first_err}")))
            }
        }
    }

    fn open_bytes(&self, bytes: &[u8]) -> PlumeResult<Self::Document> {
        match Document::from_bytes(bytes) {
            Ok(doc) => Ok(doc),
            Err(first_err) => {
                if let Some(recovered) = Self::try_recover_malformed_zip(bytes) {
                    return Ok(recovered);
                }
                Err(PlumeError::Ooxml(format!(
                    "rdocx 解析 DOCX 字节流失败: {first_err}"
                )))
            }
        }
    }

    fn save_file(&self, doc: &mut Self::Document, path: &Path) -> PlumeResult<()> {
        doc.save(path)
            .map_err(|e| PlumeError::Ooxml(format!("rdocx 保存 DOCX 失败: {e}")))
    }

    fn save_bytes(&self, doc: &mut Self::Document) -> PlumeResult<Vec<u8>> {
        doc.to_bytes()
            .map_err(|e| PlumeError::Ooxml(format!("rdocx 序列化 DOCX 失败: {e}")))
    }
}
