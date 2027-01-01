//! Excel 公式解析与交互辅助引擎：分类函数库、光标处参数提示解析、彩色引用区间提取、点选单元格引用判定、F4 绝对引用循环与智能格式化。

use std::ops::Range;

use plume_io::{col_to_name, parse_cell_ref, parse_range_ref};

use crate::types::{CellCoord, CellRange};

/// 与经典 WPS「公式」页签一一对应的函数分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FunctionCategory {
    /// 常用函数（汇总高频实用函数）。
    Common,
    /// 财务函数。
    Financial,
    /// 逻辑函数。
    Logical,
    /// 文本函数。
    Text,
    /// 日期和时间函数。
    DateTime,
    /// 查找与引用函数。
    LookupRef,
    /// 数学和三角函数。
    MathTrig,
    /// 统计函数（位于「其他函数 -> 统计」）。
    Statistical,
    /// 工程函数（位于「其他函数 -> 工程」）。
    Engineering,
    /// 信息函数（位于「其他函数 -> 信息」）。
    Information,
}

impl FunctionCategory {
    /// 返回中文分类名称。
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Common => "常用函数",
            Self::Financial => "财务",
            Self::Logical => "逻辑",
            Self::Text => "文本",
            Self::DateTime => "日期和时间",
            Self::LookupRef => "查找与引用",
            Self::MathTrig => "数学和三角",
            Self::Statistical => "统计",
            Self::Engineering => "工程",
            Self::Information => "信息",
        }
    }

    /// 返回「插入函数」向导中按顺序排列的全部函数分类。
    pub const fn all() -> &'static [Self] {
        &[
            Self::Common,
            Self::Financial,
            Self::Logical,
            Self::Text,
            Self::DateTime,
            Self::LookupRef,
            Self::MathTrig,
            Self::Statistical,
            Self::Engineering,
            Self::Information,
        ]
    }

    /// 返回「其他函数 ▾」二级级联菜单下的子分类。
    pub const fn more_subcategories() -> &'static [(Self, &'static str)] {
        &[
            (Self::Statistical, "统计(S)"),
            (Self::Engineering, "工程(E)"),
            (Self::Information, "信息(I)"),
        ]
    }
}

/// 公式编辑时画布与编辑栏同步彩色高亮的引用区域。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormulaRefHighlight {
    /// 引用覆盖的 0 起始矩形区域。
    pub range: CellRange,
    /// 调色板索引（循环映射到 6 种高对比度引用颜色）。
    pub color_index: usize,
    /// 公式中的原始引用片段（如 `"E3:E7"`、`"$E$8"`）。
    pub token: String,
    /// 该引用片段在原始公式字符串中的精确 UTF-8 字节范围。
    pub span: Range<usize>,
}

/// 公式函数目录条目（同时服务于自动补全、参数提示条、功能区分类菜单与插入函数向导）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormulaSuggestion {
    /// 标准英文函数名（如 `"SUM"`）。
    pub name: &'static str,
    /// 所属 WPS 函数分类。
    pub category: FunctionCategory,
    /// 逐项中文参数列表（供实时参数提示条加粗当前参数）。
    pub params: &'static [&'static str],
    /// 函数参数签名提示。
    pub signature: &'static str,
    /// 中文功能简介。
    pub description: &'static str,
}

/// 光标当前所处函数调用上下文（用于悬浮参数提示条精准加粗当前参数）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveFormulaCall {
    /// 当前最内层函数定义。
    pub func: FormulaSuggestion,
    /// 当前光标落在第几个参数（0-based；若光标位于函数名本身上则为 `None`，加粗函数名）。
    pub active_param_index: Option<usize>,
}

/// WPS「常用函数」默认推荐列表（按使用频次排列，包含 WPS 高频表达式求值函数 `EVALUATE`）。
pub const COMMON_FUNCTION_NAMES: &[&str] = &[
    "EVALUATE",
    "SUM",
    "AVERAGE",
    "IF",
    "COUNT",
    "MAX",
    "MIN",
    "SUMIF",
    "SUMIFS",
    "COUNTIF",
    "COUNTIFS",
    "VLOOKUP",
    "XLOOKUP",
    "IFERROR",
    "ROUND",
    "INDEX",
    "MATCH",
    "HYPERLINK",
];

/// 完整分类 Excel / IronCalc 函数目录（覆盖 WPS 全部 10 个分类）。
pub const FORMULA_CATALOG: &[FormulaSuggestion] = &[
    // ==================== 数学和三角 ====================
    FormulaSuggestion {
        name: "EVALUATE",
        category: FunctionCategory::MathTrig,
        params: &["公式文本"],
        signature: "EVALUATE(公式文本)",
        description: "对文本形式的数学算式或公式求值并返回结果（兼容 WPS EVALUATE）",
    },
    FormulaSuggestion {
        name: "NUMBERSTRING",
        category: FunctionCategory::Text,
        params: &["数值", "类型"],
        signature: "NUMBERSTRING(数值, 类型)",
        description: "将非负整数转换为中文小写(1)、财务大写(2)或逐位汉字(3)",
    },
    FormulaSuggestion {
        name: "SUM",
        category: FunctionCategory::MathTrig,
        params: &["数值1", "[数值2]", "..."],
        signature: "SUM(数值1, [数值2], ...)",
        description: "对单元格区域中所有数值求和（计算总和）",
    },
    FormulaSuggestion {
        name: "SUMIF",
        category: FunctionCategory::MathTrig,
        params: &["条件区域", "条件", "[求和区域]"],
        signature: "SUMIF(条件区域, 条件, [求和区域])",
        description: "按单一条件对满足条件的单元格求和",
    },
    FormulaSuggestion {
        name: "SUMIFS",
        category: FunctionCategory::MathTrig,
        params: &["求和区域", "条件区域1", "条件1", "..."],
        signature: "SUMIFS(求和区域, 条件区域1, 条件1, ...)",
        description: "按多组条件对指定区域求和",
    },
    FormulaSuggestion {
        name: "SUMPRODUCT",
        category: FunctionCategory::MathTrig,
        params: &["数组1", "[数组2]", "..."],
        signature: "SUMPRODUCT(数组1, [数组2], ...)",
        description: "返回相应数组或区域乘积的和",
    },
    FormulaSuggestion {
        name: "PRODUCT",
        category: FunctionCategory::MathTrig,
        params: &["数值1", "[数值2]", "..."],
        signature: "PRODUCT(数值1, [数值2], ...)",
        description: "将所有以参数形式给出的数字相乘并返回乘积",
    },
    FormulaSuggestion {
        name: "ABS",
        category: FunctionCategory::MathTrig,
        params: &["数值"],
        signature: "ABS(数值)",
        description: "返回给定数值的绝对值",
    },
    FormulaSuggestion {
        name: "ROUND",
        category: FunctionCategory::MathTrig,
        params: &["数值", "小数位数"],
        signature: "ROUND(数值, 小数位数)",
        description: "按指定的小数位数对数值进行四舍五入",
    },
    FormulaSuggestion {
        name: "ROUNDUP",
        category: FunctionCategory::MathTrig,
        params: &["数值", "小数位数"],
        signature: "ROUNDUP(数值, 小数位数)",
        description: "远离零值向上舍入数字",
    },
    FormulaSuggestion {
        name: "ROUNDDOWN",
        category: FunctionCategory::MathTrig,
        params: &["数值", "小数位数"],
        signature: "ROUNDDOWN(数值, 小数位数)",
        description: "靠近零值向下舍入数字",
    },
    FormulaSuggestion {
        name: "INT",
        category: FunctionCategory::MathTrig,
        params: &["数值"],
        signature: "INT(数值)",
        description: "将数字向下舍入到最接近的整数",
    },
    FormulaSuggestion {
        name: "TRUNC",
        category: FunctionCategory::MathTrig,
        params: &["数值", "[小数位数]"],
        signature: "TRUNC(数值, [小数位数])",
        description: "将数字截尾取整或保留指定位数而不四舍五入",
    },
    FormulaSuggestion {
        name: "MOD",
        category: FunctionCategory::MathTrig,
        params: &["被除数", "除数"],
        signature: "MOD(被除数, 除数)",
        description: "返回两数相除的余数",
    },
    FormulaSuggestion {
        name: "POWER",
        category: FunctionCategory::MathTrig,
        params: &["底数", "幂"],
        signature: "POWER(底数, 幂)",
        description: "返回数字乘幂的结果",
    },
    FormulaSuggestion {
        name: "SQRT",
        category: FunctionCategory::MathTrig,
        params: &["数值"],
        signature: "SQRT(数值)",
        description: "返回正数的算术平方根",
    },
    FormulaSuggestion {
        name: "SIGN",
        category: FunctionCategory::MathTrig,
        params: &["数值"],
        signature: "SIGN(数值)",
        description: "返回数字的符号（正数 1，零 0，负数 -1）",
    },
    FormulaSuggestion {
        name: "RAND",
        category: FunctionCategory::MathTrig,
        params: &[],
        signature: "RAND()",
        description: "返回大于等于 0 且小于 1 的均匀分布随机数",
    },
    FormulaSuggestion {
        name: "RANDBETWEEN",
        category: FunctionCategory::MathTrig,
        params: &["最小整数", "最大整数"],
        signature: "RANDBETWEEN(最小整数, 最大整数)",
        description: "返回指定区间内的随机整数",
    },
    FormulaSuggestion {
        name: "PI",
        category: FunctionCategory::MathTrig,
        params: &[],
        signature: "PI()",
        description: "返回数学常量圆周率 π（精确到 15 位）",
    },
    FormulaSuggestion {
        name: "SIN",
        category: FunctionCategory::MathTrig,
        params: &["弧度"],
        signature: "SIN(弧度)",
        description: "返回给定角度（弧度制）的正弦值",
    },
    FormulaSuggestion {
        name: "COS",
        category: FunctionCategory::MathTrig,
        params: &["弧度"],
        signature: "COS(弧度)",
        description: "返回给定角度（弧度制）的余弦值",
    },
    FormulaSuggestion {
        name: "TAN",
        category: FunctionCategory::MathTrig,
        params: &["弧度"],
        signature: "TAN(弧度)",
        description: "返回给定角度（弧度制）的正切值",
    },
    FormulaSuggestion {
        name: "EXP",
        category: FunctionCategory::MathTrig,
        params: &["指数"],
        signature: "EXP(指数)",
        description: "返回自然常数 e 的指定次幂",
    },
    FormulaSuggestion {
        name: "LN",
        category: FunctionCategory::MathTrig,
        params: &["数值"],
        signature: "LN(数值)",
        description: "返回一个数的自然对数",
    },
    FormulaSuggestion {
        name: "LOG",
        category: FunctionCategory::MathTrig,
        params: &["数值", "[底数]"],
        signature: "LOG(数值, [底数])",
        description: "按指定底数返回数字的对数（默认底数为 10）",
    },
    FormulaSuggestion {
        name: "LOG10",
        category: FunctionCategory::MathTrig,
        params: &["数值"],
        signature: "LOG10(数值)",
        description: "返回以 10 为底的对数",
    },
    FormulaSuggestion {
        name: "CEILING",
        category: FunctionCategory::MathTrig,
        params: &["数值", "基数"],
        signature: "CEILING(数值, 基数)",
        description: "将数字向上舍入到最接近的基数倍数",
    },
    FormulaSuggestion {
        name: "FLOOR",
        category: FunctionCategory::MathTrig,
        params: &["数值", "基数"],
        signature: "FLOOR(数值, 基数)",
        description: "将数字向下舍入到最接近的基数倍数",
    },
    FormulaSuggestion {
        name: "SUBTOTAL",
        category: FunctionCategory::MathTrig,
        params: &["函数编号", "引用1", "[引用2]"],
        signature: "SUBTOTAL(函数编号, 引用1, [引用2])",
        description: "返回列表或数据库中的分类汇总值",
    },
    FormulaSuggestion {
        name: "GCD",
        category: FunctionCategory::MathTrig,
        params: &["数值1", "[数值2]", "..."],
        signature: "GCD(数值1, [数值2], ...)",
        description: "返回两个或多个整数的最大公约数",
    },
    FormulaSuggestion {
        name: "LCM",
        category: FunctionCategory::MathTrig,
        params: &["数值1", "[数值2]", "..."],
        signature: "LCM(数值1, [数值2], ...)",
        description: "返回整数的最小公倍数",
    },
    FormulaSuggestion {
        name: "FACT",
        category: FunctionCategory::MathTrig,
        params: &["数值"],
        signature: "FACT(数值)",
        description: "返回非负整数的阶乘",
    },
    // ==================== 统计 ====================
    FormulaSuggestion {
        name: "AVEDEV",
        category: FunctionCategory::Statistical,
        params: &["数值1", "[数值2]", "..."],
        signature: "AVEDEV(数值1, [数值2], ...)",
        description: "返回数据点与其平均值的绝对偏差平均值",
    },
    FormulaSuggestion {
        name: "AVERAGE",
        category: FunctionCategory::Statistical,
        params: &["数值1", "[数值2]", "..."],
        signature: "AVERAGE(数值1, [数值2], ...)",
        description: "计算参数的算术平均值",
    },
    FormulaSuggestion {
        name: "AVERAGEA",
        category: FunctionCategory::Statistical,
        params: &["值1", "[值2]", "..."],
        signature: "AVERAGEA(值1, [值2], ...)",
        description: "计算列表中包含文本和逻辑值的平均值",
    },
    FormulaSuggestion {
        name: "AVERAGEIF",
        category: FunctionCategory::Statistical,
        params: &["条件区域", "条件", "[平均区域]"],
        signature: "AVERAGEIF(条件区域, 条件, [平均区域])",
        description: "计算区域中满足给定条件的所有单元格平均值",
    },
    FormulaSuggestion {
        name: "AVERAGEIFS",
        category: FunctionCategory::Statistical,
        params: &["平均区域", "条件区域1", "条件1", "..."],
        signature: "AVERAGEIFS(平均区域, 条件区域1, 条件1, ...)",
        description: "计算满足多个条件的所有单元格的平均值",
    },
    FormulaSuggestion {
        name: "COUNT",
        category: FunctionCategory::Statistical,
        params: &["值1", "[值2]", "..."],
        signature: "COUNT(值1, [值2], ...)",
        description: "计数：统计区域中包含数字的单元格个数",
    },
    FormulaSuggestion {
        name: "COUNTA",
        category: FunctionCategory::Statistical,
        params: &["值1", "[值2]", "..."],
        signature: "COUNTA(值1, [值2], ...)",
        description: "非空计数：统计区域中非空单元格的个数",
    },
    FormulaSuggestion {
        name: "COUNTBLANK",
        category: FunctionCategory::Statistical,
        params: &["区域"],
        signature: "COUNTBLANK(区域)",
        description: "统计指定区域内空白单元格的个数",
    },
    FormulaSuggestion {
        name: "COUNTIF",
        category: FunctionCategory::Statistical,
        params: &["区域", "条件"],
        signature: "COUNTIF(区域, 条件)",
        description: "计算区域中满足给定条件的单元格个数",
    },
    FormulaSuggestion {
        name: "COUNTIFS",
        category: FunctionCategory::Statistical,
        params: &["条件区域1", "条件1", "..."],
        signature: "COUNTIFS(条件区域1, 条件1, ...)",
        description: "计算同时满足多个条件的单元格个数",
    },
    FormulaSuggestion {
        name: "MAX",
        category: FunctionCategory::Statistical,
        params: &["数值1", "[数值2]", "..."],
        signature: "MAX(数值1, [数值2], ...)",
        description: "返回一组值中的最大值",
    },
    FormulaSuggestion {
        name: "MIN",
        category: FunctionCategory::Statistical,
        params: &["数值1", "[数值2]", "..."],
        signature: "MIN(数值1, [数值2], ...)",
        description: "返回一组值中的最小值",
    },
    FormulaSuggestion {
        name: "MEDIAN",
        category: FunctionCategory::Statistical,
        params: &["数值1", "[数值2]", "..."],
        signature: "MEDIAN(数值1, [数值2], ...)",
        description: "返回给定数值集合的中位数",
    },
    FormulaSuggestion {
        name: "LARGE",
        category: FunctionCategory::Statistical,
        params: &["数组", "K值"],
        signature: "LARGE(数组, K值)",
        description: "返回数据集中第 K 个最大值",
    },
    FormulaSuggestion {
        name: "SMALL",
        category: FunctionCategory::Statistical,
        params: &["数组", "K值"],
        signature: "SMALL(数组, K值)",
        description: "返回数据集中第 K 个最小值",
    },
    FormulaSuggestion {
        name: "RANK",
        category: FunctionCategory::Statistical,
        params: &["数值", "引用区域", "[排位方式]"],
        signature: "RANK(数值, 引用区域, [排位方式])",
        description: "返回一个数字在数字列表中的排位",
    },
    FormulaSuggestion {
        name: "STDEV.S",
        category: FunctionCategory::Statistical,
        params: &["数值1", "[数值2]", "..."],
        signature: "STDEV.S(数值1, [数值2], ...)",
        description: "基于样本估算标准偏差",
    },
    FormulaSuggestion {
        name: "STDEV.P",
        category: FunctionCategory::Statistical,
        params: &["数值1", "[数值2]", "..."],
        signature: "STDEV.P(数值1, [数值2], ...)",
        description: "基于整个总体计算标准偏差",
    },
    FormulaSuggestion {
        name: "VAR.S",
        category: FunctionCategory::Statistical,
        params: &["数值1", "[数值2]", "..."],
        signature: "VAR.S(数值1, [数值2], ...)",
        description: "基于样本估算方差",
    },
    FormulaSuggestion {
        name: "VAR.P",
        category: FunctionCategory::Statistical,
        params: &["数值1", "[数值2]", "..."],
        signature: "VAR.P(数值1, [数值2], ...)",
        description: "基于整个总体计算方差",
    },
    FormulaSuggestion {
        name: "CORREL",
        category: FunctionCategory::Statistical,
        params: &["数组1", "数组2"],
        signature: "CORREL(数组1, 数组2)",
        description: "返回两个单元格区域之间的相关系数",
    },
    FormulaSuggestion {
        name: "GEOMEAN",
        category: FunctionCategory::Statistical,
        params: &["数值1", "[数值2]", "..."],
        signature: "GEOMEAN(数值1, [数值2], ...)",
        description: "返回正数数组或区域的几何平均值",
    },
    // ==================== 逻辑 ====================
    FormulaSuggestion {
        name: "IF",
        category: FunctionCategory::Logical,
        params: &["测试条件", "真值", "[假值]"],
        signature: "IF(测试条件, 真值, [假值])",
        description: "判断是否满足条件，满足返回真值，否则返回假值",
    },
    FormulaSuggestion {
        name: "IFS",
        category: FunctionCategory::Logical,
        params: &["测试条件1", "真值1", "[测试条件2]", "[真值2]"],
        signature: "IFS(测试条件1, 真值1, ...)",
        description: "依次检查多个条件并返回首个为真的对应结果",
    },
    FormulaSuggestion {
        name: "IFERROR",
        category: FunctionCategory::Logical,
        params: &["表达式", "错误值替代"],
        signature: "IFERROR(表达式, 错误值替代)",
        description: "如果公式求值出错则返回指定替代值，否则返回正常结果",
    },
    FormulaSuggestion {
        name: "IFNA",
        category: FunctionCategory::Logical,
        params: &["表达式", "NA替代值"],
        signature: "IFNA(表达式, NA替代值)",
        description: "表达式返回 #N/A 错误时输出指定替代值",
    },
    FormulaSuggestion {
        name: "AND",
        category: FunctionCategory::Logical,
        params: &["逻辑值1", "[逻辑值2]", "..."],
        signature: "AND(逻辑值1, [逻辑值2], ...)",
        description: "所有参数均为 TRUE 时返回 TRUE，否则返回 FALSE",
    },
    FormulaSuggestion {
        name: "OR",
        category: FunctionCategory::Logical,
        params: &["逻辑值1", "[逻辑值2]", "..."],
        signature: "OR(逻辑值1, [逻辑值2], ...)",
        description: "任一参数为 TRUE 时返回 TRUE",
    },
    FormulaSuggestion {
        name: "NOT",
        category: FunctionCategory::Logical,
        params: &["逻辑值"],
        signature: "NOT(逻辑值)",
        description: "对参数的逻辑值求反",
    },
    FormulaSuggestion {
        name: "XOR",
        category: FunctionCategory::Logical,
        params: &["逻辑值1", "[逻辑值2]", "..."],
        signature: "XOR(逻辑值1, [逻辑值2], ...)",
        description: "返回所有参数的逻辑异或结果",
    },
    FormulaSuggestion {
        name: "SWITCH",
        category: FunctionCategory::Logical,
        params: &["表达式", "值1", "结果1", "[默认值]"],
        signature: "SWITCH(表达式, 值1, 结果1, [默认值])",
        description: "将表达式与多个值逐一匹配并返回首个匹配结果",
    },
    FormulaSuggestion {
        name: "TRUE",
        category: FunctionCategory::Logical,
        params: &[],
        signature: "TRUE()",
        description: "返回逻辑值 TRUE",
    },
    FormulaSuggestion {
        name: "FALSE",
        category: FunctionCategory::Logical,
        params: &[],
        signature: "FALSE()",
        description: "返回逻辑值 FALSE",
    },
    // ==================== 查找与引用 ====================
    FormulaSuggestion {
        name: "VLOOKUP",
        category: FunctionCategory::LookupRef,
        params: &["查找值", "数据表", "列序数", "[匹配条件]"],
        signature: "VLOOKUP(查找值, 数据表, 列序数, [匹配条件])",
        description: "在表格首列纵向查找并返回同行指定列的值",
    },
    FormulaSuggestion {
        name: "HLOOKUP",
        category: FunctionCategory::LookupRef,
        params: &["查找值", "数据表", "行序数", "[匹配条件]"],
        signature: "HLOOKUP(查找值, 数据表, 行序数, [匹配条件])",
        description: "在表格首行横向查找并返回同列指定行的值",
    },
    FormulaSuggestion {
        name: "XLOOKUP",
        category: FunctionCategory::LookupRef,
        params: &["查找值", "查找数组", "返回数组", "[未找到值]"],
        signature: "XLOOKUP(查找值, 查找数组, 返回数组, [未找到值])",
        description: "现代双向精确查找函数，支持向左查找与自定义容错值",
    },
    FormulaSuggestion {
        name: "XMATCH",
        category: FunctionCategory::LookupRef,
        params: &["查找值", "查找数组", "[匹配模式]", "[搜索模式]"],
        signature: "XMATCH(查找值, 查找数组, [匹配模式], [搜索模式])",
        description: "返回指定项在数组或区域中的相对位置",
    },
    FormulaSuggestion {
        name: "INDEX",
        category: FunctionCategory::LookupRef,
        params: &["数组", "行序数", "[列序数]"],
        signature: "INDEX(数组, 行序数, [列序数])",
        description: "返回表格或区域中指定行列交叉处的值",
    },
    FormulaSuggestion {
        name: "MATCH",
        category: FunctionCategory::LookupRef,
        params: &["查找值", "查找区域", "[匹配类型]"],
        signature: "MATCH(查找值, 查找区域, [匹配类型])",
        description: "在指定区域搜索项并返回其相对位置序号",
    },
    FormulaSuggestion {
        name: "LOOKUP",
        category: FunctionCategory::LookupRef,
        params: &["查找值", "查找向量", "[结果向量]"],
        signature: "LOOKUP(查找值, 查找向量, [结果向量])",
        description: "在单行或单列中查找值并返回另一行或列中同位置的值",
    },
    FormulaSuggestion {
        name: "CHOOSE",
        category: FunctionCategory::LookupRef,
        params: &["索引号", "值1", "[值2]", "..."],
        signature: "CHOOSE(索引号, 值1, [值2], ...)",
        description: "根据索引号从参数列表中选择对应的值",
    },
    FormulaSuggestion {
        name: "OFFSET",
        category: FunctionCategory::LookupRef,
        params: &["基点引用", "行数偏移", "列数偏移", "[高度]", "[宽度]"],
        signature: "OFFSET(基点引用, 行数偏移, 列数偏移, [高度], [宽度])",
        description: "以指定引用为参照系通过给定偏移量返回新的引用",
    },
    FormulaSuggestion {
        name: "INDIRECT",
        category: FunctionCategory::LookupRef,
        params: &["引用文本", "[A1样式]"],
        signature: "INDIRECT(引用文本, [A1样式])",
        description: "返回由文本字符串所指定的单元格引用",
    },
    FormulaSuggestion {
        name: "ROW",
        category: FunctionCategory::LookupRef,
        params: &["[引用]"],
        signature: "ROW([引用])",
        description: "返回单元格引用的行号",
    },
    FormulaSuggestion {
        name: "ROWS",
        category: FunctionCategory::LookupRef,
        params: &["数组"],
        signature: "ROWS(数组)",
        description: "返回引用或数组的行数",
    },
    FormulaSuggestion {
        name: "COLUMN",
        category: FunctionCategory::LookupRef,
        params: &["[引用]"],
        signature: "COLUMN([引用])",
        description: "返回单元格引用的列号",
    },
    FormulaSuggestion {
        name: "COLUMNS",
        category: FunctionCategory::LookupRef,
        params: &["数组"],
        signature: "COLUMNS(数组)",
        description: "返回引用或数组的列数",
    },
    FormulaSuggestion {
        name: "ADDRESS",
        category: FunctionCategory::LookupRef,
        params: &["行号", "列号", "[引用类型]"],
        signature: "ADDRESS(行号, 列号, [引用类型])",
        description: "按照给定的行号和列号建立文本类型的单元格地址",
    },
    FormulaSuggestion {
        name: "HYPERLINK",
        category: FunctionCategory::LookupRef,
        params: &["链接地址", "[显示文本]"],
        signature: "HYPERLINK(链接地址, [显示文本])",
        description: "创建一个快捷跳转链接",
    },
    // ==================== 文本 ====================
    FormulaSuggestion {
        name: "LEFT",
        category: FunctionCategory::Text,
        params: &["文本", "[字符数]"],
        signature: "LEFT(文本, [字符数])",
        description: "从文本字符串左侧开始返回指定个数的字符",
    },
    FormulaSuggestion {
        name: "RIGHT",
        category: FunctionCategory::Text,
        params: &["文本", "[字符数]"],
        signature: "RIGHT(文本, [字符数])",
        description: "从文本字符串右侧开始返回指定个数的字符",
    },
    FormulaSuggestion {
        name: "MID",
        category: FunctionCategory::Text,
        params: &["文本", "起始位置", "字符数"],
        signature: "MID(文本, 起始位置, 字符数)",
        description: "从文本字符串中指定位置起返回特定长度的字符",
    },
    FormulaSuggestion {
        name: "LEN",
        category: FunctionCategory::Text,
        params: &["文本"],
        signature: "LEN(文本)",
        description: "返回文本字符串中的字符个数",
    },
    FormulaSuggestion {
        name: "CONCAT",
        category: FunctionCategory::Text,
        params: &["文本1", "[文本2]", "..."],
        signature: "CONCAT(文本1, [文本2], ...)",
        description: "将多个区域或文本字符串合并为一个文本",
    },
    FormulaSuggestion {
        name: "CONCATENATE",
        category: FunctionCategory::Text,
        params: &["文本1", "[文本2]", "..."],
        signature: "CONCATENATE(文本1, [文本2], ...)",
        description: "将若干个文本字符串联接为一个字符串",
    },
    FormulaSuggestion {
        name: "TEXTJOIN",
        category: FunctionCategory::Text,
        params: &["分隔符", "忽略空值", "文本1", "..."],
        signature: "TEXTJOIN(分隔符, 忽略空值, 文本1, ...)",
        description: "使用指定分隔符拼接多个文本并可跳过空白单元格",
    },
    FormulaSuggestion {
        name: "TRIM",
        category: FunctionCategory::Text,
        params: &["文本"],
        signature: "TRIM(文本)",
        description: "清除文本首尾空格并将单词间连续空格缩减为单个",
    },
    FormulaSuggestion {
        name: "UPPER",
        category: FunctionCategory::Text,
        params: &["文本"],
        signature: "UPPER(文本)",
        description: "将文本全部转换为大写字母",
    },
    FormulaSuggestion {
        name: "LOWER",
        category: FunctionCategory::Text,
        params: &["文本"],
        signature: "LOWER(文本)",
        description: "将文本全部转换为小写字母",
    },
    FormulaSuggestion {
        name: "PROPER",
        category: FunctionCategory::Text,
        params: &["文本"],
        signature: "PROPER(文本)",
        description: "将每个英文单词的首字母转换为大写",
    },
    FormulaSuggestion {
        name: "FIND",
        category: FunctionCategory::Text,
        params: &["查找文本", "源文本", "[起始位置]"],
        signature: "FIND(查找文本, 源文本, [起始位置])",
        description: "区分大小写查找子串在源文本中的起始位置",
    },
    FormulaSuggestion {
        name: "SEARCH",
        category: FunctionCategory::Text,
        params: &["查找文本", "源文本", "[起始位置]"],
        signature: "SEARCH(查找文本, 源文本, [起始位置])",
        description: "不区分大小写（支持通配符）查找子串位置",
    },
    FormulaSuggestion {
        name: "SUBSTITUTE",
        category: FunctionCategory::Text,
        params: &["源文本", "旧文本", "新文本", "[替换序数]"],
        signature: "SUBSTITUTE(源文本, 旧文本, 新文本, [替换序数])",
        description: "在文本字符串中用新文本替换指定旧文本",
    },
    FormulaSuggestion {
        name: "REPLACE",
        category: FunctionCategory::Text,
        params: &["原文本", "起始位置", "字符数", "新文本"],
        signature: "REPLACE(原文本, 起始位置, 字符数, 新文本)",
        description: "按指定起始位置和长度替换文本中的部分字符",
    },
    FormulaSuggestion {
        name: "TEXT",
        category: FunctionCategory::Text,
        params: &["数值", "格式代码"],
        signature: "TEXT(数值, 格式代码)",
        description: "按指定数字格式将数值转换为格式化文本",
    },
    FormulaSuggestion {
        name: "VALUE",
        category: FunctionCategory::Text,
        params: &["文本"],
        signature: "VALUE(文本)",
        description: "将代表数字的文本字符串转换成数值",
    },
    FormulaSuggestion {
        name: "EXACT",
        category: FunctionCategory::Text,
        params: &["文本1", "文本2"],
        signature: "EXACT(文本1, 文本2)",
        description: "严格区分大小写比较两个文本字符串是否完全相同",
    },
    FormulaSuggestion {
        name: "REPT",
        category: FunctionCategory::Text,
        params: &["文本", "重复次数"],
        signature: "REPT(文本, 重复次数)",
        description: "按给定次数重复显示文本",
    },
    // ==================== 日期和时间 ====================
    FormulaSuggestion {
        name: "TODAY",
        category: FunctionCategory::DateTime,
        params: &[],
        signature: "TODAY()",
        description: "返回当前系统日期",
    },
    FormulaSuggestion {
        name: "NOW",
        category: FunctionCategory::DateTime,
        params: &[],
        signature: "NOW()",
        description: "返回当前系统日期和时间",
    },
    FormulaSuggestion {
        name: "DATE",
        category: FunctionCategory::DateTime,
        params: &["年", "月", "日"],
        signature: "DATE(年, 月, 日)",
        description: "根据年月日生成标准 Excel 日期序列值",
    },
    FormulaSuggestion {
        name: "TIME",
        category: FunctionCategory::DateTime,
        params: &["时", "分", "秒"],
        signature: "TIME(时, 分, 秒)",
        description: "根据时分秒生成时间小数值",
    },
    FormulaSuggestion {
        name: "YEAR",
        category: FunctionCategory::DateTime,
        params: &["日期"],
        signature: "YEAR(日期)",
        description: "返回日期对应的年份",
    },
    FormulaSuggestion {
        name: "MONTH",
        category: FunctionCategory::DateTime,
        params: &["日期"],
        signature: "MONTH(日期)",
        description: "返回日期对应的月份（1~12）",
    },
    FormulaSuggestion {
        name: "DAY",
        category: FunctionCategory::DateTime,
        params: &["日期"],
        signature: "DAY(日期)",
        description: "返回日期对应的天数（1~31）",
    },
    FormulaSuggestion {
        name: "HOUR",
        category: FunctionCategory::DateTime,
        params: &["时间"],
        signature: "HOUR(时间)",
        description: "返回时间值的小时数（0~23）",
    },
    FormulaSuggestion {
        name: "MINUTE",
        category: FunctionCategory::DateTime,
        params: &["时间"],
        signature: "MINUTE(时间)",
        description: "返回时间值的分钟数（0~59）",
    },
    FormulaSuggestion {
        name: "SECOND",
        category: FunctionCategory::DateTime,
        params: &["时间"],
        signature: "SECOND(时间)",
        description: "返回时间值的秒数（0~59）",
    },
    FormulaSuggestion {
        name: "WEEKDAY",
        category: FunctionCategory::DateTime,
        params: &["日期", "[返回类型]"],
        signature: "WEEKDAY(日期, [返回类型])",
        description: "返回指定日期对应的星期几",
    },
    FormulaSuggestion {
        name: "DAYS",
        category: FunctionCategory::DateTime,
        params: &["结束日期", "开始日期"],
        signature: "DAYS(结束日期, 开始日期)",
        description: "计算两个日期之间相差的天数",
    },
    FormulaSuggestion {
        name: "DATEDIF",
        category: FunctionCategory::DateTime,
        params: &["开始日期", "结束日期", "单位"],
        signature: "DATEDIF(开始日期, 结束日期, 单位)",
        description: "按年(Y)/月(M)/日(D)计算两个日期的时间间隔",
    },
    FormulaSuggestion {
        name: "EDATE",
        category: FunctionCategory::DateTime,
        params: &["开始日期", "月数"],
        signature: "EDATE(开始日期, 月数)",
        description: "返回开始日期之前或之后指定月数的日期",
    },
    FormulaSuggestion {
        name: "EOMONTH",
        category: FunctionCategory::DateTime,
        params: &["开始日期", "月数"],
        signature: "EOMONTH(开始日期, 月数)",
        description: "返回指定月数之前或之后月份的最后一天",
    },
    FormulaSuggestion {
        name: "NETWORKDAYS",
        category: FunctionCategory::DateTime,
        params: &["开始日期", "结束日期", "[节假日]"],
        signature: "NETWORKDAYS(开始日期, 结束日期, [节假日])",
        description: "返回两个日期之间的完整工作日数",
    },
    // ==================== 财务 ====================
    FormulaSuggestion {
        name: "PMT",
        category: FunctionCategory::Financial,
        params: &["利率", "期数", "现值", "[终值]", "[类型]"],
        signature: "PMT(利率, 期数, 现值, [终值], [类型])",
        description: "基于固定利率及等额分期计算每期贷款还款额",
    },
    FormulaSuggestion {
        name: "FV",
        category: FunctionCategory::Financial,
        params: &["利率", "期数", "每期付款", "[现值]", "[类型]"],
        signature: "FV(利率, 期数, 每期付款, [现值], [类型])",
        description: "基于固定利率和等额分期付款计算投资未来终值",
    },
    FormulaSuggestion {
        name: "PV",
        category: FunctionCategory::Financial,
        params: &["利率", "期数", "每期付款", "[终值]", "[类型]"],
        signature: "PV(利率, 期数, 每期付款, [终值], [类型])",
        description: "返回一笔贷款或投资的当前现值",
    },
    FormulaSuggestion {
        name: "NPV",
        category: FunctionCategory::Financial,
        params: &["贴现率", "现金流1", "[现金流2]", "..."],
        signature: "NPV(贴现率, 现金流1, [现金流2], ...)",
        description: "基于贴现率和未来各期现金流计算投资净现值",
    },
    FormulaSuggestion {
        name: "IRR",
        category: FunctionCategory::Financial,
        params: &["现金流区域", "[预估值]"],
        signature: "IRR(现金流区域, [预估值])",
        description: "返回一系列周期性现金流的内部收益率",
    },
    FormulaSuggestion {
        name: "RATE",
        category: FunctionCategory::Financial,
        params: &["期数", "每期付款", "现值", "[终值]"],
        signature: "RATE(期数, 每期付款, 现值, [终值])",
        description: "返回年金的各期利率",
    },
    FormulaSuggestion {
        name: "NPER",
        category: FunctionCategory::Financial,
        params: &["利率", "每期付款", "现值", "[终值]"],
        signature: "NPER(利率, 每期付款, 现值, [终值])",
        description: "返回投资或贷款的总期数",
    },
    FormulaSuggestion {
        name: "IPMT",
        category: FunctionCategory::Financial,
        params: &["利率", "当前期", "总期数", "现值"],
        signature: "IPMT(利率, 当前期, 总期数, 现值)",
        description: "返回贷款在给定期间内支付的利息金额",
    },
    FormulaSuggestion {
        name: "PPMT",
        category: FunctionCategory::Financial,
        params: &["利率", "当前期", "总期数", "现值"],
        signature: "PPMT(利率, 当前期, 总期数, 现值)",
        description: "返回贷款在给定期间内偿还的本金金额",
    },
    FormulaSuggestion {
        name: "SLN",
        category: FunctionCategory::Financial,
        params: &["原值", "残值", "折旧期"],
        signature: "SLN(原值, 残值, 折旧期)",
        description: "按直线法返回资产每期的线性折旧费",
    },
    FormulaSuggestion {
        name: "DB",
        category: FunctionCategory::Financial,
        params: &["原值", "残值", "寿命", "期数"],
        signature: "DB(原值, 残值, 寿命, 期数)",
        description: "使用固定余额递减法计算资产在指定期间的折旧值",
    },
    FormulaSuggestion {
        name: "DDB",
        category: FunctionCategory::Financial,
        params: &["原值", "残值", "寿命", "期数"],
        signature: "DDB(原值, 残值, 寿命, 期数)",
        description: "使用双倍余额递减法计算资产在指定期间的折旧值",
    },
    FormulaSuggestion {
        name: "EFFECT",
        category: FunctionCategory::Financial,
        params: &["名义利率", "每年复利期数"],
        signature: "EFFECT(名义利率, 每年复利期数)",
        description: "根据名义年利率和每年复利期数计算实际年利率",
    },
    FormulaSuggestion {
        name: "NOMINAL",
        category: FunctionCategory::Financial,
        params: &["实际利率", "每年复利期数"],
        signature: "NOMINAL(实际利率, 每年复利期数)",
        description: "根据实际利率和每年复利期数计算名义年利率",
    },
    // ==================== 工程 ====================
    FormulaSuggestion {
        name: "BIN2DEC",
        category: FunctionCategory::Engineering,
        params: &["二进制数"],
        signature: "BIN2DEC(二进制数)",
        description: "将二进制数转换为十进制数",
    },
    FormulaSuggestion {
        name: "BIN2HEX",
        category: FunctionCategory::Engineering,
        params: &["二进制数", "[字符数]"],
        signature: "BIN2HEX(二进制数, [字符数])",
        description: "将二进制数转换为十六进制数",
    },
    FormulaSuggestion {
        name: "DEC2BIN",
        category: FunctionCategory::Engineering,
        params: &["十进制数", "[字符数]"],
        signature: "DEC2BIN(十进制数, [字符数])",
        description: "将十进制数转换为二进制数",
    },
    FormulaSuggestion {
        name: "DEC2HEX",
        category: FunctionCategory::Engineering,
        params: &["十进制数", "[字符数]"],
        signature: "DEC2HEX(十进制数, [字符数])",
        description: "将十进制数转换为十六进制数",
    },
    FormulaSuggestion {
        name: "HEX2DEC",
        category: FunctionCategory::Engineering,
        params: &["十六进制数"],
        signature: "HEX2DEC(十六进制数)",
        description: "将十六进制数转换为十进制数",
    },
    FormulaSuggestion {
        name: "HEX2BIN",
        category: FunctionCategory::Engineering,
        params: &["十六进制数", "[字符数]"],
        signature: "HEX2BIN(十六进制数, [字符数])",
        description: "将十六进制数转换为二进制数",
    },
    FormulaSuggestion {
        name: "DELTA",
        category: FunctionCategory::Engineering,
        params: &["数值1", "[数值2]"],
        signature: "DELTA(数值1, [数值2])",
        description: "检验两个数值是否相等（相等返回 1，否则返回 0）",
    },
    FormulaSuggestion {
        name: "GESTEP",
        category: FunctionCategory::Engineering,
        params: &["数值", "[步长阈值]"],
        signature: "GESTEP(数值, [步长阈值])",
        description: "测试数字是否大于或等于阈值（是返回 1，否返回 0）",
    },
    FormulaSuggestion {
        name: "BITAND",
        category: FunctionCategory::Engineering,
        params: &["数值1", "数值2"],
        signature: "BITAND(数值1, 数值2)",
        description: "返回两个十进制整数按位与（AND）的结果",
    },
    FormulaSuggestion {
        name: "BITOR",
        category: FunctionCategory::Engineering,
        params: &["数值1", "数值2"],
        signature: "BITOR(数值1, 数值2)",
        description: "返回两个十进制整数按位或（OR）的结果",
    },
    FormulaSuggestion {
        name: "BITXOR",
        category: FunctionCategory::Engineering,
        params: &["数值1", "数值2"],
        signature: "BITXOR(数值1, 数值2)",
        description: "返回两个十进制整数按位异或（XOR）的结果",
    },
    // ==================== 信息 ====================
    FormulaSuggestion {
        name: "ISBLANK",
        category: FunctionCategory::Information,
        params: &["值"],
        signature: "ISBLANK(值)",
        description: "如果单元格为空则返回 TRUE",
    },
    FormulaSuggestion {
        name: "ISERR",
        category: FunctionCategory::Information,
        params: &["值"],
        signature: "ISERR(值)",
        description: "如果值为除 #N/A 以外的任意错误值则返回 TRUE",
    },
    FormulaSuggestion {
        name: "ISERROR",
        category: FunctionCategory::Information,
        params: &["值"],
        signature: "ISERROR(值)",
        description: "如果值为任意错误值则返回 TRUE",
    },
    FormulaSuggestion {
        name: "ISNA",
        category: FunctionCategory::Information,
        params: &["值"],
        signature: "ISNA(值)",
        description: "如果值为 #N/A 错误则返回 TRUE",
    },
    FormulaSuggestion {
        name: "ISNUMBER",
        category: FunctionCategory::Information,
        params: &["值"],
        signature: "ISNUMBER(值)",
        description: "如果值为数字则返回 TRUE",
    },
    FormulaSuggestion {
        name: "ISTEXT",
        category: FunctionCategory::Information,
        params: &["值"],
        signature: "ISTEXT(值)",
        description: "如果值为文本则返回 TRUE",
    },
    FormulaSuggestion {
        name: "ISLOGICAL",
        category: FunctionCategory::Information,
        params: &["值"],
        signature: "ISLOGICAL(值)",
        description: "如果值为逻辑值（TRUE/FALSE）则返回 TRUE",
    },
    FormulaSuggestion {
        name: "ISEVEN",
        category: FunctionCategory::Information,
        params: &["数值"],
        signature: "ISEVEN(数值)",
        description: "如果数字为偶数则返回 TRUE",
    },
    FormulaSuggestion {
        name: "ISODD",
        category: FunctionCategory::Information,
        params: &["数值"],
        signature: "ISODD(数值)",
        description: "如果数字为奇数则返回 TRUE",
    },
    FormulaSuggestion {
        name: "ISFORMULA",
        category: FunctionCategory::Information,
        params: &["引用"],
        signature: "ISFORMULA(引用)",
        description: "检查引用单元格是否包含公式",
    },
    FormulaSuggestion {
        name: "NA",
        category: FunctionCategory::Information,
        params: &[],
        signature: "NA()",
        description: "返回错误值 #N/A（表示无可用值）",
    },
    FormulaSuggestion {
        name: "TYPE",
        category: FunctionCategory::Information,
        params: &["值"],
        signature: "TYPE(值)",
        description: "返回代表值的数据类型编号（1数值/2文本/4逻辑/16错误）",
    },
];

/// 按精确函数名（不区分大小写）查找函数定义。
pub fn lookup_formula_function(name: &str) -> Option<FormulaSuggestion> {
    FORMULA_CATALOG
        .iter()
        .copied()
        .find(|f| f.name.eq_ignore_ascii_case(name))
}

/// 返回按字母排序的全部内置函数目录（供「全部 ▾」下拉与「插入函数」向导使用）。
pub fn all_formula_functions_sorted() -> Vec<FormulaSuggestion> {
    let mut list: Vec<FormulaSuggestion> = FORMULA_CATALOG.to_vec();
    list.sort_by(|a, b| a.name.cmp(b.name));
    list
}

/// 返回指定分类下的函数列表（`Common` 按高频推荐顺序返回，其余分类按字母排序）。
pub fn functions_in_category(cat: FunctionCategory) -> Vec<FormulaSuggestion> {
    if cat == FunctionCategory::Common {
        return COMMON_FUNCTION_NAMES
            .iter()
            .filter_map(|name| lookup_formula_function(name))
            .collect();
    }
    let mut list: Vec<FormulaSuggestion> = FORMULA_CATALOG
        .iter()
        .copied()
        .filter(|f| f.category == cat)
        .collect();
    list.sort_by(|a, b| a.name.cmp(b.name));
    list
}

/// 按关键字（匹配函数名、参数或中文描述）与可选分类筛选函数列表。
pub fn search_formula_functions(
    query: &str,
    category: Option<FunctionCategory>,
) -> Vec<FormulaSuggestion> {
    let base = match category {
        Some(cat) => functions_in_category(cat),
        None => all_formula_functions_sorted(),
    };
    let q = query.trim();
    if q.is_empty() {
        return base;
    }
    let q_upper = q.to_ascii_uppercase();
    let q_lower = q.to_lowercase();
    let mut scored: Vec<(u8, FormulaSuggestion)> = base
        .into_iter()
        .filter_map(|f| {
            if f.name == q_upper {
                Some((0, f))
            } else if f.name.starts_with(&q_upper) {
                Some((1, f))
            } else if f.name.contains(&q_upper) {
                Some((2, f))
            } else if f.description.to_lowercase().contains(&q_lower)
                || f.signature.to_lowercase().contains(&q_lower)
            {
                Some((3, f))
            } else {
                None
            }
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(b.1.name)));
    scored.into_iter().map(|(_, f)| f).collect()
}

/// 解析公式字符串中的所有单元格/区域引用（保留在原始字符串中的精确字节偏移，忽略字符串字面量与函数名）。
pub fn extract_formula_references(formula: &str) -> Vec<FormulaRefHighlight> {
    let lead = formula.len() - formula.trim_start().len();
    let rest = &formula[lead..];
    if !rest.starts_with('=') {
        return Vec::new();
    }

    let bytes = formula.as_bytes();
    let mut results = Vec::new();
    let mut seen_tokens: Vec<String> = Vec::new();
    let mut i = lead + 1;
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

        if b == b'$' || b.is_ascii_alphabetic() {
            let start = i;
            let prev_ok = start == lead + 1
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
            let followed_by_paren = end < bytes.len() && bytes[end] == b'(';
            if prev_ok && !followed_by_paren {
                let token = &formula[start..end];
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
                        span: start..end,
                    });
                }
            }
            continue;
        }
        i += 1;
    }

    results
}

/// 解析公式在指定光标位置处所处的最内层函数调用及当前参数序号（用于悬浮参数提示条）。
///
/// - 光标位于 `=IF(E6>=60000,"优秀","达标")` 的 `E6>=60000` 处 -> `IF`, `Some(0)`（加粗「测试条件」）；
/// - 光标位于 `"优秀"` 处 -> `IF`, `Some(1)`（加粗「真值」）；
/// - 光标位于函数名 `IF` 上（如 `=I|F(...)`） -> `IF`, `None`（加粗 `IF`）。
pub fn active_formula_call_at_cursor(formula: &str, cursor_byte: usize) -> Option<ActiveFormulaCall> {
    let lead = formula.len() - formula.trim_start().len();
    if !formula[lead..].starts_with('=') {
        return None;
    }
    let cursor = clamp_utf8_boundary(formula, cursor_byte);
    let bytes = formula.as_bytes();

    // 1. 若光标直接落在某个 `FUNC(` 的函数名字符范围内，优先展示该函数提示并加粗函数名
    if cursor > lead {
        let mut s = cursor;
        while s > lead + 1 && is_func_name_byte(bytes[s - 1]) {
            s -= 1;
        }
        let mut e = cursor;
        while e < bytes.len() && is_func_name_byte(bytes[e]) {
            e += 1;
        }
        if e > s && e < bytes.len() && bytes[e] == b'(' {
            let candidate = &formula[s..e];
            if let Some(func) = lookup_formula_function(candidate) {
                return Some(ActiveFormulaCall {
                    func,
                    active_param_index: None,
                });
            }
        }
    }

    // 2. 扫描从开头到 cursor 的括号栈，定位最内层未闭合函数调用及其逗号参数计数
    let mut stack: Vec<(Option<FormulaSuggestion>, usize)> = Vec::new();
    let mut in_string = false;
    let mut i = lead + 1;
    while i < cursor {
        let ch = formula[i..].chars().next()?;
        let clen = ch.len_utf8();
        if ch == '"' || ch == '“' || ch == '”' {
            in_string = !in_string;
            i += clen;
            continue;
        }
        if in_string {
            i += clen;
            continue;
        }
        match ch {
            '(' | '（' => {
                // 向前回溯识别紧邻的函数名
                let mut ns = i;
                while ns > lead + 1 && is_func_name_byte(bytes[ns - 1]) {
                    ns -= 1;
                }
                let fn_opt = if ns < i {
                    lookup_formula_function(&formula[ns..i])
                } else {
                    None
                };
                stack.push((fn_opt, 0));
            }
            ')' | '）' => {
                stack.pop();
            }
            ',' | '，' => {
                if let Some(top) = stack.last_mut() {
                    top.1 += 1;
                }
            }
            _ => {}
        }
        i += clen;
    }

    stack.into_iter().rev().find_map(|(fn_opt, param_idx)| {
        fn_opt.map(|func| ActiveFormulaCall {
            func,
            active_param_index: Some(param_idx),
        })
    })
}

/// 在指定光标偏移处提取函数名前缀并返回自动补全建议 `(前缀起始偏移, 前缀结束偏移, 候选列表)`。
pub fn suggest_formula_functions_at(
    formula: &str,
    cursor_byte: usize,
) -> Option<(usize, usize, Vec<FormulaSuggestion>)> {
    let lead = formula.len() - formula.trim_start().len();
    if !formula[lead..].starts_with('=') {
        return None;
    }
    let cursor = clamp_utf8_boundary(formula, cursor_byte);
    if cursor <= lead + 1 {
        return None;
    }
    let prefix_slice = &formula[..cursor];
    // 光标位于未闭合双引号字符串内时不触发函数补全
    let quote_count = prefix_slice
        .chars()
        .filter(|&c| c == '"' || c == '“' || c == '”')
        .count();
    if quote_count % 2 == 1 {
        return None;
    }

    let bytes = formula.as_bytes();
    // 若光标后紧跟 `(` 说明函数已补全完毕，应展示参数提示条而非函数列表
    if cursor < bytes.len() && bytes[cursor] == b'(' {
        return None;
    }

    let mut start = cursor;
    while start > lead + 1 && (bytes[start - 1].is_ascii_alphabetic() || bytes[start - 1] == b'.') {
        start -= 1;
    }
    if start == cursor {
        return None;
    }
    // 首字符必须是字母（排除纯小数点）
    if !bytes[start].is_ascii_alphabetic() {
        return None;
    }

    let prev = bytes[start - 1];
    if !matches!(
        prev,
        b'=' | b'(' | b',' | b'+' | b'-' | b'*' | b'/' | b'&' | b' ' | b'<' | b'>' | b'^'
    ) {
        return None;
    }

    let prefix = formula[start..cursor].to_ascii_uppercase();
    let mut matches: Vec<FormulaSuggestion> = FORMULA_CATALOG
        .iter()
        .copied()
        .filter(|item| item.name.starts_with(&prefix))
        .collect();
    matches.sort_by(|a, b| {
        let a_common = COMMON_FUNCTION_NAMES.contains(&a.name);
        let b_common = COMMON_FUNCTION_NAMES.contains(&b.name);
        b_common.cmp(&a_common).then_with(|| a.name.cmp(b.name))
    });
    matches.truncate(10);

    if matches.is_empty() {
        None
    } else {
        Some((start, cursor, matches))
    }
}

/// 兼容旧调用：根据公式末尾文本返回函数自动补全候选 `(前缀起始字节偏移, 候选列表)`。
pub fn suggest_formula_functions(formula: &str) -> Option<(usize, Vec<FormulaSuggestion>)> {
    suggest_formula_functions_at(formula, formula.len()).map(|(s, _, list)| (s, list))
}

/// 判断公式在当前光标位置是否处于「等待单元格引用」状态（Excel / WPS 点选画布插入引用模式）。
///
/// 返回 `Some(replace_span)` 时，点击或拖选网格单元格应直接把 `E6` / `E3:E7` 写入 `replace_span`；
/// 返回 `None` 时，点击其他单元格应正常提交公式并切换选中单元格。
pub fn formula_can_insert_cell_ref(formula: &str, cursor_byte: usize) -> Option<Range<usize>> {
    let lead = formula.len() - formula.trim_start().len();
    if !formula[lead..].starts_with('=') {
        return None;
    }
    let cursor = clamp_utf8_boundary(formula, cursor_byte);
    if cursor <= lead {
        return None;
    }

    // 字符串字面量内部绝不拦截鼠标点击插入引用
    let quote_count = formula[..cursor]
        .chars()
        .filter(|&c| c == '"' || c == '“' || c == '”')
        .count();
    if quote_count % 2 == 1 {
        return None;
    }

    // 情况 1：光标恰好落在已有单元格/区域引用内部或末尾 -> 点击其他单元格直接替换该引用
    for href in extract_formula_references(formula) {
        if cursor >= href.span.start && cursor <= href.span.end {
            return Some(href.span);
        }
    }

    // 情况 2：光标前最后一个非空字符是等号、左括号、逗号、冒号或运算符 -> 在光标处插入新引用
    let before = formula[lead..cursor].trim_end();
    let last_ch = before.chars().next_back()?;
    if matches!(
        last_ch,
        '=' | '(' | '（' | ',' | '，' | ';' | '+' | '-' | '*' | '/' | '^' | '&' | '<' | '>' | ':'
    ) {
        Some(cursor..cursor)
    } else {
        None
    }
}

/// 对光标所在或紧邻的单元格/区域引用执行 `F4` 绝对/相对引用循环：
/// `E6` -> `$E$6` -> `E$6` -> `$E6` -> `E6`（区域同步转换，如 `E3:E7` -> `$E$3:$E$7`）。
/// 返回 `(更新后的公式, 更新后的光标字节偏移)`。
pub fn cycle_formula_ref_abs_at(formula: &str, cursor_byte: usize) -> Option<(String, usize)> {
    let cursor = clamp_utf8_boundary(formula, cursor_byte);
    let target = extract_formula_references(formula)
        .into_iter()
        .find(|href| cursor >= href.span.start && cursor <= href.span.end)?;

    let cycled = cycle_single_or_range_ref(&target.token)?;
    let mut out = String::with_capacity(formula.len() + 4);
    out.push_str(&formula[..target.span.start]);
    out.push_str(&cycled);
    out.push_str(&formula[target.span.end..]);
    let next_cursor = target.span.start + cycled.len();
    Some((out, next_cursor))
}

/// 提交公式前的宽容规范化：
/// 1. 自动转换公式中误输的中文全角标点（`“` `”` -> `"`，字符串外的 `，` -> `,`、`（` -> `(`、`）` -> `)`）；
/// 2. 若括号未闭合且处于字符串外部，自动补齐末尾缺失的右括号 `)`（与 Excel / WPS 体验一致）。
pub fn normalize_formula_on_commit(raw: &str) -> String {
    let lead = raw.len() - raw.trim_start().len();
    if !raw[lead..].starts_with('=') {
        return raw.to_string();
    }

    let mut out = String::with_capacity(raw.len() + 4);
    let mut in_string = false;
    let mut open_parens = 0isize;

    for ch in raw.chars() {
        match ch {
            '"' | '“' | '”' => {
                in_string = !in_string;
                out.push('"');
            }
            c if in_string => {
                out.push(c);
            }
            '，' => out.push(','),
            '（' => {
                open_parens += 1;
                out.push('(');
            }
            '）' => {
                open_parens -= 1;
                out.push(')');
            }
            '(' => {
                open_parens += 1;
                out.push('(');
            }
            ')' => {
                open_parens -= 1;
                out.push(')');
            }
            other => out.push(other),
        }
    }

    if !in_string && open_parens > 0 {
        for _ in 0..open_parens {
            out.push(')');
        }
    }
    out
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

/// 判断字节是否可作为 Excel 函数名字符（字母、数字、点号、下划线）。
#[inline]
fn is_func_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'.' || b == b'_'
}

/// 将任意字节偏移安全钳制到 UTF-8 字符边界。
fn clamp_utf8_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// 对单个或区间引用执行 4 态绝对引用循环。
fn cycle_single_or_range_ref(token: &str) -> Option<String> {
    if let Some((left, right)) = token.split_once(':') {
        let (l_abs_c, l_abs_r) = parse_abs_flags(left);
        let (next_c, next_r) = next_abs_pair(l_abs_c, l_abs_r);
        let a = format_cell_with_abs(left, next_c, next_r)?;
        let b = format_cell_with_abs(right, next_c, next_r)?;
        Some(format!("{a}:{b}"))
    } else {
        let (abs_c, abs_r) = parse_abs_flags(token);
        let (next_c, next_r) = next_abs_pair(abs_c, abs_r);
        format_cell_with_abs(token, next_c, next_r)
    }
}

fn parse_abs_flags(cell_tok: &str) -> (bool, bool) {
    let bytes = cell_tok.as_bytes();
    let abs_col = bytes.first() == Some(&b'$');
    let mut i = if abs_col { 1 } else { 0 };
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
        i += 1;
    }
    let abs_row = bytes.get(i) == Some(&b'$');
    (abs_col, abs_row)
}

const fn next_abs_pair(abs_col: bool, abs_row: bool) -> (bool, bool) {
    match (abs_col, abs_row) {
        (false, false) => (true, true),   // E6 -> $E$6
        (true, true) => (false, true),    // $E$6 -> E$6
        (false, true) => (true, false),   // E$6 -> $E6
        (true, false) => (false, false),  // $E6 -> E6
    }
}

fn format_cell_with_abs(cell_tok: &str, abs_col: bool, abs_row: bool) -> Option<String> {
    let (row, col) = parse_cell_ref(cell_tok)?;
    let col_str = col_to_name(col);
    let c_prefix = if abs_col { "$" } else { "" };
    let r_prefix = if abs_row { "$" } else { "" };
    Some(format!("{c_prefix}{col_str}{r_prefix}{}", row + 1))
}
