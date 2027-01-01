//! OOXML（`.docx` / `.xlsx` `c:chartSpace`）与 OpenDocument（`.ods` `chart:chart`）图表通用解析与矢量 SVG 渲染引擎。
//!
//! 将主流办公图表（簇状/堆积柱形图、条形图、折线图、面积图、饼图、圆环图、散点图、雷达图）直接渲染为高清 SVG 字节流，
//! 供 Word 画布与电子表格画布统一复用 GPUI 原生 `ImageFormat::Svg` 硬件加速展示。

use std::f64::consts::PI;
use std::fmt::Write as _;

use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};

/// 办公软件默认 8 色主题调色板（对齐 Office 2016 / WPS 12.0 默认图表配色）。
const PALETTE: &[&str] = &[
    "#5B9BD5", "#ED7D31", "#A5A5A5", "#FFC000", "#4472C4", "#70AD47", "#255E91", "#9E480E",
];

/// 支持的图表视觉形态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChartKind {
    /// 垂直柱形图。
    #[default]
    Column,
    /// 水平条形图。
    Bar,
    /// 折线图。
    Line,
    /// 面积图。
    Area,
    /// 饼图。
    Pie,
    /// 圆环图。
    Doughnut,
    /// XY 散点图 / 气泡图。
    Scatter,
    /// 雷达图。
    Radar,
}

/// 系列堆叠方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChartGrouping {
    #[default]
    Clustered,
    Stacked,
    PercentStacked,
}

/// 单条数据系列快照。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChartSeries {
    /// 系列图例名称（如 `系列 1`）。
    pub name: String,
    /// Y 轴 / 主数值序列。
    pub values: Vec<f64>,
    /// 散点图专用 X 坐标数值序列（非散点图为空）。
    pub x_values: Vec<f64>,
    /// 显式指定的十六进制填充/线条色（无则回退调色板）。
    pub color_hex: Option<String>,
}

/// 独立于文档格式的统一图表渲染描述。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChartSpec {
    /// 图表主类型。
    pub kind: ChartKind,
    /// 簇状 / 堆叠 / 百分比堆叠模式。
    pub grouping: ChartGrouping,
    /// 图表主标题（无则不占标题高度）。
    pub title: Option<String>,
    /// 类目轴标签（如 `["类别 1", "类别 2", ...]`）。
    pub categories: Vec<String>,
    /// 全部数据系列。
    pub series: Vec<ChartSeries>,
    /// 是否显示底部图例。
    pub show_legend: bool,
}

#[inline]
fn local_name(full: &str) -> &str {
    match full.rsplit_once(':') {
        Some((_, r)) => r,
        None => full,
    }
}

/// 将 OOXML 主题颜色名称（`accent1`..`accent6`）映射为标准 Office/WPS 默认图表十六进制色。
fn map_scheme_color_hex(val: &str) -> Option<&'static str> {
    match val {
        "accent1" => Some("#5B9BD5"),
        "accent2" => Some("#ED7D31"),
        "accent3" => Some("#A5A5A5"),
        "accent4" => Some("#FFC000"),
        "accent5" => Some("#4472C4"),
        "accent6" => Some("#70AD47"),
        _ => None,
    }
}

fn attr_val(e: &quick_xml::events::BytesStart<'_>, target: &str) -> Option<String> {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == target {
            return attr
                .normalized_value(XmlVersion::default())
                .ok()
                .map(|v| v.into_owned());
        }
    }
    None
}

/// 解析 OOXML `c:chartSpace`（`.docx` `word/charts/chart*.xml` 或 `.xlsx` `xl/charts/chart*.xml`）。
pub fn parse_ooxml_chart_xml(xml: &str) -> Option<ChartSpec> {
    let mut spec = ChartSpec {
        show_legend: false,
        ..ChartSpec::default()
    };
    let mut kind_detected = false;
    let mut in_title = false;
    let mut title_parts: Vec<String> = Vec::new();
    let mut in_ser = false;
    let mut in_tx = false;
    let mut in_cat = false;
    let mut in_val = false;
    let mut in_xval = false;
    let mut in_yval = false;
    let mut in_sp_pr = false;
    let mut in_fill = false;
    let mut in_effect_or_dlbls = false;
    let mut in_text_leaf = false;
    let mut cur_pt_idx: Option<usize> = None;

    let mut cur_ser = ChartSeries::default();
    let mut cur_cat: Vec<(usize, String)> = Vec::new();
    let mut cur_val: Vec<(usize, f64)> = Vec::new();
    let mut cur_xval: Vec<(usize, f64)> = Vec::new();
    let mut text_buf = String::new();
    let mut ser_index = 0usize;

    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let ename = e.name();
                let lname = local_name(ename.as_ref());
                match lname {
                    "barChart" | "bar3DChart" if !kind_detected => {
                        spec.kind = ChartKind::Column;
                        kind_detected = true;
                    }
                    "lineChart" | "line3DChart" | "stockChart" if !kind_detected => {
                        spec.kind = ChartKind::Line;
                        kind_detected = true;
                    }
                    "areaChart" | "area3DChart" if !kind_detected => {
                        spec.kind = ChartKind::Area;
                        kind_detected = true;
                    }
                    "pieChart" | "pie3DChart" | "ofPieChart" if !kind_detected => {
                        spec.kind = ChartKind::Pie;
                        kind_detected = true;
                    }
                    "doughnutChart" if !kind_detected => {
                        spec.kind = ChartKind::Doughnut;
                        kind_detected = true;
                    }
                    "scatterChart" | "bubbleChart" if !kind_detected => {
                        spec.kind = ChartKind::Scatter;
                        kind_detected = true;
                    }
                    "radarChart" if !kind_detected => {
                        spec.kind = ChartKind::Radar;
                        kind_detected = true;
                    }
                    "legend" => spec.show_legend = true,
                    "title" if !in_ser => in_title = true,
                    "ser" => {
                        in_ser = true;
                        cur_ser = ChartSeries::default();
                        cur_cat.clear();
                        cur_val.clear();
                        cur_xval.clear();
                    }
                    "tx" if in_ser => in_tx = true,
                    "cat" if in_ser => in_cat = true,
                    "val" if in_ser => in_val = true,
                    "xVal" if in_ser => in_xval = true,
                    "yVal" if in_ser => in_yval = true,
                    "spPr" if in_ser && !in_effect_or_dlbls => in_sp_pr = true,
                    "dLbls" | "effectLst" if in_ser => in_effect_or_dlbls = true,
                    "solidFill" | "gradFill" if in_sp_pr && !in_effect_or_dlbls => in_fill = true,
                    "pt" if in_ser && (in_cat || in_val || in_xval || in_yval) => {
                        cur_pt_idx = attr_val(e, "idx").and_then(|s| s.parse::<usize>().ok());
                    }
                    "t" if in_title => {
                        in_text_leaf = true;
                        text_buf.clear();
                    }
                    "v" if in_title || (in_ser && (in_tx || in_cat || in_val || in_xval || in_yval)) => {
                        in_text_leaf = true;
                        text_buf.clear();
                    }
                    "srgbClr" if in_sp_pr && in_fill && !in_effect_or_dlbls && cur_ser.color_hex.is_none() => {
                        if let Some(hex) = attr_val(e, "val")
                            && hex.len() == 6
                        {
                            cur_ser.color_hex = Some(format!("#{hex}"));
                        }
                    }
                    "schemeClr" if in_sp_pr && in_fill && !in_effect_or_dlbls && cur_ser.color_hex.is_none() => {
                        if let Some(val) = attr_val(e, "val")
                            && let Some(hex) = map_scheme_color_hex(&val)
                        {
                            cur_ser.color_hex = Some(hex.to_string());
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(ref e)) => {
                let ename = e.name();
                let lname = local_name(ename.as_ref());
                match lname {
                    "barDir" => {
                        if attr_val(e, "val").as_deref() == Some("bar") {
                            spec.kind = ChartKind::Bar;
                        } else if matches!(spec.kind, ChartKind::Column | ChartKind::Bar) {
                            spec.kind = ChartKind::Column;
                        }
                    }
                    "grouping" => match attr_val(e, "val").as_deref() {
                        Some("stacked") => spec.grouping = ChartGrouping::Stacked,
                        Some("percentStacked") => spec.grouping = ChartGrouping::PercentStacked,
                        _ => {}
                    },
                    "srgbClr" if in_sp_pr && in_fill && !in_effect_or_dlbls && cur_ser.color_hex.is_none() => {
                        if let Some(hex) = attr_val(e, "val")
                            && hex.len() == 6
                        {
                            cur_ser.color_hex = Some(format!("#{hex}"));
                        }
                    }
                    "schemeClr" if in_sp_pr && in_fill && !in_effect_or_dlbls && cur_ser.color_hex.is_none() => {
                        if let Some(val) = attr_val(e, "val")
                            && let Some(hex) = map_scheme_color_hex(&val)
                        {
                            cur_ser.color_hex = Some(hex.to_string());
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(ref t)) if in_text_leaf => {
                text_buf.push_str(&t.xml_content(XmlVersion::default()));
            }
            Ok(Event::End(ref e)) => {
                let ename = e.name();
                let lname = local_name(ename.as_ref());
                match lname {
                    "t" | "v" if in_text_leaf => {
                        in_text_leaf = false;
                        if in_title {
                            if !text_buf.is_empty() {
                                title_parts.push(text_buf.clone());
                            }
                            text_buf.clear();
                        } else if in_ser {
                            let val_str = text_buf.trim().to_string();
                            if in_tx && !val_str.is_empty() && cur_ser.name.is_empty() {
                                cur_ser.name = val_str;
                            } else if in_cat {
                                let idx = cur_pt_idx.unwrap_or(cur_cat.len());
                                cur_cat.push((idx, val_str));
                            } else if in_val || in_yval {
                                if let Ok(num) = val_str.parse::<f64>() {
                                    let idx = cur_pt_idx.unwrap_or(cur_val.len());
                                    cur_val.push((idx, num));
                                }
                            } else if in_xval
                                && let Ok(num) = val_str.parse::<f64>()
                            {
                                let idx = cur_pt_idx.unwrap_or(cur_xval.len());
                                cur_xval.push((idx, num));
                            }
                        }
                        text_buf.clear();
                    }
                    "pt" => cur_pt_idx = None,
                    "tx" => in_tx = false,
                    "cat" => in_cat = false,
                    "val" => in_val = false,
                    "xVal" => in_xval = false,
                    "yVal" => in_yval = false,
                    "spPr" => {
                        in_sp_pr = false;
                        in_fill = false;
                    }
                    "solidFill" | "gradFill" => in_fill = false,
                    "dLbls" | "effectLst" => in_effect_or_dlbls = false,
                    "title" => in_title = false,
                    "ser" if in_ser => {
                        in_ser = false;
                        ser_index += 1;
                        if cur_ser.name.is_empty() {
                            cur_ser.name = format!("系列 {ser_index}");
                        }
                        if spec.categories.is_empty() && !cur_cat.is_empty() {
                            cur_cat.sort_by_key(|(i, _)| *i);
                            spec.categories = cur_cat.iter().map(|(_, s)| s.clone()).collect();
                        }
                        if !cur_val.is_empty() {
                            cur_val.sort_by_key(|(i, _)| *i);
                            let max_i = cur_val.last().map(|(i, _)| *i).unwrap_or(0);
                            let mut dense = vec![0.0; (max_i + 1).min(512)];
                            for (i, v) in &cur_val {
                                if *i < dense.len() {
                                    dense[*i] = *v;
                                }
                            }
                            cur_ser.values = dense;
                        }
                        if !cur_xval.is_empty() {
                            cur_xval.sort_by_key(|(i, _)| *i);
                            cur_ser.x_values = cur_xval.iter().map(|(_, v)| *v).collect();
                        }
                        if !cur_ser.values.is_empty() {
                            spec.series.push(std::mem::take(&mut cur_ser));
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    if !title_parts.is_empty() {
        let joined = title_parts.join("");
        if !joined.trim().is_empty() {
            spec.title = Some(joined.trim().to_string());
        }
    }
    if spec.series.is_empty() {
        return None;
    }
    if spec.categories.is_empty() {
        let n = spec.series.iter().map(|s| s.values.len()).max().unwrap_or(0);
        spec.categories = (1..=n).map(|i| format!("{i}")).collect();
    }
    Some(spec)
}

/// 解析 OpenDocument 图表 `Object N/content.xml`（提取 `<chart:chart>` 类型与内嵌 `<table:table>` 数据表）。
pub fn parse_ods_chart_xml(xml: &str) -> Option<ChartSpec> {
    let mut spec = ChartSpec {
        show_legend: true,
        ..ChartSpec::default()
    };
    let mut in_table = false;
    let mut in_header_rows = false;
    let mut in_cell = false;
    let mut in_p = false;
    let mut cur_row: Vec<(Option<f64>, String)> = Vec::new();
    let mut header_row: Vec<String> = Vec::new();
    let mut data_rows: Vec<Vec<(Option<f64>, String)>> = Vec::new();
    let mut cur_cell_val: Option<f64> = None;
    let mut cur_cell_text = String::new();

    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let ename = e.name();
                let lname = local_name(ename.as_ref());
                match lname {
                    "chart" => {
                        if let Some(cls) = attr_val(e, "class") {
                            spec.kind = match cls.rsplit(':').next().unwrap_or(&cls) {
                                "line" => ChartKind::Line,
                                "area" => ChartKind::Area,
                                "circle" => ChartKind::Pie,
                                "ring" => ChartKind::Doughnut,
                                "scatter" | "bubble" => ChartKind::Scatter,
                                "radar" | "filled-radar" => ChartKind::Radar,
                                _ => ChartKind::Column,
                            };
                        }
                    }
                    "table" => in_table = true,
                    "table-header-rows" if in_table => in_header_rows = true,
                    "table-row" if in_table => cur_row.clear(),
                    "table-cell" if in_table => {
                        in_cell = true;
                        cur_cell_text.clear();
                        cur_cell_val = attr_val(e, "value").and_then(|s| s.parse::<f64>().ok());
                    }
                    "p" if in_cell => in_p = true,
                    _ => {}
                }
            }
            Ok(Event::Empty(ref e)) => {
                let ename = e.name();
                if in_table && local_name(ename.as_ref()) == "table-cell" {
                    let v = attr_val(e, "value").and_then(|s| s.parse::<f64>().ok());
                    cur_row.push((v, String::new()));
                }
            }
            Ok(Event::Text(ref t)) if in_p => {
                cur_cell_text.push_str(&t.xml_content(XmlVersion::default()));
            }
            Ok(Event::End(ref e)) => {
                let ename = e.name();
                let lname = local_name(ename.as_ref());
                match lname {
                    "p" => in_p = false,
                    "table-cell" if in_cell => {
                        in_cell = false;
                        cur_row.push((cur_cell_val.take(), cur_cell_text.trim().to_string()));
                    }
                    "table-row" if in_table => {
                        if in_header_rows {
                            header_row = cur_row.iter().map(|(_, s)| s.clone()).collect();
                        } else if !cur_row.is_empty() {
                            data_rows.push(std::mem::take(&mut cur_row));
                        }
                    }
                    "table-header-rows" => in_header_rows = false,
                    "table" => in_table = false,
                    _ => {}
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    if data_rows.is_empty() {
        return None;
    }
    let col_count = data_rows.iter().map(Vec::len).max().unwrap_or(0);
    if col_count < 2 {
        return None;
    }
    for row in &data_rows {
        let cat = row
            .first()
            .map(|(v, s)| {
                if !s.is_empty() {
                    s.clone()
                } else {
                    v.map(format_tick).unwrap_or_default()
                }
            })
            .unwrap_or_default();
        spec.categories.push(cat);
    }
    for c in 1..col_count {
        let name = header_row
            .get(c)
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| format!("Series {c}"));
        let values: Vec<f64> = data_rows
            .iter()
            .map(|r| {
                r.get(c)
                    .and_then(|(v, s)| v.or_else(|| s.parse::<f64>().ok()))
                    .unwrap_or(0.0)
            })
            .collect();
        if values.iter().any(|v| v.abs() > 1e-12) {
            spec.series.push(ChartSeries {
                name,
                values,
                x_values: Vec::new(),
                color_hex: None,
            });
        }
    }
    (!spec.series.is_empty()).then_some(spec)
}

/// 将任意 [`ChartSpec`] 渲染为高清矢量 SVG 字节流（自动适配中英文字体、坐标轴刻度、网格线、图例与数值布局）。
pub fn render_chart_to_svg(spec: &ChartSpec, width_px: f32, height_px: f32) -> Vec<u8> {
    let w = (width_px.clamp(220.0, 960.0)) as f64;
    let h = (height_px.clamp(140.0, 680.0)) as f64;
    let font_fam = "Microsoft YaHei, Segoe UI, SimSun, sans-serif";

    let mut svg = String::with_capacity(4096);
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w:.0}" height="{h:.0}" viewBox="0 0 {w:.0} {h:.0}">"#
    );
    let _ = writeln!(
        svg,
        r##"<rect x="0.5" y="0.5" width="{:.1}" height="{:.1}" rx="3" fill="#FFFFFF" stroke="#D9D9D9" stroke-width="1"/>"##,
        w - 1.0,
        h - 1.0
    );

    let top_pad = if let Some(ref title) = spec.title {
        let _ = writeln!(
            svg,
            r##"<text x="{:.1}" y="26" text-anchor="middle" font-family="{font_fam}" font-size="14" font-weight="600" fill="#333333">{}</text>"##,
            w * 0.5,
            xml_escape(title)
        );
        42.0
    } else {
        18.0
    };

    let legend_h = if spec.show_legend && !spec.series.is_empty() {
        26.0
    } else {
        8.0
    };

    match spec.kind {
        ChartKind::Pie | ChartKind::Doughnut => {
            render_pie_or_doughnut(&mut svg, spec, w, h, top_pad, legend_h, font_fam);
        }
        ChartKind::Radar => {
            render_radar(&mut svg, spec, w, h, top_pad, legend_h, font_fam);
        }
        ChartKind::Bar => {
            render_horizontal_bars(&mut svg, spec, w, h, top_pad, legend_h, font_fam);
        }
        ChartKind::Scatter => {
            render_scatter(&mut svg, spec, w, h, top_pad, legend_h, font_fam);
        }
        ChartKind::Line | ChartKind::Area => {
            render_line_or_area(&mut svg, spec, w, h, top_pad, legend_h, font_fam);
        }
        ChartKind::Column => {
            render_vertical_columns(&mut svg, spec, w, h, top_pad, legend_h, font_fam);
        }
    }

    if spec.show_legend && !spec.series.is_empty() {
        let items: Vec<(&str, &str)> = if matches!(spec.kind, ChartKind::Pie | ChartKind::Doughnut)
        {
            spec.categories
                .iter()
                .enumerate()
                .take(8)
                .map(|(i, cat)| (cat.as_str(), PALETTE[i % PALETTE.len()]))
                .collect()
        } else {
            spec.series
                .iter()
                .enumerate()
                .take(8)
                .map(|(i, s)| {
                    (
                        s.name.as_str(),
                        s.color_hex
                            .as_deref()
                            .unwrap_or(PALETTE[i % PALETTE.len()]),
                    )
                })
                .collect()
        };
        let item_w = ((w - 28.0) / items.len().max(1) as f64).min(115.0);
        let total_w = item_w * items.len() as f64;
        let start_x = (w - total_w) * 0.5;
        let ly = h - 12.0;
        for (i, (label, color)) in items.iter().enumerate() {
            let x = start_x + i as f64 * item_w;
            let _ = writeln!(
                svg,
                r#"<rect x="{:.1}" y="{:.1}" width="9" height="9" rx="1" fill="{color}"/>"#,
                x,
                ly - 7.5
            );
            let _ = writeln!(
                svg,
                r##"<text x="{:.1}" y="{:.1}" font-family="{font_fam}" font-size="10" fill="#595959">{}</text>"##,
                x + 13.0,
                ly,
                xml_escape(&truncate_label(label, 12))
            );
        }
    }

    svg.push_str("</svg>");
    svg.into_bytes()
}

fn series_color(spec: &ChartSpec, idx: usize) -> &str {
    spec.series
        .get(idx)
        .and_then(|s| s.color_hex.as_deref())
        .unwrap_or(PALETTE[idx % PALETTE.len()])
}

fn compute_nice_scale(raw_min: f64, raw_max: f64) -> (f64, f64, f64) {
    let min_v = raw_min.min(0.0);
    let mut max_v = raw_max.max(0.0);
    if (max_v - min_v).abs() < 1e-9 {
        max_v = min_v + 1.0;
    }
    let range = max_v - min_v;
    let rough_step = range / 5.0;
    let mag = 10.0_f64.powf(rough_step.abs().log10().floor());
    let norm = rough_step / mag;
    let nice_norm = if norm <= 1.0 {
        1.0
    } else if norm <= 2.0 {
        2.0
    } else if norm <= 5.0 {
        5.0
    } else {
        10.0
    };
    let step = (nice_norm * mag).max(1e-6);
    let nice_min = (min_v / step).floor() * step;
    let nice_max = (max_v / step).ceil() * step;
    (nice_min, nice_max, step)
}

fn value_bounds(spec: &ChartSpec) -> (f64, f64) {
    let n_cat = spec
        .categories
        .len()
        .max(spec.series.iter().map(|s| s.values.len()).max().unwrap_or(1));
    if matches!(spec.grouping, ChartGrouping::PercentStacked) {
        return (0.0, 100.0);
    }
    if matches!(spec.grouping, ChartGrouping::Stacked) {
        let mut lo = 0.0f64;
        let mut hi = 0.0f64;
        for c in 0..n_cat {
            let mut pos_sum = 0.0;
            let mut neg_sum = 0.0;
            for s in &spec.series {
                let v = s.values.get(c).copied().unwrap_or(0.0);
                if v >= 0.0 {
                    pos_sum += v;
                } else {
                    neg_sum += v;
                }
            }
            hi = hi.max(pos_sum);
            lo = lo.min(neg_sum);
        }
        return (lo, hi);
    }
    let mut lo = 0.0f64;
    let mut hi = 0.0f64;
    for s in &spec.series {
        for &v in &s.values {
            if v.is_finite() {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
    }
    (lo, hi)
}

fn render_vertical_columns(
    svg: &mut String,
    spec: &ChartSpec,
    w: f64,
    h: f64,
    top_pad: f64,
    legend_h: f64,
    font_fam: &str,
) {
    let left_pad = 48.0;
    let right_pad = 18.0;
    let bottom_pad = legend_h + 26.0;
    let plot_w = (w - left_pad - right_pad).max(60.0);
    let plot_h = (h - top_pad - bottom_pad).max(50.0);

    let (raw_min, raw_max) = value_bounds(spec);
    let (v_min, v_max, step) = compute_nice_scale(raw_min, raw_max);
    let v_span = (v_max - v_min).max(1e-6);
    let y_of = |v: f64| top_pad + plot_h * (1.0 - (v - v_min) / v_span);

    let mut tick = v_min;
    let mut guard = 0;
    while tick <= v_max + step * 0.01 && guard < 12 {
        let y = y_of(tick);
        let _ = writeln!(
            svg,
            r##"<line x1="{left_pad:.1}" y1="{y:.1}" x2="{:.1}" y2="{y:.1}" stroke="#E5E7EB" stroke-width="1"/>"##,
            left_pad + plot_w
        );
        let _ = writeln!(
            svg,
            r##"<text x="{:.1}" y="{:.1}" text-anchor="end" font-family="{font_fam}" font-size="10" fill="#666666">{}</text>"##,
            left_pad - 6.0,
            y + 3.5,
            format_tick(tick)
        );
        tick += step;
        guard += 1;
    }

    let n_cat = spec
        .categories
        .len()
        .max(spec.series.iter().map(|s| s.values.len()).max().unwrap_or(1));
    let n_ser = spec.series.len().max(1);
    let cat_w = plot_w / n_cat as f64;
    let zero_y = y_of(0.0);

    for c in 0..n_cat {
        let cx = left_pad + c as f64 * cat_w;
        if matches!(
            spec.grouping,
            ChartGrouping::Stacked | ChartGrouping::PercentStacked
        ) {
            let bw = (cat_w * 0.56).clamp(6.0, 48.0);
            let bx = cx + (cat_w - bw) * 0.5;
            let total_abs: f64 = spec
                .series
                .iter()
                .map(|s| s.values.get(c).copied().unwrap_or(0.0).abs())
                .sum::<f64>()
                .max(1e-9);
            let mut pos_acc = 0.0;
            let mut neg_acc = 0.0;
            for s_idx in 0..n_ser {
                let raw_v = spec.series[s_idx].values.get(c).copied().unwrap_or(0.0);
                let v = if spec.grouping == ChartGrouping::PercentStacked {
                    raw_v.abs() / total_abs * 100.0
                } else {
                    raw_v
                };
                let (y0, y1) = if v >= 0.0 {
                    let top = y_of(pos_acc + v);
                    let bot = y_of(pos_acc);
                    pos_acc += v;
                    (top, bot)
                } else {
                    let top = y_of(neg_acc);
                    let bot = y_of(neg_acc + v);
                    neg_acc += v;
                    (top, bot)
                };
                let bh = (y1 - y0).abs().max(0.5);
                let _ = writeln!(
                    svg,
                    r#"<rect x="{bx:.1}" y="{:.1}" width="{bw:.1}" height="{bh:.1}" fill="{}"/>"#,
                    y0.min(y1),
                    series_color(spec, s_idx)
                );
            }
        } else {
            let group_w = cat_w * 0.72;
            let gap = 2.0_f64.min(group_w * 0.06);
            let bw = ((group_w - gap * (n_ser.saturating_sub(1)) as f64) / n_ser as f64)
                .clamp(3.0, 36.0);
            let actual_gw = bw * n_ser as f64 + gap * (n_ser.saturating_sub(1)) as f64;
            let gx = cx + (cat_w - actual_gw) * 0.5;
            for s_idx in 0..n_ser {
                let v = spec.series[s_idx].values.get(c).copied().unwrap_or(0.0);
                let vy = y_of(v);
                let top = vy.min(zero_y);
                let bh = (vy - zero_y).abs().max(0.5);
                let bx = gx + s_idx as f64 * (bw + gap);
                let _ = writeln!(
                    svg,
                    r#"<rect x="{bx:.1}" y="{top:.1}" width="{bw:.1}" height="{bh:.1}" fill="{}"/>"#,
                    series_color(spec, s_idx)
                );
            }
        }

        let label_step = (n_cat / 10).max(1);
        if c % label_step == 0
            && let Some(cat_label) = spec.categories.get(c)
        {
            let _ = writeln!(
                svg,
                r##"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-family="{font_fam}" font-size="10" fill="#595959">{}</text>"##,
                cx + cat_w * 0.5,
                top_pad + plot_h + 15.0,
                xml_escape(&truncate_label(cat_label, 12))
            );
        }
    }

    let _ = writeln!(
        svg,
        r##"<line x1="{left_pad:.1}" y1="{zero_y:.1}" x2="{:.1}" y2="{zero_y:.1}" stroke="#BFBFBF" stroke-width="1"/>"##,
        left_pad + plot_w
    );
}

fn render_horizontal_bars(
    svg: &mut String,
    spec: &ChartSpec,
    w: f64,
    h: f64,
    top_pad: f64,
    legend_h: f64,
    font_fam: &str,
) {
    let left_pad = 72.0;
    let right_pad = 22.0;
    let bottom_pad = legend_h + 24.0;
    let plot_w = (w - left_pad - right_pad).max(60.0);
    let plot_h = (h - top_pad - bottom_pad).max(50.0);

    let (raw_min, raw_max) = value_bounds(spec);
    let (v_min, v_max, step) = compute_nice_scale(raw_min, raw_max);
    let v_span = (v_max - v_min).max(1e-6);
    let x_of = |v: f64| left_pad + plot_w * ((v - v_min) / v_span);

    let mut tick = v_min;
    let mut guard = 0;
    while tick <= v_max + step * 0.01 && guard < 12 {
        let x = x_of(tick);
        let _ = writeln!(
            svg,
            r##"<line x1="{x:.1}" y1="{top_pad:.1}" x2="{x:.1}" y2="{:.1}" stroke="#E5E7EB" stroke-width="1"/>"##,
            top_pad + plot_h
        );
        let _ = writeln!(
            svg,
            r##"<text x="{x:.1}" y="{:.1}" text-anchor="middle" font-family="{font_fam}" font-size="10" fill="#666666">{}</text>"##,
            top_pad + plot_h + 14.0,
            format_tick(tick)
        );
        tick += step;
        guard += 1;
    }

    let n_cat = spec
        .categories
        .len()
        .max(spec.series.iter().map(|s| s.values.len()).max().unwrap_or(1));
    let n_ser = spec.series.len().max(1);
    let cat_h = plot_h / n_cat as f64;
    let zero_x = x_of(0.0);

    for c in 0..n_cat {
        // OOXML 水平条形图默认自下而上排布类目（类别 4 在顶，类别 1 在底）
        let row_pos = n_cat - 1 - c;
        let cy = top_pad + row_pos as f64 * cat_h;
        let group_h = cat_h * 0.68;
        let bh = (group_h / n_ser as f64).clamp(4.0, 26.0);
        let gy = cy + (cat_h - bh * n_ser as f64) * 0.5;
        for s_idx in 0..n_ser {
            let v = spec.series[s_idx].values.get(c).copied().unwrap_or(0.0);
            let vx = x_of(v);
            let left = vx.min(zero_x);
            let bw = (vx - zero_x).abs().max(0.5);
            let by = gy + s_idx as f64 * bh;
            let _ = writeln!(
                svg,
                r#"<rect x="{left:.1}" y="{by:.1}" width="{bw:.1}" height="{:.1}" fill="{}"/>"#,
                (bh - 1.0).max(2.0),
                series_color(spec, s_idx)
            );
        }
        if let Some(cat_label) = spec.categories.get(c) {
            let _ = writeln!(
                svg,
                r##"<text x="{:.1}" y="{:.1}" text-anchor="end" font-family="{font_fam}" font-size="10" fill="#595959">{}</text>"##,
                left_pad - 6.0,
                cy + cat_h * 0.5 + 3.5,
                xml_escape(&truncate_label(cat_label, 10))
            );
        }
    }

    let _ = writeln!(
        svg,
        r##"<line x1="{zero_x:.1}" y1="{top_pad:.1}" x2="{zero_x:.1}" y2="{:.1}" stroke="#BFBFBF" stroke-width="1"/>"##,
        top_pad + plot_h
    );
}

fn render_line_or_area(
    svg: &mut String,
    spec: &ChartSpec,
    w: f64,
    h: f64,
    top_pad: f64,
    legend_h: f64,
    font_fam: &str,
) {
    let left_pad = 48.0;
    let right_pad = 18.0;
    let bottom_pad = legend_h + 26.0;
    let plot_w = (w - left_pad - right_pad).max(60.0);
    let plot_h = (h - top_pad - bottom_pad).max(50.0);

    let (raw_min, raw_max) = value_bounds(spec);
    let (v_min, v_max, step) = compute_nice_scale(raw_min, raw_max);
    let v_span = (v_max - v_min).max(1e-6);
    let y_of = |v: f64| top_pad + plot_h * (1.0 - (v - v_min) / v_span);

    let mut tick = v_min;
    let mut guard = 0;
    while tick <= v_max + step * 0.01 && guard < 12 {
        let y = y_of(tick);
        let _ = writeln!(
            svg,
            r##"<line x1="{left_pad:.1}" y1="{y:.1}" x2="{:.1}" y2="{y:.1}" stroke="#E5E7EB" stroke-width="1"/>"##,
            left_pad + plot_w
        );
        let _ = writeln!(
            svg,
            r##"<text x="{:.1}" y="{:.1}" text-anchor="end" font-family="{font_fam}" font-size="10" fill="#666666">{}</text>"##,
            left_pad - 6.0,
            y + 3.5,
            format_tick(tick)
        );
        tick += step;
        guard += 1;
    }

    let n_cat = spec
        .categories
        .len()
        .max(spec.series.iter().map(|s| s.values.len()).max().unwrap_or(1));
    let x_of_idx = |i: usize| {
        if n_cat <= 1 {
            left_pad + plot_w * 0.5
        } else {
            left_pad + plot_w * ((i as f64 + 0.5) / n_cat as f64)
        }
    };
    let base_y = y_of(0.0).min(top_pad + plot_h);

    for (s_idx, s) in spec.series.iter().enumerate() {
        let color = series_color(spec, s_idx);
        let mut pts = String::new();
        let mut first_x = left_pad;
        let mut last_x = left_pad;
        for (i, &v) in s.values.iter().enumerate() {
            let x = x_of_idx(i);
            let y = y_of(v);
            if i == 0 {
                first_x = x;
            }
            last_x = x;
            let _ = write!(pts, "{x:.1},{y:.1} ");
        }
        if spec.kind == ChartKind::Area && !s.values.is_empty() {
            let _ = writeln!(
                svg,
                r#"<polygon points="{first_x:.1},{base_y:.1} {pts}{last_x:.1},{base_y:.1}" fill="{color}" fill-opacity="0.32"/>"#
            );
        }
        let _ = writeln!(
            svg,
            r#"<polyline fill="none" stroke="{color}" stroke-width="2.2" stroke-linejoin="round" stroke-linecap="round" points="{pts}"/>"#
        );
        if s.values.len() <= 24 {
            for (i, &v) in s.values.iter().enumerate() {
                let _ = writeln!(
                    svg,
                    r#"<circle cx="{:.1}" cy="{:.1}" r="2.6" fill="{color}"/>"#,
                    x_of_idx(i),
                    y_of(v)
                );
            }
        }
    }

    let label_step = (n_cat / 10).max(1);
    for (c, cat_label) in spec.categories.iter().enumerate() {
        if c % label_step == 0 {
            let _ = writeln!(
                svg,
                r##"<text x="{:.1}" y="{:.1}" text-anchor="middle" font-family="{font_fam}" font-size="10" fill="#595959">{}</text>"##,
                x_of_idx(c),
                top_pad + plot_h + 15.0,
                xml_escape(&truncate_label(cat_label, 12))
            );
        }
    }
}

fn render_pie_or_doughnut(
    svg: &mut String,
    spec: &ChartSpec,
    w: f64,
    h: f64,
    top_pad: f64,
    legend_h: f64,
    font_fam: &str,
) {
    let Some(first) = spec.series.first() else {
        return;
    };
    let total: f64 = first.values.iter().map(|v| v.abs()).sum();
    if total <= 1e-9 {
        return;
    }
    let avail_h = (h - top_pad - legend_h - 10.0).max(50.0);
    let r = (avail_h * 0.45).min((w - 40.0) * 0.38).max(24.0);
    let cx = w * 0.5;
    let cy = top_pad + avail_h * 0.5;
    let mut start_angle = -PI / 2.0;

    for (i, &raw_v) in first.values.iter().enumerate() {
        let v = raw_v.abs();
        if v <= 1e-9 {
            continue;
        }
        let sweep = (v / total) * 2.0 * PI;
        let end_angle = start_angle + sweep;
        let color = PALETTE[i % PALETTE.len()];

        if sweep >= 2.0 * PI - 1e-4 {
            let _ = writeln!(
                svg,
                r##"<circle cx="{cx:.1}" cy="{cy:.1}" r="{r:.1}" fill="{color}" stroke="#FFFFFF" stroke-width="1.5"/>"##
            );
        } else {
            let x1 = cx + r * start_angle.cos();
            let y1 = cy + r * start_angle.sin();
            let x2 = cx + r * end_angle.cos();
            let y2 = cy + r * end_angle.sin();
            let large_arc = if sweep > PI { 1 } else { 0 };
            let _ = writeln!(
                svg,
                r##"<path d="M {cx:.1} {cy:.1} L {x1:.1} {y1:.1} A {r:.1} {r:.1} 0 {large_arc} 1 {x2:.1} {y2:.1} Z" fill="{color}" stroke="#FFFFFF" stroke-width="1.5"/>"##
            );
        }

        let pct = (v / total * 100.0).round() as i32;
        if pct >= 6 {
            let mid = start_angle + sweep * 0.5;
            let lr = if spec.kind == ChartKind::Doughnut {
                r * 0.74
            } else {
                r * 0.62
            };
            let lx = cx + lr * mid.cos();
            let ly = cy + lr * mid.sin() + 3.5;
            let _ = writeln!(
                svg,
                r##"<text x="{lx:.1}" y="{ly:.1}" text-anchor="middle" font-family="{font_fam}" font-size="10" font-weight="600" fill="#FFFFFF">{pct}%</text>"##
            );
        }
        start_angle = end_angle;
    }

    if spec.kind == ChartKind::Doughnut {
        let _ = writeln!(
            svg,
            r##"<circle cx="{cx:.1}" cy="{cy:.1}" r="{:.1}" fill="#FFFFFF"/>"##,
            r * 0.48
        );
    }
}

fn render_scatter(
    svg: &mut String,
    spec: &ChartSpec,
    w: f64,
    h: f64,
    top_pad: f64,
    legend_h: f64,
    font_fam: &str,
) {
    let left_pad = 48.0;
    let right_pad = 18.0;
    let bottom_pad = legend_h + 24.0;
    let plot_w = (w - left_pad - right_pad).max(60.0);
    let plot_h = (h - top_pad - bottom_pad).max(50.0);

    let mut x_lo = f64::INFINITY;
    let mut x_hi = f64::NEG_INFINITY;
    let mut y_lo = 0.0f64;
    let mut y_hi = 0.0f64;
    for s in &spec.series {
        for (i, &yv) in s.values.iter().enumerate() {
            let xv = s.x_values.get(i).copied().unwrap_or((i + 1) as f64);
            x_lo = x_lo.min(xv);
            x_hi = x_hi.max(xv);
            y_lo = y_lo.min(yv);
            y_hi = y_hi.max(yv);
        }
    }
    if !x_lo.is_finite() {
        return;
    }
    let (xn_min, xn_max, x_step) = compute_nice_scale(x_lo.min(0.0), x_hi);
    let (yn_min, yn_max, y_step) = compute_nice_scale(y_lo, y_hi);
    let x_of = |v: f64| left_pad + plot_w * ((v - xn_min) / (xn_max - xn_min).max(1e-6));
    let y_of = |v: f64| top_pad + plot_h * (1.0 - (v - yn_min) / (yn_max - yn_min).max(1e-6));

    let mut yt = yn_min;
    let mut g = 0;
    while yt <= yn_max + y_step * 0.01 && g < 12 {
        let y = y_of(yt);
        let _ = writeln!(
            svg,
            r##"<line x1="{left_pad:.1}" y1="{y:.1}" x2="{:.1}" y2="{y:.1}" stroke="#E5E7EB" stroke-width="1"/>"##,
            left_pad + plot_w
        );
        let _ = writeln!(
            svg,
            r##"<text x="{:.1}" y="{:.1}" text-anchor="end" font-family="{font_fam}" font-size="10" fill="#666666">{}</text>"##,
            left_pad - 6.0,
            y + 3.5,
            format_tick(yt)
        );
        yt += y_step;
        g += 1;
    }
    let mut xt = xn_min;
    g = 0;
    while xt <= xn_max + x_step * 0.01 && g < 12 {
        let x = x_of(xt);
        let _ = writeln!(
            svg,
            r##"<text x="{x:.1}" y="{:.1}" text-anchor="middle" font-family="{font_fam}" font-size="10" fill="#666666">{}</text>"##,
            top_pad + plot_h + 14.0,
            format_tick(xt)
        );
        xt += x_step;
        g += 1;
    }

    for (s_idx, s) in spec.series.iter().enumerate() {
        let color = series_color(spec, s_idx);
        for (i, &yv) in s.values.iter().enumerate() {
            let xv = s.x_values.get(i).copied().unwrap_or((i + 1) as f64);
            let _ = writeln!(
                svg,
                r##"<circle cx="{:.1}" cy="{:.1}" r="3.6" fill="{color}" fill-opacity="0.85" stroke="#FFFFFF" stroke-width="0.8"/>"##,
                x_of(xv),
                y_of(yv)
            );
        }
    }
}

fn render_radar(
    svg: &mut String,
    spec: &ChartSpec,
    w: f64,
    h: f64,
    top_pad: f64,
    legend_h: f64,
    font_fam: &str,
) {
    let n = spec
        .categories
        .len()
        .max(spec.series.iter().map(|s| s.values.len()).max().unwrap_or(3))
        .max(3);
    let avail_h = (h - top_pad - legend_h - 14.0).max(60.0);
    let r = (avail_h * 0.40).min((w - 80.0) * 0.36).max(24.0);
    let cx = w * 0.5;
    let cy = top_pad + avail_h * 0.5;
    let (_, raw_max) = value_bounds(spec);
    let max_v = raw_max.max(1.0);

    for ring in 1..=4 {
        let rr = r * (ring as f64 / 4.0);
        let mut pts = String::new();
        for i in 0..n {
            let a = -PI / 2.0 + 2.0 * PI * (i as f64 / n as f64);
            let _ = write!(pts, "{:.1},{:.1} ", cx + rr * a.cos(), cy + rr * a.sin());
        }
        let _ = writeln!(
            svg,
            r##"<polygon points="{pts}" fill="none" stroke="#E5E7EB" stroke-width="1"/>"##
        );
    }

    for i in 0..n {
        let a = -PI / 2.0 + 2.0 * PI * (i as f64 / n as f64);
        let x2 = cx + r * a.cos();
        let y2 = cy + r * a.sin();
        let _ = writeln!(
            svg,
            r##"<line x1="{cx:.1}" y1="{cy:.1}" x2="{x2:.1}" y2="{y2:.1}" stroke="#E5E7EB" stroke-width="1"/>"##
        );
        if let Some(cat) = spec.categories.get(i) {
            let lx = cx + (r + 14.0) * a.cos();
            let ly = cy + (r + 14.0) * a.sin() + 3.5;
            let _ = writeln!(
                svg,
                r##"<text x="{lx:.1}" y="{ly:.1}" text-anchor="middle" font-family="{font_fam}" font-size="10" fill="#595959">{}</text>"##,
                xml_escape(&truncate_label(cat, 10))
            );
        }
    }

    for (s_idx, s) in spec.series.iter().enumerate() {
        let color = series_color(spec, s_idx);
        let mut pts = String::new();
        for i in 0..n {
            let v = s.values.get(i).copied().unwrap_or(0.0).clamp(0.0, max_v);
            let rr = r * (v / max_v);
            let a = -PI / 2.0 + 2.0 * PI * (i as f64 / n as f64);
            let _ = write!(pts, "{:.1},{:.1} ", cx + rr * a.cos(), cy + rr * a.sin());
        }
        let _ = writeln!(
            svg,
            r#"<polygon points="{pts}" fill="{color}" fill-opacity="0.22" stroke="{color}" stroke-width="2"/>"#
        );
    }
}

fn format_tick(v: f64) -> String {
    if (v - v.round()).abs() < 1e-6 {
        format!("{:.0}", v)
    } else if v.abs() >= 10.0 {
        format!("{:.1}", v)
    } else {
        format!("{:.2}", v)
    }
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}
