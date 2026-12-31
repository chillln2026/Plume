//! 条件格式规则引擎（数据条、三色阶热力图与数值/文本高亮规则）。

use plume_core::ColorRgb;
use serde::{Deserialize, Serialize};

use crate::types::CellRange;

/// 电子表格条件格式规则定义。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ConditionalFormatRule {
    /// 比例数据条（根据区域内数值范围按比例绘制横向色条）。
    DataBar {
        /// 应用区域。
        range: CellRange,
        /// 数据条主题色。
        color: ColorRgb,
    },
    /// 三色阶热力图（最小值 -> 中间值 -> 最大值线性插值背景色）。
    ColorScale {
        /// 应用区域。
        range: CellRange,
        /// 最小值端颜色。
        min_color: ColorRgb,
        /// 中间值颜色。
        mid_color: ColorRgb,
        /// 最大值端颜色。
        max_color: ColorRgb,
    },
    /// 大于阈值高亮规则。
    HighlightGreaterThan {
        /// 应用区域。
        range: CellRange,
        /// 判定阈值。
        threshold: f64,
        /// 命中后的填充色。
        fill: ColorRgb,
        /// 命中后的文字色。
        text: ColorRgb,
    },
    /// 小于阈值高亮规则。
    HighlightLessThan {
        /// 应用区域。
        range: CellRange,
        /// 判定阈值。
        threshold: f64,
        /// 命中后的填充色。
        fill: ColorRgb,
        /// 命中后的文字色。
        text: ColorRgb,
    },
    /// 包含指定文本关键字高亮规则。
    HighlightTextContains {
        /// 应用区域。
        range: CellRange,
        /// 匹配关键字（忽略大小写）。
        keyword: String,
        /// 命中后的填充色。
        fill: ColorRgb,
        /// 命中后的文字色。
        text: ColorRgb,
    },
}

impl ConditionalFormatRule {
    /// 返回规则覆盖的目标区域。
    pub fn range(&self) -> CellRange {
        match self {
            Self::DataBar { range, .. }
            | Self::ColorScale { range, .. }
            | Self::HighlightGreaterThan { range, .. }
            | Self::HighlightLessThan { range, .. }
            | Self::HighlightTextContains { range, .. } => *range,
        }
    }
}

/// 单个单元格经条件格式求值后的渲染修饰结果。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CellCfDecoration {
    /// 数据条比例 `0.0..=1.0` 与颜色。
    pub data_bar: Option<(f32, ColorRgb)>,
    /// 条件格式覆盖的填充背景色（如色阶或高亮规则）。
    pub fill_color: Option<ColorRgb>,
    /// 条件格式覆盖的前景文字色。
    pub text_color: Option<ColorRgb>,
}

/// 在两个 RGB 颜色之间按比例 `t ∈ [0.0, 1.0]` 进行线性插值。
#[inline]
pub fn lerp_color(a: ColorRgb, b: ColorRgb, t: f32) -> ColorRgb {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| -> u8 { ((x as f32) + ((y as f32) - (x as f32)) * t).round() as u8 };
    ColorRgb::rgb(lerp(a.r, b.r), lerp(a.g, b.g), lerp(a.b, b.b))
}

/// 计算三色阶热力图在归一化位置 `ratio ∈ [0.0, 1.0]` 处的背景色。
#[inline]
pub fn eval_three_color_scale(
    min_c: ColorRgb,
    mid_c: ColorRgb,
    max_c: ColorRgb,
    ratio: f32,
) -> ColorRgb {
    let r = ratio.clamp(0.0, 1.0);
    if r <= 0.5 {
        lerp_color(min_c, mid_c, r * 2.0)
    } else {
        lerp_color(mid_c, max_c, (r - 0.5) * 2.0)
    }
}
