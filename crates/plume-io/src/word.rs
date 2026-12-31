//! Word 文档 I/O 适配器：基于 `rdocx` 实现 `.docx` 打开、编辑与无损透传保存。

use std::path::Path;

use plume_core::{PlumeError, PlumeResult};
use rdocx::Document;

use crate::traits::WordCodec;

/// 基于 `rdocx` 的 `.docx` 文档编解码适配器。
#[derive(Debug, Default, Clone, Copy)]
pub struct RdocxCodec;

impl WordCodec for RdocxCodec {
    type Document = Document;

    fn open_file(&self, path: &Path) -> PlumeResult<Self::Document> {
        Document::open(path)
            .map_err(|e| PlumeError::Ooxml(format!("rdocx 打开 DOCX 失败: {e}")))
    }

    fn open_bytes(&self, bytes: &[u8]) -> PlumeResult<Self::Document> {
        Document::from_bytes(bytes)
            .map_err(|e| PlumeError::Ooxml(format!("rdocx 解析 DOCX 字节流失败: {e}")))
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
