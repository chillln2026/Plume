//! 内部文件格式抽象与编解码 Trait 定义，隔离所有第三方文件格式库类型。

use std::path::Path;

use plume_core::PlumeResult;

/// 支持的办公文档文件格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DocumentFormat {
    /// 现代 Excel 工作簿（`.xlsx`）。
    Xlsx,
    /// 旧版二进制 Excel 工作簿（`.xls`，只读导入）。
    Xls,
    /// OpenDocument 电子表格（`.ods`，只读导入）。
    Ods,
    /// 二进制 Excel 工作簿（`.xlsb`，只读导入）。
    Xlsb,
    /// 现代 Word 文档（`.docx`）。
    Docx,
}

impl DocumentFormat {
    /// 根据文件路径扩展名识别文档格式。
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "xlsx" | "xlsm" => Some(Self::Xlsx),
            "xls" => Some(Self::Xls),
            "ods" => Some(Self::Ods),
            "xlsb" => Some(Self::Xlsb),
            "docx" => Some(Self::Docx),
            _ => None,
        }
    }

    /// 是否属于电子表格类格式。
    pub fn is_spreadsheet(self) -> bool {
        matches!(self, Self::Xlsx | Self::Xls | Self::Ods | Self::Xlsb)
    }

    /// 是否属于文字文档类格式。
    pub fn is_word(self) -> bool {
        matches!(self, Self::Docx)
    }
}

/// 引擎无关的导入单元格值（主要用于旧版 `.xls`/`.ods` 只读导入）。
#[derive(Debug, Clone, PartialEq)]
pub enum ImportedCellValue {
    /// 空值。
    Empty,
    /// 数值。
    Number(f64),
    /// Excel 序列日期时间数值（导入后自动附加日期显示格式）。
    DateTime(f64),
    /// 文本。
    Text(String),
    /// 布尔值。
    Bool(bool),
    /// 错误码文本。
    Error(String),
}

/// 引擎无关的导入合并单元格区域（0 起始闭区间）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportedMergeRegion {
    pub start_row: u32,
    pub start_col: u32,
    pub end_row: u32,
    pub end_col: u32,
}

/// 引擎无关的导入单元格记录。
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedCell {
    /// 从 0 开始的行号。
    pub row: u32,
    /// 从 0 开始的列号。
    pub col: u32,
    /// 单元格值。
    pub value: ImportedCellValue,
    /// 可选公式文本（不含前导 `=`）。
    pub formula: Option<String>,
}

/// 引擎无关的导入工作表快照。
#[derive(Debug, Clone)]
pub struct ImportedSheet {
    /// 工作表名称。
    pub name: String,
    /// 非空单元格稀疏集合。
    pub cells: Vec<ImportedCell>,
    /// 合并单元格区域列表。
    pub merges: Vec<ImportedMergeRegion>,
}

/// 引擎无关的导入工作簿快照。
#[derive(Debug, Clone)]
pub struct ImportedWorkbook {
    /// 工作簿名称。
    pub name: String,
    /// 工作表列表。
    pub sheets: Vec<ImportedSheet>,
    /// 工作簿级定义名称 `(名称, 引用公式)`。
    pub defined_names: Vec<(String, String)>,
}

/// 旧版电子表格（`.xls` / `.ods` / `.xlsb`）只读导入接口。
pub trait LegacySpreadsheetImporter {
    /// 从本地文件读取并转换为与第三方库解耦的工作簿快照。
    fn import_file(&self, path: &Path) -> PlumeResult<ImportedWorkbook>;
}

/// 电子表格完整读写编解码接口。
pub trait SpreadsheetCodec {
    /// 底层表格模型类型（由领域层持有，不向 UI 层暴露）。
    type Model;

    /// 从本地路径打开电子表格文件。
    fn open_file(&self, path: &Path) -> PlumeResult<Self::Model>;

    /// 从内存字节流打开电子表格。
    fn open_bytes(&self, bytes: &[u8], name: &str) -> PlumeResult<Self::Model>;

    /// 将电子表格保存到本地路径（支持覆盖写入）。
    fn save_file(&self, model: &Self::Model, path: &Path) -> PlumeResult<()>;

    /// 将电子表格序列化为 `.xlsx` 内存字节。
    fn save_bytes(&self, model: &Self::Model) -> PlumeResult<Vec<u8>>;
}

/// Word 文档完整读写编解码接口。
pub trait WordCodec {
    /// 底层文档模型类型（由领域层持有，不向 UI 层暴露）。
    type Document;

    /// 从本地路径打开 `.docx` 文档。
    fn open_file(&self, path: &Path) -> PlumeResult<Self::Document>;

    /// 从内存字节流打开 `.docx` 文档。
    fn open_bytes(&self, bytes: &[u8]) -> PlumeResult<Self::Document>;

    /// 将文档无损保存至本地 `.docx` 路径。
    fn save_file(&self, doc: &mut Self::Document, path: &Path) -> PlumeResult<()>;

    /// 将文档无损序列化为 `.docx` 内存字节。
    fn save_bytes(&self, doc: &mut Self::Document) -> PlumeResult<Vec<u8>>;
}
