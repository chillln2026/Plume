//! WPS / Excel 扩展公式桥接求值引擎（完整支持 `EVALUATE` 文本表达式实时求值与 `NUMBERSTRING` 中文数字转换）。
//!
//! IronCalc 0.10 原生覆盖 400+ 标准 Excel 函数，但未内置 Excel 4.0 / WPS 高频扩展函数 `EVALUATE(...)`
//! 与中文财务函数 `NUMBERSTRING(...)`。若工作簿中含有如 `=@IFERROR(evaluate(C7),0)` 的公式，直接调用
//! `Model::evaluate()` 会使 `evaluate(C7)` 返回 `#NAME?` 并被 `IFERROR` 吞为 `0`，连带导致下游汇总出错。
//!
//! 本模块采用「临时 AST 替换 + IronCalc 原生依赖图求值 + 原子还原公式索引」机制：
//! 1. 不含扩展函数的工作簿零开销直通 `Model::evaluate()`；
//! 2. 含 `EVALUATE` / `NUMBERSTRING` 的单元格在求值期将扩展调用解析并展开为原生 IronCalc AST 节点，
//!    交由 IronCalc 统一完成本格及全部下游依赖（如 `=SUM(D4:D25)`、条件格式等）的重算；
//! 3. 求值完毕后原子还原原公式索引与 `parsed_formulas` 长度，同时保留最新计算结果 `FormulaValue`，
//!    确保编辑栏显示、撤销重做以及 `.xlsx` 回写导出均完整保留原始公式文本与准确缓存值。

use std::sync::Arc;

use ironcalc::base::Model;
use ironcalc::base::cell::CellValue;
use ironcalc::base::expressions::parser::static_analysis::StaticResult;
use ironcalc::base::expressions::parser::{DefinedNameS, Node, Parser, new_parser_english};
use ironcalc::base::expressions::token::Error as IcError;
use ironcalc::base::expressions::types::CellReferenceRC;
use ironcalc::base::types::{ArrayKind, Cell, FormulaValue, SpillValue};
use rustc_hash::FxHashMap;

/// 扩展表达式递归改写最大深度，防止自引用或循环 `EVALUATE` 导致栈溢出。
const MAX_REWRITE_DEPTH: usize = 8;

/// 链式 `EVALUATE`（如某格 `EVALUATE` 依赖另一格 `EVALUATE` 结果）最大迭代轮次。
const MAX_CHAIN_PASSES: usize = 3;

/// 需要通过扩展桥接还原的单个公式单元格快照。
#[derive(Clone)]
struct SavedFormulaCell {
    sheet: u32,
    row: i32,
    col: i32,
    orig_f: i32,
    style: i32,
    array_meta: Option<((i32, i32), ArrayKind)>,
}

/// 扩展函数参数的求值结果。
#[derive(Debug, Clone)]
enum ArgEvalValue {
    Empty,
    Number(f64),
    Boolean(bool),
    Text(String),
    Error(IcError),
}

/// 检测工作簿中是否存在需要扩展桥接求值的公式（`EVALUATE` / `NUMBERSTRING` 或含 `EVALUATE` 的名称定义）。
pub fn has_extended_formulas(model: &Model<'static>) -> bool {
    for sheet_formulas in &model.parsed_formulas {
        for (node, _) in sheet_formulas {
            if node_contains_extended_fn(node) {
                return true;
            }
        }
    }
    false
}

/// 执行带 WPS 扩展函数支持的完整工作簿重算，并保证原公式结构无损保留。
pub fn evaluate_model_with_extensions(model: &mut Model<'static>) {
    if !has_extended_formulas(model) {
        model.evaluate();
        return;
    }

    // 阶段 1：先执行一次标准求值，确保所有作为 EVALUATE/NUMBERSTRING 输入源的普通上游公式先得到最新值
    model.evaluate();

    // 阶段 2：收集所有包含扩展函数的公式单元格快照
    let ext_cells = collect_extended_formula_cells(model);
    if ext_cells.is_empty() {
        return;
    }

    let orig_parsed_lens: Vec<usize> = model.parsed_formulas.iter().map(Vec::len).collect();

    // 构造一个复用的 IronCalc 英语解析器（与工作簿表名、名称定义、表格完全一致）
    let sheet_names: Vec<String> = model
        .workbook
        .worksheets
        .iter()
        .map(|ws| ws.name.clone())
        .collect();
    let defined_names: Vec<DefinedNameS> = model
        .workbook
        .defined_names
        .iter()
        .map(|dn| (dn.name.clone(), dn.sheet_id, dn.formula.clone()))
        .collect();
    let tables = model.workbook.tables.clone();
    let mut parser = new_parser_english(sheet_names.clone(), defined_names, tables);

    // 阶段 3：支持多轮链式求值（通常首轮即收敛，若存在链式依赖则最多收敛 3 轮）
    let mut last_values: Vec<Option<FormulaValue>> = vec![None; ext_cells.len()];

    for _pass in 0..MAX_CHAIN_PASSES {
        // 先还原原始 parsed_formulas 长度，避免跨轮累积临时节点
        truncate_parsed_formulas(model, &orig_parsed_lens);

        // 对含复杂非直读参数（如 SUBSTITUTE(C7,"×","*")）的扩展调用先执行一次参数预求值
        let pre_eval_map = pre_evaluate_complex_args(model, &ext_cells, &orig_parsed_lens);
        truncate_parsed_formulas(model, &orig_parsed_lens);

        // 为每个扩展单元格生成展开后的临时原生 AST 并临时指向之
        for item in &ext_cells {
            let Some(orig_node) = model
                .parsed_formulas
                .get(item.sheet as usize)
                .and_then(|v| v.get(item.orig_f as usize))
                .map(|(n, _)| Arc::clone(n))
            else {
                continue;
            };

            let mut call_seq = 0usize;
            let rewritten = rewrite_node(
                &orig_node,
                model,
                &mut parser,
                &sheet_names,
                item.sheet,
                item.row,
                item.col,
                &pre_eval_map,
                &mut call_seq,
                0,
            );
            let sheet_vec = &mut model.parsed_formulas[item.sheet as usize];
            let tmp_f = sheet_vec.len() as i32;
            sheet_vec.push((Arc::new(rewritten), StaticResult::Unknown));

            let tmp_cell = make_formula_cell(
                tmp_f,
                item.style,
                item.array_meta.clone(),
                FormulaValue::Unevaluated,
            );
            if let Some(ws) = model.workbook.worksheets.get_mut(item.sheet as usize) {
                ws.sheet_data.set_cell(item.row, item.col, tmp_cell);
            }
        }

        // 阶段 4：交由 IronCalc 执行完整重算（本格 + 全部下游 SUM/AVERAGE/IF + 条件格式一次性精准刷新）
        model.evaluate();

        // 采集本轮各扩展单元格最新求值结果，判断是否已收敛
        let mut changed = false;
        let mut cur_values = Vec::with_capacity(ext_cells.len());
        for (idx, item) in ext_cells.iter().enumerate() {
            let val = read_formula_value(model, item.sheet, item.row, item.col);
            if last_values[idx].as_ref() != Some(&val) {
                changed = true;
            }
            cur_values.push(val);
        }

        // 将计算好的 FormulaValue 写回原始公式单元格，保证下一轮或最终保存均持有原始公式 + 最新值
        for (item, val) in ext_cells.iter().zip(cur_values.iter()) {
            let restored = make_formula_cell(
                item.orig_f,
                item.style,
                item.array_meta.clone(),
                val.clone(),
            );
            if let Some(ws) = model.workbook.worksheets.get_mut(item.sheet as usize) {
                ws.sheet_data.set_cell(item.row, item.col, restored);
            }
        }

        for (slot, val) in last_values.iter_mut().zip(cur_values.into_iter()) {
            *slot = Some(val);
        }

        if !changed {
            break;
        }
    }

    // 阶段 5：彻底清理全部临时 AST，确保 Model 内部状态与保存导出 100% 干净
    truncate_parsed_formulas(model, &orig_parsed_lens);
}

/// 剥离 Excel OOXML 常见前缀（`_xlfn.` / `_xludf.` / `_xlfn._xlws.`）并返回小写函数名。
fn strip_fn_prefixes(name: &str) -> String {
    let mut lower = name.trim().to_ascii_lowercase();
    loop {
        let next = lower
            .strip_prefix("_xlfn._xlws.")
            .or_else(|| lower.strip_prefix("_xlfn._xludf."))
            .or_else(|| lower.strip_prefix("_xlfn."))
            .or_else(|| lower.strip_prefix("_xludf."));
        match next {
            Some(rest) => lower = rest.to_string(),
            None => break,
        }
    }
    lower
}

/// 判断函数名是否为 WPS / Excel 4.0 `EVALUATE`。
#[inline]
fn is_evaluate_fn(name: &str) -> bool {
    strip_fn_prefixes(name) == "evaluate"
}

/// 判断函数名是否为 WPS / Excel 中文数字格式化函数 `NUMBERSTRING`。
#[inline]
fn is_numberstring_fn(name: &str) -> bool {
    strip_fn_prefixes(name) == "numberstring"
}

/// 判断原始字符串公式是否可能包含 `EVALUATE(` 或 `NUMBERSTRING(` 调用（用于名称定义展开判定）。
fn raw_formula_mentions_ext(formula: &str) -> bool {
    let lower = formula.to_ascii_lowercase();
    lower.contains("evaluate(") || lower.contains("numberstring(")
}

/// 递归检测 AST 节点中是否包含需要扩展求值的函数调用或相关名称定义。
fn node_contains_extended_fn(node: &Node) -> bool {
    match node {
        Node::NamedFunctionKind { id, name, args } => {
            if id.is_none() && (is_evaluate_fn(name) || is_numberstring_fn(name)) {
                return true;
            }
            args.iter().any(node_contains_extended_fn)
        }
        Node::DefinedNameKind { formula, .. } => raw_formula_mentions_ext(formula),
        Node::ImplicitIntersection { child, .. } | Node::SpillRangeOperator { child } => {
            node_contains_extended_fn(child)
        }
        Node::UnaryKind { right, .. } => node_contains_extended_fn(right),
        Node::OpRangeKind { left, right }
        | Node::OpIntersectKind { left, right }
        | Node::OpConcatenateKind { left, right }
        | Node::OpSumKind { left, right, .. }
        | Node::OpProductKind { left, right, .. }
        | Node::OpPowerKind { left, right }
        | Node::CompareKind { left, right, .. } => {
            node_contains_extended_fn(left) || node_contains_extended_fn(right)
        }
        Node::OpUnionKind(list) | Node::FunctionKind { args: list, .. } => {
            list.iter().any(node_contains_extended_fn)
        }
        Node::LambdaDefKind { body, .. } => node_contains_extended_fn(body),
        Node::LambdaCallKind { lambda, args } => {
            node_contains_extended_fn(lambda) || args.iter().any(node_contains_extended_fn)
        }
        Node::BooleanKind(_)
        | Node::NumberKind(_)
        | Node::StringKind(_)
        | Node::ReferenceKind { .. }
        | Node::RangeKind { .. }
        | Node::WrongReferenceKind { .. }
        | Node::WrongRangeKind { .. }
        | Node::ArrayKind(_)
        | Node::TableNameKind(_)
        | Node::NamedVariableKind { .. }
        | Node::ErrorKind(_)
        | Node::ParseErrorKind(_)
        | Node::EmptyArgKind => false,
    }
}

/// 扫描所有工作表，收集所有使用了扩展函数的公式单元格快照。
fn collect_extended_formula_cells(model: &Model<'static>) -> Vec<SavedFormulaCell> {
    let mut out = Vec::new();
    for (s_idx, ws) in model.workbook.worksheets.iter().enumerate() {
        let Some(sheet_parsed) = model.parsed_formulas.get(s_idx) else {
            continue;
        };
        let ext_flags: Vec<bool> = sheet_parsed
            .iter()
            .map(|(n, _)| node_contains_extended_fn(n))
            .collect();
        if !ext_flags.iter().any(|&b| b) {
            continue;
        }
        for (row, col, cell) in ws.sheet_data.cells() {
            match &*cell {
                Cell::CellFormula { f, s, .. } => {
                    if *f >= 0 && ext_flags.get(*f as usize).copied().unwrap_or(false) {
                        out.push(SavedFormulaCell {
                            sheet: s_idx as u32,
                            row,
                            col,
                            orig_f: *f,
                            style: *s,
                            array_meta: None,
                        });
                    }
                }
                Cell::ArrayFormula { f, s, r, kind, .. } => {
                    if *f >= 0 && ext_flags.get(*f as usize).copied().unwrap_or(false) {
                        out.push(SavedFormulaCell {
                            sheet: s_idx as u32,
                            row,
                            col,
                            orig_f: *f,
                            style: *s,
                            array_meta: Some((*r, kind.clone())),
                        });
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// 判断参数表达式能否直接快速求值（无需走 IronCalc 预求值子轮次）。
fn is_simple_direct_arg(node: &Node) -> bool {
    match node {
        Node::BooleanKind(_)
        | Node::NumberKind(_)
        | Node::StringKind(_)
        | Node::ErrorKind(_)
        | Node::ReferenceKind { .. }
        | Node::RangeKind { .. }
        | Node::EmptyArgKind => true,
        Node::ImplicitIntersection { child, .. } => is_simple_direct_arg(child),
        Node::OpConcatenateKind { left, right } => {
            is_simple_direct_arg(left) && is_simple_direct_arg(right)
        }
        _ => false,
    }
}

/// 收集某个扩展单元格 AST 中所有需要 IronCalc 预求值的复杂参数节点（例如 `EVALUATE(SUBSTITUTE(C7,"×","*"))`）。
fn collect_complex_args(node: &Node, call_seq: &mut usize, out: &mut Vec<(usize, usize, Node)>) {
    match node {
        Node::NamedFunctionKind { id, name, args }
            if id.is_none() && (is_evaluate_fn(name) || is_numberstring_fn(name)) =>
        {
            let my_seq = *call_seq;
            *call_seq += 1;
            for (arg_idx, arg) in args.iter().enumerate() {
                if !is_simple_direct_arg(arg) && !node_contains_extended_fn(arg) {
                    out.push((my_seq, arg_idx, arg.clone()));
                }
                collect_complex_args(arg, call_seq, out);
            }
        }
        Node::NamedFunctionKind { args, .. }
        | Node::OpUnionKind(args)
        | Node::FunctionKind { args, .. } => {
            for a in args {
                collect_complex_args(a, call_seq, out);
            }
        }
        Node::ImplicitIntersection { child, .. } | Node::SpillRangeOperator { child } => {
            collect_complex_args(child, call_seq, out);
        }
        Node::UnaryKind { right, .. } => collect_complex_args(right, call_seq, out),
        Node::OpRangeKind { left, right }
        | Node::OpIntersectKind { left, right }
        | Node::OpConcatenateKind { left, right }
        | Node::OpSumKind { left, right, .. }
        | Node::OpProductKind { left, right, .. }
        | Node::OpPowerKind { left, right }
        | Node::CompareKind { left, right, .. } => {
            collect_complex_args(left, call_seq, out);
            collect_complex_args(right, call_seq, out);
        }
        Node::LambdaDefKind { body, .. } => collect_complex_args(body, call_seq, out),
        Node::LambdaCallKind { lambda, args } => {
            collect_complex_args(lambda, call_seq, out);
            for a in args {
                collect_complex_args(a, call_seq, out);
            }
        }
        _ => {}
    }
}

/// 预求值所有非直读型复杂扩展函数参数（如 `EVALUATE(SUBSTITUTE(C7,"×","*"))`），返回 `(sheet, row, col, call_seq, arg_idx) -> 值`。
fn pre_evaluate_complex_args(
    model: &mut Model<'static>,
    ext_cells: &[SavedFormulaCell],
    orig_parsed_lens: &[usize],
) -> FxHashMap<(u32, i32, i32, usize, usize), ArgEvalValue> {
    let mut result_map = FxHashMap::default();

    // 收集每个单元格的复杂参数队列；多数场景每格仅 0 或 1 个复杂参数，按最大轮次分批在同一坐标原地求值
    let mut per_cell_tasks: Vec<(&SavedFormulaCell, Vec<(usize, usize, Node)>)> = Vec::new();
    let mut max_slots = 0usize;
    for item in ext_cells {
        let Some(orig_node) = model
            .parsed_formulas
            .get(item.sheet as usize)
            .and_then(|v| v.get(item.orig_f as usize))
            .map(|(n, _)| Arc::clone(n))
        else {
            continue;
        };
        let mut tasks = Vec::new();
        let mut seq = 0usize;
        collect_complex_args(&orig_node, &mut seq, &mut tasks);
        if !tasks.is_empty() {
            max_slots = max_slots.max(tasks.len());
            per_cell_tasks.push((item, tasks));
        }
    }

    if max_slots == 0 {
        return result_map;
    }

    // 保存原单元格当前值，避免预求值污染缓存
    let saved_vals: Vec<FormulaValue> = per_cell_tasks
        .iter()
        .map(|(item, _)| read_formula_value(model, item.sheet, item.row, item.col))
        .collect();

    for slot in 0..max_slots {
        truncate_parsed_formulas(model, orig_parsed_lens);
        let mut active_indices = Vec::new();
        for (idx, (item, tasks)) in per_cell_tasks.iter().enumerate() {
            let Some((call_seq, arg_idx, arg_node)) = tasks.get(slot) else {
                continue;
            };
            let sheet_vec = &mut model.parsed_formulas[item.sheet as usize];
            let tmp_f = sheet_vec.len() as i32;
            sheet_vec.push((Arc::new(arg_node.clone()), StaticResult::Scalar));

            let tmp_cell = make_formula_cell(
                tmp_f,
                item.style,
                item.array_meta.clone(),
                FormulaValue::Unevaluated,
            );
            if let Some(ws) = model.workbook.worksheets.get_mut(item.sheet as usize) {
                ws.sheet_data.set_cell(item.row, item.col, tmp_cell);
            }
            active_indices.push((idx, *call_seq, *arg_idx));
        }

        if active_indices.is_empty() {
            continue;
        }
        model.evaluate();

        for (idx, call_seq, arg_idx) in active_indices {
            let item = per_cell_tasks[idx].0;
            let val = read_cell_as_arg_value(model, item.sheet, item.row, item.col);
            result_map.insert((item.sheet, item.row, item.col, call_seq, arg_idx), val);
        }
    }

    // 还原各单元格原始公式与原缓存值
    for ((item, _), orig_val) in per_cell_tasks.iter().zip(saved_vals.into_iter()) {
        let restored = make_formula_cell(
            item.orig_f,
            item.style,
            item.array_meta.clone(),
            orig_val,
        );
        if let Some(ws) = model.workbook.worksheets.get_mut(item.sheet as usize) {
            ws.sheet_data.set_cell(item.row, item.col, restored);
        }
    }

    result_map
}

/// 递归改写 AST 节点，将其中全部 `EVALUATE(...)` 与 `NUMBERSTRING(...)` 展开为标准 IronCalc AST 节点。
#[allow(clippy::too_many_arguments)]
fn rewrite_node(
    node: &Node,
    model: &Model<'static>,
    parser: &mut Parser<'_>,
    sheet_names: &[String],
    cur_sheet: u32,
    cur_row: i32,
    cur_col: i32,
    pre_eval: &FxHashMap<(u32, i32, i32, usize, usize), ArgEvalValue>,
    call_seq: &mut usize,
    depth: usize,
) -> Node {
    if depth > MAX_REWRITE_DEPTH {
        return Node::ErrorKind(IcError::CIRC);
    }

    match node {
        Node::NamedFunctionKind { id, name, args } if id.is_none() && is_evaluate_fn(name) => {
            let my_seq = *call_seq;
            *call_seq += 1;
            if args.len() != 1 {
                return Node::ErrorKind(IcError::VALUE);
            }
            let arg_val = resolve_arg_value(
                &args[0],
                model,
                cur_sheet,
                cur_row,
                cur_col,
                pre_eval.get(&(cur_sheet, cur_row, cur_col, my_seq, 0)),
            );
            eval_arg_to_node(
                arg_val,
                model,
                parser,
                sheet_names,
                cur_sheet,
                cur_row,
                cur_col,
                pre_eval,
                call_seq,
                depth + 1,
            )
        }
        Node::NamedFunctionKind { id, name, args } if id.is_none() && is_numberstring_fn(name) => {
            let my_seq = *call_seq;
            *call_seq += 1;
            if args.len() != 2 {
                return Node::ErrorKind(IcError::VALUE);
            }
            let v0 = resolve_arg_value(
                &args[0],
                model,
                cur_sheet,
                cur_row,
                cur_col,
                pre_eval.get(&(cur_sheet, cur_row, cur_col, my_seq, 0)),
            );
            let v1 = resolve_arg_value(
                &args[1],
                model,
                cur_sheet,
                cur_row,
                cur_col,
                pre_eval.get(&(cur_sheet, cur_row, cur_col, my_seq, 1)),
            );
            eval_numberstring(v0, v1)
        }
        Node::DefinedNameKind { formula, .. } if raw_formula_mentions_ext(formula) => {
            let trimmed = formula.trim();
            let expr = trimmed.strip_prefix('=').unwrap_or(trimmed).trim();
            if expr.is_empty() {
                return Node::ErrorKind(IcError::VALUE);
            }
            let sheet_name = sheet_names
                .get(cur_sheet as usize)
                .cloned()
                .unwrap_or_else(|| "Sheet1".to_string());
            let ctx = CellReferenceRC {
                sheet: sheet_name,
                row: cur_row,
                column: cur_col,
            };
            let parsed = parser.parse(expr, &ctx);
            if node_has_parse_error(&parsed) {
                return Node::ErrorKind(IcError::VALUE);
            }
            rewrite_node(
                &parsed,
                model,
                parser,
                sheet_names,
                cur_sheet,
                cur_row,
                cur_col,
                pre_eval,
                call_seq,
                depth + 1,
            )
        }
        Node::NamedFunctionKind { id, name, args } => Node::NamedFunctionKind {
            id: *id,
            name: name.clone(),
            args: args
                .iter()
                .map(|a| {
                    rewrite_node(
                        a,
                        model,
                        parser,
                        sheet_names,
                        cur_sheet,
                        cur_row,
                        cur_col,
                        pre_eval,
                        call_seq,
                        depth,
                    )
                })
                .collect(),
        },
        Node::FunctionKind { kind, args } => Node::FunctionKind {
            kind: kind.clone(),
            args: args
                .iter()
                .map(|a| {
                    rewrite_node(
                        a,
                        model,
                        parser,
                        sheet_names,
                        cur_sheet,
                        cur_row,
                        cur_col,
                        pre_eval,
                        call_seq,
                        depth,
                    )
                })
                .collect(),
        },
        Node::ImplicitIntersection { automatic, child } => Node::ImplicitIntersection {
            automatic: *automatic,
            child: Box::new(rewrite_node(
                child,
                model,
                parser,
                sheet_names,
                cur_sheet,
                cur_row,
                cur_col,
                pre_eval,
                call_seq,
                depth,
            )),
        },
        Node::SpillRangeOperator { child } => Node::SpillRangeOperator {
            child: Box::new(rewrite_node(
                child,
                model,
                parser,
                sheet_names,
                cur_sheet,
                cur_row,
                cur_col,
                pre_eval,
                call_seq,
                depth,
            )),
        },
        Node::UnaryKind { kind, right } => Node::UnaryKind {
            kind: kind.clone(),
            right: Box::new(rewrite_node(
                right,
                model,
                parser,
                sheet_names,
                cur_sheet,
                cur_row,
                cur_col,
                pre_eval,
                call_seq,
                depth,
            )),
        },
        Node::OpRangeKind { left, right } => Node::OpRangeKind {
            left: Box::new(rewrite_node(
                left, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval, call_seq,
                depth,
            )),
            right: Box::new(rewrite_node(
                right, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval, call_seq,
                depth,
            )),
        },
        Node::OpIntersectKind { left, right } => Node::OpIntersectKind {
            left: Box::new(rewrite_node(
                left, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval, call_seq,
                depth,
            )),
            right: Box::new(rewrite_node(
                right, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval, call_seq,
                depth,
            )),
        },
        Node::OpConcatenateKind { left, right } => Node::OpConcatenateKind {
            left: Box::new(rewrite_node(
                left, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval, call_seq,
                depth,
            )),
            right: Box::new(rewrite_node(
                right, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval, call_seq,
                depth,
            )),
        },
        Node::OpSumKind { kind, left, right } => Node::OpSumKind {
            kind: kind.clone(),
            left: Box::new(rewrite_node(
                left, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval, call_seq,
                depth,
            )),
            right: Box::new(rewrite_node(
                right, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval, call_seq,
                depth,
            )),
        },
        Node::OpProductKind { kind, left, right } => Node::OpProductKind {
            kind: kind.clone(),
            left: Box::new(rewrite_node(
                left, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval, call_seq,
                depth,
            )),
            right: Box::new(rewrite_node(
                right, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval, call_seq,
                depth,
            )),
        },
        Node::OpPowerKind { left, right } => Node::OpPowerKind {
            left: Box::new(rewrite_node(
                left, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval, call_seq,
                depth,
            )),
            right: Box::new(rewrite_node(
                right, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval, call_seq,
                depth,
            )),
        },
        Node::CompareKind { kind, left, right } => Node::CompareKind {
            kind: kind.clone(),
            left: Box::new(rewrite_node(
                left, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval, call_seq,
                depth,
            )),
            right: Box::new(rewrite_node(
                right, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval, call_seq,
                depth,
            )),
        },
        Node::OpUnionKind(list) => Node::OpUnionKind(
            list.iter()
                .map(|a| {
                    rewrite_node(
                        a, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval,
                        call_seq, depth,
                    )
                })
                .collect(),
        ),
        Node::LambdaDefKind { parameters, body } => Node::LambdaDefKind {
            parameters: parameters.clone(),
            body: Box::new(rewrite_node(
                body, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval, call_seq,
                depth,
            )),
        },
        Node::LambdaCallKind { lambda, args } => Node::LambdaCallKind {
            lambda: Box::new(rewrite_node(
                lambda, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval,
                call_seq, depth,
            )),
            args: args
                .iter()
                .map(|a| {
                    rewrite_node(
                        a, model, parser, sheet_names, cur_sheet, cur_row, cur_col, pre_eval,
                        call_seq, depth,
                    )
                })
                .collect(),
        },
        other => other.clone(),
    }
}

/// 解析扩展函数单个参数的实时值（优先直读单元格/字面量/拼接，复杂表达式读取预求值表）。
fn resolve_arg_value(
    node: &Node,
    model: &Model<'static>,
    cur_sheet: u32,
    cur_row: i32,
    cur_col: i32,
    pre_val: Option<&ArgEvalValue>,
) -> ArgEvalValue {
    if let Some(v) = pre_val {
        return v.clone();
    }
    match node {
        Node::ImplicitIntersection { child, .. } => {
            resolve_arg_value(child, model, cur_sheet, cur_row, cur_col, None)
        }
        Node::EmptyArgKind => ArgEvalValue::Empty,
        Node::NumberKind(n) => ArgEvalValue::Number(*n),
        Node::BooleanKind(b) => ArgEvalValue::Boolean(*b),
        Node::StringKind(s) => ArgEvalValue::Text(s.clone()),
        Node::ErrorKind(e) => ArgEvalValue::Error(e.clone()),
        Node::ReferenceKind {
            sheet_index,
            absolute_row,
            absolute_column,
            row,
            column,
            ..
        } => {
            let r = if *absolute_row { *row } else { *row + cur_row };
            let c = if *absolute_column {
                *column
            } else {
                *column + cur_col
            };
            read_cell_as_arg_value(model, *sheet_index, r, c)
        }
        Node::RangeKind {
            sheet_index,
            absolute_row1,
            absolute_column1,
            row1,
            column1,
            absolute_row2,
            absolute_column2,
            row2,
            column2,
            ..
        } => {
            let r1 = if *absolute_row1 { *row1 } else { *row1 + cur_row };
            let c1 = if *absolute_column1 {
                *column1
            } else {
                *column1 + cur_col
            };
            let r2 = if *absolute_row2 { *row2 } else { *row2 + cur_row };
            let c2 = if *absolute_column2 {
                *column2
            } else {
                *column2 + cur_col
            };
            let (r_min, r_max) = (r1.min(r2), r1.max(r2));
            let (c_min, c_max) = (c1.min(c2), c1.max(c2));
            if r_min == r_max && c_min == c_max {
                read_cell_as_arg_value(model, *sheet_index, r_min, c_min)
            } else if c_min == c_max && (r_min..=r_max).contains(&cur_row) {
                read_cell_as_arg_value(model, *sheet_index, cur_row, c_min)
            } else if r_min == r_max && (c_min..=c_max).contains(&cur_col) {
                read_cell_as_arg_value(model, *sheet_index, r_min, cur_col)
            } else {
                ArgEvalValue::Error(IcError::VALUE)
            }
        }
        Node::OpConcatenateKind { left, right } => {
            let lv = resolve_arg_value(left, model, cur_sheet, cur_row, cur_col, None);
            let rv = resolve_arg_value(right, model, cur_sheet, cur_row, cur_col, None);
            let ls = match arg_to_concat_str(lv) {
                Ok(s) => s,
                Err(e) => return ArgEvalValue::Error(e),
            };
            let rs = match arg_to_concat_str(rv) {
                Ok(s) => s,
                Err(e) => return ArgEvalValue::Error(e),
            };
            ArgEvalValue::Text(format!("{ls}{rs}"))
        }
        _ => ArgEvalValue::Error(IcError::VALUE),
    }
}

/// 将 `EVALUATE(arg)` 的参数值转为可被 IronCalc 直接求值的原生 AST 节点。
#[allow(clippy::too_many_arguments)]
fn eval_arg_to_node(
    arg_val: ArgEvalValue,
    model: &Model<'static>,
    parser: &mut Parser<'_>,
    sheet_names: &[String],
    cur_sheet: u32,
    cur_row: i32,
    cur_col: i32,
    pre_eval: &FxHashMap<(u32, i32, i32, usize, usize), ArgEvalValue>,
    call_seq: &mut usize,
    depth: usize,
) -> Node {
    match arg_val {
        ArgEvalValue::Empty => Node::ErrorKind(IcError::VALUE),
        ArgEvalValue::Number(n) => Node::NumberKind(n),
        ArgEvalValue::Boolean(b) => Node::BooleanKind(b),
        ArgEvalValue::Error(e) => Node::ErrorKind(e),
        ArgEvalValue::Text(raw) => {
            let trimmed = raw.trim();
            let expr = trimmed.strip_prefix('=').unwrap_or(trimmed).trim();
            if expr.is_empty() {
                return Node::ErrorKind(IcError::VALUE);
            }
            let sheet_name = sheet_names
                .get(cur_sheet as usize)
                .cloned()
                .unwrap_or_else(|| "Sheet1".to_string());
            let ctx = CellReferenceRC {
                sheet: sheet_name,
                row: cur_row,
                column: cur_col,
            };
            let parsed = parser.parse(expr, &ctx);
            if node_has_parse_error(&parsed) {
                return Node::ErrorKind(IcError::VALUE);
            }
            if node_contains_extended_fn(&parsed) {
                rewrite_node(
                    &parsed,
                    model,
                    parser,
                    sheet_names,
                    cur_sheet,
                    cur_row,
                    cur_col,
                    pre_eval,
                    call_seq,
                    depth,
                )
            } else {
                parsed
            }
        }
    }
}

/// 递归检测解析结果中是否包含任何语法错误节点。
fn node_has_parse_error(node: &Node) -> bool {
    match node {
        Node::ParseErrorKind(_) => true,
        Node::ImplicitIntersection { child, .. } | Node::SpillRangeOperator { child } => {
            node_has_parse_error(child)
        }
        Node::UnaryKind { right, .. } => node_has_parse_error(right),
        Node::OpRangeKind { left, right }
        | Node::OpIntersectKind { left, right }
        | Node::OpConcatenateKind { left, right }
        | Node::OpSumKind { left, right, .. }
        | Node::OpProductKind { left, right, .. }
        | Node::OpPowerKind { left, right }
        | Node::CompareKind { left, right, .. } => {
            node_has_parse_error(left) || node_has_parse_error(right)
        }
        Node::OpUnionKind(list)
        | Node::FunctionKind { args: list, .. }
        | Node::NamedFunctionKind { args: list, .. } => list.iter().any(node_has_parse_error),
        Node::LambdaDefKind { body, .. } => node_has_parse_error(body),
        Node::LambdaCallKind { lambda, args } => {
            node_has_parse_error(lambda) || args.iter().any(node_has_parse_error)
        }
        _ => false,
    }
}

/// 将参数值转换为 `&` 字符串拼接语义下的文本片段。
fn arg_to_concat_str(v: ArgEvalValue) -> Result<String, IcError> {
    match v {
        ArgEvalValue::Empty => Ok(String::new()),
        ArgEvalValue::Number(n) => Ok(n.to_string()),
        ArgEvalValue::Boolean(b) => Ok(if b { "TRUE" } else { "FALSE" }.to_string()),
        ArgEvalValue::Text(s) => Ok(s),
        ArgEvalValue::Error(e) => Err(e),
    }
}

/// 读取指定工作表单元格的精确语义值（区分错误值与普通文本）。
fn read_cell_as_arg_value(model: &Model<'static>, sheet: u32, row: i32, col: i32) -> ArgEvalValue {
    if row < 1 || col < 1 {
        return ArgEvalValue::Error(IcError::REF);
    }
    let Some(ws) = model.workbook.worksheets.get(sheet as usize) else {
        return ArgEvalValue::Error(IcError::REF);
    };
    let Some(cell) = ws.sheet_data.cell(row, col) else {
        return ArgEvalValue::Empty;
    };
    match &*cell {
        Cell::ErrorCell { ei, .. } => return ArgEvalValue::Error(ei.clone()),
        Cell::CellFormula {
            v: FormulaValue::Error { ei, .. },
            ..
        }
        | Cell::ArrayFormula {
            v: FormulaValue::Error { ei, .. },
            ..
        } => return ArgEvalValue::Error(ei.clone()),
        Cell::SpillCell {
            v: SpillValue::Error(ei),
            ..
        } => return ArgEvalValue::Error(ei.clone()),
        _ => {}
    }
    match model.get_cell_value_by_index(sheet, row, col) {
        Ok(CellValue::None) => ArgEvalValue::Empty,
        Ok(CellValue::Number(n)) => ArgEvalValue::Number(n),
        Ok(CellValue::Boolean(b)) => ArgEvalValue::Boolean(b),
        Ok(CellValue::String(s)) => ArgEvalValue::Text(s),
        Err(_) => ArgEvalValue::Error(IcError::REF),
    }
}

/// 读取单元格当前的 `FormulaValue`。
fn read_formula_value(model: &Model<'static>, sheet: u32, row: i32, col: i32) -> FormulaValue {
    model
        .workbook
        .worksheets
        .get(sheet as usize)
        .and_then(|ws| ws.sheet_data.cell(row, col))
        .map(|cell| match &*cell {
            Cell::CellFormula { v, .. } | Cell::ArrayFormula { v, .. } => v.clone(),
            _ => FormulaValue::Unevaluated,
        })
        .unwrap_or(FormulaValue::Unevaluated)
}

/// 按是否数组公式构造 `Cell::CellFormula` 或 `Cell::ArrayFormula`。
fn make_formula_cell(
    f: i32,
    s: i32,
    array_meta: Option<((i32, i32), ArrayKind)>,
    v: FormulaValue,
) -> Cell {
    match array_meta {
        Some((r, kind)) => Cell::ArrayFormula { f, s, r, kind, v },
        None => Cell::CellFormula { f, s, v },
    }
}

/// 将每个工作表的 `parsed_formulas` 截断回临时求值前的原始长度。
fn truncate_parsed_formulas(model: &mut Model<'static>, orig_lens: &[usize]) {
    for (vec, &len) in model.parsed_formulas.iter_mut().zip(orig_lens.iter()) {
        vec.truncate(len);
    }
}

/// 兼容中文 WPS/Excel 的 `NUMBERSTRING(数值, 类型)` 求值实现（支持类型 1/2/3）。
fn eval_numberstring(num_arg: ArgEvalValue, kind_arg: ArgEvalValue) -> Node {
    let num = match arg_to_f64(num_arg) {
        Ok(n) => n,
        Err(e) => return Node::ErrorKind(e),
    };
    let kind = match arg_to_f64(kind_arg) {
        Ok(k) => k.trunc() as i32,
        Err(e) => return Node::ErrorKind(e),
    };
    if !num.is_finite() || num < 0.0 || num > 9_999_999_999_999.0 {
        return Node::ErrorKind(IcError::VALUE);
    }
    let int_val = num.floor() as u64;
    let out = match kind {
        1 => format_chinese_number(int_val, false),
        2 => format_chinese_number(int_val, true),
        3 => format_chinese_digits_only(int_val),
        _ => return Node::ErrorKind(IcError::VALUE),
    };
    Node::StringKind(out)
}

fn arg_to_f64(v: ArgEvalValue) -> Result<f64, IcError> {
    match v {
        ArgEvalValue::Empty => Ok(0.0),
        ArgEvalValue::Number(n) => Ok(n),
        ArgEvalValue::Boolean(b) => Ok(if b { 1.0 } else { 0.0 }),
        ArgEvalValue::Text(s) => s.trim().parse::<f64>().map_err(|_| IcError::VALUE),
        ArgEvalValue::Error(e) => Err(e),
    }
}

/// `NUMBERSTRING(n, 3)`：按位直译中文数字（如 `1205` -> `"一二零五"`）。
fn format_chinese_digits_only(n: u64) -> String {
    const DIGITS: [char; 10] = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
    if n == 0 {
        return "零".to_string();
    }
    n.to_string()
        .bytes()
        .map(|b| {
            let d = (b - b'0') as usize;
            if d == 0 { '零' } else { DIGITS[d] }
        })
        .collect()
}

/// `NUMBERSTRING(n, 1/2)`：标准中文小写/大写财务整数读法。
fn format_chinese_number(n: u64, uppercase: bool) -> String {
    const LOWER_DIGITS: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    const UPPER_DIGITS: [&str; 10] = ["零", "壹", "贰", "叁", "肆", "伍", "陆", "柒", "捌", "玖"];
    const LOWER_UNITS: [&str; 4] = ["", "十", "百", "千"];
    const UPPER_UNITS: [&str; 4] = ["", "拾", "佰", "仟"];
    const SECTIONS: [&str; 4] = ["", "万", "亿", "兆"];

    if n == 0 {
        return "零".to_string();
    }
    let digits = if uppercase {
        &UPPER_DIGITS
    } else {
        &LOWER_DIGITS
    };
    let units = if uppercase {
        &UPPER_UNITS
    } else {
        &LOWER_UNITS
    };

    let mut groups = Vec::new();
    let mut rem = n;
    while rem > 0 {
        groups.push((rem % 10_000) as usize);
        rem /= 10_000;
    }

    let mut result = String::new();
    let mut need_zero = false;
    for (idx, &grp) in groups.iter().enumerate().rev() {
        if grp == 0 {
            if !result.is_empty() {
                need_zero = true;
            }
            continue;
        }
        if need_zero || (!result.is_empty() && grp < 1000) {
            result.push_str(digits[0]);
        }
        need_zero = false;

        let mut grp_str = String::new();
        let mut zero_pending = false;
        let parts = [grp / 1000, (grp / 100) % 10, (grp / 10) % 10, grp % 10];
        for (pos, &d) in parts.iter().enumerate() {
            let unit_idx = 3 - pos;
            if d == 0 {
                if !grp_str.is_empty() {
                    zero_pending = true;
                }
            } else {
                if zero_pending {
                    grp_str.push_str(digits[0]);
                    zero_pending = false;
                }
                grp_str.push_str(digits[d]);
                grp_str.push_str(units[unit_idx]);
            }
        }
        result.push_str(&grp_str);
        if let Some(&sec) = SECTIONS.get(idx) {
            result.push_str(sec);
        }
    }

    result
}
