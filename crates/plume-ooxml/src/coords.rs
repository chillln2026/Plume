//! Excel A1 坐标与范围解析工具模块。

/// 将从 0 开始的列索引转换为 Excel A1 列字母（例如 `0 -> "A"`，`26 -> "AA"`）。
pub fn col_to_name(mut col: u32) -> String {
    let mut chars = Vec::with_capacity(4);
    loop {
        let rem = (col % 26) as u8;
        chars.push((b'A' + rem) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    chars.into_iter().rev().collect()
}

/// 将 Excel 列字母（例如 `"A" -> 0`，`"AA" -> 26`）转换为从 0 开始的列索引。
pub fn name_to_col(name: &str) -> Option<u32> {
    if name.is_empty() {
        return None;
    }
    let mut col: u32 = 0;
    for b in name.bytes() {
        let upper = b.to_ascii_uppercase();
        if !upper.is_ascii_uppercase() {
            return None;
        }
        col = col.checked_mul(26)?.checked_add((upper - b'A') as u32 + 1)?;
    }
    col.checked_sub(1)
}

/// 将从 0 开始的 `(row, col)` 格式化为 Excel A1 引用（例如 `(0, 0) -> "A1"`）。
pub fn format_cell_ref(row: u32, col: u32) -> String {
    format!("{}{}", col_to_name(col), row + 1)
}

/// 解析 Excel A1 单元格引用（支持绝对引用 `$` 符号），返回从 0 开始的 `(row, col)`。
pub fn parse_cell_ref(reference: &str) -> Option<(u32, u32)> {
    let s = reference.trim();
    let mut col_part = String::with_capacity(4);
    let mut row_part = String::with_capacity(8);
    let mut in_row = false;

    for ch in s.chars() {
        if ch == '$' {
            continue;
        }
        if !in_row && ch.is_ascii_alphabetic() {
            col_part.push(ch);
        } else if ch.is_ascii_digit() {
            in_row = true;
            row_part.push(ch);
        } else {
            return None;
        }
    }

    if col_part.is_empty() || row_part.is_empty() {
        return None;
    }
    let col = name_to_col(&col_part)?;
    let row_1: u32 = row_part.parse().ok()?;
    let row = row_1.checked_sub(1)?;
    Some((row, col))
}

/// 解析 Excel 区域引用（如 `"A1:C5"` 或单格 `"B2"`），返回闭区间 `(起始坐标, 结束坐标)`。
pub fn parse_range_ref(reference: &str) -> Option<((u32, u32), (u32, u32))> {
    if let Some((start, end)) = reference.split_once(':') {
        let a = parse_cell_ref(start)?;
        let b = parse_cell_ref(end)?;
        Some(((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1))))
    } else {
        let a = parse_cell_ref(reference)?;
        Some((a, a))
    }
}

/// 将从 0 开始的闭区间范围格式化为 `"A1:C5"`（单格则返回 `"A1"`）。
pub fn format_range_ref(start_row: u32, start_col: u32, end_row: u32, end_col: u32) -> String {
    if start_row == end_row && start_col == end_col {
        format_cell_ref(start_row, start_col)
    } else {
        format!(
            "{}:{}",
            format_cell_ref(start_row, start_col),
            format_cell_ref(end_row, end_col)
        )
    }
}
