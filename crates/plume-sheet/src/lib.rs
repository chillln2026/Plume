//! Plume Office 电子表格领域模型，封装 IronCalc 计算引擎、稀疏视图状态与撤销重做命令。

pub mod commands;
pub mod types;
pub mod workbook;

pub use commands::SheetDocument;
pub use types::{
    CellCoord, CellRange, CellRenderData, DEFAULT_COL_WIDTH_PX, DEFAULT_ROW_HEIGHT_PX, MAX_COLS,
    MAX_ROWS, SelectionStats, SheetMetaInfo,
};
pub use workbook::{SheetViewExt, WorkbookState};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn welcome_sample_evaluates_ironcalc_formulas() {
        let doc = SheetDocument::new_welcome_sample().unwrap();
        // 华东大区 128 * 680 = 87040
        let e3 = doc.cell_render_data(2, 4);
        assert!(e3.has_formula);
        assert!(e3.text.contains("87,040.00"), "实际值: {}", e3.text);

        // 考核状态 IF(E3>=60000,"优秀","达标") -> 优秀
        assert_eq!(doc.cell_render_data(2, 6).text, "优秀");
        // COUNTIF 统计优秀区域个数 = 2（华东 87040 + 华北 83200）
        assert_eq!(doc.cell_render_data(7, 6).text, "2");
        assert_eq!(doc.sheets_meta().len(), 2);
    }

    #[test]
    fn edit_recalculates_and_undo_redo_restores() {
        let mut doc = SheetDocument::new_blank("测试.xlsx").unwrap();
        doc.commit_cell_edit(CellCoord::new(0, 0), "10").unwrap();
        doc.commit_cell_edit(CellCoord::new(1, 0), "25").unwrap();
        doc.commit_cell_edit(CellCoord::new(2, 0), "=SUM(A1:A2)").unwrap();

        assert_eq!(doc.cell_render_data(2, 0).text, "35");
        assert!(doc.is_dirty());

        // 修改 A1 后公式实时联动重算
        doc.commit_cell_edit(CellCoord::new(0, 0), "100").unwrap();
        assert_eq!(doc.cell_render_data(2, 0).text, "125");

        // 撤销后公式结果自动回退至 35
        doc.undo().unwrap();
        assert_eq!(doc.cell_render_data(2, 0).text, "35");

        // 重做后恢复 125
        doc.redo().unwrap();
        assert_eq!(doc.cell_render_data(2, 0).text, "125");
    }

    #[test]
    fn auto_sum_and_selection_stats_work() {
        let mut doc = SheetDocument::new_blank("统计.xlsx").unwrap();
        doc.commit_cell_edit(CellCoord::new(0, 0), "10").unwrap();
        doc.commit_cell_edit(CellCoord::new(1, 0), "20").unwrap();
        doc.commit_cell_edit(CellCoord::new(2, 0), "30").unwrap();

        doc.selection = CellRange::new(CellCoord::new(0, 0), CellCoord::new(2, 0));
        let stats = doc.selection_stats();
        assert_eq!(stats.count, 3);
        assert_eq!(stats.numeric_count, 3);
        assert!((stats.sum - 60.0).abs() < 1e-9);
        assert!((stats.average.unwrap() - 20.0).abs() < 1e-9);

        doc.active_cell = CellCoord::new(3, 0);
        let formula = doc.apply_auto_sum().unwrap();
        assert_eq!(formula, "=SUM(A1:A3)");
        assert_eq!(doc.cell_render_data(3, 0).text, "60");
    }

    #[test]
    fn xlsx_file_roundtrip_via_plume_io() {
        let mut doc = SheetDocument::new_welcome_sample().unwrap();
        let tmp = std::env::temp_dir().join(format!("plume_sheet_test_{}.xlsx", std::process::id()));
        doc.save_as(&tmp).unwrap();
        assert!(!doc.is_dirty());

        let loaded = SheetDocument::open(&tmp).unwrap();
        assert_eq!(loaded.sheets_meta().len(), 2);
        assert_eq!(loaded.cell_render_data(2, 6).text, "优秀");
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn roaring_bitmap_row_hiding() {
        let mut state = WorkbookState::new_blank("位图测试").unwrap();
        assert!(state.is_row_visible(0, 50_000));
        state.set_row_hidden(0, 50_000, true);
        assert!(!state.is_row_visible(0, 50_000));
        assert_eq!(state.row_height_px(0, 50_000), 0.0);
        state.set_row_hidden(0, 50_000, false);
        assert!(state.is_row_visible(0, 50_000));
    }
}
