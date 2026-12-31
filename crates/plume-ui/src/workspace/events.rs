//! 全局键盘快捷键分发以及电子表格画布的鼠标选区、智能填充柄拖拽、格式刷与滚轮缩放处理。

use gpui::{
    Context, CursorStyle, Focusable, KeyDownEvent, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ScrollDelta, ScrollEvent, Window,
};
use plume_io::col_to_name;
use plume_sheet::{CellCoord, CellRange, DEFAULT_COL_WIDTH_PX, DEFAULT_ROW_HEIGHT_PX};

use crate::sheet_canvas::ResizeGuide;

use super::{ContextMenuKind, DocumentTab, PlumeWorkspace};

impl PlumeWorkspace {
    /// 计算智能填充柄从源选区向右下拖拽时的单轴扩展预览矩形。
    pub(super) fn compute_fill_preview(src: CellRange, hovered: CellCoord) -> CellRange {
        let (tl, br) = src.normalized();
        let dr = hovered.row.saturating_sub(br.row);
        let dc = hovered.col.saturating_sub(br.col);
        if dr == 0 && dc == 0 {
            return src;
        }
        if dr >= dc {
            CellRange::new(tl, CellCoord::new(hovered.row, br.col))
        } else {
            CellRange::new(tl, CellCoord::new(br.row, hovered.col))
        }
    }

    /// 表格键盘导航、快捷键与直接键入编辑处理。
    pub(super) fn on_workspace_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        let ctrl = ks.modifiers.control;
        let shift = ks.modifiers.shift;

        // 当任意行内输入框或 Word 连续编辑器处于焦点态时，将常规字符与文本剪贴板键完整交由编辑器自身处理
        let input_focused = self.formula_input.focus_handle(cx).is_focused(window)
            || self.doc_editor.focus_handle(cx).is_focused(window)
            || self.doc_input.focus_handle(cx).is_focused(window)
            || self.sheet_rename_input.focus_handle(cx).is_focused(window)
            || self.doc_find_input.focus_handle(cx).is_focused(window)
            || self.doc_replace_input.focus_handle(cx).is_focused(window)
            || self.sheet_comment_input.focus_handle(cx).is_focused(window);

        if ctrl {
            match ks.key.as_str() {
                "s" => {
                    self.flush_pending_inline_edits(window, cx);
                    self.save_action(shift, cx);
                    return;
                }
                "w" => {
                    let idx = self.active_tab;
                    self.request_close_tab(idx, window, cx);
                    return;
                }
                "o" if !input_focused => {
                    self.open_file_action(window, cx);
                    return;
                }
                "z" if !input_focused => {
                    if shift {
                        self.redo_action(window, cx);
                    } else {
                        self.undo_action(window, cx);
                    }
                    return;
                }
                "y" if !input_focused => {
                    self.redo_action(window, cx);
                    return;
                }
                "c" if !input_focused => {
                    self.copy_action(cx);
                    return;
                }
                "x" if !input_focused => {
                    self.cut_action(window, cx);
                    return;
                }
                "v" if !input_focused => {
                    self.paste_action(window, cx);
                    return;
                }
                "b" => {
                    match self.current_tab_mut() {
                        DocumentTab::Sheet(s) => {
                            let _ = s.toggle_bold();
                        }
                        DocumentTab::Doc(d) => d.toggle_bold(),
                    }
                    cx.notify();
                    return;
                }
                "i" => {
                    match self.current_tab_mut() {
                        DocumentTab::Sheet(s) => {
                            let _ = s.toggle_italic();
                        }
                        DocumentTab::Doc(d) => d.toggle_italic(),
                    }
                    cx.notify();
                    return;
                }
                "u" => {
                    match self.current_tab_mut() {
                        DocumentTab::Sheet(s) => {
                            let _ = s.toggle_underline();
                        }
                        DocumentTab::Doc(d) => d.toggle_underline(),
                    }
                    cx.notify();
                    return;
                }
                "f" => {
                    self.open_doc_find_bar(false, window, cx);
                    return;
                }
                "h" => {
                    self.open_doc_find_bar(true, window, cx);
                    return;
                }
                "enter" => {
                    if self.doc_editing_table_cell.is_some() {
                        let cur_val = self.doc_input.read(cx).text().to_string();
                        self.commit_active_doc_editor(cur_val, window, cx);
                    }
                    if let DocumentTab::Doc(d) = self.current_tab_mut() {
                        d.add_paragraph_after_active("");
                        let idx = d.active_paragraph;
                        self.begin_doc_paragraph_edit(idx, window, cx);
                        return;
                    }
                }
                _ => {}
            }
        }

        if input_focused {
            return;
        }

        if ks.key == "escape" {
            self.file_menu_open = false;
            self.context_menu = None;
            self.close_prompt = None;
            self.filter_popup_col = None;
            self.format_painter = None;
            self.format_painter_locked = false;
            self.fill_dragging = false;
            self.fill_preview = None;
            self.resizing_col = None;
            self.resizing_row = None;
            self.resize_guide = None;
            self.renaming_sheet_idx = None;
            self.doc_find_open = false;
            self.sheet_comment_open = false;
            self.doc_editing_table_cell = None;
            cx.notify();
            return;
        }

        // 以下按键仅在表格非编辑态下处理
        if !matches!(self.current_tab(), DocumentTab::Sheet(_)) || self.cell_editing {
            return;
        }

        match ks.key.as_str() {
            "up" => self.move_sheet_selection(-1, 0, shift, window, cx),
            "down" => self.move_sheet_selection(1, 0, shift, window, cx),
            "left" => self.move_sheet_selection(0, -1, shift, window, cx),
            "right" => self.move_sheet_selection(0, 1, shift, window, cx),
            "tab" => self.move_sheet_selection(0, if shift { -1 } else { 1 }, false, window, cx),
            "enter" => self.move_sheet_selection(if shift { -1 } else { 1 }, 0, false, window, cx),
            "f2" => self.begin_cell_edit(None, window, cx),
            "delete" | "backspace" => {
                if let DocumentTab::Sheet(s) = self.current_tab_mut() {
                    let _ = s.clear_selection();
                }
                self.sync_formula_bar_from_active_cell(Some(window), cx);
                self.status_hint = "已清除选区内容".to_string();
                cx.notify();
            }
            _ => {
                // 直接键入任意可打印字符即进入原位编辑（与 Excel / WPS 体验一致）
                if !ctrl
                    && !ks.modifiers.alt
                    && let Some(ch) = ks.key_char.as_ref()
                    && !ch.is_empty()
                    && ch.chars().all(|c| !c.is_control())
                {
                    self.begin_cell_edit(Some(ch.clone()), window, cx);
                }
            }
        }
    }

    /// 移动表格活动单元格并自动滚动视口以保持可见。
    pub(super) fn move_sheet_selection(
        &mut self,
        dr: i32,
        dc: i32,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let DocumentTab::Sheet(sheet) = self.current_tab_mut() {
            sheet.move_active_cell(dr, dc, extend);
            let target = if extend {
                sheet.selection.end
            } else {
                sheet.active_cell
            };
            let cell_top = target.row as f32 * DEFAULT_ROW_HEIGHT_PX * sheet.zoom;
            let cell_left = target.col as f32 * DEFAULT_COL_WIDTH_PX * sheet.zoom;
            if cell_top < sheet.scroll_y {
                sheet.scroll_y = cell_top;
            } else if cell_top > sheet.scroll_y + 480.0 {
                sheet.scroll_y = (cell_top - 420.0).max(0.0);
            }
            if cell_left < sheet.scroll_x {
                sheet.scroll_x = cell_left;
            } else if cell_left > sheet.scroll_x + 920.0 {
                sheet.scroll_x = (cell_left - 800.0).max(0.0);
            }
        }
        self.sync_formula_bar_from_active_cell(Some(window), cx);
        cx.notify();
    }

    /// 表格画布鼠标按下事件（筛选下拉按钮、填充柄拖拽、单击选格/格式刷、双击编辑、行列头选中）。
    pub(super) fn on_grid_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.file_menu_open = false;
        self.context_menu = None;
        self.renaming_sheet_idx = None;

        let snap = self.grid_layout.borrow().clone();

        // 0. 优先命中列宽/行高表头分隔线（单击拖拽调宽/调高，双击自动适配最佳列宽/行高）
        if let Some((col, _)) = snap.hit_test_col_resize(event.position) {
            if self.cell_editing {
                let text = self.formula_input.read(cx).text().to_string();
                self.commit_active_cell_input(text, 0, 0, window, cx);
            }
            if event.click_count >= 2 {
                if let DocumentTab::Sheet(sheet) = self.current_tab_mut() {
                    let fitted = sheet.state.auto_fit_col_width(sheet.active_sheet, col);
                    self.status_hint = format!(
                        "已自动调整 {} 列宽为 {:.0} px ({:.1} 字符)",
                        col_to_name(col),
                        fitted,
                        fitted / 9.0
                    );
                }
                self.record_wal("auto_fit_col", serde_json::json!({ "col": col }));
                cx.notify();
                return;
            }
            let init_w = match self.current_tab() {
                DocumentTab::Sheet(sheet) => sheet.state.col_width_px(sheet.active_sheet, col),
                DocumentTab::Doc(_) => DEFAULT_COL_WIDTH_PX,
            };
            let lx = f32::from(event.position.x - snap.bounds.left());
            self.resizing_col = Some((col, f32::from(event.position.x), init_w));
            self.resize_guide = Some(ResizeGuide::Col { x: lx });
            self.grid_hover_cursor = Some(CursorStyle::ResizeColumn);
            self.status_hint = format!(
                "调整 {} 列宽: {:.0} px ({:.1} 字符)",
                col_to_name(col),
                init_w,
                init_w / 9.0
            );
            cx.notify();
            return;
        }

        if let Some((row, _)) = snap.hit_test_row_resize(event.position) {
            if self.cell_editing {
                let text = self.formula_input.read(cx).text().to_string();
                self.commit_active_cell_input(text, 0, 0, window, cx);
            }
            if event.click_count >= 2 {
                if let DocumentTab::Sheet(sheet) = self.current_tab_mut() {
                    let fitted = sheet.state.auto_fit_row_height(sheet.active_sheet, row);
                    self.status_hint = format!(
                        "已自动调整第 {} 行高为 {:.0} px ({:.1} 磅)",
                        row + 1,
                        fitted,
                        fitted / 1.5625
                    );
                }
                self.record_wal("auto_fit_row", serde_json::json!({ "row": row }));
                cx.notify();
                return;
            }
            let init_h = match self.current_tab() {
                DocumentTab::Sheet(sheet) => sheet.state.row_height_px(sheet.active_sheet, row),
                DocumentTab::Doc(_) => DEFAULT_ROW_HEIGHT_PX,
            };
            let ly = f32::from(event.position.y - snap.bounds.top());
            self.resizing_row = Some((row, f32::from(event.position.y), init_h));
            self.resize_guide = Some(ResizeGuide::Row { y: ly });
            self.grid_hover_cursor = Some(CursorStyle::ResizeRow);
            self.status_hint = format!(
                "调整第 {} 行高: {:.0} px ({:.1} 磅)",
                row + 1,
                init_h,
                init_h / 1.5625
            );
            cx.notify();
            return;
        }

        // 1. 优先命中自动筛选表头下拉按钮
        if let Some(col) = snap.hit_test_filter_button(event.position) {
            self.filter_popup_col = if self.filter_popup_col == Some(col) {
                None
            } else {
                Some(col)
            };
            cx.notify();
            return;
        }
        self.filter_popup_col = None;

        // 若正在原位编辑，先提交当前编辑内容
        if self.cell_editing {
            let text = self.formula_input.read(cx).text().to_string();
            self.commit_active_cell_input(text, 0, 0, window, cx);
        }

        // 2. 命中活动选区右下角智能填充柄
        if self.format_painter.is_none() && snap.hit_test_fill_handle(event.position) {
            let initial_sel = match self.current_tab() {
                DocumentTab::Sheet(sheet) => Some(sheet.selection),
                DocumentTab::Doc(_) => None,
            };
            if let Some(sel) = initial_sel {
                self.fill_dragging = true;
                self.fill_preview = Some(sel);
                self.status_hint = "拖动填充柄以自动扩展序列或改写公式引用".to_string();
            }
            window.focus(&self.workspace_focus, cx);
            cx.notify();
            return;
        }

        // 3. 普通单元格点击（支持合并单元格锚点解析）
        if let Some(coord) = snap.hit_test_cell(event.position) {
            if let DocumentTab::Sheet(sheet) = self.current_tab_mut() {
                let anchor = sheet.resolve_merge_anchor(coord);
                let merged = sheet
                    .state
                    .find_merge_containing(sheet.active_sheet, coord.row, coord.col);
                if event.modifiers.shift {
                    sheet.selection.end = coord;
                } else {
                    sheet.active_cell = anchor;
                    sheet.selection = merged
                        .map(|m| m.to_range())
                        .unwrap_or_else(|| CellRange::single(anchor));
                    self.grid_dragging = true;
                }
            }
            self.sync_formula_bar_from_active_cell(Some(window), cx);
            if event.click_count >= 2 && self.format_painter.is_none() {
                self.grid_dragging = false;
                self.begin_cell_edit(None, window, cx);
            } else {
                window.focus(&self.workspace_focus, cx);
                cx.notify();
            }
            return;
        }

        if let Some(col) = snap.hit_test_col_header(event.position) {
            if let DocumentTab::Sheet(sheet) = self.current_tab_mut() {
                sheet.active_cell = CellCoord::new(0, col);
                sheet.selection = CellRange::new(CellCoord::new(0, col), CellCoord::new(999, col));
            }
            self.sync_formula_bar_from_active_cell(Some(window), cx);
            window.focus(&self.workspace_focus, cx);
            cx.notify();
            return;
        }

        if let Some(row) = snap.hit_test_row_header(event.position) {
            if let DocumentTab::Sheet(sheet) = self.current_tab_mut() {
                sheet.active_cell = CellCoord::new(row, 0);
                sheet.selection = CellRange::new(CellCoord::new(row, 0), CellCoord::new(row, 63));
            }
            self.sync_formula_bar_from_active_cell(Some(window), cx);
            window.focus(&self.workspace_focus, cx);
            cx.notify();
        }
    }

    /// 表格画布鼠标移动（动态切换列宽/行高调整光标，或驱动实时列宽/行高拖拽、智能填充柄与框选）。
    pub(super) fn on_grid_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let snap = self.grid_layout.borrow().clone();

        if let Some((col, start_x, init_w)) = self.resizing_col {
            if !event.dragging() {
                self.resizing_col = None;
                self.resize_guide = None;
                cx.notify();
                return;
            }
            let dx = f32::from(event.position.x) - start_x;
            let mut updated_w = init_w;
            if let DocumentTab::Sheet(sheet) = self.current_tab_mut() {
                let z = sheet.zoom.clamp(0.5, 2.5);
                updated_w = (init_w + dx / z).clamp(24.0, 600.0);
                sheet.state.set_col_width_px(sheet.active_sheet, col, updated_w);
            }
            let lx = f32::from(event.position.x - snap.bounds.left()).max(46.0);
            self.resize_guide = Some(ResizeGuide::Col { x: lx });
            self.status_hint = format!(
                "列 {} 宽度: {:.0} px ({:.1} 字符)",
                col_to_name(col),
                updated_w,
                updated_w / 9.0
            );
            cx.notify();
            return;
        }

        if let Some((row, start_y, init_h)) = self.resizing_row {
            if !event.dragging() {
                self.resizing_row = None;
                self.resize_guide = None;
                cx.notify();
                return;
            }
            let dy = f32::from(event.position.y) - start_y;
            let mut updated_h = init_h;
            if let DocumentTab::Sheet(sheet) = self.current_tab_mut() {
                let z = sheet.zoom.clamp(0.5, 2.5);
                updated_h = (init_h + dy / z).clamp(16.0, 400.0);
                sheet.state.set_row_height_px(sheet.active_sheet, row, updated_h);
            }
            let ly = f32::from(event.position.y - snap.bounds.top()).max(24.0);
            self.resize_guide = Some(ResizeGuide::Row { y: ly });
            self.status_hint = format!(
                "第 {} 行高: {:.0} px ({:.1} 磅)",
                row + 1,
                updated_h,
                updated_h / 1.5625
            );
            cx.notify();
            return;
        }

        if !event.dragging() {
            let next_cursor = if snap.hit_test_col_resize(event.position).is_some() {
                Some(CursorStyle::ResizeColumn)
            } else if snap.hit_test_row_resize(event.position).is_some() {
                Some(CursorStyle::ResizeRow)
            } else if snap.hit_test_fill_handle(event.position) {
                Some(CursorStyle::Crosshair)
            } else {
                None
            };
            if self.grid_hover_cursor != next_cursor {
                self.grid_hover_cursor = next_cursor;
                cx.notify();
            }
            return;
        }

        if self.fill_dragging {
            if let Some(coord) = snap.hit_test_cell(event.position)
                && let DocumentTab::Sheet(sheet) = self.current_tab()
            {
                let next_preview = Self::compute_fill_preview(sheet.selection, coord);
                if self.fill_preview != Some(next_preview) {
                    self.fill_preview = Some(next_preview);
                    cx.notify();
                }
            }
            return;
        }

        if !self.grid_dragging {
            return;
        }
        if let Some(coord) = snap.hit_test_cell(event.position)
            && let DocumentTab::Sheet(sheet) = self.current_tab_mut()
            && sheet.selection.end != coord
        {
            sheet.selection.end = coord;
            cx.notify();
        }
    }

    /// 结束列宽/行高拖拽、鼠标框选、提交智能填充柄扩展或落地格式刷样式。
    pub(super) fn on_grid_mouse_up(
        &mut self,
        _: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((col, _, _)) = self.resizing_col.take() {
            self.resize_guide = None;
            if let DocumentTab::Sheet(sheet) = self.current_tab() {
                let w = sheet.state.col_width_px(sheet.active_sheet, col);
                self.record_wal(
                    "resize_col",
                    serde_json::json!({ "col": col, "width_px": w }),
                );
                self.status_hint = format!(
                    "已调整 {} 列宽为 {:.0} px ({:.1} 字符)",
                    col_to_name(col),
                    w,
                    w / 9.0
                );
            }
            cx.notify();
            return;
        }

        if let Some((row, _, _)) = self.resizing_row.take() {
            self.resize_guide = None;
            if let DocumentTab::Sheet(sheet) = self.current_tab() {
                let h = sheet.state.row_height_px(sheet.active_sheet, row);
                self.record_wal(
                    "resize_row",
                    serde_json::json!({ "row": row, "height_px": h }),
                );
                self.status_hint = format!(
                    "已调整第 {} 行高为 {:.0} px ({:.1} 磅)",
                    row + 1,
                    h,
                    h / 1.5625
                );
            }
            cx.notify();
            return;
        }

        if self.fill_dragging {
            self.fill_dragging = false;
            if let Some(preview) = self.fill_preview.take() {
                let mut filled_count = 0usize;
                if let DocumentTab::Sheet(sheet) = self.current_tab_mut()
                    && preview != sheet.selection
                {
                    match sheet.apply_smart_fill(preview) {
                        Ok(n) => {
                            filled_count = n;
                        }
                        Err(e) => {
                            self.status_hint = format!("智能填充失败: {e}");
                        }
                    }
                }
                if filled_count > 0 {
                    self.record_wal(
                        "smart_fill",
                        serde_json::json!({ "target": preview.to_a1(), "cells": filled_count }),
                    );
                    self.status_hint = format!("已完成智能填充（更新 {filled_count} 个单元格）");
                    self.sync_formula_bar_from_active_cell(Some(window), cx);
                }
            }
            cx.notify();
            return;
        }

        if self.grid_dragging {
            self.grid_dragging = false;
            if let Some(copied_style) = self.format_painter.clone() {
                if let DocumentTab::Sheet(sheet) = self.current_tab_mut() {
                    if sheet.apply_format_painter_style(&copied_style).is_ok() {
                        self.status_hint = "已应用格式刷样式".to_string();
                    }
                }
                self.record_wal("format_painter", serde_json::json!({ "applied": true }));
                if !self.format_painter_locked {
                    self.format_painter = None;
                }
                cx.notify();
            }
        }
    }

    /// 表格画布右键事件：区分列标、行号与数据单元格，自动同步选区并弹出对应 WPS 上下文菜单。
    pub(super) fn on_grid_right_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        window.prevent_default();
        self.file_menu_open = false;
        self.filter_popup_col = None;
        self.renaming_sheet_idx = None;

        if self.cell_editing {
            let text = self.formula_input.read(cx).text().to_string();
            self.commit_active_cell_input(text, 0, 0, window, cx);
        }

        let snap = self.grid_layout.borrow().clone();

        if let Some(col) = snap.hit_test_col_header(event.position) {
            if let DocumentTab::Sheet(sheet) = self.current_tab_mut() {
                sheet.active_cell = CellCoord::new(0, col);
                sheet.selection = CellRange::new(CellCoord::new(0, col), CellCoord::new(999, col));
            }
            self.sync_formula_bar_from_active_cell(Some(window), cx);
            self.open_context_menu(ContextMenuKind::SheetColHeader { col }, event.position, cx);
            return;
        }

        if let Some(row) = snap.hit_test_row_header(event.position) {
            if let DocumentTab::Sheet(sheet) = self.current_tab_mut() {
                sheet.active_cell = CellCoord::new(row, 0);
                sheet.selection = CellRange::new(CellCoord::new(row, 0), CellCoord::new(row, 63));
            }
            self.sync_formula_bar_from_active_cell(Some(window), cx);
            self.open_context_menu(ContextMenuKind::SheetRowHeader { row }, event.position, cx);
            return;
        }

        if let Some(coord) = snap.hit_test_cell(event.position) {
            let mut target_coord = coord;
            if let DocumentTab::Sheet(sheet) = self.current_tab_mut() {
                let anchor = sheet.resolve_merge_anchor(coord);
                target_coord = anchor;
                if !sheet.selection.contains(coord.row, coord.col) {
                    let merged = sheet
                        .state
                        .find_merge_containing(sheet.active_sheet, coord.row, coord.col);
                    sheet.active_cell = anchor;
                    sheet.selection = merged
                        .map(|m| m.to_range())
                        .unwrap_or_else(|| CellRange::single(anchor));
                }
            }
            self.sync_formula_bar_from_active_cell(Some(window), cx);
            self.open_context_menu(
                ContextMenuKind::SheetCell {
                    row: target_coord.row,
                    col: target_coord.col,
                },
                event.position,
                cx,
            );
        }
    }

    /// 表格滚轮滚动与 `Ctrl+滚轮` 缩放。
    pub(super) fn on_grid_scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu = None;
        let (dx, dy) = match event.delta {
            ScrollDelta::Pixels(pt) => (f32::from(pt.x), f32::from(pt.y)),
            ScrollDelta::Lines(pt) => (pt.x * 48.0, pt.y * 48.0),
        };
        if event.modifiers.control {
            let z = self.current_tab().zoom();
            let step = if dy > 0.0 { 0.1 } else { -0.1 };
            self.current_tab_mut().set_zoom(z + step);
            cx.notify();
            return;
        }
        if let DocumentTab::Sheet(sheet) = self.current_tab_mut() {
            if event.modifiers.shift {
                sheet.scroll_x = (sheet.scroll_x - dy).max(0.0);
            } else {
                sheet.scroll_x = (sheet.scroll_x - dx).max(0.0);
                sheet.scroll_y = (sheet.scroll_y - dy).max(0.0);
            }
            cx.notify();
        }
    }
}
