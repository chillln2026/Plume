//! Plume Office OOXML（`.xlsx` / `.docx`）流式编解码库。

pub mod coords;
pub mod docx;
pub mod xlsx;

pub use coords::{
    col_to_name, format_cell_ref, format_range_ref, name_to_col, parse_cell_ref, parse_range_ref,
};
pub use docx::{
    DocxDocument, DocxParagraph, read_docx_file, read_docx_from_reader, write_docx_file,
    write_docx_to_writer,
};
pub use xlsx::{
    XlsxCell, XlsxCellValue, XlsxMergeRange, XlsxSheet, XlsxWorkbook, read_xlsx_bytes,
    read_xlsx_file, read_xlsx_from_reader, write_xlsx_bytes, write_xlsx_file, write_xlsx_to_writer,
};

#[cfg(test)]
mod tests {
    use super::*;
    use plume_core::{ColorRgb, HorizontalAlign, StyleId, StylePool};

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
    fn xlsx_roundtrip_preserves_values_formulas_styles_merges_and_passthrough() {
        let mut pool = StylePool::new();
        let header_style = pool.modify(StyleId::DEFAULT, |s| {
            s.bold = true;
            s.fill_color = Some(ColorRgb::from_u32_rgb(0xE8F5E9));
            s.h_align = HorizontalAlign::Center;
            s.number_format = Some("#,##0.00".to_string());
        });

        let mut sheet = XlsxSheet::new("销售报表", 1);
        sheet.frozen_rows = 1;
        sheet.col_widths.push((0, 18.5));
        sheet.row_heights.push((0, 24.0));
        sheet.merges.push(XlsxMergeRange {
            start_row: 0,
            start_col: 0,
            end_row: 0,
            end_col: 2,
        });
        sheet.cells.push(XlsxCell {
            row: 0,
            col: 0,
            value: XlsxCellValue::Text("2026年销售汇总 & 分析".to_string()),
            formula: None,
            style_id: header_style,
        });
        sheet.cells.push(XlsxCell {
            row: 1,
            col: 0,
            value: XlsxCellValue::Number(120.5),
            formula: None,
            style_id: StyleId::DEFAULT,
        });
        sheet.cells.push(XlsxCell {
            row: 1,
            col: 1,
            value: XlsxCellValue::Number(241.0),
            formula: Some("A2*2".to_string()),
            style_id: header_style,
        });
        sheet.passthrough_xml = b"<pageMargins left=\"0.7\" right=\"0.7\" top=\"0.75\" bottom=\"0.75\" header=\"0.3\" footer=\"0.3\"/>".to_vec();

        let wb = XlsxWorkbook {
            sheets: vec![sheet],
            styles: pool,
            passthrough_entries: vec![("customXml/item1.xml".to_string(), b"<custom/>".to_vec())],
        };

        let bytes = write_xlsx_bytes(&wb).unwrap();
        let loaded = read_xlsx_bytes(&bytes).unwrap();

        assert_eq!(loaded.sheets.len(), 1);
        let s = &loaded.sheets[0];
        assert_eq!(s.name, "销售报表");
        assert_eq!(s.frozen_rows, 1);
        assert_eq!(s.merges.len(), 1);
        assert_eq!(s.cells.len(), 3);
        assert_eq!(
            s.cells[0].value,
            XlsxCellValue::Text("2026年销售汇总 & 分析".to_string())
        );
        assert_eq!(s.cells[2].formula.as_deref(), Some("A2*2"));
        assert!(loaded.styles.get(s.cells[0].style_id).bold);
        assert_eq!(
            loaded.styles.get(s.cells[0].style_id).fill_color,
            Some(ColorRgb::from_u32_rgb(0xE8F5E9))
        );
        assert!(String::from_utf8_lossy(&s.passthrough_xml).contains("pageMargins"));
        assert_eq!(loaded.passthrough_entries.len(), 1);
        assert_eq!(loaded.passthrough_entries[0].0, "customXml/item1.xml");
    }
}
