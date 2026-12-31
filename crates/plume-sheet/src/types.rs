//! 电子表格核心坐标、选区、渲染视图与统计数据结构（不暴露任何第三方计算库类型）。

use plume_core::{ColorRgb, HorizontalAlign, VerticalAlign};
use plume_io::{format_cell_ref, format_range_ref};
use serde::{Deserialize, Serialize};

/// Excel 标准最大行数（1,048,576 行）。
pub const MAX_ROWS: u32 = 1_048_576;

/// Excel 标准最大列数（16,384 列，即 XFD）。
pub const MAX_COLS: u32 = 16_384;

/// 默认列宽（逻辑像素）。
pub const DEFAULT_COL_WIDTH_PX: f32 = 92.0;

/// 默认行高（逻辑像素）。
pub const DEFAULT_ROW_HEIGHT_PX: f32 = 24.0;

/// 从 0 开始的单元格坐标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct CellCoord {
    /// 行索引（从 0 开始，对应界面第 `row + 1` 行）。
    pub row: u32,
    /// 列索引（从 0 开始，对应界面 `A` 列起）。
    pub col: u32,
}

impl CellCoord {
    /// 创建并钳制到有效电子表格边界内的单元格坐标。
    pub fn new(row: u32, col: u32) -> Self {
        Self {
            row: row.min(MAX_ROWS - 1),
            col: col.min(MAX_COLS - 1),
        }
    }

    /// 格式化为 Excel A1 引用字符串（如 `"A1"`）。
    pub fn to_a1(self) -> String {
        format_cell_ref(self.row, self.col)
    }
}

/// 电子表格闭区间选区范围（允许反向拖选，调用 `normalized` 后得到左上至右下坐标）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct CellRange {
    /// 锚点起始单元格。
    pub start: CellCoord,
    /// 拖选终止单元格。
    pub end: CellCoord,
}

impl CellRange {
    /// 构造单格选区。
    pub fn single(coord: CellCoord) -> Self {
        Self {
            start: coord,
            end: coord,
        }
    }

    /// 构造矩形选区。
    pub fn new(start: CellCoord, end: CellCoord) -> Self {
        Self { start, end }
    }

    /// 规范化为 `(左上角, 右下角)` 闭区间。
    pub fn normalized(self) -> (CellCoord, CellCoord) {
        (
            CellCoord {
                row: self.start.row.min(self.end.row),
                col: self.start.col.min(self.end.col),
            },
            CellCoord {
                row: self.start.row.max(self.end.row),
                col: self.start.col.max(self.end.col),
            },
        )
    }

    /// 判断坐标是否落在选区范围内。
    pub fn contains(self, row: u32, col: u32) -> bool {
        let (tl, br) = self.normalized();
        row >= tl.row && row <= br.row && col >= tl.col && col <= br.col
    }

    /// 返回是否为单格选区。
    pub fn is_single(self) -> bool {
        self.start == self.end
    }

    /// 返回选区覆盖的总行数。
    pub fn row_count(self) -> u32 {
        let (tl, br) = self.normalized();
        br.row - tl.row + 1
    }

    /// 返回选区覆盖的总列数。
    pub fn col_count(self) -> u32 {
        let (tl, br) = self.normalized();
        br.col - tl.col + 1
    }

    /// 格式化为 Excel A1 选区引用（如 `"A1:C5"` 或 `"A1"`）。
    pub fn to_a1(self) -> String {
        let (tl, br) = self.normalized();
        format_range_ref(tl.row, tl.col, br.row, br.col)
    }
}

/// 面向 GPU 画布渲染的轻量单元格视图快照。
#[derive(Debug, Clone)]
pub struct CellRenderData {
    /// 经过数字格式与公式求值后的最终显示文本。
    pub text: String,
    /// 当前值是否为数值（用于在 `General` 对齐模式下自动右对齐）。
    pub is_numeric: bool,
    /// 当前单元格是否处于错误状态（如 `#DIV/0!`）。
    pub is_error: bool,
    /// 当前单元格是否包含公式。
    pub has_formula: bool,
    /// 字体族名称（默认宋体 `SimSun`）。
    pub font_family: String,
    /// 字号（磅值 pt）。
    pub font_size_pt: f32,
    /// 是否加粗。
    pub bold: bool,
    /// 是否斜体。
    pub italic: bool,
    /// 是否带下划线。
    pub underline: bool,
    /// 是否带删除线。
    pub strikethrough: bool,
    /// 文本前景色（为空则采用主题默认正文色）。
    pub text_color: Option<ColorRgb>,
    /// 单元格填充背景色。
    pub fill_color: Option<ColorRgb>,
    /// 水平对齐方式。
    pub h_align: HorizontalAlign,
    /// 垂直对齐方式。
    pub v_align: VerticalAlign,
    /// 是否自动换行。
    pub wrap_text: bool,
}

impl Default for CellRenderData {
    fn default() -> Self {
        Self {
            text: String::new(),
            is_numeric: false,
            is_error: false,
            has_formula: false,
            font_family: "SimSun".to_string(),
            font_size_pt: 11.0,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            text_color: None,
            fill_color: None,
            h_align: HorizontalAlign::General,
            v_align: VerticalAlign::Middle,
            wrap_text: false,
        }
    }
}

/// 状态栏实时选区统计结果。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SelectionStats {
    /// 选区内非空单元格数量。
    pub count: usize,
    /// 选区内数值型单元格数量。
    pub numeric_count: usize,
    /// 选区内数值求和。
    pub sum: f64,
    /// 选区内数值平均值（无数值时为 `None`）。
    pub average: Option<f64>,
}

/// 工作表元信息摘要（供底部 Sheet 标签栏渲染）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetMetaInfo {
    /// 工作表索引（从 0 开始）。
    pub index: usize,
    /// 工作表名称。
    pub name: String,
    /// 冻结行数。
    pub frozen_rows: u32,
    /// 冻结列数。
    pub frozen_cols: u32,
}
