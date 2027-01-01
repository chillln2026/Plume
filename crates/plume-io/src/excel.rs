//! 电子表格文件 I/O 适配器：基于 `ironcalc` 处理 `.xlsx` 读写，基于 `calamine` 兼容旧版 `.xls`/`.ods` 只读导入。

use std::fs::File;
use std::io::{BufReader, BufWriter, Cursor, Read};
use std::path::Path;

use calamine::{Data, Reader, Sheets, open_workbook_auto};
use ironcalc::base::expressions::types::Area as IcArea;
use ironcalc::base::types::{
    Alignment as IcAlignment, Border as IcBorder, BorderItem as IcBorderItem,
    BorderStyle as IcBorderStyle, CellType as IcCellType, Color as IcColor,
    HorizontalAlignment as IcHAlign, Style as IcStyle, VerticalAlignment as IcVAlign,
};
use ironcalc::base::{DefinedNameEntry, Model};
use plume_core::{
    BorderEdge, BorderLineStyle, CellStyle, HorizontalAlign, PlumeError, PlumeResult, VerticalAlign,
};
use quick_xml::Reader as XmlReader;
use quick_xml::events::Event as XmlEvent;
use rustc_hash::FxHashMap;
use zip::ZipArchive;

use crate::biff8_style::{Biff8WorkbookStyles, parse_biff8_styles_from_path};

use crate::traits::{
    DocumentFormat, ImportedCell, ImportedCellValue, ImportedMergeRegion, ImportedSheet,
    ImportedWorkbook, LegacySpreadsheetImporter, SpreadsheetCodec,
};

/// 基于 `calamine` 的旧版电子表格（`.xls`/`.ods`/`.xlsb`）只读导入器。
#[derive(Debug, Default, Clone, Copy)]
pub struct CalamineImporter;

impl LegacySpreadsheetImporter for CalamineImporter {
    fn import_file(&self, path: &Path) -> PlumeResult<ImportedWorkbook> {
        let mut wb = open_workbook_auto(path)
            .map_err(|e| PlumeError::Ooxml(format!("calamine 打开表格失败: {e}")))?;
        let fmt = DocumentFormat::from_path(path).unwrap_or(DocumentFormat::Xls);
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Workbook")
            .to_string();

        let defined_names: Vec<(String, String)> = wb
            .defined_names()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        let sheet_names = wb.sheet_names();
        let ods_merges_by_sheet = if fmt == DocumentFormat::Ods {
            extract_ods_merges(path).unwrap_or_default()
        } else {
            FxHashMap::default()
        };
        let mut sheets = Vec::with_capacity(sheet_names.len());

        for sheet_name in sheet_names {
            let formulas = wb.worksheet_formula(&sheet_name).ok();
            // 使用绝对坐标 `(abs_row, abs_col)` 汇总值与公式，修复 `used_cells()` 相对 `range.start()` 导致整表平移错行的缺陷
            let mut cell_map: FxHashMap<(u32, u32), (ImportedCellValue, Option<String>)> =
                FxHashMap::default();

            if let Ok(range) = wb.worksheet_range(&sheet_name) {
                let (start_r, start_c) = range.start().unwrap_or((0, 0));
                for (r, c, data) in range.used_cells() {
                    let abs_row = start_r + r as u32;
                    let abs_col = start_c + c as u32;
                    let value = match data {
                        Data::Empty => ImportedCellValue::Empty,
                        Data::Int(i) => ImportedCellValue::Number(*i as f64),
                        Data::Float(f) => ImportedCellValue::Number(*f),
                        Data::String(s) => ImportedCellValue::Text(s.clone()),
                        Data::Bool(b) => ImportedCellValue::Bool(*b),
                        Data::DateTime(dt) => ImportedCellValue::DateTime(dt.as_f64()),
                        Data::DateTimeIso(s) => {
                            ImportedCellValue::Text(format_ods_iso_datetime(s))
                        }
                        Data::DurationIso(s) => {
                            ImportedCellValue::Text(format_ods_iso_duration(s))
                        }
                        Data::Error(err) => ImportedCellValue::Error(format!("{err:?}")),
                    };
                    if value != ImportedCellValue::Empty {
                        cell_map.insert((abs_row, abs_col), (value, None));
                    }
                }
            }

            if let Some(ref f_range) = formulas {
                let (f_start_r, f_start_c) = f_range.start().unwrap_or((0, 0));
                for (r, c, f_text) in f_range.used_cells() {
                    if f_text.is_empty() {
                        continue;
                    }
                    let abs_row = f_start_r + r as u32;
                    let abs_col = f_start_c + c as u32;
                    let normalized = normalize_legacy_formula(f_text, fmt);
                    let entry = cell_map
                        .entry((abs_row, abs_col))
                        .or_insert_with(|| (ImportedCellValue::Empty, None));
                    entry.1 = Some(normalized);
                }
            }

            let mut cells: Vec<ImportedCell> = cell_map
                .into_iter()
                .map(|((row, col), (value, formula))| ImportedCell {
                    row,
                    col,
                    value,
                    formula,
                })
                .collect();
            cells.sort_unstable_by_key(|c| (c.row, c.col));

            // 提取旧版 `.xls` 与 `.ods` 合并单元格区域
            let mut merges = Vec::new();
            if let Sheets::Xls(ref xls) = wb
                && let Ok(dims) = xls.merge_cells_by_sheet_name(&sheet_name)
            {
                for d in dims {
                    let (sr, sc) = d.start;
                    let (er, ec) = d.end;
                    if er >= sr && ec >= sc && (er > sr || ec > sc) {
                        merges.push(ImportedMergeRegion {
                            start_row: sr,
                            start_col: sc,
                            end_row: er,
                            end_col: ec,
                        });
                    }
                }
            } else if fmt == DocumentFormat::Ods
                && let Some(ods_list) = ods_merges_by_sheet.get(&sheet_name)
            {
                merges.extend_from_slice(ods_list);
            }

            sheets.push(ImportedSheet {
                name: sheet_name,
                cells,
                merges,
            });
        }

        if sheets.is_empty() {
            sheets.push(ImportedSheet {
                name: "Sheet1".to_string(),
                cells: Vec::new(),
                merges: Vec::new(),
            });
        }

        Ok(ImportedWorkbook {
            name,
            sheets,
            defined_names,
        })
    }
}

/// 从 `.ods` 压缩包的 `content.xml` 解析各工作表的合并单元格区域（`table:number-rows-spanned` / `table:number-columns-spanned`）。
fn extract_ods_merges(path: &Path) -> Option<FxHashMap<String, Vec<ImportedMergeRegion>>> {
    let file = File::open(path).ok()?;
    let mut archive = ZipArchive::new(BufReader::new(file)).ok()?;
    let mut content = String::new();
    archive
        .by_name("content.xml")
        .ok()?
        .read_to_string(&mut content)
        .ok()?;

    let mut reader = XmlReader::from_str(&content);
    let mut result: FxHashMap<String, Vec<ImportedMergeRegion>> = FxHashMap::default();
    let mut cur_sheet: Option<String> = None;
    let mut cur_row: u32 = 0;
    let mut cur_col: u32 = 0;
    let mut row_repeat: u32 = 1;

    let parse_attr_u32 = |e: &quick_xml::events::BytesStart<'_>, target: &str| -> Option<u32> {
        for attr in e.attributes().flatten() {
            if attr.key.as_ref() == target {
                return attr.value.parse::<u32>().ok();
            }
        }
        None
    };

    loop {
        match reader.read_event() {
            Ok(XmlEvent::Start(ref e)) => match e.name().as_ref() {
                "table:table" => {
                    cur_sheet = e.attributes().flatten().find_map(|a| {
                        (a.key.as_ref() == "table:name").then(|| a.value.into_owned())
                    });
                    cur_row = 0;
                }
                "table:table-row" => {
                    cur_col = 0;
                    row_repeat = parse_attr_u32(e, "table:number-rows-repeated")
                        .unwrap_or(1)
                        .min(100_000);
                }
                "table:table-cell" | "table:covered-table-cell" => {
                    let col_rep = parse_attr_u32(e, "table:number-columns-repeated")
                        .unwrap_or(1)
                        .min(16_384);
                    if e.name().as_ref() == "table:table-cell" {
                        let r_span = parse_attr_u32(e, "table:number-rows-spanned").unwrap_or(1);
                        let c_span = parse_attr_u32(e, "table:number-columns-spanned").unwrap_or(1);
                        if (r_span > 1 || c_span > 1)
                            && let Some(ref sname) = cur_sheet
                        {
                            result.entry(sname.clone()).or_default().push(
                                ImportedMergeRegion {
                                    start_row: cur_row,
                                    start_col: cur_col,
                                    end_row: cur_row.saturating_add(r_span.saturating_sub(1)),
                                    end_col: cur_col.saturating_add(c_span.saturating_sub(1)),
                                },
                            );
                        }
                    }
                    cur_col = cur_col.saturating_add(col_rep);
                }
                _ => {}
            },
            Ok(XmlEvent::Empty(ref e)) => match e.name().as_ref() {
                "table:table-row" => {
                    let rep = parse_attr_u32(e, "table:number-rows-repeated")
                        .unwrap_or(1)
                        .min(100_000);
                    cur_row = cur_row.saturating_add(rep);
                }
                "table:table-cell" | "table:covered-table-cell" => {
                    let col_rep = parse_attr_u32(e, "table:number-columns-repeated")
                        .unwrap_or(1)
                        .min(16_384);
                    if e.name().as_ref() == "table:table-cell" {
                        let r_span = parse_attr_u32(e, "table:number-rows-spanned").unwrap_or(1);
                        let c_span = parse_attr_u32(e, "table:number-columns-spanned").unwrap_or(1);
                        if (r_span > 1 || c_span > 1)
                            && let Some(ref sname) = cur_sheet
                        {
                            result.entry(sname.clone()).or_default().push(
                                ImportedMergeRegion {
                                    start_row: cur_row,
                                    start_col: cur_col,
                                    end_row: cur_row.saturating_add(r_span.saturating_sub(1)),
                                    end_col: cur_col.saturating_add(c_span.saturating_sub(1)),
                                },
                            );
                        }
                    }
                    cur_col = cur_col.saturating_add(col_rep);
                }
                _ => {}
            },
            Ok(XmlEvent::End(ref e)) => {
                if e.name().as_ref() == "table:table-row" {
                    cur_row = cur_row.saturating_add(row_repeat);
                    row_repeat = 1;
                } else if e.name().as_ref() == "table:table" {
                    cur_sheet = None;
                }
            }
            Ok(XmlEvent::Eof) | Err(_) => break,
            _ => {}
        }
    }
    Some(result)
}

/// 将 ODS ISO-8601 日期时间字符串（如 `2021-01-01T10:10:10`）转为更符合表格习惯的 `2021-01-01 10:10:10`。
fn format_ods_iso_datetime(raw: &str) -> String {
    let s = raw.trim();
    if let Some((date_part, time_part)) = s.split_once('T') {
        let time_clean = time_part.trim_end_matches('Z');
        if !date_part.is_empty() && !time_clean.is_empty() {
            return format!("{date_part} {time_clean}");
        }
    }
    s.to_string()
}

/// 将 ODS ISO-8601 时长字符串（如 `PT10H10M10S`、`PT10H10M10.123456S`、`P1DT2H3M4S`）转为 Excel/WPS 标准时间格式 `10:10:10`。
fn format_ods_iso_duration(raw: &str) -> String {
    let s = raw.trim();
    let (neg, rest) = if let Some(r) = s.strip_prefix('-') {
        (true, r)
    } else {
        (false, s)
    };
    let Some(body) = rest.strip_prefix('P') else {
        return s.to_string();
    };
    let (date_part, time_part) = match body.split_once('T') {
        Some((d, t)) => (d, t),
        None => (body, ""),
    };

    let mut days: u64 = 0;
    let mut num_buf = String::new();
    for ch in date_part.chars() {
        if ch.is_ascii_digit() {
            num_buf.push(ch);
        } else {
            if ch == 'D'
                && let Ok(v) = num_buf.parse::<u64>()
            {
                days = v;
            }
            num_buf.clear();
        }
    }

    let mut hours: u64 = 0;
    let mut mins: u64 = 0;
    let mut secs: f64 = 0.0;
    let mut has_time = false;
    num_buf.clear();
    for ch in time_part.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            num_buf.push(ch);
        } else {
            match ch {
                'H' => {
                    if let Ok(v) = num_buf.parse::<u64>() {
                        hours = v;
                        has_time = true;
                    }
                }
                'M' => {
                    if let Ok(v) = num_buf.parse::<u64>() {
                        mins = v;
                        has_time = true;
                    }
                }
                'S' => {
                    if let Ok(v) = num_buf.parse::<f64>() {
                        secs = v;
                        has_time = true;
                    }
                }
                _ => {}
            }
            num_buf.clear();
        }
    }

    if !has_time && days == 0 {
        return s.to_string();
    }
    let total_hours = days.saturating_mul(24).saturating_add(hours);
    let sec_int = secs.trunc() as u64;
    let frac = (secs - secs.trunc()).abs();
    let sign = if neg { "-" } else { "" };
    if frac > 1e-4 {
        let frac_str = format!("{frac:.2}");
        let frac_digits = frac_str.strip_prefix("0.").unwrap_or("00");
        format!("{sign}{total_hours:02}:{mins:02}:{sec_int:02}.{frac_digits}")
    } else {
        format!("{sign}{total_hours:02}:{mins:02}:{sec_int:02}")
    }
}

/// 清洗旧版 `.xls` BIFF8 与 `.ods` OpenFormula 公式语法，转换为标准 Excel 公式表达式。
fn normalize_legacy_formula(raw: &str, fmt: DocumentFormat) -> String {
    let trimmed = raw.trim();
    if fmt == DocumentFormat::Ods || trimmed.starts_with("of:=") || trimmed.starts_with("oooc:=") {
        return translate_ods_openformula(trimmed);
    }
    let body = trimmed.strip_prefix('=').unwrap_or(trimmed);
    clean_biff8_xlfn_wrappers(body)
}

#[cfg(test)]
pub(crate) fn clean_biff8_xlfn_wrappers_for_test(expr: &str) -> String {
    clean_biff8_xlfn_wrappers(expr)
}

#[cfg(test)]
pub(crate) fn translate_ods_openformula_for_test(raw: &str) -> String {
    translate_ods_openformula(raw)
}

/// 清洗 calamine BIFF8 反编译产生的 `User(_xlfn.COUNTIFS, arg1, ...)` 包装函数为标准 `COUNTIFS(arg1, ...)`。
fn clean_biff8_xlfn_wrappers(expr: &str) -> String {
    let mut out = expr.to_string();
    loop {
        let Some(pos) = out.find("User(_xlfn.") else {
            break;
        };
        let after_prefix = &out[pos + "User(_xlfn.".len()..];
        // 提取函数名直至 `,` 或 `)`
        let fn_end = after_prefix
            .find([',', ')'])
            .unwrap_or(after_prefix.len());
        let fn_name = after_prefix[..fn_end].trim();
        let rest_start = pos + "User(_xlfn.".len() + fn_end;
        let rest = &out[rest_start..];
        let rebuilt = if let Some(after_comma) = rest.strip_prefix(',') {
            format!("{}{}({}", &out[..pos], fn_name, after_comma.trim_start())
        } else {
            format!("{}{}({}", &out[..pos], fn_name, rest)
        };
        out = rebuilt;
    }
    // 兼容独立 `_xlfn.` 前缀（如 `_xlfn.IFERROR(...)` -> `IFERROR(...)`）
    out.replace("_xlfn.", "")
}

/// 将 ODS OpenFormula（`of:=CONCATENATE("a";"b")`、`of:=[.A1]>[.A2]`、`['Sheet 1'.A1:.B2]`）转换为标准 Excel 公式。
fn translate_ods_openformula(raw: &str) -> String {
    let s = raw
        .strip_prefix("of:=")
        .or_else(|| raw.strip_prefix("oooc:="))
        .or_else(|| raw.strip_prefix('='))
        .unwrap_or(raw)
        .trim();

    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    let mut in_quotes = false;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            in_quotes = !in_quotes;
            out.push('"');
            i += 1;
            continue;
        }
        if !in_quotes && b == b';' {
            out.push(',');
            i += 1;
            continue;
        }
        if !in_quotes && b == b'[' {
            if let Some(rel_end) = s[i + 1..].find(']') {
                let inner = &s[i + 1..i + 1 + rel_end];
                out.push_str(&convert_ods_ref(inner));
                i += rel_end + 2;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// 将单个 ODS 单元格或区域引用（如 `.A1`、`$Sheet1.A1:.B3`、`'$Sheet 1'.$A$1`）转为 Excel 引用。
fn convert_ods_ref(inner: &str) -> String {
    if let Some((lhs, rhs)) = inner.split_once(':') {
        format!("{}:{}", convert_ods_single_ref(lhs), convert_ods_single_ref(rhs))
    } else {
        convert_ods_single_ref(inner)
    }
}

fn convert_ods_single_ref(part: &str) -> String {
    let trimmed = part.trim();
    if let Some(rest) = trimmed.strip_prefix('.') {
        return rest.to_string();
    }
    if let Some((sheet_raw, cell)) = trimmed.rsplit_once('.') {
        let sheet = sheet_raw.trim_start_matches('$');
        if sheet.is_empty() {
            cell.to_string()
        } else {
            format!("{sheet}!{cell}")
        }
    } else {
        trimmed.to_string()
    }
}

/// 基于 `ironcalc` 的电子表格编解码适配器，负责 `.xlsx` 完整导入导出及旧格式桥接导入。
#[derive(Debug, Clone)]
pub struct IronCalcCodec {
    /// 区域设置（默认 `"en"`，兼容标准 Excel 语法）。
    pub locale: &'static str,
    /// 时区标识（默认 `"UTC"`）。
    pub timezone: &'static str,
    /// 公式语言（默认 `"en"`）。
    pub language: &'static str,
}

impl Default for IronCalcCodec {
    fn default() -> Self {
        Self {
            locale: "en",
            timezone: "UTC",
            language: "en",
        }
    }
}

impl IronCalcCodec {
    /// 创建默认配置（`en` / `UTC` / `en`）的 IronCalc 编解码器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 校验已加载 `.xlsx` 模型有效性、补算缺失 `<v>` 缓存的公式并刷新条件格式缓存。
    fn finalize_loaded_xlsx_model(mut model: Model<'static>) -> PlumeResult<Model<'static>> {
        if model.workbook.worksheets.is_empty() {
            return Err(PlumeError::Ooxml(
                "工作簿不包含任何有效工作表（文件可能已损坏）".to_string(),
            ));
        }

        // 检测因 `.xlsx` 缺少 `<v>` 缓存节点而被 IronCalc 标记为 `#ERROR!` 的公式（如 `03_small_book1.xlsx`），
        // 仅在发现此类缺失缓存公式时触发重算，以免冲掉含 `EVALUATE` 等外部缓存值的工作簿；
        // 若该工作表不含任何公式（如纯数据大表），直接跳过千万级单元格扫描以节省数百毫秒打开耗时
        let mut needs_eval = false;
        let mut has_cf = false;
        for (s_idx, ws) in model.workbook.worksheets.iter().enumerate() {
            if !ws.conditional_formatting.is_empty() {
                has_cf = true;
            }
            let has_formulas_in_sheet = model
                .parsed_formulas
                .get(s_idx)
                .is_some_and(|f| !f.is_empty());
            if !needs_eval && has_formulas_in_sheet {
                for (r, c, cell) in ws.sheet_data.cells() {
                    if cell.has_formula()
                        && matches!(cell.get_type(), IcCellType::ErrorValue)
                        && model
                            .get_formatted_cell_value(s_idx as u32, r, c)
                            .ok()
                            .as_deref()
                            == Some("#ERROR!")
                    {
                        needs_eval = true;
                        break;
                    }
                }
            }
        }

        if needs_eval {
            model.evaluate();
        }
        if has_cf {
            model.evaluate_conditional_formatting();
        }
        Ok(model)
    }

    /// 将 `calamine` 导入的旧版工作簿快照加载到 IronCalc 计算模型中。
    fn build_model_from_snapshot(&self, snap: ImportedWorkbook) -> PlumeResult<Model<'static>> {
        let mut model = Model::new_empty("Imported", self.locale, self.timezone, self.language)
            .map_err(PlumeError::Ooxml)?;

        for (idx, sheet) in snap.sheets.iter().enumerate() {
            let sheet_idx = if idx == 0 {
                let _ = model.rename_sheet_by_index(0, &sheet.name);
                0u32
            } else {
                let (_, new_idx) = model.new_sheet();
                let _ = model.rename_sheet_by_index(new_idx, &sheet.name);
                new_idx
            };

            // 暂存本工作表公式单元格与缓存值，待全部工作表与定义名称就绪后再写入公式，避免跨表引用报错
            for cell in &sheet.cells {
                if cell.formula.is_some() {
                    continue;
                }
                let row_1 = (cell.row + 1) as i32;
                let col_1 = (cell.col + 1) as i32;
                write_legacy_literal_cell(&mut model, sheet_idx, row_1, col_1, &cell.value);
            }
        }

        // 先导入工作簿级定义名称（如 `ExpenseTypesList`），确保依赖定义名称的公式可正常解析
        for (name, formula) in &snap.defined_names {
            let cleaned_formula = clean_biff8_xlfn_wrappers(formula.trim().trim_start_matches('='));
            if name.trim().is_empty() || cleaned_formula.is_empty() {
                continue;
            }
            let _ = model.new_defined_name(DefinedNameEntry {
                name: name.clone(),
                scope: None,
                formula: cleaned_formula,
                hidden: false,
                comment: String::new(),
            });
        }

        // 写入公式单元格，并记录原始缓存值以兜底旧版 BIFF8 隐式交集/不支持语法
        let mut formula_fallbacks: Vec<(u32, i32, i32, ImportedCellValue)> = Vec::new();
        for (idx, sheet) in snap.sheets.iter().enumerate() {
            let sheet_idx = idx as u32;
            for cell in &sheet.cells {
                let Some(ref f) = cell.formula else {
                    continue;
                };
                let row_1 = (cell.row + 1) as i32;
                let col_1 = (cell.col + 1) as i32;
                let expr = if f.starts_with('=') {
                    f.clone()
                } else {
                    format!("={f}")
                };
                let _ = model.set_user_input(sheet_idx, row_1, col_1, expr);
                if cell.value != ImportedCellValue::Empty
                    && !matches!(cell.value, ImportedCellValue::Error(_))
                {
                    formula_fallbacks.push((sheet_idx, row_1, col_1, cell.value.clone()));
                }
            }

            // 恢复旧版工作表合并单元格区域
            for m in &sheet.merges {
                let area = IcArea {
                    sheet: sheet_idx,
                    row: (m.start_row + 1) as i32,
                    column: (m.start_col + 1) as i32,
                    width: (m.end_col - m.start_col + 1) as i32,
                    height: (m.end_row - m.start_row + 1) as i32,
                };
                let _ = model.merge_cells(&area);
            }
        }

        model.evaluate();

        // 若旧版 `.xls` 存在动态数组 `#SPILL!`（旧版隐式交集 CSE 公式如 `=A1:A3*2`）或不支持的扩展宏函数，
        // 且原文件携带有效非错误缓存值，则回填缓存值确保显示与 WPS/Excel 一致
        let mut patched = false;
        for (sheet_idx, row_1, col_1, cached) in formula_fallbacks {
            if let Ok(val) = model.get_formatted_cell_value(sheet_idx, row_1, col_1)
                && matches!(val.as_str(), "#SPILL!" | "#ERROR!" | "#NAME?" | "#VALUE!")
            {
                write_legacy_literal_cell(&mut model, sheet_idx, row_1, col_1, &cached);
                patched = true;
            }
        }
        if patched {
            model.evaluate();
        }
        Ok(model)
    }
}

/// 以精确类型将旧版字面量值写入 IronCalc，防止 `-`/`+`/`=` 开头的纯文本被误当公式解析，并为日期序列号附带日期格式。
fn write_legacy_literal_cell(
    model: &mut Model<'static>,
    sheet_idx: u32,
    row_1: i32,
    col_1: i32,
    value: &ImportedCellValue,
) {
    match value {
        ImportedCellValue::Empty => {}
        ImportedCellValue::Number(n) => {
            let _ = model.update_cell_with_number(sheet_idx, row_1, col_1, *n);
        }
        ImportedCellValue::DateTime(serial) => {
            let _ = model.update_cell_with_number(sheet_idx, row_1, col_1, *serial);
            if let Ok(mut style) = model.get_style_for_cell(sheet_idx, row_1, col_1) {
                let has_time = (serial.fract()).abs() > 1e-6;
                style.num_fmt = if has_time {
                    "yyyy-mm-dd hh:mm:ss".to_string()
                } else {
                    "yyyy-mm-dd".to_string()
                };
                let _ = model.set_cell_style(sheet_idx, row_1, col_1, &style);
            }
        }
        ImportedCellValue::Text(t) => {
            let _ = model.update_cell_with_text(sheet_idx, row_1, col_1, t);
        }
        ImportedCellValue::Bool(b) => {
            let _ = model.update_cell_with_bool(sheet_idx, row_1, col_1, *b);
        }
        ImportedCellValue::Error(e) => {
            let _ = model.set_user_input(sheet_idx, row_1, col_1, e.clone());
        }
    }
}

impl SpreadsheetCodec for IronCalcCodec {
    type Model = Model<'static>;

    fn open_file(&self, path: &Path) -> PlumeResult<Self::Model> {
        let fmt = DocumentFormat::from_path(path).unwrap_or(DocumentFormat::Xlsx);
        match fmt {
            DocumentFormat::Xlsx => {
                let path_str = path.to_string_lossy();
                let model = ironcalc::import::load_from_xlsx(
                    &path_str,
                    self.locale,
                    self.timezone,
                    self.language,
                )
                .map_err(|e| PlumeError::Ooxml(format!("IronCalc 读取 XLSX 失败: {e:?}")))?;
                Self::finalize_loaded_xlsx_model(model)
            }
            DocumentFormat::Xls => {
                let snapshot = CalamineImporter.import_file(path)?;
                let mut model = self.build_model_from_snapshot(snapshot)?;
                if let Some(biff) = parse_biff8_styles_from_path(path) {
                    apply_biff8_styles_to_model(&mut model, &biff);
                }
                Ok(model)
            }
            DocumentFormat::Ods | DocumentFormat::Xlsb => {
                let snapshot = CalamineImporter.import_file(path)?;
                self.build_model_from_snapshot(snapshot)
            }
            DocumentFormat::Docx => Err(PlumeError::Ooxml(
                "不能使用电子表格编解码器打开 .docx 文件".to_string(),
            )),
        }
    }

    fn open_bytes(&self, bytes: &[u8], name: &str) -> PlumeResult<Self::Model> {
        let model = ironcalc::import::load_from_xlsx_bytes(
            bytes,
            name,
            self.locale,
            self.timezone,
            self.language,
        )
        .map_err(|e| PlumeError::Ooxml(format!("IronCalc 解析 XLSX 字节流失败: {e:?}")))?;
        Self::finalize_loaded_xlsx_model(model)
    }

    fn save_file(&self, model: &Self::Model, path: &Path) -> PlumeResult<()> {
        // 使用 save_xlsx_to_writer 覆盖写入，避免 save_to_xlsx 对已存在文件报错
        let file = File::create(path)?;
        let writer = BufWriter::new(file);
        ironcalc::export::save_xlsx_to_writer(model, writer)
            .map_err(|e| PlumeError::Ooxml(format!("IronCalc 导出 XLSX 失败: {e:?}")))?;
        Ok(())
    }

    fn save_bytes(&self, model: &Self::Model) -> PlumeResult<Vec<u8>> {
        let cursor = Cursor::new(Vec::new());
        let cursor = ironcalc::export::save_xlsx_to_writer(model, cursor)
            .map_err(|e| PlumeError::Ooxml(format!("IronCalc 序列化 XLSX 失败: {e:?}")))?;
        Ok(cursor.into_inner())
    }
}

/// 将 BIFF8 样式池、列宽、行高及单元格样式批量应用到已导入的 IronCalc 模型中。
fn apply_biff8_styles_to_model(model: &mut Model<'static>, biff: &Biff8WorkbookStyles) {
    // 1. 将每个去重后的 BIFF8 XF 预先转换为 IronCalc Style（O(XF 数)，典型 < 200 条）
    let ic_styles: Vec<IcStyle> = biff.xfs.iter().map(cell_style_to_ic_style).collect();
    let mut name_to_idx: FxHashMap<String, u32> = FxHashMap::default();
    for (i, ws) in model.workbook.worksheets.iter().enumerate() {
        name_to_idx.insert(ws.name.clone(), i as u32);
    }

    for (fallback_idx, sheet) in biff.sheets.iter().enumerate() {
        let sheet_idx = name_to_idx
            .get(&sheet.name)
            .copied()
            .unwrap_or(fallback_idx as u32);
        if (sheet_idx as usize) >= model.workbook.worksheets.len() {
            continue;
        }

        // 列宽（IronCalc `set_column_width` 接收像素值，系数 9.0 与 OOXML 一致）
        for cw in &sheet.col_widths {
            let width_px = (cw.width_chars * 9.0).clamp(18.0, 960.0);
            for col in cw.min_col..=cw.max_col.min(cw.min_col.saturating_add(255)) {
                let c1 = (col + 1) as i32;
                if cw.hidden {
                    let _ = model.set_column_hidden(sheet_idx, c1, true);
                } else if (cw.width_chars - 8.43).abs() > 0.3 {
                    let _ = model.set_column_width(sheet_idx, c1, width_px);
                }
            }
        }

        // 行高（IronCalc `set_row_height` 接收像素值，系数 1.5625 与 OOXML 一致）
        for rh in &sheet.row_heights {
            let r1 = (rh.row + 1) as i32;
            if rh.hidden {
                let _ = model.set_row_hidden(sheet_idx, r1, true);
            } else {
                let h_px = (rh.height_pt * 1.5625).clamp(16.0, 560.0);
                let _ = model.set_row_height(sheet_idx, r1, h_px);
            }
        }

        // 单元格样式（仅处理含可见视觉或数字格式的非默认 XF）
        for &(row, col, xf_idx) in &sheet.cell_xfs {
            let Some(ic_st) = ic_styles.get(xf_idx as usize) else {
                continue;
            };
            let r1 = (row + 1) as i32;
            let c1 = (col + 1) as i32;

            // 若 calamine 已将该格识别为日期序列号，且 BIFF8 XF 未带自定义数字格式，则保留日期格式
            let has_explicit_fmt = biff
                .xfs
                .get(xf_idx as usize)
                .is_some_and(|st| st.number_format.is_some());
            if !has_explicit_fmt
                && let Ok(existing) = model.get_style_for_cell(sheet_idx, r1, c1)
                && !existing.num_fmt.is_empty()
                && !existing.num_fmt.eq_ignore_ascii_case("general")
            {
                let mut merged = ic_st.clone();
                merged.num_fmt = existing.num_fmt;
                let _ = model.set_cell_style(sheet_idx, r1, c1, &merged);
            } else {
                let _ = model.set_cell_style(sheet_idx, r1, c1, ic_st);
            }
        }
    }
}

fn biff_edge_to_ic(edge: BorderEdge) -> Option<IcBorderItem> {
    let style = match edge.style {
        BorderLineStyle::None => return None,
        BorderLineStyle::Thin => IcBorderStyle::Thin,
        BorderLineStyle::Medium => IcBorderStyle::Medium,
        BorderLineStyle::Thick => IcBorderStyle::Thick,
        BorderLineStyle::Dashed => IcBorderStyle::MediumDashed,
        BorderLineStyle::Dotted => IcBorderStyle::Dotted,
        BorderLineStyle::Double => IcBorderStyle::Double,
    };
    let color = match edge.color {
        Some(c) => IcColor::Rgb(c.to_hex_rgb()),
        None => IcColor::None,
    };
    Some(IcBorderItem { style, color })
}

fn cell_style_to_ic_style(style: &CellStyle) -> IcStyle {
    let mut ic = IcStyle::default();
    ic.font.name = style.font_family.clone();
    ic.font.sz = (style.font_size_tenth_pt / 10).max(6) as i32;
    ic.font.b = style.bold;
    ic.font.i = style.italic;
    ic.font.u = style.underline;
    ic.font.strike = style.strikethrough;
    ic.font.color = match style.text_color {
        Some(c) => IcColor::Rgb(c.to_hex_rgb()),
        None => IcColor::None,
    };
    ic.fill.color = match style.fill_color {
        Some(c) => IcColor::Rgb(c.to_hex_rgb()),
        None => IcColor::None,
    };
    ic.border = IcBorder {
        diagonal_up: false,
        diagonal_down: false,
        diagonal: None,
        top: biff_edge_to_ic(style.borders.top),
        right: biff_edge_to_ic(style.borders.right),
        bottom: biff_edge_to_ic(style.borders.bottom),
        left: biff_edge_to_ic(style.borders.left),
    };
    ic.alignment = Some(IcAlignment {
        horizontal: match style.h_align {
            HorizontalAlign::General => IcHAlign::General,
            HorizontalAlign::Left => IcHAlign::Left,
            HorizontalAlign::Center => IcHAlign::Center,
            HorizontalAlign::Right => IcHAlign::Right,
            HorizontalAlign::Justify => IcHAlign::Justify,
        },
        vertical: match style.v_align {
            VerticalAlign::Top => IcVAlign::Top,
            VerticalAlign::Middle => IcVAlign::Center,
            VerticalAlign::Bottom => IcVAlign::Bottom,
        },
        wrap_text: style.wrap_text,
    });
    ic.num_fmt = style
        .number_format
        .clone()
        .unwrap_or_else(|| "general".to_string());
    ic
}
