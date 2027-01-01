//! 电子表格核心坐标、选区、合并区域、筛选排序与渲染视图数据结构（不暴露任何第三方计算库类型）。

use plume_core::{Borders, ColorRgb, HorizontalAlign, VerticalAlign};
use plume_io::{format_cell_ref, format_range_ref};
use rustc_hash::FxHashMap;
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

/// 合并单元格区域（0 起始闭区间）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MergedRegion {
    pub start_row: u32,
    pub start_col: u32,
    pub end_row: u32,
    pub end_col: u32,
}

impl MergedRegion {
    /// 判断指定单元格是否处于该合并区域内部。
    #[inline]
    pub fn contains(self, row: u32, col: u32) -> bool {
        row >= self.start_row && row <= self.end_row && col >= self.start_col && col <= self.end_col
    }

    /// 判断指定单元格是否为该合并区域的左上主格。
    #[inline]
    pub fn is_anchor(self, row: u32, col: u32) -> bool {
        row == self.start_row && col == self.start_col
    }

    /// 转换为 [`CellRange`]。
    #[inline]
    pub fn to_range(self) -> CellRange {
        CellRange::new(
            CellCoord::new(self.start_row, self.start_col),
            CellCoord::new(self.end_row, self.end_col),
        )
    }
}

/// 工作表自动筛选状态。
#[derive(Debug, Clone, Default)]
pub struct AutoFilterState {
    /// 筛选表头所在行索引（0 起始）。
    pub header_row: u32,
    /// 筛选覆盖的起始列（含）。
    pub start_col: u32,
    /// 筛选覆盖的结束列（含）。
    pub end_col: u32,
    /// 筛选数据区末行索引（含）。
    pub end_row: u32,
    /// 各列激活的文本匹配条件（列索引 -> 关键字或精确值）。
    pub column_filters: FxHashMap<u32, String>,
}

/// 多列排序关键字。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortKey {
    /// 参与排序的列索引（0 起始）。
    pub col: u32,
    /// 是否升序（`true` 升序，`false` 降序）。
    pub ascending: bool,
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
    /// 单元格填充背景色（已综合条件格式色阶/高亮覆盖）。
    pub fill_color: Option<ColorRgb>,
    /// 条件格式数据条（比例 `0.0..=1.0`, 颜色）。
    pub data_bar: Option<(f32, ColorRgb)>,
    /// 水平对齐方式。
    pub h_align: HorizontalAlign,
    /// 垂直对齐方式。
    pub v_align: VerticalAlign,
    /// 是否自动换行。
    pub wrap_text: bool,
    /// 单元格四周边框样式与颜色。
    pub borders: Borders,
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
            data_bar: None,
            h_align: HorizontalAlign::General,
            v_align: VerticalAlign::Middle,
            wrap_text: false,
            borders: Borders::default(),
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

/// 电子表格页面打印方向（对应 WPS 页面布局 -> 纸张方向）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PageOrientation {
    /// 纵向打印。
    #[default]
    Portrait,
    /// 横向打印。
    Landscape,
}

/// 电子表格纸张规格（对应 WPS 页面布局 -> 纸张大小）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PaperSizeKind {
    #[default]
    A4,
    A3,
    Letter,
}

impl PaperSizeKind {
    /// 返回中文规格显示名。
    pub const fn label(self) -> &'static str {
        match self {
            Self::A4 => "A4",
            Self::A3 => "A3",
            Self::Letter => "信纸",
        }
    }
}

/// 电子表格页边距预设（对应 WPS 页面布局 -> 页边距）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PageMarginPreset {
    #[default]
    Normal,
    Narrow,
    Wide,
}

impl PageMarginPreset {
    /// 返回中文预设名。
    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "常规",
            Self::Narrow => "窄边距",
            Self::Wide => "宽边距",
        }
    }
}

/// 工作表页面打印配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetPageSetup {
    pub orientation: PageOrientation,
    pub paper_size: PaperSizeKind,
    pub margins: PageMarginPreset,
    /// 打印缩放百分比（默认 100%，`0` 表示“适应一页宽”）。
    pub scale_percent: u16,
    /// 是否将首行设为每页重复打印的顶端标题行。
    pub repeat_header_row: bool,
}

impl Default for SheetPageSetup {
    fn default() -> Self {
        Self {
            orientation: PageOrientation::Portrait,
            paper_size: PaperSizeKind::A4,
            margins: PageMarginPreset::Normal,
            scale_percent: 100,
            repeat_header_row: false,
        }
    }
}

/// 表格工作簿视图模式（对应 WPS 视图 -> 普通 / 分页预览）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SheetViewMode {
    /// 普通网格视图。
    #[default]
    Normal,
    /// 分页预览（叠加蓝色打印分页虚线与页码水印）。
    PageBreakPreview,
}

/// 表格画布视觉护眼主题（对应 WPS 视图 -> 护眼模式 / 夜间模式）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SheetVisualTheme {
    /// 标准纯白表格纸面。
    #[default]
    Default,
    /// WPS 经典豆沙绿护眼底色。
    EyeCare,
    /// 低蓝光深色夜间模式。
    Night,
}

/// 经典套用表格样式预设（对应 WPS 开始 -> 表格样式 / 插入 -> 表格）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableStylePreset {
    /// 经典表格绿表头 + 淡绿斑马纹。
    ClassicGreen,
    /// 商务办公蓝表头 + 淡蓝斑马纹。
    BusinessBlue,
    /// 极简雅致灰表头 + 浅灰斑马纹。
    SlateGray,
}
