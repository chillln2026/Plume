//! 电子表格文件 I/O 适配器：基于 `ironcalc` 处理 `.xlsx` 读写，基于 `calamine` 兼容旧版 `.xls`/`.ods` 只读导入。

use std::fs::File;
use std::io::{BufWriter, Cursor};
use std::path::Path;

use calamine::{Data, Reader, open_workbook_auto};
use ironcalc::base::Model;
use plume_core::{PlumeError, PlumeResult};

use crate::traits::{
    DocumentFormat, ImportedCell, ImportedCellValue, ImportedSheet, ImportedWorkbook,
    LegacySpreadsheetImporter, SpreadsheetCodec,
};

/// 基于 `calamine` 的旧版电子表格（`.xls`/`.ods`/`.xlsb`）只读导入器。
#[derive(Debug, Default, Clone, Copy)]
pub struct CalamineImporter;

impl LegacySpreadsheetImporter for CalamineImporter {
    fn import_file(&self, path: &Path) -> PlumeResult<ImportedWorkbook> {
        let mut wb = open_workbook_auto(path)
            .map_err(|e| PlumeError::Ooxml(format!("calamine 打开表格失败: {e}")))?;
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Workbook")
            .to_string();

        let sheet_names = wb.sheet_names();
        let mut sheets = Vec::with_capacity(sheet_names.len());

        for sheet_name in sheet_names {
            let mut cells = Vec::new();
            let formulas = wb.worksheet_formula(&sheet_name).ok();

            if let Ok(range) = wb.worksheet_range(&sheet_name) {
                for (r, c, data) in range.used_cells() {
                    let row = r as u32;
                    let col = c as u32;
                    let formula = formulas
                        .as_ref()
                        .and_then(|f| f.get_value((row, col)))
                        .filter(|s| !s.is_empty())
                        .cloned();
                    let value = match data {
                        Data::Empty => ImportedCellValue::Empty,
                        Data::Int(i) => ImportedCellValue::Number(*i as f64),
                        Data::Float(f) => ImportedCellValue::Number(*f),
                        Data::String(s) => ImportedCellValue::Text(s.clone()),
                        Data::Bool(b) => ImportedCellValue::Bool(*b),
                        Data::DateTime(dt) => ImportedCellValue::Number(dt.as_f64()),
                        Data::DateTimeIso(s) | Data::DurationIso(s) => {
                            ImportedCellValue::Text(s.clone())
                        }
                        Data::Error(err) => ImportedCellValue::Error(format!("{err:?}")),
                    };
                    if value != ImportedCellValue::Empty || formula.is_some() {
                        cells.push(ImportedCell {
                            row,
                            col,
                            value,
                            formula,
                        });
                    }
                }
            }

            sheets.push(ImportedSheet {
                name: sheet_name,
                cells,
            });
        }

        if sheets.is_empty() {
            sheets.push(ImportedSheet {
                name: "Sheet1".to_string(),
                cells: Vec::new(),
            });
        }

        Ok(ImportedWorkbook { name, sheets })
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

            for cell in &sheet.cells {
                let row_1 = (cell.row + 1) as i32;
                let col_1 = (cell.col + 1) as i32;
                if let Some(ref f) = cell.formula {
                    let expr = if f.starts_with('=') {
                        f.clone()
                    } else {
                        format!("={f}")
                    };
                    let _ = model.set_user_input(sheet_idx, row_1, col_1, expr);
                } else {
                    match &cell.value {
                        ImportedCellValue::Empty => {}
                        ImportedCellValue::Number(n) => {
                            let _ = model.set_user_input(sheet_idx, row_1, col_1, n.to_string());
                        }
                        ImportedCellValue::Text(t) => {
                            let _ = model.set_user_input(sheet_idx, row_1, col_1, t.clone());
                        }
                        ImportedCellValue::Bool(b) => {
                            let _ = model.set_user_input(
                                sheet_idx,
                                row_1,
                                col_1,
                                if *b { "TRUE" } else { "FALSE" }.to_string(),
                            );
                        }
                        ImportedCellValue::Error(e) => {
                            let _ = model.set_user_input(sheet_idx, row_1, col_1, e.clone());
                        }
                    }
                }
            }
        }

        model.evaluate();
        Ok(model)
    }
}

impl SpreadsheetCodec for IronCalcCodec {
    type Model = Model<'static>;

    fn open_file(&self, path: &Path) -> PlumeResult<Self::Model> {
        let fmt = DocumentFormat::from_path(path).unwrap_or(DocumentFormat::Xlsx);
        match fmt {
            DocumentFormat::Xlsx => {
                let path_str = path.to_string_lossy();
                // IronCalc 导入已遵循工作簿 fullCalcOnLoad 标志并保留 Excel/WPS 缓存公式结果（含 EVALUATE 等扩展函数），不强制全量重算以免冲掉缓存值
                let model = ironcalc::import::load_from_xlsx(
                    &path_str,
                    self.locale,
                    self.timezone,
                    self.language,
                )
                .map_err(|e| PlumeError::Ooxml(format!("IronCalc 读取 XLSX 失败: {e:?}")))?;
                Ok(model)
            }
            DocumentFormat::Xls | DocumentFormat::Ods | DocumentFormat::Xlsb => {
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
        Ok(model)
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
