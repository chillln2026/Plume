//! Plume Office 电子表格领域模型，封装 IronCalc 计算引擎、合并单元格、自动筛选、条件格式、智能填充与撤销重做。

pub mod cf;
pub mod commands;
pub mod evaluate_ext;
pub mod formula;
pub mod large_grid;
pub mod ooxml_aux;
pub mod types;
pub mod workbook;

pub use cf::{CellCfDecoration, ConditionalFormatRule, eval_three_color_scale, lerp_color};
pub use commands::SheetDocument;
pub use formula::{
    ActiveFormulaCall, COMMON_FUNCTION_NAMES, FORMULA_CATALOG, FormulaRefHighlight,
    FormulaSuggestion, FunctionCategory, active_formula_call_at_cursor,
    adjust_number_format_decimals, all_formula_functions_sorted, cycle_formula_ref_abs_at,
    extract_formula_references, formula_can_insert_cell_ref, functions_in_category,
    lookup_formula_function, normalize_formula_on_commit, search_formula_functions,
    suggest_formula_functions, suggest_formula_functions_at,
};
pub use ooxml_aux::{SheetDrawingItem, SheetImageFormat, SheetTableRegion};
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

    #[test]
    fn formula_ux_param_hints_point_ref_f4_normalize_and_categories_work() {
        // 1. 光标处函数参数提示解析（覆盖函数名本身、第 0/1/2 参数与嵌套调用）
        let f = r#"=IF(E6>=60000,"优秀","达标")"#;
        let on_fn = active_formula_call_at_cursor(f, 2).unwrap();
        assert_eq!(on_fn.func.name, "IF");
        assert_eq!(on_fn.active_param_index, None);

        let on_p0 = active_formula_call_at_cursor(f, 6).unwrap();
        assert_eq!(on_p0.func.name, "IF");
        assert_eq!(on_p0.active_param_index, Some(0));

        let comma1 = f.find(',').unwrap();
        let on_p1 = active_formula_call_at_cursor(f, comma1 + 2).unwrap();
        assert_eq!(on_p1.active_param_index, Some(1));

        let comma2 = f.rfind(',').unwrap();
        let on_p2 = active_formula_call_at_cursor(f, comma2 + 2).unwrap();
        assert_eq!(on_p2.active_param_index, Some(2));

        let nested = r#"=IF(SUM(C3:C7)>500,"好","差")"#;
        let inner = active_formula_call_at_cursor(nested, 10).unwrap();
        assert_eq!(inner.func.name, "SUM");
        assert_eq!(inner.active_param_index, Some(0));
        let outer = active_formula_call_at_cursor(nested, nested.find(',').unwrap() + 1).unwrap();
        assert_eq!(outer.func.name, "IF");
        assert_eq!(outer.active_param_index, Some(1));

        // 2. 点选单元格插入/替换引用判定
        assert_eq!(formula_can_insert_cell_ref("=IF(", 4), Some(4..4));
        assert_eq!(formula_can_insert_cell_ref("=IF(E6", 6), Some(4..6));
        assert_eq!(formula_can_insert_cell_ref(r#"=IF(E6>0,"测试"#, 12), None);
        assert_eq!(formula_can_insert_cell_ref("=SUM(E3:E7)", 11), None);

        // 3. F4 四态绝对/相对引用循环
        let (s1, c1) = cycle_formula_ref_abs_at("=IF(E6", 6).unwrap();
        assert_eq!(s1, "=IF($E$6");
        let (s2, c2) = cycle_formula_ref_abs_at(&s1, c1).unwrap();
        assert_eq!(s2, "=IF(E$6");
        let (s3, c3) = cycle_formula_ref_abs_at(&s2, c2).unwrap();
        assert_eq!(s3, "=IF($E6");
        let (s4, _) = cycle_formula_ref_abs_at(&s3, c3).unwrap();
        assert_eq!(s4, "=IF(E6");
        let (r1, _) = cycle_formula_ref_abs_at("=SUM(E3:E7)", 8).unwrap();
        assert_eq!(r1, "=SUM($E$3:$E$7)");

        // 4. 提交公式自动转换中文全角标点并补齐缺失右括号
        assert_eq!(
            normalize_formula_on_commit("=IF(E6>=60000，“优秀”，“达标”"),
            r#"=IF(E6>=60000,"优秀","达标")"#
        );

        // 5. 分类函数库与中英文搜索、自动汇总与显示公式模式
        assert!(!functions_in_category(FunctionCategory::Statistical).is_empty());
        assert!(!functions_in_category(FunctionCategory::Engineering).is_empty());
        assert!(!functions_in_category(FunctionCategory::Information).is_empty());
        let cn_hits = search_formula_functions("求和", None);
        assert!(cn_hits.iter().any(|x| x.name == "SUM"));

        let mut doc = SheetDocument::new_blank("公式体验测试.xlsx").unwrap();
        doc.commit_cell_edit(CellCoord::new(0, 0), "10").unwrap();
        doc.commit_cell_edit(CellCoord::new(1, 0), "30").unwrap();
        doc.active_cell = CellCoord::new(2, 0);
        assert_eq!(doc.suggest_auto_func("AVERAGE"), "=AVERAGE(A1:A2)");
        doc.apply_auto_func("AVERAGE").unwrap();
        assert_eq!(doc.cell_render_data(2, 0).text, "20");
        doc.show_formulas = true;
        assert_eq!(doc.cell_render_data(2, 0).text, "=AVERAGE(A1:A2)");
    }

    #[test]
    fn evaluate_and_numberstring_recalculate_live_and_roundtrip_xlsx() {
        let mut doc = SheetDocument::new_blank("扩展公式测试.xlsx").unwrap();

        // 模拟经典 WPS 报销算式列与 =@IFERROR(evaluate(C...),0) 公式列
        doc.commit_cell_edit(CellCoord::new(0, 2), "10+14+134*0.7").unwrap();
        doc.commit_cell_edit(CellCoord::new(1, 2), "14+86*0.7").unwrap();
        doc.commit_cell_edit(CellCoord::new(2, 2), "15").unwrap();
        doc.commit_cell_edit(CellCoord::new(3, 2), "8+13+80+42+403*0.7").unwrap();
        doc.commit_cell_edit(CellCoord::new(4, 2), "无效算式").unwrap();
        doc.commit_cell_edit(CellCoord::new(5, 2), "10/0").unwrap();
        // C7 留空

        for row in 0..7 {
            let r1 = row + 1;
            doc.commit_cell_edit(
                CellCoord::new(row, 3),
                format!("=@IFERROR(evaluate(C{r1}),0)"),
            )
            .unwrap();
        }
        // 下游汇总依赖 EVALUATE 列与另一列
        doc.commit_cell_edit(CellCoord::new(3, 4), "100").unwrap();
        doc.commit_cell_edit(CellCoord::new(7, 3), "=SUM(D1:D7)+SUM(E1:E7)")
            .unwrap();

        assert!((doc.state.get_cell_number(0, 0, 3).unwrap() - 117.8).abs() < 1e-6);
        assert!((doc.state.get_cell_number(0, 1, 3).unwrap() - 74.2).abs() < 1e-6);
        assert!((doc.state.get_cell_number(0, 2, 3).unwrap() - 15.0).abs() < 1e-6);
        assert!((doc.state.get_cell_number(0, 3, 3).unwrap() - 425.1).abs() < 1e-6);
        assert!((doc.state.get_cell_number(0, 4, 3).unwrap() - 0.0).abs() < 1e-6);
        assert!((doc.state.get_cell_number(0, 5, 3).unwrap() - 0.0).abs() < 1e-6);
        assert!((doc.state.get_cell_number(0, 6, 3).unwrap() - 0.0).abs() < 1e-6);
        assert!((doc.state.get_cell_number(0, 7, 3).unwrap() - 732.1).abs() < 1e-6);

        // 编辑算式文本（+20），验证 EVALUATE 单元格与下游 SUM 同步实时重算，且原公式不丢失
        doc.commit_cell_edit(CellCoord::new(3, 2), "8+13+80+42+403*0.7+20")
            .unwrap();
        assert!((doc.state.get_cell_number(0, 3, 3).unwrap() - 445.1).abs() < 1e-6);
        assert!((doc.state.get_cell_number(0, 7, 3).unwrap() - 752.1).abs() < 1e-6);
        let kept_formula = doc.state.get_cell_input(0, 3, 3);
        assert!(
            kept_formula.to_ascii_lowercase().contains("evaluate(c4)"),
            "原公式应无损保留，实际: {kept_formula}"
        );

        // 撤销后恢复为 425.1 / 732.1，重做后回到 445.1 / 752.1
        doc.undo().unwrap();
        assert!((doc.state.get_cell_number(0, 3, 3).unwrap() - 425.1).abs() < 1e-6);
        assert!((doc.state.get_cell_number(0, 7, 3).unwrap() - 732.1).abs() < 1e-6);
        doc.redo().unwrap();
        assert!((doc.state.get_cell_number(0, 3, 3).unwrap() - 445.1).abs() < 1e-6);
        assert!((doc.state.get_cell_number(0, 7, 3).unwrap() - 752.1).abs() < 1e-6);

        // 复杂参数表达式（SUBSTITUTE / 字符串拼接 / 内含公式）与 NUMBERSTRING
        doc.commit_cell_edit(CellCoord::new(8, 2), "12×5+3").unwrap();
        doc.commit_cell_edit(
            CellCoord::new(8, 3),
            r#"=EVALUATE(SUBSTITUTE(C9,"×","*"))"#,
        )
        .unwrap();
        assert!((doc.state.get_cell_number(0, 8, 3).unwrap() - 63.0).abs() < 1e-6);

        doc.commit_cell_edit(CellCoord::new(9, 3), r#"=EVALUATE(C3&"+5")"#)
            .unwrap();
        assert!((doc.state.get_cell_number(0, 9, 3).unwrap() - 20.0).abs() < 1e-6);

        doc.commit_cell_edit(CellCoord::new(10, 3), r#"=EVALUATE("SUM(D1:D3)")"#)
            .unwrap();
        assert!((doc.state.get_cell_number(0, 10, 3).unwrap() - 207.0).abs() < 1e-6);

        doc.commit_cell_edit(CellCoord::new(11, 3), "=NUMBERSTRING(1234, 1)")
            .unwrap();
        assert_eq!(doc.cell_render_data(11, 3).text, "一千二百三十四");
        doc.commit_cell_edit(CellCoord::new(12, 3), "=NUMBERSTRING(1234, 2)")
            .unwrap();
        assert_eq!(doc.cell_render_data(12, 3).text, "壹仟贰佰叁拾肆");

        // .xlsx 保存并回读，验证原始 EVALUATE 公式与最新计算值均可无损往返且再次重算正常
        let bytes = doc.state.save_bytes().unwrap();
        let mut reloaded = WorkbookState::open_bytes(&bytes, "扩展公式测试.xlsx").unwrap();
        assert!((reloaded.get_cell_number(0, 3, 3).unwrap() - 445.1).abs() < 1e-6);
        assert!((reloaded.get_cell_number(0, 7, 3).unwrap() - 752.1).abs() < 1e-6);
        reloaded.evaluate();
        assert!((reloaded.get_cell_number(0, 3, 3).unwrap() - 445.1).abs() < 1e-6);
        assert!(
            reloaded
                .get_cell_input(0, 3, 3)
                .to_ascii_lowercase()
                .contains("evaluate(c4)")
        );

        // 光标参数提示也能识别 evaluate(...)
        let call = active_formula_call_at_cursor("=@IFERROR(evaluate(C7),0)", 20).unwrap();
        assert_eq!(call.func.name, "EVALUATE");
        assert_eq!(call.active_param_index, Some(0));
    }

    #[test]
    fn merged_selection_borders_and_viewport_pruning_work() {
        let mut doc = SheetDocument::new_blank("兼容回归.xlsx").unwrap();
        doc.commit_cell_edit(CellCoord::new(0, 0), "合并标题\n第二行").unwrap();
        doc.selection = CellRange::new(CellCoord::new(0, 0), CellCoord::new(0, 4));
        assert!(doc.toggle_merge_center().unwrap());

        // 切回工作表 0 后，初始选区应自动展开至整个合并区域 A1:E1
        doc.select_sheet(0);
        assert_eq!(
            doc.selection,
            CellRange::new(CellCoord::new(0, 0), CellCoord::new(0, 4))
        );

        // 从合并区域向右移动应直接跨出至 F1 而非被困在合并格内
        doc.move_active_cell(0, 1, false);
        assert_eq!(doc.active_cell, CellCoord::new(0, 5));

        // 边框样式往返保存与视口 O(log N) 合并裁剪
        let mut st = doc.active_cell_style();
        st.borders = plume_core::Borders::all_thin(ColorRgb::from_u32_rgb(0x334155));
        doc.state.set_cell_style(0, 0, 5, &st).unwrap();
        let rd = doc.cell_render_data(0, 5);
        assert!(!rd.borders.is_empty());

        let vis_hit = doc.merged_regions_in_viewport(0, 10, 0, 10);
        assert_eq!(vis_hit.len(), 1);
        let vis_miss = doc.merged_regions_in_viewport(100, 120, 0, 10);
        assert!(vis_miss.is_empty());
    }

    #[test]
    fn cached_used_bounds_and_selection_stats_track_mutations() {
        let mut doc = SheetDocument::new_blank("大表性能缓存.xlsx").unwrap();
        assert_eq!(doc.state.used_bounds(0), (0, 0));

        doc.commit_cell_edit(CellCoord::new(0, 0), "10").unwrap();
        doc.commit_cell_edit(CellCoord::new(2, 3), "30").unwrap();
        assert_eq!(doc.state.used_bounds(0), (2, 3));

        doc.selection = CellRange::new(CellCoord::new(0, 0), CellCoord::new(2, 3));
        let st1 = doc.selection_stats();
        assert_eq!(st1.count, 2);
        assert_eq!(st1.numeric_count, 2);
        assert!((st1.sum - 40.0).abs() < 1e-6);

        // 隐藏行后修订号递增，缓存自动失效并重新统计
        doc.state.set_row_hidden(0, 2, true);
        let st2 = doc.selection_stats();
        assert_eq!(st2.count, 1);
        assert!((st2.sum - 10.0).abs() < 1e-6);

        // 取消隐藏后恢复
        doc.state.unhide_all_rows(0);
        let st3 = doc.selection_stats();
        assert_eq!(st3.count, 2);
        assert!((st3.sum - 40.0).abs() < 1e-6);

        // 缓存样式查询与非缓存路径一致
        let mut style_cache = rustc_hash::FxHashMap::default();
        let cached_rd = doc.cell_render_data_cached(2, 3, &mut style_cache);
        let plain_rd = doc.cell_render_data(2, 3);
        assert_eq!(cached_rd.text, plain_rd.text);
        assert_eq!(cached_rd.is_numeric, plain_rd.is_numeric);

        // 插入/删除行列自动同步已用边界缓存
        doc.state.insert_rows(0, 0, 5).unwrap();
        assert_eq!(doc.state.used_bounds(0), (7, 3));
        doc.state.delete_rows(0, 0, 5).unwrap();
        assert_eq!(doc.state.used_bounds(0), (2, 3));
    }

    #[test]
    fn batch3_xlsx_and_ods_charts_images_active_tab_table_styles_and_durations() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .unwrap();
        let test_dir = root.join("test");
        if !test_dir.is_dir() {
            return;
        }

        // 1. 03_small_book1.xlsx：2 张 OOXML 图表（圆环图 + 柱形图）+ Table1 超级表蓝色主题样式
        let p_book1 = test_dir.join("xlsx/03_small_book1.xlsx");
        if p_book1.is_file() {
            let doc = SheetDocument::open(&p_book1).expect("open 03_small_book1.xlsx");
            let drawings = doc.state.sheet_drawings(0);
            assert_eq!(drawings.len(), 2, "03_small_book1 应提取 2 张图表");
            assert!(drawings.iter().all(|d| d.is_chart && d.format == SheetImageFormat::Svg));
            assert!(!doc.state.sheet_tables(0).is_empty(), "应识别 Table1 超级表");
            let hdr = doc.cell_render_data(20, 2); // C21
            assert!(hdr.bold && hdr.fill_color.is_some(), "Table1 表头 C21 应带蓝色底色与加粗");
        }

        // 2. 04_small_xlookup.xlsx：activeTab="3" -> 初始激活第 4 个工作表 ReturnLarger
        let p_xlookup = test_dir.join("xlsx/04_small_xlookup.xlsx");
        if p_xlookup.is_file() {
            let doc = SheetDocument::open(&p_xlookup).expect("open 04_small_xlookup.xlsx");
            assert_eq!(doc.active_sheet, 3, "应按 workbookView activeTab=3 激活 ReturnLarger");
        }

        // 3. 08_small_pivots.xlsx：数据透视表区域样式识别
        let p_pivots = test_dir.join("xlsx/08_small_pivots.xlsx");
        if p_pivots.is_file() {
            let doc = SheetDocument::open(&p_pivots).expect("open 08_small_pivots.xlsx");
            assert!(!doc.state.sheet_tables(0).is_empty(), "PivotSheet1 应提取透视表区域");
            let p_hdr = doc.cell_render_data(2, 0); // A3
            assert!(p_hdr.bold && p_hdr.fill_color.is_some(), "透视表表头应带浅蓝主题样式");
        }

        // 4. 11_medium_picture_richdata.xlsx：Excel 365 Place-in-Cell 图片
        let p_rich = test_dir.join("xlsx/11_medium_picture_richdata.xlsx");
        if p_rich.is_file() {
            let doc = SheetDocument::open(&p_rich).expect("open 11_medium_picture_richdata.xlsx");
            assert!(
                !doc.state.sheet_drawings(0).is_empty(),
                "11_medium_picture_richdata 应提取单元格内嵌图片"
            );
        }

        // 5. 14_large_it_spend_1.4MB.xlsx：浮动 PNG Logo
        let p_it = test_dir.join("xlsx/14_large_it_spend_1.4MB.xlsx");
        if p_it.is_file() {
            let doc = SheetDocument::open(&p_it).expect("open 14_large_it_spend_1.4MB.xlsx");
            assert_eq!(doc.state.sheet_drawings(0).len(), 1);
            assert_eq!(doc.state.sheet_drawings(0)[0].format, SheetImageFormat::Png);
        }

        // 6. 22_large_sales_marketing_8.5MB.xlsx：activeTab=3 (Info 页) + Logo 图片 + 隐藏表图表
        let p_sales = test_dir.join("xlsx/22_large_sales_marketing_8.5MB.xlsx");
        if p_sales.is_file() {
            let doc = SheetDocument::open(&p_sales).expect("open 22_large_sales_marketing_8.5MB.xlsx");
            assert_eq!(doc.active_sheet, 3, "应自动打开非隐藏的 Info 表 (activeTab=3)");
            assert_eq!(doc.state.sheet_drawings(3).len(), 1, "Info 页应含 Obvience Logo 图片");
        }

        // 7. 04_small_date_formats.ods：ISO-8601 时长格式化（PT10H10M10S -> 10:10:10）
        let p_ods_date = test_dir.join("ods/04_small_date_formats.ods");
        if p_ods_date.is_file() {
            let doc = SheetDocument::open(&p_ods_date).expect("open 04_small_date_formats.ods");
            let mut texts = Vec::new();
            for r in 0..10 {
                for c in 0..4 {
                    let t = doc.cell_render_data(r, c).text;
                    if !t.is_empty() {
                        texts.push(t);
                    }
                }
            }
            assert!(
                texts.iter().all(|t| !t.starts_with("PT")),
                "ODS 时长不应残留原始 PT... ISO 字符串: {texts:?}"
            );
            assert!(
                texts.iter().any(|t| t == "10:10:10"),
                "应将 PT10H10M10S 格式化为 10:10:10: {texts:?}"
            );
        }

        // 8. 05_medium_picture.ods & 07_medium_two_images.ods：ODS 嵌入图片
        let p_ods_pic = test_dir.join("ods/05_medium_picture.ods");
        if p_ods_pic.is_file() {
            let doc = SheetDocument::open(&p_ods_pic).expect("open 05_medium_picture.ods");
            assert_eq!(doc.state.sheet_drawings(0).len(), 1, "工作表1 应含 1 张嵌入图片");
            assert_eq!(doc.state.sheet_drawings(1).len(), 1, "工作表2 应含 1 张嵌入图片");
        }
        let p_ods_two = test_dir.join("ods/07_medium_two_images.ods");
        if p_ods_two.is_file() {
            let doc = SheetDocument::open(&p_ods_two).expect("open 07_medium_two_images.ods");
            assert_eq!(doc.state.sheet_drawings(0).len(), 2, "Sheet1 应含 2 张嵌入图片");
        }

        // 9. 06_medium_many_charts.ods：ODS 嵌入图表（回读单元格数值渲染 SVG）
        let p_ods_charts = test_dir.join("ods/06_medium_many_charts.ods");
        if p_ods_charts.is_file() {
            let doc = SheetDocument::open(&p_ods_charts).expect("open 06_medium_many_charts.ods");
            let charts_count: usize = (0..doc.sheets_meta().len())
                .map(|i| doc.state.sheet_drawings(i).len())
                .sum();
            assert!(
                charts_count >= 20,
                "06_medium_many_charts.ods 应提取并渲染大量 ODS 图表，实际: {charts_count}"
            );
        }
    }

    #[test]
    fn batch4_xls_biff8_styles_col_widths_borders_fills_and_active_tab() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .unwrap();
        let xls_dir = root.join("test/xls");
        if !xls_dir.is_dir() {
            return;
        }

        // 1. 03_medium_readformulas.xls：BIFF8 背景填充色、边框与列宽还原
        let p_rf = xls_dir.join("03_medium_readformulas.xls");
        if p_rf.is_file() {
            let doc = SheetDocument::open(&p_rf).expect("open 03_medium_readformulas.xls");
            let mut styled_fills = 0usize;
            let mut styled_borders = 0usize;
            for r in 0..30 {
                for c in 0..12 {
                    let rd = doc.cell_render_data(r, c);
                    if rd.fill_color.is_some() {
                        styled_fills += 1;
                    }
                    if !rd.borders.is_empty() {
                        styled_borders += 1;
                    }
                }
            }
            assert!(
                styled_fills > 0 || styled_borders > 0,
                "03_medium_readformulas.xls 应还原 BIFF8 填充色或边框 (fills={styled_fills}, borders={styled_borders})"
            );
        }

        // 2. 02_small_shared_formulas.xls：WINDOW1 activeTab -> Data 工作表
        let p_sf = xls_dir.join("02_small_shared_formulas.xls");
        if p_sf.is_file() {
            let doc = SheetDocument::open(&p_sf).expect("open 02_small_shared_formulas.xls");
            let active_name = &doc.sheets_meta()[doc.active_sheet].name;
            assert_eq!(active_name, "Data", "02_small_shared_formulas 应默认激活 Data 表");
        }

        // 3. 05_large_expense_template_2.6MB.xls：多工作表样式、activeTab 与非默认列宽行高及内嵌收据图
        let p_exp = xls_dir.join("05_large_expense_template_2.6MB.xls");
        if p_exp.is_file() {
            let doc = SheetDocument::open(&p_exp).expect("open 05_large_expense_template_2.6MB.xls");
            let has_custom_col = (0..doc.sheets_meta().len()).any(|s| {
                (0..12).any(|c| (doc.state.col_width_px(s, c) - DEFAULT_COL_WIDTH_PX).abs() > 2.0)
            });
            assert!(has_custom_col, "05_large_expense_template 应还原自定义 BIFF8 列宽");
            let mut styled = 0usize;
            for r in 0..30 {
                for c in 0..12 {
                    let rd = doc.state.get_cell_render_data(0, r, c);
                    if rd.fill_color.is_some() || rd.bold || !rd.borders.is_empty() {
                        styled += 1;
                    }
                }
            }
            assert!(styled >= 10, "费用报销模板 Sheet0 应还原丰富 BIFF8 样式，实际 styled={styled}");
            let total_xls_pics: usize = (0..doc.sheets_meta().len())
                .map(|s| doc.state.sheet_drawings(s).len())
                .sum();
            assert!(
                total_xls_pics >= 2,
                "费用报销模板应提取 BIFF8 Escher 内嵌收据图片，实际 total={total_xls_pics}"
            );
        }

        // 4. 08_cn_easyexcel_dataformat.xls：中文自定义列宽与日期数字格式（零 #VALUE!）
        let p_df = xls_dir.join("08_cn_easyexcel_dataformat.xls");
        if p_df.is_file() {
            let doc = SheetDocument::open(&p_df).expect("open 08_cn_easyexcel_dataformat.xls");
            let w0 = doc.state.col_width_px(0, 0);
            let w1 = doc.state.col_width_px(0, 1);
            assert!(
                w0 > 95.0 || w1 > 95.0,
                "08_cn_easyexcel_dataformat.xls 应还原较宽中文日期列宽 (w0={w0}, w1={w1})"
            );
            for r in [4u32, 5, 6, 13, 25, 26] {
                let a = doc.cell_render_data(r, 0).text;
                let e = doc.cell_render_data(r, 4).text;
                assert_ne!(a, "#VALUE!", "A{} 不应因 [DBNum1]/[$-804] 格式指令报 #VALUE!", r + 1);
                assert_ne!(e, "#VALUE!", "E{} 不应因末尾悬空下划线格式报 #VALUE!", r + 1);
            }
        }
    }

    #[test]
    fn large_grid_engine_opens_14mb_adventureworks_edits_and_roundtrips() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .unwrap();
        let p = root.join("test/xlsx/17_xlarge_adventureworks_14MB.xlsx");
        if !p.is_file() {
            return;
        }
        let mut doc = SheetDocument::open(&p).expect("open 17_xlarge_adventureworks_14MB.xlsx");
        assert!(doc.state.is_large_grid(), "14MB AdventureWorks 应自动启用紧凑大表引擎");
        assert_eq!(doc.sheets_meta().len(), 7);
        assert_eq!(doc.active_sheet, 1, "应遵循 workbookView activeTab=1");
        assert!(!doc.state.sheet_tables(0).is_empty(), "应保留 7 张超级表样式区域");

        // 支持原地编辑与撤销重做
        let old = doc.cell_render_data(0, 0).text;
        doc.commit_cell_edit(CellCoord::new(0, 0), "Plume大表编辑测试")
            .unwrap();
        assert_eq!(doc.cell_render_data(0, 0).text, "Plume大表编辑测试");
        doc.undo().unwrap();
        assert_eq!(doc.cell_render_data(0, 0).text, old);
    }

    #[test]
    #[ignore = "手工基准测试：需本地 test/xlsx/21_stress_easyexcel_large07_77MB.xlsx"]
    fn bench_large_77mb_xlsx_interactive_latency() {
        let path = std::path::Path::new(
            r"c:\Users\Administrator\Documents\GitHub\Plume\test\xlsx\21_stress_easyexcel_large07_77MB.xlsx",
        );
        if !path.is_file() {
            return;
        }
        let t0 = std::time::Instant::now();
        let mut doc = SheetDocument::open(path).expect("open 77MB xlsx");
        let open_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = std::time::Instant::now();
        let ub = doc.state.used_bounds(0);
        let ub_us = t1.elapsed().as_secs_f64() * 1_000_000.0;

        doc.active_cell = CellCoord::new(18, 7);
        doc.selection = CellRange::single(CellCoord::new(18, 7));
        let t2 = std::time::Instant::now();
        let st_single = doc.selection_stats();
        let st_single_us = t2.elapsed().as_secs_f64() * 1_000_000.0;

        let t3 = std::time::Instant::now();
        let st_single_cached = doc.selection_stats();
        let st_cached_us = t3.elapsed().as_secs_f64() * 1_000_000.0;
        assert_eq!(st_single, st_single_cached);

        let t4 = std::time::Instant::now();
        let mut style_cache = rustc_hash::FxHashMap::default();
        let mut non_empty = 0usize;
        for r in 0..40u32 {
            for c in 0..16u32 {
                if !doc.cell_render_data_cached(r, c, &mut style_cache).text.is_empty() {
                    non_empty += 1;
                }
            }
        }
        let vp_ms = t4.elapsed().as_secs_f64() * 1000.0;

        let t5 = std::time::Instant::now();
        let mcr = doc.state.max_custom_row(0);
        let mcr_us = t5.elapsed().as_secs_f64() * 1_000_000.0;

        doc.selection = CellRange::new(CellCoord::new(0, 0), CellCoord::new(ub.0, ub.1));
        let t6 = std::time::Instant::now();
        let st_all = doc.selection_stats();
        let st_all_ms = t6.elapsed().as_secs_f64() * 1000.0;

        let t7 = std::time::Instant::now();
        let hits = doc.state.find_all_matching_cells(0, "王五15", false);
        let find_ms = t7.elapsed().as_secs_f64() * 1000.0;

        eprintln!(
            "77MB BENCH => engine='{}', open={open_ms:.1}ms, used_bounds={ub:?} ({ub_us:.2}us), \
             max_custom_row={mcr} ({mcr_us:.2}us), 1x1 stats={st_single_us:.2}us (cached={st_cached_us:.2}us), \
             viewport_40x16={vp_ms:.2}ms (non_empty={non_empty}), Ctrl+A stats(count={}, sum={:.0})={st_all_ms:.1}ms, \
             Ctrl+F('王五15', hits={})={find_ms:.1}ms, H19='{}'",
            doc.state.engine_description(),
            st_all.count,
            st_all.sum,
            hits.len(),
            doc.cell_render_data(18, 7).text,
        );

        assert!(doc.state.is_large_grid(), "77MB 超大表应自动启用紧凑列存大表引擎");
        assert_eq!(ub, (464510, 24));
        assert_eq!(doc.cell_render_data(18, 7).text, "29");
        assert!(!hits.is_empty(), "Ctrl+F 应命中 王五15");
        assert!(ub_us < 1000.0);
        assert!(st_single_us < 5000.0);
        assert!(vp_ms < 25.0);
    }
}
