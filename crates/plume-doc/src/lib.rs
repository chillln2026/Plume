//! Plume Office 文字处理领域模型，基于 `rdocx` 封装段落编辑、样式控制与无损 `.docx` 读写。

pub mod document;
pub mod model;

pub use document::WordDocument;
pub use model::{DocStats, ParagraphStyleKind, ParagraphView, TextAlignKind, WordState};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn welcome_sample_stats_and_styles() {
        let doc = WordDocument::new_welcome_sample();
        let paras = doc.paragraphs_view();
        assert_eq!(paras.len(), 6);
        assert_eq!(paras[0].style, ParagraphStyleKind::Heading1);
        assert_eq!(paras[0].alignment, TextAlignKind::Center);
        let stats = doc.stats();
        assert!(stats.word_count > 80);
        assert!(stats.page_count >= 1);
    }

    #[test]
    fn edit_undo_redo_and_docx_file_roundtrip() {
        let mut doc = WordDocument::new_blank("测试文档.docx");
        doc.commit_paragraph_text(0, "第一段正文内容").unwrap();
        assert!(doc.is_dirty());
        assert_eq!(doc.paragraphs_view()[0].text, "第一段正文内容");

        doc.undo().unwrap();
        assert_eq!(doc.paragraphs_view()[0].text, "");
        assert!(!doc.is_dirty());

        doc.redo().unwrap();
        assert_eq!(doc.paragraphs_view()[0].text, "第一段正文内容");

        let tmp = std::env::temp_dir().join(format!("plume_doc_test_{}.docx", std::process::id()));
        doc.save_as(&tmp).unwrap();
        assert!(!doc.is_dirty());

        let loaded = WordDocument::open(&tmp).unwrap();
        assert_eq!(loaded.paragraphs_view()[0].text, "第一段正文内容");
        let _ = std::fs::remove_file(&tmp);
    }
}
