//! 高性能 GPU 虚拟化无限电子表格画布（仅渲染可见视口单元格，物理像素对齐 1px 清晰网格线）。

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, Bounds, ContentMask, FontStyle, FontWeight, Pixels, Point, SharedString, TextAlign,
    TextRun, UnderlineStyle, Window, canvas, fill, font, point, prelude::*, px, quad, rgb, size,
};
use plume_core::HorizontalAlign;
use plume_io::col_to_name;
use plume_sheet::{
    CellCoord, CellRange, CellRenderData, DEFAULT_COL_WIDTH_PX, DEFAULT_ROW_HEIGHT_PX, MAX_COLS,
    MAX_ROWS, SheetDocument,
};

use crate::theme::{OfficeTheme, color_rgb_to_hsla};

/// 左侧行号标题栏逻辑宽度（像素）。
pub const ROW_HEADER_WIDTH: f32 = 46.0;

/// 顶部列字母标题栏逻辑高度（像素）。
pub const COL_HEADER_HEIGHT: f32 = 24.0;

/// 单帧可见视口几何快照，供鼠标点击、拖选与双击定位精确复用，避免渲染与命中测试坐标漂移。
#[derive(Debug, Clone, Default)]
pub struct GridLayoutSnapshot {
    /// 画布在窗口中的绝对边界。
    pub bounds: Bounds<Pixels>,
    /// 当前可见列区间 `(列索引, 相对左边界, 相对右边界)`。
    pub col_spans: Vec<(u32, f32, f32)>,
    /// 当前可见行区间 `(行索引, 相对上边界, 相对下边界)`。
    pub row_spans: Vec<(u32, f32, f32)>,
    /// 活动单元格在画布内的精确局部矩形 `(x, y, w, h)`（不可见时为 `None`）。
    pub active_cell_rect: Option<(f32, f32, f32, f32)>,
}

impl GridLayoutSnapshot {
    /// 将窗口绝对鼠标坐标命中测试为表格单元格坐标。
    pub fn hit_test_cell(&self, pos: Point<Pixels>) -> Option<CellCoord> {
        let lx = f32::from(pos.x - self.bounds.left());
        let ly = f32::from(pos.y - self.bounds.top());
        if lx < ROW_HEADER_WIDTH || ly < COL_HEADER_HEIGHT {
            return None;
        }
        let col = self
            .col_spans
            .iter()
            .find(|(_, x0, x1)| lx >= *x0 && lx < *x1)
            .map(|(c, _, _)| *c)?;
        let row = self
            .row_spans
            .iter()
            .find(|(_, y0, y1)| ly >= *y0 && ly < *y1)
            .map(|(r, _, _)| *r)?;
        Some(CellCoord::new(row, col))
    }

    /// 判断鼠标是否点击在列标题上，若命中则返回列索引。
    pub fn hit_test_col_header(&self, pos: Point<Pixels>) -> Option<u32> {
        let lx = f32::from(pos.x - self.bounds.left());
        let ly = f32::from(pos.y - self.bounds.top());
        if lx < ROW_HEADER_WIDTH || ly < 0.0 || ly >= COL_HEADER_HEIGHT {
            return None;
        }
        self.col_spans
            .iter()
            .find(|(_, x0, x1)| lx >= *x0 && lx < *x1)
            .map(|(c, _, _)| *c)
    }

    /// 判断鼠标是否点击在行标题上，若命中则返回行索引。
    pub fn hit_test_row_header(&self, pos: Point<Pixels>) -> Option<u32> {
        let lx = f32::from(pos.x - self.bounds.left());
        let ly = f32::from(pos.y - self.bounds.top());
        if lx < 0.0 || lx >= ROW_HEADER_WIDTH || ly < COL_HEADER_HEIGHT {
            return None;
        }
        self.row_spans
            .iter()
            .find(|(_, y0, y1)| ly >= *y0 && ly < *y1)
            .map(|(r, _, _)| *r)
    }
}

/// 单帧绘制数据包（在 render 阶段仅收集可见单元格，严禁遍历不可见区域）。
pub struct SheetPaintPayload {
    pub theme: OfficeTheme,
    pub active_cell: CellCoord,
    pub selection: CellRange,
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub zoom: f32,
    pub show_gridlines: bool,
    pub frozen_rows: u32,
    pub frozen_cols: u32,
    /// 可见列信息 `(列索引, 缩放后列宽)`，从滚动起点起按需采样。
    pub col_widths: Vec<(u32, f32)>,
    /// 可见行信息 `(行索引, 缩放后行高)`，从滚动起点起按需采样。
    pub row_heights: Vec<(u32, f32)>,
    /// 可见单元格渲染快照列表 `(行内序号, 列内序号, 渲染数据)`。
    pub visible_cells: Vec<(usize, usize, CellRenderData)>,
    /// 列滚动子像素偏移（实现平滑滚轮滚动）。
    pub sub_scroll_x: f32,
    /// 行滚动子像素偏移（实现平滑滚轮滚动）。
    pub sub_scroll_y: f32,
}

impl SheetPaintPayload {
    /// 基于当前视口估算尺寸按需构建可见区渲染数据包（O(可见单元格数)）。
    pub fn capture(
        doc: &SheetDocument,
        theme: OfficeTheme,
        est_viewport_w: f32,
        est_viewport_h: f32,
    ) -> Self {
        let zoom = doc.zoom.clamp(0.5, 2.5);
        let sheet_idx = doc.active_sheet;
        let def_col = DEFAULT_COL_WIDTH_PX * zoom;
        let def_row = DEFAULT_ROW_HEIGHT_PX * zoom;

        // O(1) 计算滚动起始行列与子像素偏移，确保 10 万行仍可 120 FPS 瞬时定位
        let first_col = ((doc.scroll_x.max(0.0) / def_col).floor() as u32).min(MAX_COLS - 1);
        let sub_scroll_x = doc.scroll_x.max(0.0) - (first_col as f32 * def_col);

        let first_row = ((doc.scroll_y.max(0.0) / def_row).floor() as u32).min(MAX_ROWS - 1);
        let sub_scroll_y = doc.scroll_y.max(0.0) - (first_row as f32 * def_row);

        let max_w = (est_viewport_w - ROW_HEADER_WIDTH).max(800.0) + 240.0;
        let max_h = (est_viewport_h - COL_HEADER_HEIGHT).max(600.0) + 180.0;

        let mut col_widths = Vec::with_capacity(28);
        let mut acc_x = -sub_scroll_x;
        let mut col = first_col;
        while acc_x < max_w && col < MAX_COLS && col_widths.len() < 80 {
            let w = doc.state.col_width_px(sheet_idx, col) * zoom;
            if w > 0.0 {
                col_widths.push((col, w));
                acc_x += w;
            }
            col += 1;
        }

        let mut row_heights = Vec::with_capacity(56);
        let mut acc_y = -sub_scroll_y;
        let mut row = first_row;
        while acc_y < max_h && row < MAX_ROWS && row_heights.len() < 160 {
            let h = doc.state.row_height_px(sheet_idx, row) * zoom;
            if h > 0.0 {
                row_heights.push((row, h));
                acc_y += h;
            }
            row += 1;
        }

        // 仅查询可见矩形内的单元格数据
        let mut visible_cells = Vec::new();
        for (ri, &(r, _)) in row_heights.iter().enumerate() {
            for (ci, &(c, _)) in col_widths.iter().enumerate() {
                let data = doc.cell_render_data(r, c);
                if !data.text.is_empty() || data.fill_color.is_some() {
                    visible_cells.push((ri, ci, data));
                }
            }
        }

        Self {
            theme,
            active_cell: doc.active_cell,
            selection: doc.selection,
            scroll_x: doc.scroll_x,
            scroll_y: doc.scroll_y,
            zoom,
            show_gridlines: doc.show_gridlines,
            frozen_rows: doc.state.frozen_rows(sheet_idx),
            frozen_cols: doc.state.frozen_cols(sheet_idx),
            col_widths,
            row_heights,
            visible_cells,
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
            let mut snap = GridLayoutSnapshot {
                bounds,
                col_spans: Vec::with_capacity(payload.col_widths.len()),
                row_spans: Vec::with_capacity(payload.row_heights.len()),
                active_cell_rect: None,
            };

            let mut x = ROW_HEADER_WIDTH - payload.sub_scroll_x;
            let width_limit = f32::from(bounds.size.width);
            for &(col, w) in &payload.col_widths {
                let x1 = x + w;
                if x < width_limit {
                    snap.col_spans.push((col, x, x1));
                }
                x = x1;
            }

            let mut y = COL_HEADER_HEIGHT - payload.sub_scroll_y;
            let height_limit = f32::from(bounds.size.height);
            for &(row, h) in &payload.row_heights {
                let y1 = y + h;
                if y < height_limit {
                    snap.row_spans.push((row, y, y1));
                }
                y = y1;
            }

            // 计算活动单元格局部矩形，供原位编辑器对齐
            if let (Some(&(_, cx0, cx1)), Some(&(_, cy0, cy1))) = (
                snap.col_spans.iter().find(|(c, _, _)| *c == payload.active_cell.col),
                snap.row_spans.iter().find(|(r, _, _)| *r == payload.active_cell.row),
            ) {
                snap.active_cell_rect = Some((cx0, cy0, cx1 - cx0, cy1 - cy0));
            }

            *layout_out.borrow_mut() = snap;
            payload
        },
        move |bounds, payload, window, cx| {
            let snap = layout_for_paint.borrow().clone();
            paint_spreadsheet(bounds, &payload, &snap, window, cx);
        },
    )
    .size_full()
}

/// 将逻辑像素值对齐到物理设备像素边界，消除 1px 网格线亚像素模糊。
#[inline]
fn snap_px(val: f32, scale: f32) -> Pixels {
    px((val * scale).round() / scale)
}

/// 在 GPU 场景中分层绘制电子表格：底色 -> 填充 -> 1px 网格线 -> 文本 -> 选区框与填充柄 -> 行列标题。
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

    let data_bounds = Bounds::new(
        point(bounds.left() + px(ROW_HEADER_WIDTH), bounds.top() + px(COL_HEADER_HEIGHT)),
        size(
            (bounds.size.width - px(ROW_HEADER_WIDTH)).max(px(0.0)),
            (bounds.size.height - px(COL_HEADER_HEIGHT)).max(px(0.0)),
        ),
    );

    // 1. 整体白底
    window.paint_quad(fill(bounds, p.theme.surface_white));

    // 2. 数据区裁剪绘制（单元格背景、网格线、文本、选区框与填充柄）
    window.with_content_mask(Some(ContentMask { bounds: data_bounds }), |window| {
        // 2a. 单元格自定义背景填充
        for &(ri, ci, ref cell) in &p.visible_cells {
            if let Some(bg) = cell.fill_color
                && let (Some(&(_, y0, y1)), Some(&(_, x0, x1))) =
                    (snap.row_spans.get(ri), snap.col_spans.get(ci))
            {
                let rect = Bounds::new(
                    point(snap_px(ox + x0, scale), snap_px(oy + y0, scale)),
                    size(px((x1 - x0).max(0.0)), px((y1 - y0).max(0.0))),
                );
                window.paint_quad(fill(rect, color_rgb_to_hsla(bg)));
            }
        }

        // 2b. 物理像素对齐的 1px 清晰网格线
        if p.show_gridlines {
            for &(_, _, x1) in &snap.col_spans {
                let gx = snap_px(ox + x1, scale);
                window.paint_quad(fill(
                    Bounds::new(
                        point(gx, bounds.top() + px(COL_HEADER_HEIGHT)),
                        size(one_px, (bounds.size.height - px(COL_HEADER_HEIGHT)).max(px(0.0))),
                    ),
                    p.theme.grid_line,
                ));
            }
            for &(_, _, y1) in &snap.row_spans {
                let gy = snap_px(oy + y1, scale);
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.left() + px(ROW_HEADER_WIDTH), gy),
                        size((bounds.size.width - px(ROW_HEADER_WIDTH)).max(px(0.0)), one_px),
                    ),
                    p.theme.grid_line,
                ));
            }
        }

        // 2c. 单元格文字 DirectWrite 渲染（每格独立裁剪防溢出相邻格）
        for &(ri, ci, ref cell) in &p.visible_cells {
            if cell.text.is_empty() {
                continue;
            }
            let (Some(&(_, y0, y1)), Some(&(_, x0, x1))) =
                (snap.row_spans.get(ri), snap.col_spans.get(ci))
            else {
                continue;
            };
            let cell_w = (x1 - x0).max(0.0);
            let cell_h = (y1 - y0).max(0.0);
            if cell_w < 4.0 || cell_h < 6.0 {
                continue;
            }

            let cell_bounds = Bounds::new(
                point(px(ox + x0 + 1.0), px(oy + y0 + 1.0)),
                size(px((cell_w - 2.0).max(0.0)), px((cell_h - 2.0).max(0.0))),
            );
            let pad_x = 6.0 * p.zoom;
            let font_size = px((cell.font_size_pt * 1.18 * p.zoom).clamp(8.0, 48.0));

            let mut f = font(cell.font_family.clone());
            if cell.bold {
                f.weight = FontWeight::BOLD;
            }
            if cell.italic {
                f.style = FontStyle::Italic;
            }
            let text_color = if cell.is_error {
                rgb(0xC62828).into()
            } else {
                cell.text_color
                    .map(color_rgb_to_hsla)
                    .unwrap_or_else(|| p.theme.text_primary.into())
            };
            let underline = cell.underline.then(|| UnderlineStyle {
                color: Some(text_color),
                thickness: px(1.0),
                wavy: false,
            });
            let text: SharedString = cell.text.clone().into();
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

            let text_x = match effective_align {
                HorizontalAlign::Right => {
                    px(ox + x1 - pad_x) - shaped.width
                }
                HorizontalAlign::Center => {
                    px(ox + x0) + (px(cell_w) - shaped.width) * 0.5
                }
                _ => px(ox + x0 + pad_x),
            };
            let line_h = font_size * 1.25;
            let text_y = px(oy + y0) + ((px(cell_h) - line_h) * 0.5).max(px(1.0));

            window.with_content_mask(Some(ContentMask { bounds: cell_bounds }), |window| {
                let _ = shaped.paint(
                    point(text_x, text_y),
                    line_h,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            });
        }

        // 2d. 选区蒙层、绿色外边框与右下角 6x6px 填充柄
        let (tl, br) = p.selection.normalized();
        let sel_x0 = snap
            .col_spans
            .iter()
            .find(|(c, _, _)| *c >= tl.col && *c <= br.col)
            .map(|(_, x0, _)| *x0);
        let sel_x1 = snap
            .col_spans
            .iter()
            .rev()
            .find(|(c, _, _)| *c >= tl.col && *c <= br.col)
            .map(|(_, _, x1)| *x1);
        let sel_y0 = snap
            .row_spans
            .iter()
            .find(|(r, _, _)| *r >= tl.row && *r <= br.row)
            .map(|(_, y0, _)| *y0);
        let sel_y1 = snap
            .row_spans
            .iter()
            .rev()
            .find(|(r, _, _)| *r >= tl.row && *r <= br.row)
            .map(|(_, _, y1)| *y1);

        if let (Some(sx0), Some(sx1), Some(sy0), Some(sy1)) = (sel_x0, sel_x1, sel_y0, sel_y1) {
            let sel_bounds = Bounds::new(
                point(snap_px(ox + sx0, scale), snap_px(oy + sy0, scale)),
                size(px((sx1 - sx0).max(0.0)), px((sy1 - sy0).max(0.0))),
            );

            // 多格选区填充半透明浅绿底色，活动单格保持白底清晰对比
            if !p.selection.is_single() {
                window.paint_quad(fill(sel_bounds, p.theme.selection_overlay));
                if let Some((ax, ay, aw, ah)) = snap.active_cell_rect {
                    let active_bg = Bounds::new(
                        point(snap_px(ox + ax + 1.0, scale), snap_px(oy + ay + 1.0, scale)),
                        size(px((aw - 2.0).max(0.0)), px((ah - 2.0).max(0.0))),
                    );
                    window.paint_quad(quad(
                        active_bg,
                        px(0.0),
                        gpui::transparent_black(),
                        px(1.0),
                        p.theme.accent,
                        gpui::BorderStyle::Solid,
                    ));
                }
            }

            // 选区外围 2px 绿色活动框
            window.paint_quad(quad(
                sel_bounds,
                px(0.0),
                gpui::transparent_black(),
                px(2.0),
                p.theme.accent,
                gpui::BorderStyle::Solid,
            ));

            // 右下角经典 6x6px 填充柄（带 1px 白色隔离描边）
            let handle_rect = Bounds::new(
                point(snap_px(ox + sx1 - 3.5, scale), snap_px(oy + sy1 - 3.5, scale)),
                size(px(7.0), px(7.0)),
            );
            window.paint_quad(quad(
                handle_rect,
                px(1.0),
                p.theme.accent,
                px(1.0),
                p.theme.surface_white,
                gpui::BorderStyle::Solid,
            ));
        }

        // 2e. 冻结窗格分隔指示线
        if p.frozen_rows > 0
            && let Some(&(_, _, fy)) = snap.row_spans.iter().find(|(r, _, _)| *r == p.frozen_rows - 1)
        {
            window.paint_quad(fill(
                Bounds::new(
                    point(bounds.left() + px(ROW_HEADER_WIDTH), snap_px(oy + fy, scale)),
                    size(px((bw - ROW_HEADER_WIDTH).max(0.0)), px(2.0)),
                ),
                rgb(0x8FA79A),
            ));
        }
    });

    // 3. 顶部列字母标题栏（随选区联动高亮）
    let col_header_bg = Bounds::new(
        point(bounds.left() + px(ROW_HEADER_WIDTH), bounds.top()),
        size(px((bw - ROW_HEADER_WIDTH).max(0.0)), px(COL_HEADER_HEIGHT)),
    );
    window.paint_quad(fill(col_header_bg, p.theme.header_bg));

    let (tl, br) = p.selection.normalized();
    let header_font = font("Microsoft YaHei");
    let header_font_size = px(11.5);

    window.with_content_mask(Some(ContentMask { bounds: col_header_bg }), |window| {
        for &(col, x0, x1) in &snap.col_spans {
            let selected = col >= tl.col && col <= br.col;
            let col_rect = Bounds::new(
                point(snap_px(ox + x0, scale), bounds.top()),
                size(px((x1 - x0).max(0.0)), px(COL_HEADER_HEIGHT)),
            );
            if selected {
                window.paint_quad(fill(col_rect, p.theme.header_highlight));
                // 底部 2px 绿色联动高亮条
                window.paint_quad(fill(
                    Bounds::new(
                        point(snap_px(ox + x0, scale), bounds.top() + px(COL_HEADER_HEIGHT - 2.0)),
                        size(px((x1 - x0).max(0.0)), px(2.0)),
                    ),
                    p.theme.accent,
                ));
            }
            // 列标题右分隔线
            window.paint_quad(fill(
                Bounds::new(
                    point(snap_px(ox + x1, scale), bounds.top()),
                    size(one_px, px(COL_HEADER_HEIGHT)),
                ),
                p.theme.border_subtle,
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
                    p.theme.accent.into()
                } else {
                    p.theme.text_secondary.into()
                },
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(label, header_font_size, &[run], None);
            let tx = px(ox + x0) + (px(x1 - x0) - line.width) * 0.5;
            let ty = bounds.top() + px(4.5);
            let _ = line.paint(point(tx, ty), px(16.0), TextAlign::Left, None, window, cx);
        }
    });

    // 4. 左侧行号标题栏（随选区联动高亮）
    let row_header_bg = Bounds::new(
        point(bounds.left(), bounds.top() + px(COL_HEADER_HEIGHT)),
        size(px(ROW_HEADER_WIDTH), px((bh - COL_HEADER_HEIGHT).max(0.0))),
    );
    window.paint_quad(fill(row_header_bg, p.theme.header_bg));

    window.with_content_mask(Some(ContentMask { bounds: row_header_bg }), |window| {
        for &(row, y0, y1) in &snap.row_spans {
            let selected = row >= tl.row && row <= br.row;
            let row_rect = Bounds::new(
                point(bounds.left(), snap_px(oy + y0, scale)),
                size(px(ROW_HEADER_WIDTH), px((y1 - y0).max(0.0))),
            );
            if selected {
                window.paint_quad(fill(row_rect, p.theme.header_highlight));
                // 右侧 2px 绿色联动高亮条
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.left() + px(ROW_HEADER_WIDTH - 2.0), snap_px(oy + y0, scale)),
                        size(px(2.0), px((y1 - y0).max(0.0))),
                    ),
                    p.theme.accent,
                ));
            }
            // 行标题底分隔线
            window.paint_quad(fill(
                Bounds::new(
                    point(bounds.left(), snap_px(oy + y1, scale)),
                    size(px(ROW_HEADER_WIDTH), one_px),
                ),
                p.theme.border_subtle,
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
                    p.theme.accent.into()
                } else {
                    p.theme.text_secondary.into()
                },
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(label, header_font_size, &[run], None);
            let tx = bounds.left() + (px(ROW_HEADER_WIDTH) - line.width) * 0.5;
            let ty = px(oy + y0) + ((px(y1 - y0) - px(16.0)) * 0.5).max(px(1.0));
            let _ = line.paint(point(tx, ty), px(16.0), TextAlign::Left, None, window, cx);
        }
    });

    // 5. 左上角全选交叉格（含 WPS 经典右下小三角装饰）
    let corner_rect = Bounds::new(
        bounds.origin,
        size(px(ROW_HEADER_WIDTH), px(COL_HEADER_HEIGHT)),
    );
    window.paint_quad(fill(corner_rect, p.theme.header_bg));
    // 右下角微三角标识
    window.paint_quad(fill(
        Bounds::new(
            point(bounds.left() + px(ROW_HEADER_WIDTH - 10.0), bounds.top() + px(COL_HEADER_HEIGHT - 10.0)),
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
