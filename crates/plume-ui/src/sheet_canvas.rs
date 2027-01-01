//! 高性能 GPU 虚拟化无限电子表格画布：支持 4 象限冻结窗格裁剪、合并单元格、条件格式数据条、公式引用彩色高亮、自动筛选箭头与智能填充柄。

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, BorderStyle, Bounds, ContentMask, FontStyle, FontWeight, Hsla, Pixels, Point, Rgba,
    SharedString, TextAlign, TextRun, UnderlineStyle, Window, canvas, fill, font, point,
    prelude::*, px, quad, rgb, rgba, size,
};
use plume_core::{BorderEdge, BorderLineStyle, Borders, HorizontalAlign, VerticalAlign};
use plume_io::col_to_name;
use plume_sheet::{
    AutoFilterState, CellCoord, CellRange, CellRenderData, DEFAULT_COL_WIDTH_PX,
    DEFAULT_ROW_HEIGHT_PX, FormulaRefHighlight, MAX_COLS, MAX_ROWS, MergedRegion, SheetDocument,
    SheetViewMode, SheetVisualTheme,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::theme::{OfficeTheme, color_rgb_to_hsla};

/// 左侧行号标题栏逻辑宽度（像素）。
pub const ROW_HEADER_WIDTH: f32 = 46.0;

/// 顶部列字母标题栏逻辑高度（像素）。
pub const COL_HEADER_HEIGHT: f32 = 24.0;

/// 公式彩色引用高亮调色板（6 组高对比度配色：边框/文字色, 柔光填充色）。
pub const FORMULA_REF_PALETTE: [(u32, u32); 6] = [
    (0x2563EB, 0x2563EB1F), // 蓝
    (0xD97706, 0xD977061F), // 橙
    (0x7C3AED, 0x7C3AED1F), // 紫
    (0x0D9488, 0x0D94881F), // 青
    (0xDC2626, 0xDC26261F), // 红
    (0x16A34A, 0x16A34A1F), // 绿
];

/// 拖拽表头列宽或行高分隔线时的实时辅助指示线坐标（相对画布左上角）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResizeGuide {
    /// 列宽调整垂直辅助线（画布局部 X 坐标）。
    Col { x: f32 },
    /// 行高调整水平辅助线（画布局部 Y 坐标）。
    Row { y: f32 },
}

/// 单帧可见视口几何快照（含 4 象限冻结窗格分界与填充柄/筛选按钮/行列调宽命中框）。
#[derive(Debug, Clone, Default)]
pub struct GridLayoutSnapshot {
    /// 画布在窗口中的绝对边界。
    pub bounds: Bounds<Pixels>,
    /// 本帧左侧行号标题栏实际占用宽度（隐藏行号列标时为 `0.0`）。
    pub row_header_w: f32,
    /// 本帧顶部列标实际占用高度（隐藏行号列标时为 `0.0`）。
    pub col_header_h: f32,
    /// 冻结列分界 X 坐标（相对画布左边缘，无冻结列时等于 `row_header_w`）。
    pub freeze_x: f32,
    /// 冻结行分界 Y 坐标（相对画布上边缘，无冻结行时等于 `COL_HEADER_HEIGHT`）。
    pub freeze_y: f32,
    /// 冻结列区间 `(列索引, 相对左边界, 相对右边界)`。
    pub frozen_col_spans: Vec<(u32, f32, f32)>,
    /// 可滚动可见列区间 `(列索引, 相对左边界, 相对右边界)`。
    pub scroll_col_spans: Vec<(u32, f32, f32)>,
    /// 冻结行区间 `(行索引, 相对上边界, 相对下边界)`。
    pub frozen_row_spans: Vec<(u32, f32, f32)>,
    /// 可滚动可见行区间 `(行索引, 相对上边界, 相对下边界)`。
    pub scroll_row_spans: Vec<(u32, f32, f32)>,
    /// 合并所有可见列（兼容查询）。
    pub col_spans: Vec<(u32, f32, f32)>,
    /// 合并所有可见行（兼容查询）。
    pub row_spans: Vec<(u32, f32, f32)>,
    /// 活动单元格在画布内的局部矩形 `(x, y, w, h)`。
    pub active_cell_rect: Option<(f32, f32, f32, f32)>,
    /// 右下角绿色填充柄的局部矩形 `(x, y, w, h)`。
    pub fill_handle_rect: Option<(f32, f32, f32, f32)>,
    /// 自动筛选表头下拉按钮命中框 `(列索引, x, y, w, h)`。
    pub filter_buttons: Vec<(u32, f32, f32, f32, f32)>,
}

impl GridLayoutSnapshot {
    /// 将窗口绝对鼠标坐标命中测试为表格单元格坐标（完整支持 4 象限冻结窗格与隐藏行号列标）。
    pub fn hit_test_cell(&self, pos: Point<Pixels>) -> Option<CellCoord> {
        let lx = f32::from(pos.x - self.bounds.left());
        let ly = f32::from(pos.y - self.bounds.top());
        if lx < self.row_header_w || ly < self.col_header_h {
            return None;
        }
        let col = self.hit_col_at_x(lx)?;
        let row = self.hit_row_at_y(ly)?;
        Some(CellCoord::new(row, col))
    }

    /// 根据画布局部 X 坐标命中列索引（冻结列优先）。
    fn hit_col_at_x(&self, lx: f32) -> Option<u32> {
        if !self.frozen_col_spans.is_empty() && lx < self.freeze_x {
            return self
                .frozen_col_spans
                .iter()
                .find(|(_, x0, x1)| lx >= *x0 && lx < *x1)
                .map(|(c, _, _)| *c);
        }
        let list = if self.scroll_col_spans.is_empty() {
            &self.col_spans
        } else {
            &self.scroll_col_spans
        };
        list.iter()
            .find(|(_, x0, x1)| lx >= *x0 && lx < *x1)
            .map(|(c, _, _)| *c)
    }

    /// 根据画布局部 Y 坐标命中行索引（冻结行优先）。
    fn hit_row_at_y(&self, ly: f32) -> Option<u32> {
        if !self.frozen_row_spans.is_empty() && ly < self.freeze_y {
            return self
                .frozen_row_spans
                .iter()
                .find(|(_, y0, y1)| ly >= *y0 && ly < *y1)
                .map(|(r, _, _)| *r);
        }
        let list = if self.scroll_row_spans.is_empty() {
            &self.row_spans
        } else {
            &self.scroll_row_spans
        };
        list.iter()
            .find(|(_, y0, y1)| ly >= *y0 && ly < *y1)
            .map(|(r, _, _)| *r)
    }

    /// 判断鼠标是否点击在列标题右侧分隔线上（±4.5px 抓握区），命中返回 `(列索引, 当前缩放后列宽)`。
    pub fn hit_test_col_resize(&self, pos: Point<Pixels>) -> Option<(u32, f32)> {
        if self.col_header_h <= 0.0 {
            return None;
        }
        let lx = f32::from(pos.x - self.bounds.left());
        let ly = f32::from(pos.y - self.bounds.top());
        if lx < self.row_header_w || ly < 0.0 || ly >= self.col_header_h {
            return None;
        }
        const TOL: f32 = 4.5;
        for &(c, x0, x1) in &self.frozen_col_spans {
            if (lx - x1).abs() <= TOL {
                return Some((c, (x1 - x0).max(16.0)));
            }
        }
        let list = if self.scroll_col_spans.is_empty() {
            &self.col_spans
        } else {
            &self.scroll_col_spans
        };
        for &(c, x0, x1) in list {
            if x1 >= self.freeze_x - TOL && (lx - x1).abs() <= TOL {
                return Some((c, (x1 - x0).max(16.0)));
            }
        }
        None
    }

    /// 判断鼠标是否点击在行号标题底部分隔线上（±4.5px 抓握区），命中返回 `(行索引, 当前缩放后行高)`。
    pub fn hit_test_row_resize(&self, pos: Point<Pixels>) -> Option<(u32, f32)> {
        if self.row_header_w <= 0.0 {
            return None;
        }
        let lx = f32::from(pos.x - self.bounds.left());
        let ly = f32::from(pos.y - self.bounds.top());
        if lx < 0.0 || lx >= self.row_header_w || ly < self.col_header_h {
            return None;
        }
        const TOL: f32 = 4.5;
        for &(r, y0, y1) in &self.frozen_row_spans {
            if (ly - y1).abs() <= TOL {
                return Some((r, (y1 - y0).max(14.0)));
            }
        }
        let list = if self.scroll_row_spans.is_empty() {
            &self.row_spans
        } else {
            &self.scroll_row_spans
        };
        for &(r, y0, y1) in list {
            if y1 >= self.freeze_y - TOL && (ly - y1).abs() <= TOL {
                return Some((r, (y1 - y0).max(14.0)));
            }
        }
        None
    }

    /// 判断鼠标是否点击在列标题上。
    pub fn hit_test_col_header(&self, pos: Point<Pixels>) -> Option<u32> {
        if self.col_header_h <= 0.0 {
            return None;
        }
        let lx = f32::from(pos.x - self.bounds.left());
        let ly = f32::from(pos.y - self.bounds.top());
        if lx < self.row_header_w || ly < 0.0 || ly >= self.col_header_h {
            return None;
        }
        self.hit_col_at_x(lx)
    }

    /// 判断鼠标是否点击在行标题上。
    pub fn hit_test_row_header(&self, pos: Point<Pixels>) -> Option<u32> {
        if self.row_header_w <= 0.0 {
            return None;
        }
        let lx = f32::from(pos.x - self.bounds.left());
        let ly = f32::from(pos.y - self.bounds.top());
        if lx < 0.0 || lx >= self.row_header_w || ly < self.col_header_h {
            return None;
        }
        self.hit_row_at_y(ly)
    }

    /// 判断鼠标是否命中活动选区右下角的智能填充柄（带 4px 友好抓握容差）。
    pub fn hit_test_fill_handle(&self, pos: Point<Pixels>) -> bool {
        let Some((hx, hy, hw, hh)) = self.fill_handle_rect else {
            return false;
        };
        let lx = f32::from(pos.x - self.bounds.left());
        let ly = f32::from(pos.y - self.bounds.top());
        lx >= hx - 4.0 && lx <= hx + hw + 4.0 && ly >= hy - 4.0 && ly <= hy + hh + 4.0
    }

    /// 判断鼠标是否点击在某个自动筛选表头下拉箭头上，命中则返回列索引。
    pub fn hit_test_filter_button(&self, pos: Point<Pixels>) -> Option<u32> {
        let lx = f32::from(pos.x - self.bounds.left());
        let ly = f32::from(pos.y - self.bounds.top());
        self.filter_buttons
            .iter()
            .find(|(_, x, y, w, h)| lx >= *x && lx <= *x + *w && ly >= *y && ly <= *y + *h)
            .map(|(c, _, _, _, _)| *c)
    }
}

/// 单帧绘制数据包（仅采样冻结区 + 可见滚动区单元格，O(可见单元格) 保持 120 FPS）。
pub struct SheetPaintPayload {
    pub theme: OfficeTheme,
    pub active_cell: CellCoord,
    pub selection: CellRange,
    pub zoom: f32,
    pub show_gridlines: bool,
    pub show_headers: bool,
    pub reading_mode: bool,
    pub show_comments: bool,
    pub view_mode: SheetViewMode,
    pub visual_theme: SheetVisualTheme,
    pub comments: FxHashMap<(u32, u32), String>,
    pub print_area: Option<CellRange>,
    pub page_break_rows: Vec<u32>,
    pub frozen_rows: u32,
    pub frozen_cols: u32,
    /// 冻结列 `(列索引, 缩放列宽)`。
    pub frozen_col_widths: Vec<(u32, f32)>,
    /// 可滚动可见列 `(列索引, 缩放列宽)`。
    pub scroll_col_widths: Vec<(u32, f32)>,
    /// 冻结行 `(行索引, 缩放行高)`。
    pub frozen_row_heights: Vec<(u32, f32)>,
    /// 可滚动可见行 `(行索引, 缩放行高)`。
    pub scroll_row_heights: Vec<(u32, f32)>,
    /// 兼容旧接口的可见行列表（冻结行 + 滚动行）。
    pub row_heights: Vec<(u32, f32)>,
    /// 可见单元格渲染数据映射 `(row, col) -> CellRenderData`。
    pub cell_map: FxHashMap<(u32, u32), CellRenderData>,
    /// 当前视口相交的合并单元格列表（已按视口裁剪）。
    pub merged_regions: Vec<MergedRegion>,
    /// 视口内归属于合并单元格的 `(row, col)` 快速 O(1) 判定集合。
    pub merged_cell_set: FxHashSet<(u32, u32)>,
    /// 自动筛选状态（用于绘制表头筛选箭头）。
    pub auto_filter: Option<AutoFilterState>,
    /// 公式编辑期间需要高亮的彩色引用列表。
    pub formula_refs: Vec<FormulaRefHighlight>,
    /// 智能填充柄拖拽过程中的虚线预览目标区域。
    pub fill_preview: Option<CellRange>,
    /// 拖拽表头调整列宽/行高时的实时虚线辅助线。
    pub resize_guide: Option<ResizeGuide>,
    /// Excel 查找面板打开时的命中单元格坐标列表（用于画布高亮标注）。
    pub find_matches: Vec<(u32, u32)>,
    /// 当前聚焦的查找命中单元格坐标。
    pub active_find_match: Option<(u32, u32)>,
    /// 正在通过批注编辑器浮层编辑的单元格坐标（避免静态批注便签与编辑浮层重叠）。
    pub suppress_comment_cell: Option<(u32, u32)>,
    /// 当前是否正处于单元格原位编辑态（编辑期间隐藏右下角绿色填充柄，与 Excel/WPS 行为一致）。
    pub is_cell_editing: bool,
    /// 当前工作表有效数据边界 `(max_row, max_col)`（用于分页预览边界框绘制）。
    pub used_bounds: (u32, u32),
    /// 滚动区水平子像素偏移。
    pub sub_scroll_x: f32,
    /// 滚动区垂直子像素偏移。
    pub sub_scroll_y: f32,
}

impl SheetPaintPayload {
    /// 简化捕获接口（无公式高亮与填充预览）。
    pub fn capture(
        doc: &SheetDocument,
        theme: OfficeTheme,
        est_viewport_w: f32,
        est_viewport_h: f32,
    ) -> Self {
        Self::capture_with_overlays(doc, theme, est_viewport_w, est_viewport_h, Vec::new(), None)
    }

    /// 完整捕获接口（支持公式彩色引用高亮、智能填充柄预览与行列调宽辅助线）。
    pub fn capture_with_overlays(
        doc: &SheetDocument,
        theme: OfficeTheme,
        est_viewport_w: f32,
        est_viewport_h: f32,
        formula_refs: Vec<FormulaRefHighlight>,
        fill_preview: Option<CellRange>,
    ) -> Self {
        Self::capture_with_overlays_and_guide(
            doc,
            theme,
            est_viewport_w,
            est_viewport_h,
            formula_refs,
            fill_preview,
            None,
        )
    }

    /// 完整捕获接口（附带列宽/行高拖拽辅助线）。
    pub fn capture_with_overlays_and_guide(
        doc: &SheetDocument,
        theme: OfficeTheme,
        est_viewport_w: f32,
        est_viewport_h: f32,
        formula_refs: Vec<FormulaRefHighlight>,
        fill_preview: Option<CellRange>,
        resize_guide: Option<ResizeGuide>,
    ) -> Self {
        let zoom = doc.zoom.clamp(0.5, 2.5);
        let sheet_idx = doc.active_sheet;
        let def_col = DEFAULT_COL_WIDTH_PX * zoom;
        let def_row = DEFAULT_ROW_HEIGHT_PX * zoom;

        let frozen_rows = doc.state.frozen_rows(sheet_idx).min(32);
        let frozen_cols = doc.state.frozen_cols(sheet_idx).min(16);

        // 1. 采样冻结列与冻结行
        let mut frozen_col_widths = Vec::with_capacity(frozen_cols as usize);
        let mut frozen_w = 0.0f32;
        for c in 0..frozen_cols {
            let w = doc.state.col_width_px(sheet_idx, c) * zoom;
            if w > 0.0 {
                frozen_col_widths.push((c, w));
                frozen_w += w;
            }
        }

        let mut frozen_row_heights = Vec::with_capacity(frozen_rows as usize);
        let mut frozen_h = 0.0f32;
        for r in 0..frozen_rows {
            let h = doc.state.row_height_px(sheet_idx, r) * zoom;
            if h > 0.0 {
                frozen_row_heights.push((r, h));
                frozen_h += h;
            }
        }

        // 2. 定位滚动起始列与起始行（存在自定义列宽时精确累加实际列宽，避免宽列横向滚动错位；10万行仍走 O(1) 快速路径）
        let target_sx = doc.scroll_x.max(0.0);
        let (first_scroll_col, sub_scroll_x) = if doc.state.has_custom_col_widths(sheet_idx)
            && target_sx < 60_000.0
        {
            let mut c = frozen_cols;
            let mut acc = 0.0f32;
            while c + 1 < MAX_COLS {
                let w = doc.state.col_width_px(sheet_idx, c) * zoom;
                if w > 0.0 && acc + w > target_sx {
                    break;
                }
                acc += w;
                c += 1;
            }
            (c, (target_sx - acc).max(0.0))
        } else {
            let offset = ((target_sx / def_col).floor() as u32)
                .min(MAX_COLS.saturating_sub(frozen_cols + 1));
            (frozen_cols + offset, target_sx - offset as f32 * def_col)
        };

        let target_sy = doc.scroll_y.max(0.0);
        let max_custom_r = doc.state.max_custom_row(sheet_idx);
        let (first_scroll_row, sub_scroll_y) = if max_custom_r > 0
            && max_custom_r <= 2000
            && target_sy < (max_custom_r as f32 + 20.0) * def_row * 2.0
        {
            let mut r = frozen_rows;
            let mut acc = 0.0f32;
            while r + 1 < MAX_ROWS {
                let h = doc.state.row_height_px(sheet_idx, r) * zoom;
                if h > 0.0 && acc + h > target_sy {
                    break;
                }
                acc += h;
                r += 1;
            }
            (r, (target_sy - acc).max(0.0))
        } else {
            let offset = ((target_sy / def_row).floor() as u32)
                .min(MAX_ROWS.saturating_sub(frozen_rows + 1));
            (frozen_rows + offset, target_sy - offset as f32 * def_row)
        };

        let max_w = (est_viewport_w - ROW_HEADER_WIDTH - frozen_w).max(800.0) + 240.0;
        let max_h = (est_viewport_h - COL_HEADER_HEIGHT - frozen_h).max(600.0) + 180.0;

        let mut scroll_col_widths = Vec::with_capacity(28);
        let mut acc_x = -sub_scroll_x;
        let mut col = first_scroll_col;
        while acc_x < max_w && col < MAX_COLS && scroll_col_widths.len() < 80 {
            let w = doc.state.col_width_px(sheet_idx, col) * zoom;
            if w > 0.0 {
                scroll_col_widths.push((col, w));
                acc_x += w;
            }
            col += 1;
        }

        let mut scroll_row_heights = Vec::with_capacity(56);
        let mut acc_y = -sub_scroll_y;
        let mut row = first_scroll_row;
        let mut scanned_hidden = 0u32;
        while acc_y < max_h && row < MAX_ROWS && scroll_row_heights.len() < 160 && scanned_hidden < 5000 {
            let h = doc.state.row_height_px(sheet_idx, row) * zoom;
            if h > 0.0 {
                scroll_row_heights.push((row, h));
                acc_y += h;
            } else {
                scanned_hidden += 1;
            }
            row += 1;
        }

        let mut row_heights = Vec::with_capacity(frozen_row_heights.len() + scroll_row_heights.len());
        row_heights.extend_from_slice(&frozen_row_heights);
        row_heights.extend_from_slice(&scroll_row_heights);

        let all_cols: Vec<u32> = frozen_col_widths
            .iter()
            .chain(scroll_col_widths.iter())
            .map(|(c, _)| *c)
            .collect();
        let all_rows: Vec<u32> = frozen_row_heights
            .iter()
            .chain(scroll_row_heights.iter())
            .map(|(r, _)| *r)
            .collect();

        // 3. 按视口 $O(\log N)$ 裁剪合并区域并构建 O(1) 成员查表集合，避免 50,000 合并格帧卡顿
        let min_vis_r = all_rows.iter().copied().min().unwrap_or(0);
        let max_vis_r = all_rows.iter().copied().max().unwrap_or(0);
        let min_vis_c = all_cols.iter().copied().min().unwrap_or(0);
        let max_vis_c = all_cols.iter().copied().max().unwrap_or(0);
        let mut merged_regions =
            doc.merged_regions_in_viewport(min_vis_r, max_vis_r, min_vis_c, max_vis_c);
        // 补充活动格与选区可能命中的合并区域
        if let Some(m) = doc
            .state
            .find_merge_containing(sheet_idx, doc.active_cell.row, doc.active_cell.col)
            && !merged_regions.contains(&m)
        {
            merged_regions.push(m);
        }
        let mut merged_cell_set = FxHashSet::default();
        for m in &merged_regions {
            let r0 = m.start_row.max(min_vis_r);
            let r1 = m.end_row.min(max_vis_r);
            let c0 = m.start_col.max(min_vis_c);
            let c1 = m.end_col.min(max_vis_c);
            if r0 <= r1 && c0 <= c1 && (r1 - r0 + 1).saturating_mul(c1 - c0 + 1) <= 4096 {
                for r in r0..=r1 {
                    for c in c0..=c1 {
                        merged_cell_set.insert((r, c));
                    }
                }
            }
        }

        let mut cell_map = FxHashMap::default();
        let mut frame_style_cache = FxHashMap::default();
        for &r in &all_rows {
            for &c in &all_cols {
                let data = doc.cell_render_data_cached(r, c, &mut frame_style_cache);
                if !data.text.is_empty()
                    || data.fill_color.is_some()
                    || data.data_bar.is_some()
                    || !data.borders.is_empty()
                {
                    cell_map.insert((r, c), data);
                }
            }
        }
        for m in &merged_regions {
            cell_map
                .entry((m.start_row, m.start_col))
                .or_insert_with(|| {
                    doc.cell_render_data_cached(m.start_row, m.start_col, &mut frame_style_cache)
                });
        }

        Self {
            theme,
            active_cell: doc.active_cell,
            selection: doc.selection,
            zoom,
            show_gridlines: doc.show_gridlines,
            show_headers: doc.show_headers,
            reading_mode: doc.reading_mode,
            show_comments: doc.show_comments,
            view_mode: doc.view_mode,
            visual_theme: doc.visual_theme,
            comments: doc.state.comments_map(sheet_idx),
            print_area: doc.state.print_area(sheet_idx),
            page_break_rows: doc.state.page_break_rows(sheet_idx),
            frozen_rows,
            frozen_cols,
            frozen_col_widths,
            scroll_col_widths,
            frozen_row_heights,
            scroll_row_heights,
            row_heights,
            cell_map,
            merged_regions,
            merged_cell_set,
            auto_filter: doc.auto_filter().cloned(),
            formula_refs,
            fill_preview,
            resize_guide,
            find_matches: Vec::new(),
            active_find_match: None,
            suppress_comment_cell: None,
            is_cell_editing: false,
            used_bounds: doc.state.used_bounds(sheet_idx),
            sub_scroll_x,
            sub_scroll_y,
        }
    }
}

/// 构造自定义 GPUI 虚拟化表格画布元素。
pub fn build_sheet_canvas(
    payload: SheetPaintPayload,
    layout_out: Rc<RefCell<GridLayoutSnapshot>>,
) -> impl IntoElement {
    let layout_for_paint = layout_out.clone();
    canvas(
        move |bounds, _window, _cx| {
            let width_limit = f32::from(bounds.size.width);
            let height_limit = f32::from(bounds.size.height);
            let row_header_w = if payload.show_headers { ROW_HEADER_WIDTH } else { 0.0 };
            let col_header_h = if payload.show_headers { COL_HEADER_HEIGHT } else { 0.0 };

            // 计算冻结列与滚动列坐标
            let mut frozen_col_spans = Vec::with_capacity(payload.frozen_col_widths.len());
            let mut x = row_header_w;
            for &(col, w) in &payload.frozen_col_widths {
                let x1 = x + w;
                if x < width_limit {
                    frozen_col_spans.push((col, x, x1));
                }
                x = x1;
            }
            let freeze_x = x;

            let mut scroll_col_spans = Vec::with_capacity(payload.scroll_col_widths.len());
            let mut sx = freeze_x - payload.sub_scroll_x;
            for &(col, w) in &payload.scroll_col_widths {
                let x1 = sx + w;
                if sx < width_limit && x1 > freeze_x {
                    scroll_col_spans.push((col, sx, x1));
                }
                sx = x1;
            }

            // 计算冻结行与滚动行坐标
            let mut frozen_row_spans = Vec::with_capacity(payload.frozen_row_heights.len());
            let mut y = col_header_h;
            for &(row, h) in &payload.frozen_row_heights {
                let y1 = y + h;
                if y < height_limit {
                    frozen_row_spans.push((row, y, y1));
                }
                y = y1;
            }
            let freeze_y = y;

            let mut scroll_row_spans = Vec::with_capacity(payload.scroll_row_heights.len());
            let mut sy = freeze_y - payload.sub_scroll_y;
            for &(row, h) in &payload.scroll_row_heights {
                let y1 = sy + h;
                if sy < height_limit && y1 > freeze_y {
                    scroll_row_spans.push((row, sy, y1));
                }
                sy = y1;
            }

            let mut col_spans = Vec::with_capacity(frozen_col_spans.len() + scroll_col_spans.len());
            col_spans.extend_from_slice(&frozen_col_spans);
            col_spans.extend_from_slice(&scroll_col_spans);

            let mut row_spans = Vec::with_capacity(frozen_row_spans.len() + scroll_row_spans.len());
            row_spans.extend_from_slice(&frozen_row_spans);
            row_spans.extend_from_slice(&scroll_row_spans);

            // 计算活动单元格局部矩形（若处于合并单元格中则扩展至整个合并区域）
            let active_span = payload
                .merged_regions
                .iter()
                .find(|m| m.contains(payload.active_cell.row, payload.active_cell.col))
                .map(|m| m.to_range())
                .unwrap_or_else(|| CellRange::single(payload.active_cell));
            let active_cell_rect = range_local_rect(&col_spans, &row_spans, active_span);

            // 将选区自动扩展至完整包裹相交合并单元格（杜绝选区绿框与填充柄拦腰切断合并标题）
            let effective_selection =
                expand_range_for_merges(payload.selection, &payload.merged_regions);

            // 计算选区右下角填充柄命中框（单元格原位编辑态隐藏填充柄，杜绝编辑框下方露出孤立绿点）
            let fill_handle_rect = if payload.is_cell_editing {
                None
            } else {
                range_local_rect(&col_spans, &row_spans, effective_selection)
                    .map(|(rx, ry, rw, rh)| (rx + rw - 3.5, ry + rh - 3.5, 7.0, 7.0))
            };

            // 计算自动筛选表头按钮命中框
            let mut filter_buttons = Vec::new();
            if let Some(ref af) = payload.auto_filter
                && let Some(&(_, ry0, ry1)) = row_spans.iter().find(|(r, _, _)| *r == af.header_row)
            {
                for &(c, cx0, cx1) in &col_spans {
                    if c >= af.start_col && c <= af.end_col && (cx1 - cx0) >= 22.0 {
                        let btn_sz = 16.0;
                        let bx = cx1 - btn_sz - 3.0;
                        let by = ry0 + ((ry1 - ry0 - btn_sz) * 0.5).max(1.0);
                        filter_buttons.push((c, bx, by, btn_sz, btn_sz));
                    }
                }
            }

            *layout_out.borrow_mut() = GridLayoutSnapshot {
                bounds,
                row_header_w,
                col_header_h,
                freeze_x,
                freeze_y,
                frozen_col_spans,
                scroll_col_spans,
                frozen_row_spans,
                scroll_row_spans,
                col_spans,
                row_spans,
                active_cell_rect,
                fill_handle_rect,
                filter_buttons,
            };
            payload
        },
        move |bounds, payload, window, cx| {
            let snap = layout_for_paint.borrow().clone();
            paint_spreadsheet(bounds, &payload, &snap, window, cx);
        },
    )
    .size_full()
}

/// 将矩形选区向外扩展，使其完整覆盖任何与其相交的合并单元格（与 Excel/WPS 选区语义完全一致）。
fn expand_range_for_merges(range: CellRange, merges: &[MergedRegion]) -> CellRange {
    let (mut tl, mut br) = range.normalized();
    for _ in 0..4 {
        let mut changed = false;
        for m in merges {
            let overlaps = m.start_row <= br.row
                && m.end_row >= tl.row
                && m.start_col <= br.col
                && m.end_col >= tl.col;
            if overlaps {
                if m.start_row < tl.row {
                    tl.row = m.start_row;
                    changed = true;
                }
                if m.start_col < tl.col {
                    tl.col = m.start_col;
                    changed = true;
                }
                if m.end_row > br.row {
                    br.row = m.end_row;
                    changed = true;
                }
                if m.end_col > br.col {
                    br.col = m.end_col;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    CellRange::new(tl, br)
}

/// 计算矩形选区在给定行列区间列表中的局部像素矩形 `(x, y, w, h)`。
fn range_local_rect(
    col_spans: &[(u32, f32, f32)],
    row_spans: &[(u32, f32, f32)],
    range: CellRange,
) -> Option<(f32, f32, f32, f32)> {
    let (tl, br) = range.normalized();
    let x0 = col_spans
        .iter()
        .find(|(c, _, _)| *c >= tl.col && *c <= br.col)
        .map(|(_, x0, _)| *x0)?;
    let x1 = col_spans
        .iter()
        .rev()
        .find(|(c, _, _)| *c >= tl.col && *c <= br.col)
        .map(|(_, _, x1)| *x1)?;
    let y0 = row_spans
        .iter()
        .find(|(r, _, _)| *r >= tl.row && *r <= br.row)
        .map(|(_, y0, _)| *y0)?;
    let y1 = row_spans
        .iter()
        .rev()
        .find(|(r, _, _)| *r >= tl.row && *r <= br.row)
        .map(|(_, _, y1)| *y1)?;
    Some((x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)))
}

/// 将逻辑像素对齐到物理设备像素边界，消除 1px 网格线模糊。
#[inline]
fn snap_px(val: f32, scale: f32) -> Pixels {
    px((val * scale).round() / scale)
}

/// 在 GPU 场景中按 4 象限冻结窗格分层绘制整个电子表格。
fn paint_spreadsheet(
    bounds: Bounds<Pixels>,
    p: &SheetPaintPayload,
    snap: &GridLayoutSnapshot,
    window: &mut Window,
    cx: &mut App,
) {
    let scale = window.scale_factor();
    let one_px = px((1.0 / scale).max(0.5));
    let ox = f32::from(bounds.left());
    let oy = f32::from(bounds.top());
    let bw = f32::from(bounds.size.width);
    let bh = f32::from(bounds.size.height);

    let row_hdr_w = if p.show_headers { ROW_HEADER_WIDTH } else { 0.0 };
    let col_hdr_h = if p.show_headers { COL_HEADER_HEIGHT } else { 0.0 };
    let paper_bg = p.theme.paper_bg;

    // 整体画布纸面底色（联动全局浅色 / 护眼豆沙绿 / 夜间深色外观主题）
    window.paint_quad(fill(bounds, paper_bg));

    // 定义 4 个象限的裁剪矩形
    let quad_br = Bounds::new(
        point(px(ox + snap.freeze_x), px(oy + snap.freeze_y)),
        size(px((bw - snap.freeze_x).max(0.0)), px((bh - snap.freeze_y).max(0.0))),
    );
    let quad_bl = Bounds::new(
        point(px(ox + row_hdr_w), px(oy + snap.freeze_y)),
        size(
            px((snap.freeze_x - row_hdr_w).max(0.0)),
            px((bh - snap.freeze_y).max(0.0)),
        ),
    );
    let quad_tr = Bounds::new(
        point(px(ox + snap.freeze_x), px(oy + col_hdr_h)),
        size(
            px((bw - snap.freeze_x).max(0.0)),
            px((snap.freeze_y - col_hdr_h).max(0.0)),
        ),
    );
    let quad_tl = Bounds::new(
        point(px(ox + row_hdr_w), px(oy + col_hdr_h)),
        size(
            px((snap.freeze_x - row_hdr_w).max(0.0)),
            px((snap.freeze_y - col_hdr_h).max(0.0)),
        ),
    );

    // 预计算分页预览外框矩形（供各象限在文字底层绘制「第 1 页」轻水印，避免遮挡单元格数值）
    let page_watermark_rect = if p.view_mode == SheetViewMode::PageBreakPreview {
        let outer_area = p.print_area.unwrap_or_else(|| {
            let (ur, uc) = p.used_bounds;
            CellRange::new(CellCoord::new(0, 0), CellCoord::new(ur, uc))
        });
        range_local_rect(&snap.col_spans, &snap.row_spans, outer_area)
    } else {
        None
    };

    // 按从下到上顺序绘制 4 个象限（右下滚动区 -> 左下冻结列 -> 右上冻结行 -> 左上冻结角）
    paint_quadrant(
        quad_br,
        &snap.scroll_col_spans,
        &snap.scroll_row_spans,
        ox,
        oy,
        scale,
        one_px,
        page_watermark_rect,
        p,
        window,
        cx,
    );
    if !snap.frozen_col_spans.is_empty() {
        paint_quadrant(
            quad_bl,
            &snap.frozen_col_spans,
            &snap.scroll_row_spans,
            ox,
            oy,
            scale,
            one_px,
            page_watermark_rect,
            p,
            window,
            cx,
        );
    }
    if !snap.frozen_row_spans.is_empty() {
        paint_quadrant(
            quad_tr,
            &snap.scroll_col_spans,
            &snap.frozen_row_spans,
            ox,
            oy,
            scale,
            one_px,
            page_watermark_rect,
            p,
            window,
            cx,
        );
    }
    if !snap.frozen_col_spans.is_empty() && !snap.frozen_row_spans.is_empty() {
        paint_quadrant(
            quad_tl,
            &snap.frozen_col_spans,
            &snap.frozen_row_spans,
            ox,
            oy,
            scale,
            one_px,
            page_watermark_rect,
            p,
            window,
            cx,
        );
    }

    // 绘制跨全视口的阅读模式十字聚光灯、分页预览蓝虚线、公式彩色引用框、活动选区框、填充预览框、批注红角标与填充柄
    let data_bounds = Bounds::new(
        point(bounds.left() + px(row_hdr_w), bounds.top() + px(col_hdr_h)),
        size(
            (bounds.size.width - px(row_hdr_w)).max(px(0.0)),
            (bounds.size.height - px(col_hdr_h)).max(px(0.0)),
        ),
    );
    window.with_content_mask(Some(ContentMask { bounds: data_bounds }), |window| {
        // WPS 经典阅读模式：十字聚光灯柔光高亮当前活动单元格整行与整列
        if p.reading_mode {
            let spotlight = if p.theme.appearance.is_dark() {
                rgba(0x38B87226)
            } else {
                rgba(0x1D6F421A)
            };
            if let Some(&(_, ry0, ry1)) =
                snap.row_spans.iter().find(|(r, _, _)| *r == p.active_cell.row)
            {
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.left() + px(row_hdr_w), snap_px(oy + ry0, scale)),
                        size(px((bw - row_hdr_w).max(0.0)), px((ry1 - ry0).max(0.0))),
                    ),
                    spotlight,
                ));
            }
            if let Some(&(_, cx0, cx1)) =
                snap.col_spans.iter().find(|(c, _, _)| *c == p.active_cell.col)
            {
                window.paint_quad(fill(
                    Bounds::new(
                        point(snap_px(ox + cx0, scale), bounds.top() + px(col_hdr_h)),
                        size(px((cx1 - cx0).max(0.0)), px((bh - col_hdr_h).max(0.0))),
                    ),
                    spotlight,
                ));
            }
        }

        // 分页预览模式：绘制蓝色打印分页虚线与数据区蓝色打印外框（「第 1 页」水印已在象限文字底层绘制）
        if p.view_mode == SheetViewMode::PageBreakPreview {
            let page_blue = rgb(0x2563EB);
            if let Some((ax, ay, aw, ah)) = page_watermark_rect {
                window.paint_quad(quad(
                    Bounds::new(
                        point(snap_px(ox + ax, scale), snap_px(oy + ay, scale)),
                        size(px(aw), px(ah)),
                    ),
                    px(0.0),
                    gpui::transparent_black(),
                    px(2.0),
                    page_blue,
                    BorderStyle::Solid,
                ));
            }
            // 每 45 行与每 9 列自动标注自然 A4 分页虚线，以及用户手动分页符
            for &(r, ry0, _) in &snap.row_spans {
                if (r > 0 && r % 45 == 0) || p.page_break_rows.contains(&r) {
                    window.paint_quad(quad(
                        Bounds::new(
                            point(bounds.left() + px(row_hdr_w), snap_px(oy + ry0, scale)),
                            size(px((bw - row_hdr_w).max(0.0)), px(1.5)),
                        ),
                        px(0.0),
                        gpui::transparent_black(),
                        px(1.5),
                        page_blue,
                        BorderStyle::Dashed,
                    ));
                }
            }
            for &(c, cx0, _) in &snap.col_spans {
                if c > 0 && c % 9 == 0 {
                    window.paint_quad(quad(
                        Bounds::new(
                            point(snap_px(ox + cx0, scale), bounds.top() + px(col_hdr_h)),
                            size(px(1.5), px((bh - col_hdr_h).max(0.0))),
                        ),
                        px(0.0),
                        gpui::transparent_black(),
                        px(1.5),
                        page_blue,
                        BorderStyle::Dashed,
                    ));
                }
            }
        }

        // Excel 查找命中单元格琥珀描边（琥珀底色已在象限文字底层绘制，且自动展开覆盖合并单元格整框）
        if !p.find_matches.is_empty() {
            for &(mr, mc) in &p.find_matches {
                let target_range = p
                    .merged_regions
                    .iter()
                    .find(|m| m.contains(mr, mc))
                    .map(|m| m.to_range())
                    .unwrap_or_else(|| CellRange::single(CellCoord::new(mr, mc)));
                if let Some((fx, fy, fw, fh)) =
                    range_local_rect(&snap.col_spans, &snap.row_spans, target_range)
                {
                    let is_focus = p.active_find_match == Some((mr, mc));
                    window.paint_quad(quad(
                        Bounds::new(
                            point(snap_px(ox + fx, scale), snap_px(oy + fy, scale)),
                            size(px(fw), px(fh)),
                        ),
                        px(1.0),
                        gpui::transparent_black(),
                        if is_focus { px(2.0) } else { px(1.2) },
                        if is_focus { rgb(0xD97706) } else { rgb(0xF59E0B) },
                        BorderStyle::Solid,
                    ));
                }
            }
        }

        // 单元格批注右上角红色小标记 + 可选展开批注便签（正在编辑该格批注时抑制静态便签防重叠）
        for (&(cr, cc), comment_text) in &p.comments {
            if let Some(&(_, ry0, _)) = snap.row_spans.iter().find(|(r, _, _)| *r == cr)
                && let Some(&(_, _, cx1)) = snap.col_spans.iter().find(|(c, _, _)| *c == cc)
            {
                let tag_sz = 6.0;
                window.paint_quad(fill(
                    Bounds::new(
                        point(snap_px(ox + cx1 - tag_sz, scale), snap_px(oy + ry0, scale)),
                        size(px(tag_sz), px(tag_sz)),
                    ),
                    rgb(0xDC2626),
                ));
                let suppressed = p.suppress_comment_cell == Some((cr, cc));
                // 默认仅显示右上角红三角标记（与 Excel/WPS 一致，防止自动遮挡右侧 B1:D1 表头），
                // 开启「审阅 -> 显示所有批注」时才在画布常驻展开黄色便签
                if !suppressed && p.show_comments {
                    let sanitized_comment = comment_text.replace(['\r', '\n'], " ");
                    let preview: SharedString = format!("批注: {sanitized_comment}").into();
                    let (note_bg, note_border, note_fg) = if p.theme.appearance.is_dark() {
                        (rgb(0x2F291D), rgb(0xB45309), rgb(0xFDE68A))
                    } else {
                        (rgb(0xFEF9C3), rgb(0xD97706), rgb(0x78350F))
                    };
                    let run = TextRun {
                        len: preview.len(),
                        font: font("Microsoft YaHei"),
                        color: note_fg.into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped = window
                        .text_system()
                        .shape_line(preview, px(10.5), &[run], None);
                    let note_w = (f32::from(shaped.width) + 18.0).clamp(136.0, 290.0);
                    let note_h = 28.0f32;
                    let nx = (ox + cx1 + 4.0).min(ox + bw - note_w - 6.0);
                    let ny = (oy + ry0).max(oy + col_hdr_h + 2.0);
                    window.paint_quad(quad(
                        Bounds::new(point(px(nx), px(ny)), size(px(note_w), px(note_h))),
                        px(4.0),
                        note_bg,
                        px(1.0),
                        note_border,
                        BorderStyle::Solid,
                    ));
                    let note_clip = Bounds::new(
                        point(px(nx + 4.0), px(ny + 2.0)),
                        size(px(note_w - 8.0), px(note_h - 4.0)),
                    );
                    window.with_content_mask(Some(ContentMask { bounds: note_clip }), |window| {
                        let _ = shaped.paint(
                            point(px(nx + 7.0), px(ny + 6.5)),
                            px(14.0),
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    });
                }
            }
        }
        // 冻结窗格主分隔线
        if p.frozen_rows > 0 {
            window.paint_quad(fill(
                Bounds::new(
                    point(bounds.left() + px(ROW_HEADER_WIDTH), snap_px(oy + snap.freeze_y, scale)),
                    size(px((bw - ROW_HEADER_WIDTH).max(0.0)), px(1.5)),
                ),
                rgb(0x88A395),
            ));
        }
        if p.frozen_cols > 0 {
            window.paint_quad(fill(
                Bounds::new(
                    point(snap_px(ox + snap.freeze_x, scale), bounds.top() + px(COL_HEADER_HEIGHT)),
                    size(px(1.5), px((bh - COL_HEADER_HEIGHT).max(0.0))),
                ),
                rgb(0x88A395),
            ));
        }

        // 公式彩色引用框（公式栏/原位编辑时高亮引用的区域，带 WPS 风格四角拖拽锚点）
        for href in &p.formula_refs {
            if let Some((rx, ry, rw, rh)) =
                range_local_rect(&snap.col_spans, &snap.row_spans, href.range)
            {
                let (border_hex, fill_hex) =
                    FORMULA_REF_PALETTE[href.color_index % FORMULA_REF_PALETTE.len()];
                let rect = Bounds::new(
                    point(snap_px(ox + rx, scale), snap_px(oy + ry, scale)),
                    size(px(rw), px(rh)),
                );
                window.paint_quad(fill(rect, rgba(fill_hex)));
                window.paint_quad(quad(
                    rect,
                    px(0.0),
                    gpui::transparent_black(),
                    px(2.0),
                    rgb(border_hex),
                    BorderStyle::Solid,
                ));
                // 四角 5×5px 实心彩色小方块锚点（与 WPS/Excel 公式编辑框完全一致）
                let hs = 5.0f32;
                let half = hs * 0.5;
                let corners = [
                    (ox + rx - half, oy + ry - half),
                    (ox + rx + rw - half, oy + ry - half),
                    (ox + rx - half, oy + ry + rh - half),
                    (ox + rx + rw - half, oy + ry + rh - half),
                ];
                for (cx_h, cy_h) in corners {
                    window.paint_quad(quad(
                        Bounds::new(
                            point(snap_px(cx_h, scale), snap_px(cy_h, scale)),
                            size(px(hs), px(hs)),
                        ),
                        px(0.5),
                        rgb(border_hex),
                        px(0.8),
                        p.theme.surface_white,
                        BorderStyle::Solid,
                    ));
                }
            }
        }

        // 选区半透明蒙层、2px 绿色外框与右下角 7x7px 智能填充柄（完整包裹相交合并单元格）
        let effective_selection = expand_range_for_merges(p.selection, &p.merged_regions);
        let active_span = p
            .merged_regions
            .iter()
            .find(|m| m.contains(p.active_cell.row, p.active_cell.col))
            .map(|m| m.to_range())
            .unwrap_or_else(|| CellRange::single(p.active_cell));
        let is_single_logical_cell = effective_selection.normalized() == active_span.normalized();
        if let Some((sx, sy, sw, sh)) =
            range_local_rect(&snap.col_spans, &snap.row_spans, effective_selection)
        {
            let sel_bounds = Bounds::new(
                point(snap_px(ox + sx, scale), snap_px(oy + sy, scale)),
                size(px(sw), px(sh)),
            );

            if !is_single_logical_cell {
                window.paint_quad(fill(sel_bounds, p.theme.selection_overlay));
                if let Some((ax, ay, aw, ah)) = snap.active_cell_rect {
                    let active_rect = Bounds::new(
                        point(snap_px(ox + ax + 1.0, scale), snap_px(oy + ay + 1.0, scale)),
                        size(px((aw - 2.0).max(0.0)), px((ah - 2.0).max(0.0))),
                    );
                    window.paint_quad(quad(
                        active_rect,
                        px(0.0),
                        gpui::transparent_black(),
                        px(1.0),
                        p.theme.accent,
                        BorderStyle::Solid,
                    ));
                }
            }

            window.paint_quad(quad(
                sel_bounds,
                px(0.0),
                gpui::transparent_black(),
                px(2.0),
                p.theme.accent,
                BorderStyle::Solid,
            ));

            if let Some((hx, hy, hw, hh)) = snap.fill_handle_rect {
                let handle_rect = Bounds::new(
                    point(snap_px(ox + hx, scale), snap_px(oy + hy, scale)),
                    size(px(hw), px(hh)),
                );
                window.paint_quad(quad(
                    handle_rect,
                    px(1.0),
                    p.theme.accent,
                    px(1.0),
                    p.theme.surface_white,
                    BorderStyle::Solid,
                ));
            }
        }

        // 智能填充柄拖拽预览虚线框
        if let Some(preview_range) = p.fill_preview
            && let Some((px0, py0, pw, ph)) =
                range_local_rect(&snap.col_spans, &snap.row_spans, preview_range)
        {
            let rect = Bounds::new(
                point(snap_px(ox + px0, scale), snap_px(oy + py0, scale)),
                size(px(pw), px(ph)),
            );
            window.paint_quad(fill(rect, rgba(0x1D6F4214)));
            window.paint_quad(quad(
                rect,
                px(0.0),
                gpui::transparent_black(),
                px(2.0),
                p.theme.accent,
                BorderStyle::Dashed,
            ));
        }

        // 自动筛选表头下拉指示按钮
        if let Some(ref af) = p.auto_filter {
            for &(col, bx, by, bw_btn, bh_btn) in &snap.filter_buttons {
                let filtered = af.column_filters.contains_key(&col);
                let btn_rect = Bounds::new(
                    point(snap_px(ox + bx, scale), snap_px(oy + by, scale)),
                    size(px(bw_btn), px(bh_btn)),
                );
                window.paint_quad(quad(
                    btn_rect,
                    px(3.0),
                    if filtered {
                        p.theme.accent
                    } else {
                        p.theme.subtle_panel_bg
                    },
                    px(1.0),
                    if filtered {
                        p.theme.accent
                    } else {
                        p.theme.border_subtle
                    },
                    BorderStyle::Solid,
                ));
                let arrow: SharedString = if filtered { "✦" } else { "▾" }.into();
                let run = TextRun {
                    len: arrow.len(),
                    font: font("Microsoft YaHei"),
                    color: if filtered {
                        gpui::white()
                    } else {
                        p.theme.text_secondary.into()
                    },
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window
                    .text_system()
                    .shape_line(arrow, px(10.0), &[run], None);
                let tx = px(ox + bx) + (px(bw_btn) - shaped.width) * 0.5;
                let ty = px(oy + by + 1.5);
                let _ = shaped.paint(point(tx, ty), px(12.0), TextAlign::Left, None, window, cx);
            }
        }
    });

    if p.show_headers {
        // 顶部列字母标题栏（分别裁剪冻结列与滚动列，防止表头重叠）
        paint_col_headers(bounds, ox, bw, scale, one_px, p, snap, window, cx);

        // 左侧行号标题栏（分别裁剪冻结行与滚动行）
        paint_row_headers(bounds, oy, bh, scale, one_px, p, snap, window, cx);

        // 左上角全选交叉格
        let corner_rect = Bounds::new(
            bounds.origin,
            size(px(ROW_HEADER_WIDTH), px(COL_HEADER_HEIGHT)),
        );
        window.paint_quad(fill(corner_rect, p.theme.header_bg));
        window.paint_quad(fill(
            Bounds::new(
                point(
                    bounds.left() + px(ROW_HEADER_WIDTH - 10.0),
                    bounds.top() + px(COL_HEADER_HEIGHT - 10.0),
                ),
                size(px(6.0), px(6.0)),
            ),
            rgb(0xC5CCD6),
        ));

        // 行列标题主分界线
        window.paint_quad(fill(
            Bounds::new(
                point(bounds.left(), snap_px(oy + COL_HEADER_HEIGHT, scale)),
                size(bounds.size.width, one_px),
            ),
            p.theme.border_subtle,
        ));
        window.paint_quad(fill(
            Bounds::new(
                point(snap_px(ox + ROW_HEADER_WIDTH, scale), bounds.top()),
                size(one_px, bounds.size.height),
            ),
            p.theme.border_subtle,
        ));
    }

    // 列宽/行高拖拽时的全画布实时虚线辅助指示线
    if let Some(guide) = p.resize_guide {
        match guide {
            ResizeGuide::Col { x } => {
                let gx = snap_px(ox + x, scale);
                window.paint_quad(quad(
                    Bounds::new(point(gx, bounds.top()), size(px(1.5), bounds.size.height)),
                    px(0.0),
                    gpui::transparent_black(),
                    px(1.5),
                    p.theme.accent,
                    BorderStyle::Dashed,
                ));
            }
            ResizeGuide::Row { y } => {
                let gy = snap_px(oy + y, scale);
                window.paint_quad(quad(
                    Bounds::new(point(bounds.left(), gy), size(bounds.size.width, px(1.5))),
                    px(0.0),
                    gpui::transparent_black(),
                    px(1.5),
                    p.theme.accent,
                    BorderStyle::Dashed,
                ));
            }
        }
    }
}

/// 绘制单个象限的单元格背景、数据条、网格线、文字与合并单元格。
#[allow(clippy::too_many_arguments)]
fn paint_quadrant(
    clip_bounds: Bounds<Pixels>,
    col_spans: &[(u32, f32, f32)],
    row_spans: &[(u32, f32, f32)],
    ox: f32,
    oy: f32,
    scale: f32,
    one_px: Pixels,
    page_watermark_rect: Option<(f32, f32, f32, f32)>,
    p: &SheetPaintPayload,
    window: &mut Window,
    cx: &mut App,
) {
    if f32::from(clip_bounds.size.width) <= 0.0 || f32::from(clip_bounds.size.height) <= 0.0 {
        return;
    }
    let paper_bg = p.theme.paper_bg;
    let grid_line_color = p.theme.grid_line;
    let find_match_bg = if p.theme.appearance.is_dark() {
        rgba(0xF59E0B36)
    } else {
        rgba(0xFEF3C7FF)
    };
    let find_focus_bg = if p.theme.appearance.is_dark() {
        rgba(0xF59E0B5C)
    } else {
        rgba(0xFDE68AFF)
    };
    window.with_content_mask(Some(ContentMask { bounds: clip_bounds }), |window| {
        // 清除象限底色（确保冻结象限不透出下方滚动内容，同时支持护眼模式与夜间模式）
        window.paint_quad(fill(clip_bounds, paper_bg));

        // 1. 普通单元格背景、条件格式数据条与查找命中底色（位于文字下方，保证文字绝对锐利）
        for &(r, y0, y1) in row_spans {
            for &(c, x0, x1) in col_spans {
                if p.merged_cell_set.contains(&(r, c)) {
                    continue;
                }
                if let Some(cell) = p.cell_map.get(&(r, c)) {
                    paint_cell_background_and_bar(
                        cell,
                        ox + x0,
                        oy + y0,
                        x1 - x0,
                        y1 - y0,
                        scale,
                        p.theme,
                        window,
                    );
                }
                if !p.find_matches.is_empty() && p.find_matches.contains(&(r, c)) {
                    let is_focus = p.active_find_match == Some((r, c));
                    window.paint_quad(fill(
                        Bounds::new(
                            point(snap_px(ox + x0, scale), snap_px(oy + y0, scale)),
                            size(px((x1 - x0).max(0.0)), px((y1 - y0).max(0.0))),
                        ),
                        if is_focus { find_focus_bg } else { find_match_bg },
                    ));
                }
            }
        }

        // 2. 物理像素对齐 1px 网格线
        if p.show_gridlines {
            for &(_, _, x1) in col_spans {
                let gx = snap_px(ox + x1, scale);
                window.paint_quad(fill(
                    Bounds::new(point(gx, clip_bounds.top()), size(one_px, clip_bounds.size.height)),
                    grid_line_color,
                ));
            }
            for &(_, _, y1) in row_spans {
                let gy = snap_px(oy + y1, scale);
                window.paint_quad(fill(
                    Bounds::new(point(clip_bounds.left(), gy), size(clip_bounds.size.width, one_px)),
                    grid_line_color,
                ));
            }
        }

        // 2.2 普通单元格四周边框（绘制在网格线之上，完整还原细/中/粗/虚线/双线边框）
        for &(r, y0, y1) in row_spans {
            for &(c, x0, x1) in col_spans {
                if p.merged_cell_set.contains(&(r, c)) {
                    continue;
                }
                if let Some(cell) = p.cell_map.get(&(r, c))
                    && !cell.borders.is_empty()
                {
                    paint_cell_borders(
                        cell.borders,
                        ox + x0,
                        oy + y0,
                        x1 - x0,
                        y1 - y0,
                        scale,
                        p.theme,
                        window,
                    );
                }
            }
        }

        // 2.5 分页预览模式「第 1 页」轻水印（位于网格线之上、单元格文字之下，完全还原 Excel 观感）
        if let Some((ax, ay, aw, ah)) = page_watermark_rect {
            let wm: SharedString = "第 1 页".into();
            let wm_color = if p.theme.appearance.is_dark() {
                rgba(0x60A5FA30)
            } else {
                rgba(0x2563EB22)
            };
            let mut wm_font = font("Microsoft YaHei");
            wm_font.weight = FontWeight::BOLD;
            let wm_run = TextRun {
                len: wm.len(),
                font: wm_font,
                color: wm_color.into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped_wm = window.text_system().shape_line(wm, px(28.0), &[wm_run], None);
            let wx = ox + ax + (aw - f32::from(shaped_wm.width)) * 0.5;
            let wy = oy + ay + (ah - 32.0) * 0.5;
            let _ = shaped_wm.paint(
                point(px(wx.max(ox + ax + 8.0)), px(wy.max(oy + ay + 4.0))),
                px(32.0),
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }

        // 3. 普通单元格文字（遵循 Excel/WPS 规则：右侧相邻为空时允许左对齐文本自然溢出，右侧非空时严格裁剪在格内）
        for &(r, y0, y1) in row_spans {
            for (ci, &(c, x0, x1)) in col_spans.iter().enumerate() {
                if p.merged_cell_set.contains(&(r, c)) {
                    continue;
                }
                if let Some(cell) = p.cell_map.get(&(r, c)) {
                    let eff_align = match cell.h_align {
                        HorizontalAlign::General => {
                            if cell.is_numeric {
                                HorizontalAlign::Right
                            } else {
                                HorizontalAlign::Left
                            }
                        }
                        other => other,
                    };
                    let is_filter_hdr = p.auto_filter.as_ref().is_some_and(|af| {
                        r == af.header_row && c >= af.start_col && c <= af.end_col
                    });
                    let cell_w = x1 - x0;
                    let text_w = if is_filter_hdr && cell_w > 26.0 {
                        (cell_w - 18.0).max(8.0)
                    } else {
                        cell_w
                    };
                    let mut clip_right = x0 + text_w;
                    if !is_filter_hdr
                        && matches!(eff_align, HorizontalAlign::Left | HorizontalAlign::General)
                        && !cell.wrap_text
                    {
                        for &(nc, _, nx1) in col_spans.iter().skip(ci + 1) {
                            let occupied = p
                                .cell_map
                                .get(&(r, nc))
                                .is_some_and(|d| !d.text.is_empty())
                                || p.merged_cell_set.contains(&(r, nc));
                            if occupied {
                                break;
                            }
                            clip_right = nx1;
                        }
                    }
                    paint_cell_text(
                        cell,
                        ox + x0,
                        oy + y0,
                        text_w,
                        clip_right - x0,
                        y1 - y0,
                        p.zoom,
                        p.theme,
                        p.visual_theme,
                        window,
                        cx,
                    );
                }
            }
        }

        // 4. 合并单元格（覆盖内部网格线并跨全合并区域居中/对齐绘制文字与外边框）
        for m in &p.merged_regions {
            if let Some((mx, my, mw, mh)) = range_local_rect(col_spans, row_spans, m.to_range()) {
                let rect = Bounds::new(
                    point(snap_px(ox + mx, scale), snap_px(oy + my, scale)),
                    size(px(mw), px(mh)),
                );
                // 先以当前纸面底色覆盖合并区域内部网格线
                window.paint_quad(fill(rect, paper_bg));
                if let Some(cell) = p.cell_map.get(&(m.start_row, m.start_col)) {
                    paint_cell_background_and_bar(
                        cell,
                        ox + mx,
                        oy + my,
                        mw,
                        mh,
                        scale,
                        p.theme,
                        window,
                    );
                    if !p.find_matches.is_empty()
                        && p.find_matches.contains(&(m.start_row, m.start_col))
                    {
                        let is_focus = p.active_find_match == Some((m.start_row, m.start_col));
                        window.paint_quad(fill(
                            rect,
                            if is_focus { find_focus_bg } else { find_match_bg },
                        ));
                    }
                    paint_cell_text(
                        cell,
                        ox + mx,
                        oy + my,
                        mw,
                        mw,
                        mh,
                        p.zoom,
                        p.theme,
                        p.visual_theme,
                        window,
                        cx,
                    );
                    if !cell.borders.is_empty() {
                        paint_cell_borders(
                            cell.borders,
                            ox + mx,
                            oy + my,
                            mw,
                            mh,
                            scale,
                            p.theme,
                            window,
                        );
                    }
                }
                if p.show_gridlines {
                    window.paint_quad(quad(
                        rect,
                        px(0.0),
                        gpui::transparent_black(),
                        one_px,
                        grid_line_color,
                        BorderStyle::Solid,
                    ));
                }
            }
        }
    });
}

/// 绘制单元格背景填充与条件格式数据条（夜间模式自动柔化高亮度浅粉彩填充色）。
#[allow(clippy::too_many_arguments)]
fn paint_cell_background_and_bar(
    cell: &CellRenderData,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    scale: f32,
    theme: OfficeTheme,
    window: &mut Window,
) {
    if let Some(bg) = cell.fill_color {
        let rect = Bounds::new(
            point(snap_px(x, scale), snap_px(y, scale)),
            size(px(w.max(0.0)), px(h.max(0.0))),
        );
        let (display_bg, _) = theme.adapt_cell_fill(bg);
        window.paint_quad(fill(rect, display_bg));
    }
    if let Some((ratio, bar_color)) = cell.data_bar {
        let pad = 2.0;
        let inner_w = ((w - pad * 2.0) * ratio.clamp(0.04, 1.0)).max(2.0);
        let inner_h = (h - pad * 2.0).max(4.0);
        let bar_rect = Bounds::new(
            point(snap_px(x + pad, scale), snap_px(y + pad, scale)),
            size(px(inner_w), px(inner_h)),
        );
        let soft: Hsla = Rgba {
            r: bar_color.r as f32 / 255.0,
            g: bar_color.g as f32 / 255.0,
            b: bar_color.b as f32 / 255.0,
            a: 0.24,
        }
        .into();
        let edge: Hsla = color_rgb_to_hsla(bar_color);
        window.paint_quad(quad(bar_rect, px(2.0), soft, px(0.0), edge, BorderStyle::Solid));
        window.paint_quad(fill(
            Bounds::new(bar_rect.origin, size(px(2.5), px(inner_h))),
            edge,
        ));
    }
}

/// 绘制单元格四边独立边框（支持细线/中粗/粗线/虚线/点线/双线及深浅色主题自适应）。
#[allow(clippy::too_many_arguments)]
fn paint_cell_borders(
    borders: Borders,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    scale: f32,
    theme: OfficeTheme,
    window: &mut Window,
) {
    let draw_edge = |edge: BorderEdge, horizontal: bool, x0: f32, y0: f32, len: f32, window: &mut Window| {
        if edge.style == BorderLineStyle::None || len <= 0.0 {
            return;
        }
        let thickness = match edge.style {
            BorderLineStyle::None => return,
            BorderLineStyle::Thin | BorderLineStyle::Dashed | BorderLineStyle::Dotted => 1.0f32,
            BorderLineStyle::Medium => 1.8f32,
            BorderLineStyle::Thick => 2.6f32,
            BorderLineStyle::Double => 2.4f32,
        };
        let color = theme.adapt_ink_color(edge.color, false);
        let bstyle = match edge.style {
            BorderLineStyle::Dashed | BorderLineStyle::Dotted => BorderStyle::Dashed,
            _ => BorderStyle::Solid,
        };
        let rect = if horizontal {
            Bounds::new(
                point(snap_px(x0, scale), snap_px(y0, scale)),
                size(px(len), px(thickness)),
            )
        } else {
            Bounds::new(
                point(snap_px(x0, scale), snap_px(y0, scale)),
                size(px(thickness), px(len)),
            )
        };
        if bstyle == BorderStyle::Solid {
            window.paint_quad(fill(rect, color));
        } else {
            window.paint_quad(quad(
                rect,
                px(0.0),
                gpui::transparent_black(),
                px(thickness),
                color,
                bstyle,
            ));
        }
    };

    draw_edge(borders.top, true, x, y, w, window);
    draw_edge(borders.bottom, true, x, y + h - 1.0, w, window);
    draw_edge(borders.left, false, x, y, h, window);
    draw_edge(borders.right, false, x + w - 1.0, y, h, window);
}

/// 在给定单元格矩形内执行 DirectWrite 文字整形与裁剪绘制（支持空邻格溢出、多行 `\n` 安全渲染、垂直对齐、夜间反色与自动换行）。
#[allow(clippy::too_many_arguments)]
fn paint_cell_text(
    cell: &CellRenderData,
    x: f32,
    y: f32,
    w: f32,
    clip_w: f32,
    h: f32,
    zoom: f32,
    theme: OfficeTheme,
    visual_theme: SheetVisualTheme,
    window: &mut Window,
    cx: &mut App,
) {
    if cell.text.is_empty() || w < 4.0 || h < 6.0 {
        return;
    }
    let cell_bounds = Bounds::new(
        point(px(x + 1.0), px(y + 1.0)),
        size(px((clip_w - 2.0).max(0.0)), px((h - 2.0).max(0.0))),
    );
    let pad_x = (6.0 * zoom).min((w * 0.18).max(2.0));
    let font_size = px((cell.font_size_pt * 1.18 * zoom).clamp(8.0, 48.0));

    let mut f = font(cell.font_family.clone());
    if cell.bold {
        f.weight = FontWeight::BOLD;
    }
    if cell.italic {
        f.style = FontStyle::Italic;
    }
    let _ = visual_theme;
    let has_light_explicit_bg = cell
        .fill_color
        .is_some_and(|bg| !theme.adapt_cell_fill(bg).1);
    let text_color = if cell.is_error {
        rgb(0xEF4444).into()
    } else {
        theme.adapt_ink_color(cell.text_color, has_light_explicit_bg)
    };
    let underline = cell.underline.then(|| UnderlineStyle {
        color: Some(text_color),
        thickness: px(1.0),
        wavy: false,
    });

    let effective_align = match cell.h_align {
        HorizontalAlign::General => {
            if cell.is_numeric {
                HorizontalAlign::Right
            } else {
                HorizontalAlign::Left
            }
        }
        other => other,
    };
    let line_h = font_size * 1.25;

    // 统一规范化 `\r\n`/`\r` 为 `\n`，彻底杜绝 `\n`/`\r` 直接传入 `shape_line` 触发 GPUI panic
    let normalized_text = if cell.text.contains('\r') {
        cell.text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        cell.text.clone()
    };
    let has_newline = normalized_text.contains('\n');

    if cell.wrap_text && w > pad_x * 2.0 + 8.0 {
        let wrap_w = px((w - pad_x * 2.0).max(12.0));
        let text: SharedString = normalized_text.clone().into();
        let run = TextRun {
            len: text.len(),
            font: f.clone(),
            color: text_color,
            background_color: None,
            underline,
            strikethrough: None,
        };
        if let Ok(lines) = window
            .text_system()
            .shape_text(text, font_size, &[run], Some(wrap_w), None)
        {
            let align = match effective_align {
                HorizontalAlign::Center => TextAlign::Center,
                HorizontalAlign::Right => TextAlign::Right,
                _ => TextAlign::Left,
            };
            let total_h: Pixels = lines
                .iter()
                .map(|l| l.size(line_h).height)
                .fold(px(0.0), |a, b| a + b);
            let mut cur_y = match cell.v_align {
                VerticalAlign::Top => px(y + 2.0),
                VerticalAlign::Bottom => px(y) + (px(h) - total_h - px(2.0)).max(px(1.0)),
                VerticalAlign::Middle => px(y) + ((px(h) - total_h) * 0.5).max(px(1.0)),
            };
            let wrap_box = Bounds::new(point(px(x + pad_x), px(y)), size(wrap_w, px(h)));
            window.with_content_mask(Some(ContentMask { bounds: cell_bounds }), |window| {
                for wl in lines {
                    let lh_block = wl.size(line_h).height;
                    let _ = wl.paint(
                        point(px(x + pad_x), cur_y),
                        line_h,
                        align,
                        Some(wrap_box),
                        window,
                        cx,
                    );
                    cur_y += lh_block;
                }
            });
            return;
        }
    }

    if has_newline {
        // 多行显式换行文本（如 Excel Alt+Enter）：逐行安全调用 `shape_line` 并按单元格对齐方式堆叠绘制
        let raw_lines: Vec<&str> = normalized_text.split('\n').collect();
        let total_h = line_h * raw_lines.len() as f32;
        let start_y = match cell.v_align {
            VerticalAlign::Top => px(y + 2.0),
            VerticalAlign::Bottom => px(y) + (px(h) - total_h - px(2.0)).max(px(1.0)),
            VerticalAlign::Middle => px(y) + ((px(h) - total_h) * 0.5).max(px(1.0)),
        };
        window.with_content_mask(Some(ContentMask { bounds: cell_bounds }), |window| {
            for (idx, line_str) in raw_lines.iter().enumerate() {
                if line_str.is_empty() {
                    continue;
                }
                let line_shared: SharedString = (*line_str).to_string().into();
                let run = TextRun {
                    len: line_shared.len(),
                    font: f.clone(),
                    color: text_color,
                    background_color: None,
                    underline,
                    strikethrough: None,
                };
                let shaped = window
                    .text_system()
                    .shape_line(line_shared, font_size, &[run], None);
                let text_x = match effective_align {
                    HorizontalAlign::Right => px(x + w - pad_x) - shaped.width,
                    HorizontalAlign::Center => px(x) + (px(w) - shaped.width) * 0.5,
                    _ => px(x + pad_x),
                };
                let text_y = start_y + line_h * idx as f32;
                let _ = shaped.paint(point(text_x, text_y), line_h, TextAlign::Left, None, window, cx);
            }
        });
        return;
    }

    let text: SharedString = normalized_text.into();
    let run = TextRun {
        len: text.len(),
        font: f,
        color: text_color,
        background_color: None,
        underline,
        strikethrough: None,
    };
    let shaped = window
        .text_system()
        .shape_line(text, font_size, &[run], None);
    let text_x = match effective_align {
        HorizontalAlign::Right => px(x + w - pad_x) - shaped.width,
        HorizontalAlign::Center => px(x) + (px(w) - shaped.width) * 0.5,
        _ => px(x + pad_x),
    };
    let single_lh = (shaped.ascent + shaped.descent + px(4.0)).max(font_size * 1.12);
    let text_y = match cell.v_align {
        VerticalAlign::Top => px(y + 1.0),
        VerticalAlign::Bottom => px(y) + (px(h) - single_lh - px(1.0)).max(px(0.0)),
        VerticalAlign::Middle => px(y) + ((px(h) - single_lh) * 0.5).max(px(0.0)),
    };

    window.with_content_mask(Some(ContentMask { bounds: cell_bounds }), |window| {
        let _ = shaped.paint(
            point(text_x, text_y),
            single_lh,
            TextAlign::Left,
            None,
            window,
            cx,
        );
    });
}

/// 绘制顶部列字母标题栏（冻结列 + 滚动列分离裁剪）。
#[allow(clippy::too_many_arguments)]
fn paint_col_headers(
    bounds: Bounds<Pixels>,
    ox: f32,
    bw: f32,
    scale: f32,
    one_px: Pixels,
    p: &SheetPaintPayload,
    snap: &GridLayoutSnapshot,
    window: &mut Window,
    cx: &mut App,
) {
    let col_header_bg = Bounds::new(
        point(bounds.left() + px(ROW_HEADER_WIDTH), bounds.top()),
        size(px((bw - ROW_HEADER_WIDTH).max(0.0)), px(COL_HEADER_HEIGHT)),
    );
    window.paint_quad(fill(col_header_bg, p.theme.header_bg));

    let (tl, br) = p.selection.normalized();
    let scroll_clip = Bounds::new(
        point(px(ox + snap.freeze_x), bounds.top()),
        size(px((bw - snap.freeze_x).max(0.0)), px(COL_HEADER_HEIGHT)),
    );
    paint_col_header_strip(scroll_clip, &snap.scroll_col_spans, ox, bounds.top(), scale, one_px, tl.col, br.col, p.theme, window, cx);

    if !snap.frozen_col_spans.is_empty() {
        let frozen_clip = Bounds::new(
            point(bounds.left() + px(ROW_HEADER_WIDTH), bounds.top()),
            size(px((snap.freeze_x - ROW_HEADER_WIDTH).max(0.0)), px(COL_HEADER_HEIGHT)),
        );
        paint_col_header_strip(frozen_clip, &snap.frozen_col_spans, ox, bounds.top(), scale, one_px, tl.col, br.col, p.theme, window, cx);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_col_header_strip(
    clip: Bounds<Pixels>,
    spans: &[(u32, f32, f32)],
    ox: f32,
    top: Pixels,
    scale: f32,
    one_px: Pixels,
    sel_c0: u32,
    sel_c1: u32,
    theme: OfficeTheme,
    window: &mut Window,
    cx: &mut App,
) {
    let header_font = font("Microsoft YaHei");
    let header_font_size = px(11.5);
    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
        for &(col, x0, x1) in spans {
            let selected = col >= sel_c0 && col <= sel_c1;
            let col_rect = Bounds::new(
                point(snap_px(ox + x0, scale), top),
                size(px((x1 - x0).max(0.0)), px(COL_HEADER_HEIGHT)),
            );
            if selected {
                window.paint_quad(fill(col_rect, theme.header_highlight));
                window.paint_quad(fill(
                    Bounds::new(
                        point(snap_px(ox + x0, scale), top + px(COL_HEADER_HEIGHT - 2.0)),
                        size(px((x1 - x0).max(0.0)), px(2.0)),
                    ),
                    theme.accent,
                ));
            }
            window.paint_quad(fill(
                Bounds::new(point(snap_px(ox + x1, scale), top), size(one_px, px(COL_HEADER_HEIGHT))),
                theme.border_subtle,
            ));

            let label: SharedString = col_to_name(col).into();
            let mut f = header_font.clone();
            if selected {
                f.weight = FontWeight::SEMIBOLD;
            }
            let run = TextRun {
                len: label.len(),
                font: f,
                color: if selected {
                    theme.accent.into()
                } else {
                    theme.text_secondary.into()
                },
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(label, header_font_size, &[run], None);
            let tx = px(ox + x0) + (px(x1 - x0) - line.width) * 0.5;
            let ty = top + px(4.5);
            let _ = line.paint(point(tx, ty), px(16.0), TextAlign::Left, None, window, cx);
        }
    });
}

/// 绘制左侧行号标题栏（冻结行 + 滚动行分离裁剪）。
#[allow(clippy::too_many_arguments)]
fn paint_row_headers(
    bounds: Bounds<Pixels>,
    oy: f32,
    bh: f32,
    scale: f32,
    one_px: Pixels,
    p: &SheetPaintPayload,
    snap: &GridLayoutSnapshot,
    window: &mut Window,
    cx: &mut App,
) {
    let row_header_bg = Bounds::new(
        point(bounds.left(), bounds.top() + px(COL_HEADER_HEIGHT)),
        size(px(ROW_HEADER_WIDTH), px((bh - COL_HEADER_HEIGHT).max(0.0))),
    );
    window.paint_quad(fill(row_header_bg, p.theme.header_bg));

    let (tl, br) = p.selection.normalized();
    let scroll_clip = Bounds::new(
        point(bounds.left(), px(oy + snap.freeze_y)),
        size(px(ROW_HEADER_WIDTH), px((bh - snap.freeze_y).max(0.0))),
    );
    paint_row_header_strip(scroll_clip, &snap.scroll_row_spans, oy, bounds.left(), scale, one_px, tl.row, br.row, p.theme, window, cx);

    if !snap.frozen_row_spans.is_empty() {
        let frozen_clip = Bounds::new(
            point(bounds.left(), bounds.top() + px(COL_HEADER_HEIGHT)),
            size(px(ROW_HEADER_WIDTH), px((snap.freeze_y - COL_HEADER_HEIGHT).max(0.0))),
        );
        paint_row_header_strip(frozen_clip, &snap.frozen_row_spans, oy, bounds.left(), scale, one_px, tl.row, br.row, p.theme, window, cx);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_row_header_strip(
    clip: Bounds<Pixels>,
    spans: &[(u32, f32, f32)],
    oy: f32,
    left: Pixels,
    scale: f32,
    one_px: Pixels,
    sel_r0: u32,
    sel_r1: u32,
    theme: OfficeTheme,
    window: &mut Window,
    cx: &mut App,
) {
    let header_font = font("Microsoft YaHei");
    let header_font_size = px(11.5);
    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
        for &(row, y0, y1) in spans {
            let selected = row >= sel_r0 && row <= sel_r1;
            let row_rect = Bounds::new(
                point(left, snap_px(oy + y0, scale)),
                size(px(ROW_HEADER_WIDTH), px((y1 - y0).max(0.0))),
            );
            if selected {
                window.paint_quad(fill(row_rect, theme.header_highlight));
                window.paint_quad(fill(
                    Bounds::new(
                        point(left + px(ROW_HEADER_WIDTH - 2.0), snap_px(oy + y0, scale)),
                        size(px(2.0), px((y1 - y0).max(0.0))),
                    ),
                    theme.accent,
                ));
            }
            window.paint_quad(fill(
                Bounds::new(point(left, snap_px(oy + y1, scale)), size(px(ROW_HEADER_WIDTH), one_px)),
                theme.border_subtle,
            ));

            let label: SharedString = (row + 1).to_string().into();
            let mut f = header_font.clone();
            if selected {
                f.weight = FontWeight::SEMIBOLD;
            }
            let run = TextRun {
                len: label.len(),
                font: f,
                color: if selected {
                    theme.accent.into()
                } else {
                    theme.text_secondary.into()
                },
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(label, header_font_size, &[run], None);
            let tx = left + (px(ROW_HEADER_WIDTH) - line.width) * 0.5;
            let ty = px(oy + y0) + ((px(y1 - y0) - px(16.0)) * 0.5).max(px(1.0));
            let _ = line.paint(point(tx, ty), px(16.0), TextAlign::Left, None, window, cx);
        }
    });
}
