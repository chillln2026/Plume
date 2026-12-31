//! Plume Office 内部文件读写适配层，通过 Trait 隔离 `ironcalc`、`calamine` 与 `rdocx` 等第三方库。

pub mod coords;
pub mod excel;
pub mod traits;
pub mod word;

pub use coords::{
    col_to_name, format_cell_ref, format_range_ref, name_to_col, parse_cell_ref, parse_range_ref,
};
pub use excel::{CalamineImporter, IronCalcCodec};
pub use traits::{
    DocumentFormat, ImportedCell, ImportedCellValue, ImportedSheet, ImportedWorkbook,
    LegacySpreadsheetImporter, SpreadsheetCodec, WordCodec,
};
pub use word::RdocxCodec;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coord_conversions_roundtrip() {
        assert_eq!(col_to_name(0), "A");
        assert_eq!(col_to_name(25), "Z");
        assert_eq!(col_to_name(26), "AA");
        assert_eq!(col_to_name(701), "ZZ");
        assert_eq!(col_to_name(702), "AAA");

        assert_eq!(name_to_col("A"), Some(0));
        assert_eq!(name_to_col("AA"), Some(26));
        assert_eq!(name_to_col("AAA"), Some(702));

        assert_eq!(parse_cell_ref("$B$12"), Some((11, 1)));
        assert_eq!(format_cell_ref(11, 1), "B12");
        assert_eq!(parse_range_ref("A1:C3"), Some(((0, 0), (2, 2))));
        assert_eq!(format_range_ref(0, 0, 2, 2), "A1:C3");
    }

    #[test]
    fn ironcalc_xlsx_roundtrip_preserves_formulas_and_values() {
        let codec = IronCalcCodec::new();
        let mut model = ironcalc::base::Model::new_empty("测试工作簿", "en", "UTC", "en").unwrap();
        model.set_user_input(0, 1, 1, "100".to_string()).unwrap();
        model.set_user_input(0, 2, 1, "250.5".to_string()).unwrap();
        model
            .set_user_input(0, 3, 1, "=SUM(A1:A2)".to_string())
            .unwrap();
        model.evaluate();
        assert_eq!(model.get_formatted_cell_value(0, 3, 1).unwrap(), "350.5");

        let bytes = codec.save_bytes(&model).unwrap();
        let reloaded = codec.open_bytes(&bytes, "测试工作簿").unwrap();
        assert_eq!(
            reloaded.get_formatted_cell_value(0, 3, 1).unwrap(),
            "350.5"
        );
        assert_eq!(
            reloaded.get_cell_formula(0, 3, 1).unwrap().as_deref(),
            Some("=SUM(A1:A2)")
        );
    }

    #[test]
    fn rdocx_roundtrip_preserves_chinese_paragraphs() {
        let codec = RdocxCodec;
        let mut doc = rdocx::Document::new();
        doc.add_paragraph("Plume Office 需求评审文档");
        doc.add_paragraph("支持无损保留复杂 OOXML 节点与中文排版。");

        let bytes = codec.save_bytes(&mut doc).unwrap();
        let reloaded = codec.open_bytes(&bytes).unwrap();
        let paras: Vec<String> = reloaded.paragraphs().iter().map(|p| p.text()).collect();
        assert_eq!(paras.len(), 2);
        assert_eq!(paras[0], "Plume Office 需求评审文档");
        assert_eq!(paras[1], "支持无损保留复杂 OOXML 节点与中文排版。");
    }
}
