//! 公式引用高亮解析、常用 Excel 函数自动补全目录与智能小数位格式化工具。

use plume_io::parse_range_ref;

use crate::types::{CellCoord, CellRange};

/// 公式编辑时画布上需要彩色高亮的引用区域。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormulaRefHighlight {
    /// 引用覆盖的 0 起始矩形区域。
    pub range: CellRange,
    /// 调色板索引（循环映射到 6 种高对比度引用颜色）。
    pub color_index: usize,
    /// 公式中的原始引用片段（如 `"E3:E7"`、`"$E$8"`）。
    pub token: String,
}

/// 公式函数自动补全候选条目。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormulaSuggestion {
    /// 标准英文函数名（如 `"SUM"`）。
    pub name: &'static str,
    /// 函数参数签名提示。
    pub signature: &'static str,
    /// 中文功能简介。
    pub description: &'static str,
}

/// 常用 Excel / IronCalc 函数补全目录。
pub const FORMULA_CATALOG: &[FormulaSuggestion] = &[
    FormulaSuggestion { name: "SUM", signature: "SUM(区域1, [区域2], ...)", description: "计算区域内所有数值之和" },
    FormulaSuggestion { name: "SUMIF", signature: "SUMIF(条件区域, 条件, [求和区域])", description: "按单一条件对指定区域求和" },
    FormulaSuggestion { name: "SUMIFS", signature: "SUMIFS(求和区域, 条件区域1, 条件1, ...)", description: "按多组条件对指定区域求和" },
    FormulaSuggestion { name: "AVERAGE", signature: "AVERAGE(区域1, [区域2], ...)", description: "计算区域内数值的算术平均值" },
    FormulaSuggestion { name: "AVERAGEIF", signature: "AVERAGEIF(条件区域, 条件, [平均区域])", description: "按条件计算区域内数值平均值" },
    FormulaSuggestion { name: "COUNT", signature: "COUNT(区域1, [区域2], ...)", description: "统计包含数值的单元格数量" },
    FormulaSuggestion { name: "COUNTA", signature: "COUNTA(区域1, [区域2], ...)", description: "统计非空单元格数量" },
    FormulaSuggestion { name: "COUNTIF", signature: "COUNTIF(区域, 条件)", description: "统计满足指定条件的单元格数量" },
    FormulaSuggestion { name: "COUNTIFS", signature: "COUNTIFS(区域1, 条件1, ...)", description: "统计同时满足多个条件的单元格数量" },
    FormulaSuggestion { name: "IF", signature: "IF(条件, 成立返回值, 不成立返回值)", description: "根据条件真假返回不同结果" },
    FormulaSuggestion { name: "IFERROR", signature: "IFERROR(表达式, 出错替代值)", description: "表达式出错时返回指定替代值" },
    FormulaSuggestion { name: "IFS", signature: "IFS(条件1, 值1, 条件2, 值2, ...)", description: "按顺序检查多个条件并返回首个匹配值" },
    FormulaSuggestion { name: "AND", signature: "AND(条件1, [条件2], ...)", description: "所有参数均为真时返回 TRUE" },
    FormulaSuggestion { name: "OR", signature: "OR(条件1, [条件2], ...)", description: "任一参数为真时返回 TRUE" },
    FormulaSuggestion { name: "VLOOKUP", signature: "VLOOKUP(查找值, 数据表, 列序数, [精确匹配])", description: "在首列纵向查找并返回同行指定列的值" },
    FormulaSuggestion { name: "XLOOKUP", signature: "XLOOKUP(查找值, 查找数组, 返回数组, [未找到值])", description: "现代双向精确查找函数" },
    FormulaSuggestion { name: "INDEX", signature: "INDEX(数组, 行号, [列号])", description: "返回表格或区域中指定行列处的值" },
    FormulaSuggestion { name: "MATCH", signature: "MATCH(查找值, 查找区域, [匹配类型])", description: "返回查找值在区域中的相对位置" },
    FormulaSuggestion { name: "MAX", signature: "MAX(区域1, [区域2], ...)", description: "返回区域中的最大值" },
    FormulaSuggestion { name: "MIN", signature: "MIN(区域1, [区域2], ...)", description: "返回区域中的最小值" },
    FormulaSuggestion { name: "ROUND", signature: "ROUND(数值, 小数位数)", description: "按指定位数进行四舍五入" },
    FormulaSuggestion { name: "ABS", signature: "ABS(数值)", description: "返回数值的绝对值" },
    FormulaSuggestion { name: "LEFT", signature: "LEFT(文本, [字符数])", description: "从文本左侧截取指定数量字符" },
    FormulaSuggestion { name: "RIGHT", signature: "RIGHT(文本, [字符数])", description: "从文本右侧截取指定数量字符" },
    FormulaSuggestion { name: "MID", signature: "MID(文本, 起始位置, 字符数)", description: "从文本指定位置截取定长子串" },
    FormulaSuggestion { name: "LEN", signature: "LEN(文本)", description: "返回文本字符串中的字符个数" },
    FormulaSuggestion { name: "CONCAT", signature: "CONCAT(文本1, [文本2], ...)", description: "将多个文本或区域拼接为一个字符串" },
    FormulaSuggestion { name: "TRIM", signature: "TRIM(文本)", description: "清除文本首尾与多余空格" },
    FormulaSuggestion { name: "DATE", signature: "DATE(年, 月, 日)", description: "根据年月日生成标准 Excel 日期序列值" },
    FormulaSuggestion { name: "TODAY", signature: "TODAY()", description: "返回当前本地日期" },
    FormulaSuggestion { name: "NOW", signature: "NOW()", description: "返回当前日期与时间" },
    FormulaSuggestion { name: "YEAR", signature: "YEAR(日期)", description: "提取日期对应的年份" },
    FormulaSuggestion { name: "MONTH", signature: "MONTH(日期)", description: "提取日期对应的月份（1~12）" },
    FormulaSuggestion { name: "DAY", signature: "DAY(日期)", description: "提取日期对应的日（1~31）" },
];

/// 解析公式字符串中的所有单元格/区域引用（忽略字符串字面量与函数名），用于画布彩色框选高亮。
pub fn extract_formula_references(formula: &str) -> Vec<FormulaRefHighlight> {
    let trimmed = formula.trim();
    if !trimmed.starts_with('=') {
        return Vec::new();
    }

    let bytes = trimmed.as_bytes();
    let mut results = Vec::new();
    let mut seen_tokens: Vec<String> = Vec::new();
    let mut i = 1usize;
    let mut in_string = false;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            in_string = !in_string;
            i += 1;
            continue;
        }
        if in_string {
            i += 1;
            continue;
        }

        // 跳过标识符起始判断，只从潜在的引用起始字符（`$` 或 ASCII 字母）扫描
        if b == b'$' || b.is_ascii_alphabetic() {
            let start = i;
            // 确保前一个字符不是字母数字或下划线（防止截断函数名或跨表名内部片段）
            let prev_ok = start == 1
                || !matches!(
                    bytes[start - 1],
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.'
                );
            while i < bytes.len()
                && matches!(
                    bytes[i],
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'$' | b':'
                )
            {
                i += 1;
            }
            let end = i;
            // 若紧跟左括号 `(` 则是函数名而非单元格引用
            let followed_by_paren = end < bytes.len() && bytes[end] == b'(';
            if prev_ok && !followed_by_paren {
                let token = &trimmed[start..end];
                // 过滤纯字母（如 TRUE / FALSE）
                if token.bytes().any(|c| c.is_ascii_digit())
                    && let Some(((r1, c1), (r2, c2))) = parse_range_ref(token)
                {
                    let norm = token.to_ascii_uppercase();
                    let color_index = if let Some(pos) = seen_tokens.iter().position(|t| t == &norm)
                    {
                        pos
                    } else {
                        let idx = seen_tokens.len();
                        seen_tokens.push(norm);
                        idx
                    };
                    results.push(FormulaRefHighlight {
                        range: CellRange::new(CellCoord::new(r1, c1), CellCoord::new(r2, c2)),
                        color_index: color_index % 6,
                        token: token.to_string(),
                    });
                }
            }
            continue;
        }
        i += 1;
    }

    results
}

/// 根据当前正在输入的公式文本提取末尾函数名前缀并返回匹配的自动补全建议列表。
/// 返回 `(前缀起始字节偏移, 匹配候选列表)`。
pub fn suggest_formula_functions(formula: &str) -> Option<(usize, Vec<FormulaSuggestion>)> {
    if !formula.starts_with('=') {
        return None;
    }
    let bytes = formula.as_bytes();
    // 若末尾处于未闭合双引号字符串内，不触发补全
    let quote_count = bytes.iter().filter(|&&b| b == b'"').count();
    if quote_count % 2 == 1 {
        return None;
    }

    let mut start = bytes.len();
    while start > 1 && bytes[start - 1].is_ascii_alphabetic() {
        start -= 1;
    }
    if start == bytes.len() {
        return None;
    }

    // 前一个字符必须是 `=`、运算符、逗号或左括号，避免在单元格引用（如 `A1`）上误触发
    let prev = bytes[start - 1];
    if !matches!(
        prev,
        b'=' | b'(' | b',' | b'+' | b'-' | b'*' | b'/' | b'&' | b' ' | b'<' | b'>'
    ) {
        return None;
    }

    let prefix = formula[start..].to_ascii_uppercase();
    let matches: Vec<FormulaSuggestion> = FORMULA_CATALOG
        .iter()
        .copied()
        .filter(|item| item.name.starts_with(&prefix))
        .take(8)
        .collect();

    if matches.is_empty() {
        None
    } else {
        Some((start, matches))
    }
}

/// 根据当前数字格式智能增加或减少 1 位小数精度。
pub fn adjust_number_format_decimals(current: Option<&str>, increase: bool) -> String {
    let raw = current.unwrap_or("").trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("general") {
        return if increase {
            "0.0".to_string()
        } else {
            "0".to_string()
        };
    }

    let is_percent = raw.ends_with('%');
    let is_currency = raw.contains('¥') || raw.contains('$');
    let has_comma = raw.contains("#,##0");

    // 统计现有小数点后的 `0` 位数
    let cur_decimals = if let Some(dot_pos) = raw.find('.') {
        raw[dot_pos + 1..]
            .chars()
            .take_while(|&c| c == '0' || c == '#')
            .count()
    } else {
        0
    };

    let next_decimals = if increase {
        (cur_decimals + 1).min(8)
    } else {
        cur_decimals.saturating_sub(1)
    };

    let frac = if next_decimals > 0 {
        format!(".{}", "0".repeat(next_decimals))
    } else {
        String::new()
    };

    if is_percent {
        format!("0{frac}%")
    } else if is_currency {
        let sym = if raw.contains('¥') { "\"¥\"" } else { "$" };
        format!("{sym}#,##0{frac}")
    } else if has_comma {
        format!("#,##0{frac}")
    } else {
        format!("0{frac}")
    }
}
