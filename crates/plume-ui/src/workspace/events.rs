//! 全局键盘快捷键分发以及电子表格画布的鼠标选区、智能填充柄拖拽、格式刷与滚轮缩放处理。

use gpui::{
    Context, CursorStyle, Focusable, KeyDownEvent, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ScrollDelta, ScrollEvent, Window,
};
use plume_io::{col_to_name, parse_range_ref};
use plume_sheet::{
    CellCoord, CellRange, DEFAULT_COL_WIDTH_PX, DEFAULT_ROW_HEIGHT_PX,
    formula_can_insert_cell_ref,
};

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

    /// 表格键盘导航、快捷键兜底与直接键入编辑处理。
    pub(super) fn on_workspace_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        let ctrl = ks.modifiers.control;
        let shift = ks.modifiers.shift;
        let key_lower = ks.key.to_ascii_lowercase();

        // 当任意行内输入框或 Word 连续编辑器处于焦点态时，常规字符与文本快捷键交由各自 on_action 处理，绝不重复触发
        let input_focused = self.formula_input.focus_handle(cx).is_focused(window)
            || self.doc_editor.focus_handle(cx).is_focused(window)
            || self.doc_input.focus_handle(cx).is_focused(window)
            || self.sheet_rename_input.focus_handle(cx).is_focused(window)
            || self.doc_find_input.focus_handle(cx).is_focused(window)
            || self.doc_replace_input.focus_handle(cx).is_focused(window)
            || self.sheet_comment_input.focus_handle(cx).is_focused(window)
            || self.custom_color_input.focus_handle(cx).is_focused(window)
            || self.formula_dialog_search.focus_handle(cx).is_focused(window);

        if ctrl && key_lower == "enter" {
            if self.doc_editing_table_cell.is_some() {
                let cur_val = self.doc_input.read(cx).text().to_string();
                self.commit_active_doc_editor(cur_val, window, cx);
            }
            if let Some(DocumentTab::Doc(d)) = self.current_tab_mut() {
                d.add_paragraph_after_active("");
                let idx = d.active_paragraph;
                self.begin_doc_paragraph_edit(idx, window, cx);
                return;
            }
        }

        if key_lower == "escape"
            && (self.doc_font_dialog.is_some() || self.doc_paragraph_dialog.is_some())
        {
            self.doc_font_dialog = None;
            self.doc_paragraph_dialog = None;
            self.focus_doc_editor(window, cx);
            cx.notify();
            return;
        }

        if input_focused {
            return;
        }

        if key_lower == "escape" {
            self.file_menu_open = false;
            self.ribbon_popup = None;
            self.formula_menu = None;
            self.formula_dialog_open = false;
            self.formula_point_anchor = None;
            self.formula_point_span = None;
            self.context_menu = None;
            self.doc_mini_toolbar = None;
            self.doc_font_dialog = None;
            self.doc_paragraph_dialog = None;
            self.doc_format_painter = None;
            self.close_prompt = None;
            self.filter_popup_col = None;
            self.format_painter = None;
            self.format_painter_locked = false;
            self.fill_dragging = false;
            self.fill_preview = None;
            self.resizing_col = None;
            self.resizing_row = None;
            self.resize_guide = None;
            self.h_scroll_drag = None;
            self.v_scroll_drag = None;
            self.renaming_sheet_idx = None;
            self.doc_find_open = false;
            self.sheet_comment_open = false;
            self.doc_editing_table_cell = None;
            if self.selected_doc_image.take().is_some() {
                self.focus_doc_editor(window, cx);
            }
            cx.notify();
            return;
        }

        // Word 图片选中态下按 Delete / Backspace 直接删除图片（Ctrl+Z 可撤销恢复），按 +/- 快捷等比缩放
        if matches!(self.current_tab(), Some(DocumentTab::Doc(_)))
            && let Some((p_idx, img_idx)) = self.selected_doc_image
        {
            match key_lower.as_str() {
                "delete" | "backspace" => {
                    self.delete_doc_image_action(p_idx, img_idx, window, cx);
                    return;
                }
                "+" | "=" => {
                    self.handle_doc_canvas_action(
                        crate::doc_canvas::DocCanvasAction::ResizeImageScale(p_idx, img_idx, 1.15),
                        window,
                        cx,
                    );
                    return;
                }
                "-" => {
                    self.handle_doc_canvas_action(
                        crate::doc_canvas::DocCanvasAction::ResizeImageScale(p_idx, img_idx, 0.85),
                        window,
                        cx,
                    );
                    return;
                }
                _ => {}
            }
        }

        // 以下按键仅在表格非编辑态下处理
        if !matches!(self.current_tab(), Some(DocumentTab::Sheet(_))) || self.cell_editing {
            return;
        }

        match key_lower.as_str() {
            "up" => self.move_sheet_selection(-1, 0, shift, window, cx),
            "down" => self.move_sheet_selection(1, 0, shift, window, cx),
            "left" => self.move_sheet_selection(0, -1, shift, window, cx),
            "right" => self.move_sheet_selection(0, 1, shift, window, cx),
            "tab" => self.move_sheet_selection(0, if shift { -1 } else { 1 }, false, window, cx),
            "enter" => self.move_sheet_selection(if shift { -1 } else { 1 }, 0, false, window, cx),
            "f2" => self.begin_cell_edit(None, window, cx),
            "delete" | "backspace" => {
                if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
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

    /// 根容器全局鼠标移动：驱动表格水平/垂直滚动条拇指流畅拖拽（光标移出窄轨道亦不中断）。
    pub(super) fn on_root_scrollbar_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((start_mx, start_sx, travel_px, max_scroll_x)) = self.h_scroll_drag {
            if !event.dragging() {
                self.h_scroll_drag = None;
                return;
            }
            let dx = f32::from(event.position.x) - start_mx;
            if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
                sheet.scroll_x = (start_sx + dx / travel_px.max(1.0) * max_scroll_x)
                    .clamp(0.0, max_scroll_x);
            }
            cx.notify();
            return;
        }
        if let Some((start_my, start_sy, travel_px, max_scroll_y)) = self.v_scroll_drag {
            if !event.dragging() {
                self.v_scroll_drag = None;
                return;
            }
            let dy = f32::from(event.position.y) - start_my;
            if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
                sheet.scroll_y = (start_sy + dy / travel_px.max(1.0) * max_scroll_y)
                    .clamp(0.0, max_scroll_y);
            }
            cx.notify();
        }
    }

    /// 根容器释放左键：结束水平/垂直滚动条拇指拖拽。
    pub(super) fn on_root_scrollbar_mouse_up(
        &mut self,
        _: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.h_scroll_drag.is_some() || self.v_scroll_drag.is_some() {
            self.h_scroll_drag = None;
            self.v_scroll_drag = None;
            cx.notify();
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
        if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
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
        self.ribbon_popup = None;
        self.formula_menu = None;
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
                if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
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
                Some(DocumentTab::Sheet(sheet)) => sheet.state.col_width_px(sheet.active_sheet, col),
                _ => DEFAULT_COL_WIDTH_PX,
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
                if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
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
                Some(DocumentTab::Sheet(sheet)) => sheet.state.row_height_px(sheet.active_sheet, row),
                _ => DEFAULT_ROW_HEIGHT_PX,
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

        // 1.5. Excel / WPS 核心公式点选引用模式：编辑 `=` 公式且光标在待输入引用位时，点选/拖选单元格直接插入或改写引用（如 `E6` / `E3:E7`），绝不退出编辑！
        let formula_focused = self.formula_input.focus_handle(cx).is_focused(window);
        if (self.cell_editing || formula_focused)
            && let Some(coord) = snap.hit_test_cell(event.position)
        {
            let (text, sel, cursor) = {
                let inp = self.formula_input.read(cx);
                (inp.text().to_string(), inp.selected_range(), inp.cursor_offset())
            };
            if text.trim_start().starts_with('=') {
                let replace_span = if !sel.is_empty()
                    && sel.end <= text.len()
                    && parse_range_ref(&text[sel.clone()]).is_some()
                {
                    Some(sel)
                } else {
                    formula_can_insert_cell_ref(&text, cursor)
                };
                if let Some(span) = replace_span {
                    let anchor = match self.current_tab() {
                        Some(DocumentTab::Sheet(sheet)) => sheet.resolve_merge_anchor(coord),
                        _ => coord,
                    };
                    let ref_str = anchor.to_a1();
                    let next = format!("{}{ref_str}{}", &text[..span.start], &text[span.end..]);
                    let new_end = span.start + ref_str.len();
                    self.formula_input.update(cx, |inp, cx| {
                        inp.set_text_with_cursor(next, new_end, Some(window), cx);
                    });
                    self.formula_point_anchor = Some(anchor);
                    self.formula_point_span = Some(span.start..new_end);
                    let h = self.formula_input.focus_handle(cx);
                    window.focus(&h, cx);
                    window.prevent_default();
                    self.status_hint = format!(
                        "已引用 {ref_str}（拖动框选区域，F4 切换 $ 绝对引用，Enter 确认计算）"
                    );
                    cx.notify();
                    return;
                }
            }
        }

        // 若正在原位编辑或公式栏直接编辑且本次点击非引用插入，先提交当前内容再切换目标单元格
        if self.cell_editing || formula_focused {
            let text = self.formula_input.read(cx).text().to_string();
            self.commit_active_cell_input(text, 0, 0, window, cx);
        }

        // 2. 命中活动选区右下角智能填充柄
        if self.format_painter.is_none() && snap.hit_test_fill_handle(event.position) {
            let initial_sel = match self.current_tab() {
                Some(DocumentTab::Sheet(sheet)) => Some(sheet.selection),
                _ => None,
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
            if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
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
            if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
                sheet.active_cell = CellCoord::new(0, col);
                sheet.selection = CellRange::new(CellCoord::new(0, col), CellCoord::new(999, col));
            }
            self.sync_formula_bar_from_active_cell(Some(window), cx);
            window.focus(&self.workspace_focus, cx);
            cx.notify();
            return;
        }

        if let Some(row) = snap.hit_test_row_header(event.position) {
            if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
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
            if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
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
            if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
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

        // 公式点选引用拖拽扩展区域（如从 E3 拖到 E7 实时改写为 E3:E7，与网格彩框同步刷新）
        if let (Some(anchor), Some(span)) =
            (self.formula_point_anchor, self.formula_point_span.clone())
        {
            if !event.dragging() {
                self.formula_point_anchor = None;
                self.formula_point_span = None;
                return;
            }
            if let Some(coord) = snap.hit_test_cell(event.position) {
                let end_coord = match self.current_tab() {
                    Some(DocumentTab::Sheet(sheet)) => sheet.resolve_merge_anchor(coord),
                    _ => coord,
                };
                let range = CellRange::new(anchor, end_coord);
                let ref_str = if range.is_single() {
                    anchor.to_a1()
                } else {
                    range.to_a1()
                };
                let cur_text = self.formula_input.read(cx).text().to_string();
                if span.start <= span.end && span.end <= cur_text.len() {
                    let old_slice = &cur_text[span.start..span.end];
                    if old_slice != ref_str {
                        let next = format!(
                            "{}{ref_str}{}",
                            &cur_text[..span.start],
                            &cur_text[span.end..]
                        );
                        let new_end = span.start + ref_str.len();
                        self.formula_point_span = Some(span.start..new_end);
                        self.formula_input.update(cx, |inp, cx| {
                            inp.set_text_with_cursor(next, new_end, None, cx);
                        });
                        self.status_hint =
                            format!("正在框选公式引用区域 {ref_str}（松开继续输入或按 Enter 确认）");
                        cx.notify();
                    }
                }
            }
            return;
        }

        if self.fill_dragging {
            if let Some(coord) = snap.hit_test_cell(event.position)
                && let Some(DocumentTab::Sheet(sheet)) = self.current_tab()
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
            && let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut()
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
        if self.formula_point_anchor.is_some() {
            self.formula_point_anchor = None;
            self.formula_point_span = None;
            let h = self.formula_input.focus_handle(cx);
            window.focus(&h, cx);
            cx.notify();
            return;
        }

        if let Some((col, _, _)) = self.resizing_col.take() {
            self.resize_guide = None;
            if let Some(DocumentTab::Sheet(sheet)) = self.current_tab() {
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
            if let Some(DocumentTab::Sheet(sheet)) = self.current_tab() {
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
                if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut()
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
                if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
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
        self.ribbon_popup = None;
        self.formula_menu = None;
        self.filter_popup_col = None;
        self.renaming_sheet_idx = None;

        if self.cell_editing {
            let text = self.formula_input.read(cx).text().to_string();
            self.commit_active_cell_input(text, 0, 0, window, cx);
        }

        let snap = self.grid_layout.borrow().clone();

        if let Some(col) = snap.hit_test_col_header(event.position) {
            if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
                sheet.active_cell = CellCoord::new(0, col);
                sheet.selection = CellRange::new(CellCoord::new(0, col), CellCoord::new(999, col));
            }
            self.sync_formula_bar_from_active_cell(Some(window), cx);
            self.open_context_menu(ContextMenuKind::SheetColHeader { col }, event.position, cx);
            return;
        }

        if let Some(row) = snap.hit_test_row_header(event.position) {
            if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
                sheet.active_cell = CellCoord::new(row, 0);
                sheet.selection = CellRange::new(CellCoord::new(row, 0), CellCoord::new(row, 63));
            }
            self.sync_formula_bar_from_active_cell(Some(window), cx);
            self.open_context_menu(ContextMenuKind::SheetRowHeader { row }, event.position, cx);
            return;
        }

        if let Some(coord) = snap.hit_test_cell(event.position) {
            let mut target_coord = coord;
            if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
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

    /// 表格滚轮滚动与 `Ctrl+滚轮` 缩放（存在下拉菜单或模态弹窗时绝不穿透滚动背景画布）。
    pub(super) fn on_grid_scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.ribbon_popup.is_some()
            || self.formula_menu.is_some()
            || self.formula_dialog_open
            || self.context_menu.is_some()
            || self.file_menu_open
            || self.close_prompt.is_some()
        {
            return;
        }
        self.context_menu = None;
        self.ribbon_popup = None;
        self.formula_menu = None;
        let (dx, dy) = match event.delta {
            ScrollDelta::Pixels(pt) => (f32::from(pt.x), f32::from(pt.y)),
            ScrollDelta::Lines(pt) => (pt.x * 48.0, pt.y * 48.0),
        };
        if event.modifiers.control {
            if let Some(tab) = self.current_tab_mut() {
                let z = tab.zoom();
                let step = if dy > 0.0 { 0.1 } else { -0.1 };
                tab.set_zoom(z + step);
            }
            cx.notify();
            return;
        }
        if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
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
