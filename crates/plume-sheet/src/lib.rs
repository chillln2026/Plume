//! Plume Office 电子表格领域模型，封装 IronCalc 计算引擎、合并单元格、自动筛选、条件格式、智能填充与撤销重做。

pub mod cf;
pub mod commands;
pub mod formula;
pub mod types;
pub mod workbook;

pub use cf::{CellCfDecoration, ConditionalFormatRule, eval_three_color_scale, lerp_color};
pub use commands::SheetDocument;
pub use formula::{
    FORMULA_CATALOG, FormulaRefHighlight, FormulaSuggestion, adjust_number_format_decimals,
    extract_formula_references, suggest_formula_functions,
};
pub use types::{
    AutoFilterState, CellCoord, CellRange, CellRenderData, DEFAULT_COL_WIDTH_PX,
    DEFAULT_ROW_HEIGHT_PX, MAX_COLS, MAX_ROWS, MergedRegion, PageMarginPreset, PageOrientation,
    PaperSizeKind, SelectionStats, SheetMetaInfo, SheetPageSetup, SheetViewMode, SheetVisualTheme,
    SortKey, TableStylePreset,
};
pub use workbook::{SheetViewExt, WorkbookState};

#[cfg(test)]
mod tests {
    use super::*;
    use plume_core::ColorRgb;

    #[test]
    fn welcome_sample_evaluates_ironcalc_formulas_and_merges() {
        let doc = SheetDocument::new_welcome_sample().unwrap();
        let e3 = doc.cell_render_data(2, 4);
        assert!(e3.has_formula);
        assert!(e3.text.contains("87,040.00"), "实际值: {}", e3.text);
        assert!(e3.data_bar.is_some());

        assert_eq!(doc.cell_render_data(2, 6).text, "优秀");
        assert_eq!(doc.cell_render_data(7, 6).text, "2");
        assert_eq!(doc.sheets_meta().len(), 2);
        // 标题行 A1:G1 已合并居中
        assert_eq!(doc.merged_regions().len(), 1);
        assert_eq!(doc.resolve_merge_anchor(CellCoord::new(0, 3)), CellCoord::new(0, 0));
    }

    #[test]
    fn edit_recalculates_and_undo_redo_restores() {
        let mut doc = SheetDocument::new_blank("测试.xlsx").unwrap();
        doc.commit_cell_edit(CellCoord::new(0, 0), "10").unwrap();
        doc.commit_cell_edit(CellCoord::new(1, 0), "25").unwrap();
        doc.commit_cell_edit(CellCoord::new(2, 0), "=SUM(A1:A2)").unwrap();
        assert_eq!(doc.cell_render_data(2, 0).text, "35");

        doc.commit_cell_edit(CellCoord::new(0, 0), "100").unwrap();
        assert_eq!(doc.cell_render_data(2, 0).text, "125");

        doc.undo().unwrap();
        assert_eq!(doc.cell_render_data(2, 0).text, "35");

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
    fn merge_center_and_undo_work() {
        let mut doc = SheetDocument::new_blank("合并测试.xlsx").unwrap();
        doc.commit_cell_edit(CellCoord::new(1, 1), "季度汇总").unwrap();
        doc.selection = CellRange::new(CellCoord::new(1, 1), CellCoord::new(2, 3));
        assert!(doc.toggle_merge_center().unwrap());
        assert_eq!(doc.merged_regions().len(), 1);
        assert_eq!(doc.resolve_merge_anchor(CellCoord::new(2, 3)), CellCoord::new(1, 1));

        doc.undo().unwrap();
        assert!(doc.merged_regions().is_empty());
    }

    #[test]
    fn smart_fill_rewrites_formulas_and_extrapolates_series() {
        let mut doc = SheetDocument::new_blank("填充测试.xlsx").unwrap();
        // 数值等差序列 10, 20 -> 30, 40
        doc.commit_cell_edit(CellCoord::new(0, 0), "10").unwrap();
        doc.commit_cell_edit(CellCoord::new(1, 0), "20").unwrap();
        doc.selection = CellRange::new(CellCoord::new(0, 0), CellCoord::new(1, 0));
        doc.apply_smart_fill(CellRange::new(CellCoord::new(0, 0), CellCoord::new(3, 0)))
            .unwrap();
        assert_eq!(doc.cell_render_data(2, 0).text, "30");
        assert_eq!(doc.cell_render_data(3, 0).text, "40");

        // 公式相对/绝对引用改写：B1 = =A1*$A$1 -> B2 = =A2*$A$1 -> B3 = =A3*$A$1
        doc.commit_cell_edit(CellCoord::new(0, 1), "=A1*$A$1").unwrap();
        doc.selection = CellRange::single(CellCoord::new(0, 1));
        doc.apply_smart_fill(CellRange::new(CellCoord::new(0, 1), CellCoord::new(2, 1)))
            .unwrap();
        assert_eq!(doc.cell_render_data(1, 1).text, "200");
        assert_eq!(doc.cell_render_data(2, 1).text, "300");

        // 中文星期循环递增
        doc.commit_cell_edit(CellCoord::new(0, 2), "周一").unwrap();
        doc.selection = CellRange::single(CellCoord::new(0, 2));
        doc.apply_smart_fill(CellRange::new(CellCoord::new(0, 2), CellCoord::new(2, 2)))
            .unwrap();
        assert_eq!(doc.cell_render_data(1, 2).text, "周二");
        assert_eq!(doc.cell_render_data(2, 2).text, "周三");

        // 撤销后恢复
        doc.undo().unwrap();
        assert_eq!(doc.cell_render_data(2, 2).text, "");
    }

    #[test]
    fn auto_filter_and_multi_column_sort_work() {
        let mut doc = SheetDocument::new_blank("筛选排序.xlsx").unwrap();
        doc.commit_cell_edit(CellCoord::new(0, 0), "区域").unwrap();
        doc.commit_cell_edit(CellCoord::new(0, 1), "金额").unwrap();
        doc.commit_cell_edit(CellCoord::new(1, 0), "华东").unwrap();
        doc.commit_cell_edit(CellCoord::new(1, 1), "300").unwrap();
        doc.commit_cell_edit(CellCoord::new(2, 0), "华南").unwrap();
        doc.commit_cell_edit(CellCoord::new(2, 1), "100").unwrap();
        doc.commit_cell_edit(CellCoord::new(3, 0), "华东").unwrap();
        doc.commit_cell_edit(CellCoord::new(3, 1), "200").unwrap();

        // 多列排序：先按区域升序，再按金额降序
        doc.selection = CellRange::new(CellCoord::new(1, 0), CellCoord::new(3, 1));
        doc.sort_by_columns(&[
            SortKey { col: 0, ascending: true },
            SortKey { col: 1, ascending: false },
        ])
        .unwrap();
        assert_eq!(doc.cell_render_data(1, 0).text, "华东");
        assert_eq!(doc.cell_render_data(1, 1).text, "300");
        assert_eq!(doc.cell_render_data(2, 1).text, "200");
        assert_eq!(doc.cell_render_data(3, 0).text, "华南");

        // 自动筛选仅保留 "华南"
        doc.selection = CellRange::new(CellCoord::new(0, 0), CellCoord::new(0, 1));
        assert!(doc.toggle_auto_filter());
        doc.state.set_column_filter(0, 0, Some("华南".to_string()));
        assert!(doc.state.is_row_visible(0, 0)); // 表头行保持可见
        assert!(!doc.state.is_row_visible(0, 1));
        assert!(!doc.state.is_row_visible(0, 2));
        assert!(doc.state.is_row_visible(0, 3));
    }

    #[test]
    fn formula_references_autocomplete_and_decimals_work() {
        let refs = extract_formula_references("=SUM(E3:E7)+B2/$E$8");
        assert_eq!(refs.len(), 3);
        assert_eq!(refs[0].range.to_a1(), "E3:E7");
        assert_eq!(refs[1].range.to_a1(), "B2");
        assert_eq!(refs[2].range.to_a1(), "E8");

        let (start, items) = suggest_formula_functions("=SUM(A1)+VL").unwrap();
        assert_eq!(start, 9);
        assert_eq!(items[0].name, "VLOOKUP");

        assert_eq!(adjust_number_format_decimals(None, true), "0.0");
        assert_eq!(adjust_number_format_decimals(Some("\"¥\"#,##0.00"), true), "\"¥\"#,##0.000");
        assert_eq!(adjust_number_format_decimals(Some("0.00%"), false), "0.0%");
    }

    #[test]
    fn conditional_format_color_scale_and_html_export_work() {
        let mut doc = SheetDocument::new_blank("条件格式.xlsx").unwrap();
        doc.commit_cell_edit(CellCoord::new(0, 0), "10").unwrap();
        doc.commit_cell_edit(CellCoord::new(1, 0), "50").unwrap();
        doc.commit_cell_edit(CellCoord::new(2, 0), "90").unwrap();
        doc.selection = CellRange::new(CellCoord::new(0, 0), CellCoord::new(2, 0));
        doc.add_cf_color_scale();

        let min_fill = doc.cell_render_data(0, 0).fill_color.unwrap();
        let max_fill = doc.cell_render_data(2, 0).fill_color.unwrap();
        assert_ne!(min_fill, max_fill);
        assert_eq!(min_fill, ColorRgb::from_u32_rgb(0xF8D7DA));

        let html = doc.copy_selection_html();
        assert!(html.contains("<table"));
        assert!(html.contains("50"));
    }

    #[test]
    fn xlsx_file_roundtrip_via_plume_io() {
        let mut doc = SheetDocument::new_welcome_sample().unwrap();
        let tmp = std::env::temp_dir().join(format!("plume_sheet_p2_{}.xlsx", std::process::id()));
        doc.save_as(&tmp).unwrap();
        assert!(!doc.is_dirty());

        let loaded = SheetDocument::open(&tmp).unwrap();
        assert_eq!(loaded.sheets_meta().len(), 2);
        assert_eq!(loaded.cell_render_data(2, 6).text, "优秀");
        assert_eq!(loaded.merged_regions().len(), 1);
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

    #[test]
    fn xlsx_col_width_row_height_roundtrip_and_autofit() {
        let mut state = WorkbookState::new_blank("列宽测试").unwrap();
        state.set_col_width_px(0, 1, 279.0);
        state.set_row_height_px(0, 2, 40.0);
        state
            .set_cell_input(0, 0, 2, "示例长中文文本用于验证自适应列宽测算")
            .unwrap();

        let bytes = state.save_bytes().unwrap();
        let loaded = WorkbookState::open_bytes(&bytes, "列宽测试.xlsx").unwrap();
        assert!(
            (loaded.col_width_px(0, 1) - 279.0).abs() < 2.0,
            "回读列宽应精确保持 279px，实际: {}",
            loaded.col_width_px(0, 1)
        );
        assert!(
            (loaded.row_height_px(0, 2) - 40.0).abs() < 2.0,
            "回读行高应精确保持 40px，实际: {}",
            loaded.row_height_px(0, 2)
        );

        let fitted_w = state.auto_fit_col_width(0, 2);
        assert!(fitted_w > 180.0, "长中文自适应列宽应大于 180px，实际: {fitted_w}");
        let fitted_h = state.auto_fit_row_height(0, 0);
        assert!(fitted_h >= DEFAULT_ROW_HEIGHT_PX);
    }

    #[test]
    fn wps_ribbon_data_review_and_pivot_operations_work() {
        let mut doc = SheetDocument::new_blank("WPS功能测试.xlsx").unwrap();
        doc.commit_cell_edit(CellCoord::new(0, 0), "部门").unwrap();
        doc.commit_cell_edit(CellCoord::new(0, 1), "预算").unwrap();
        doc.commit_cell_edit(CellCoord::new(1, 0), "研发").unwrap();
        doc.commit_cell_edit(CellCoord::new(1, 1), "100").unwrap();
        doc.commit_cell_edit(CellCoord::new(2, 0), "研发").unwrap();
        doc.commit_cell_edit(CellCoord::new(2, 1), "100").unwrap();
        doc.commit_cell_edit(CellCoord::new(3, 0), "市场").unwrap();
        doc.commit_cell_edit(CellCoord::new(3, 1), "250").unwrap();

        // 高亮重复项与删除重复项
        doc.selection = CellRange::new(CellCoord::new(1, 0), CellCoord::new(3, 1));
        assert!(doc.highlight_duplicates_in_selection().unwrap() >= 2);
        assert_eq!(doc.remove_duplicates_in_selection().unwrap(), 1);
        assert_eq!(doc.cell_render_data(2, 0).text, "市场");

        // 文本分列
        doc.commit_cell_edit(CellCoord::new(5, 0), "华东,华南,华北").unwrap();
        doc.selection = CellRange::single(CellCoord::new(5, 0));
        assert_eq!(doc.split_selection_text_to_columns().unwrap(), 1);
        assert_eq!(doc.cell_render_data(5, 1).text, "华南");
        assert_eq!(doc.cell_render_data(5, 2).text, "华北");

        // 简繁转换 + 批注 + 保护工作表拦截
        doc.selection = CellRange::single(CellCoord::new(5, 0));
        assert_eq!(doc.convert_selection_trad_simp(true).unwrap(), 1);
        assert_eq!(doc.cell_render_data(5, 0).text, "華東");
        doc.state.set_cell_comment(0, 0, 0, "年度核对备注");
        assert_eq!(doc.state.cell_comment(0, 0, 0), Some("年度核对备注"));
        assert!(doc.state.toggle_sheet_protected(0));
        assert!(doc.commit_cell_edit(CellCoord::new(0, 0), "被拦").is_err());
        assert!(!doc.state.toggle_sheet_protected(0));

        // 一键生成数据透视汇总表
        doc.selection = CellRange::new(CellCoord::new(0, 0), CellCoord::new(2, 1));
        let (new_idx, groups) = doc.create_pivot_summary_sheet().unwrap();
        assert_eq!(new_idx, 1);
        assert_eq!(groups, 2);
        assert_eq!(doc.cell_render_data(3, 2).text, "350");
    }
}
