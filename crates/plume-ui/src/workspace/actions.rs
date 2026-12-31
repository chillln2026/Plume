//! 文档编辑、文件读写、多标签切换、剪贴板互通、工作表重命名与 Word 查找替换动作。

use gpui::{ClipboardItem, Context, Focusable, Pixels, Point, TextAlign, Window, rgb};
use plume_doc::{TextAlignKind, WordDocument, paragraph_metrics_px};
use plume_io::DocumentFormat;
use plume_sheet::SheetDocument;

use crate::clipboard::{read_sheet_clipboard, write_sheet_clipboard};
use crate::doc_canvas::DocCanvasAction;
use crate::native_dialog::{open_office_file_dialog, save_office_file_dialog};

use super::{DocumentTab, PlumeWorkspace, RibbonTab};

impl PlumeWorkspace {
    /// 同步公式栏文本为当前活动单元格的原始输入或公式。
    pub(super) fn sync_formula_bar_from_active_cell(&mut self, window: Option<&Window>, cx: &mut Context<Self>) {
        if let DocumentTab::Sheet(sheet) = self.current_tab() {
            let text = sheet.active_formula_bar_text();
            self.formula_input.update(cx, |input, cx| {
                input.set_text(text, window, cx);
            });
        }
    }

    /// 启动表格单元格原位编辑（可选择保留原内容或直接键入首个字符覆盖）。
    pub(super) fn begin_cell_edit(
        &mut self,
        initial_override: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (coord, text) = match self.current_tab() {
            DocumentTab::Sheet(sheet) => {
                let c = sheet.active_cell;
                let t = initial_override.unwrap_or_else(|| sheet.active_formula_bar_text());
                (c, t)
            }
            DocumentTab::Doc(_) => return,
        };
        self.cell_editing = true;
        self.editing_coord = coord;
        self.formula_input.update(cx, |input, cx| {
            input.set_text(text, Some(window), cx);
        });
        let handle = self.formula_input.focus_handle(cx);
        window.focus(&handle, cx);
        // 阻止鼠标事件冒泡至根容器触发 track_focus 抢回焦点
        window.prevent_default();
        cx.notify();
    }

    /// 提交单元格编辑，更新 IronCalc 引擎，写入 WAL，并按方向移动焦点单元格。
    pub(super) fn commit_active_cell_input(
        &mut self,
        value: String,
        move_dr: i32,
        move_dc: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = if self.cell_editing {
            self.editing_coord
        } else if let DocumentTab::Sheet(sheet) = self.current_tab() {
            sheet.active_cell
        } else {
            return;
        };

        let mut committed_ok = false;
        if let DocumentTab::Sheet(sheet) = self.current_tab_mut() {
            match sheet.commit_cell_edit(target, value.clone()) {
                Ok(()) => {
                    committed_ok = true;
                    if move_dr != 0 || move_dc != 0 {
                        sheet.move_active_cell(move_dr, move_dc, false);
                    }
                }
                Err(e) => {
                    self.status_hint = format!("输入错误: {e}");
                }
            }
        }

        if committed_ok {
            self.record_wal(
                "set_cell",
                serde_json::json!({ "cell": target.to_a1(), "value": value }),
            );
            self.status_hint = format!("已更新 {}", target.to_a1());
        }

        self.cell_editing = false;
        self.sync_formula_bar_from_active_cell(Some(window), cx);
        window.focus(&self.workspace_focus, cx);
        cx.notify();
    }

    /// 激活指定 Word 段落的所见即所得无边框行内编辑（光标默认落于段尾）。
    pub(super) fn begin_doc_paragraph_edit(
        &mut self,
        para_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_doc_paragraph_edit_at(para_idx, None, None, window, cx);
    }

    /// 激活指定 Word 段落的所见即所得无边框行内编辑（支持指定点击落点或光标字节偏移）。
    pub(super) fn begin_doc_paragraph_edit_at(
        &mut self,
        para_idx: usize,
        click_pos: Option<Point<Pixels>>,
        cursor_override: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc_editing_para.is_some() || self.doc_editing_table_cell.is_some() {
            let cur_val = self.doc_input.read(cx).text().to_string();
            self.commit_active_doc_editor(cur_val, window, cx);
        }
        let (clamped_idx, text, font_px, line_h, text_align) = match self.current_tab_mut() {
            DocumentTab::Doc(doc) => {
                let clamped_idx = para_idx.min(doc.state.paragraph_count().saturating_sub(1));
                doc.active_paragraph = clamped_idx;
                doc.active_table = None;
                let zoom = doc.zoom.clamp(0.6, 1.8);
                let (font_px, line_h, align) = doc
                    .state
                    .paragraph_view(clamped_idx)
                    .map(|p| {
                        let (base_f, base_lh) = paragraph_metrics_px(&p);
                        let f = (base_f * zoom).clamp(10.0, 56.0);
                        let lh = (base_lh * zoom).max(f + 4.0);
                        let al = match p.alignment {
                            TextAlignKind::Center => TextAlign::Center,
                            TextAlignKind::Right => TextAlign::Right,
                            _ => TextAlign::Left,
                        };
                        (f, lh, al)
                    })
                    .unwrap_or((14.0 * zoom, 21.0 * zoom, TextAlign::Left));
                (
                    clamped_idx,
                    doc.state.paragraph_text(clamped_idx),
                    font_px,
                    line_h,
                    align,
                )
            }
            DocumentTab::Sheet(_) => return,
        };
        let target_cursor = cursor_override.unwrap_or(text.len());
        self.doc_editing_table_cell = None;
        self.doc_editing_para = Some(clamped_idx);
        self.doc_input.update(cx, |input, cx| {
            input.font_size_px = font_px;
            input.custom_line_height_px = Some(line_h);
            input.text_align = text_align;
            input.accent_color = rgb(0x1F2329);
            input.set_text_with_cursor(text, target_cursor, Some(window), cx);
            input.pending_click_pos = click_pos;
        });
        let handle = self.doc_input.focus_handle(cx);
        window.focus(&handle, cx);
        // 阻止鼠标事件冒泡至 plume-root 时由 track_focus 抢走输入框焦点
        window.prevent_default();
        cx.notify();
    }

    /// 激活指定嵌入式 Word 表格单元格的无边框行内编辑（光标默认落于末尾）。
    pub(super) fn begin_doc_table_cell_edit(
        &mut self,
        table_idx: usize,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_doc_table_cell_edit_at(table_idx, row, col, None, window, cx);
    }

    /// 激活指定嵌入式 Word 表格单元格的无边框行内编辑（支持精准点击落点）。
    pub(super) fn begin_doc_table_cell_edit_at(
        &mut self,
        table_idx: usize,
        row: usize,
        col: usize,
        click_pos: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc_editing_para.is_some() || self.doc_editing_table_cell.is_some() {
            let cur_val = self.doc_input.read(cx).text().to_string();
            self.commit_active_doc_editor(cur_val, window, cx);
        }
        let (text, font_px, line_h) = match self.current_tab_mut() {
            DocumentTab::Doc(doc) => {
                doc.active_table = Some(table_idx);
                let zoom = doc.zoom.clamp(0.6, 1.8);
                let px_sz = (12.5 * zoom).clamp(10.0, 22.0);
                (
                    doc.state.table_cell_text(table_idx, row, col),
                    px_sz,
                    (px_sz * 1.45).max(px_sz + 4.0),
                )
            }
            DocumentTab::Sheet(_) => return,
        };
        self.doc_editing_para = None;
        self.doc_editing_table_cell = Some((table_idx, row, col));
        self.doc_input.update(cx, |input, cx| {
            input.font_size_px = font_px;
            input.custom_line_height_px = Some(line_h);
            input.text_align = TextAlign::Left;
            input.accent_color = rgb(0x1F2329);
            input.set_text(text, Some(window), cx);
            input.pending_click_pos = click_pos;
        });
        let handle = self.doc_input.focus_handle(cx);
        window.focus(&handle, cx);
        window.prevent_default();
        cx.notify();
    }

    /// Word 段落按 `Enter` 在光标处自然分段并无缝跳转至新段首（与 WPS / Word 一致）。
    pub(super) fn split_active_doc_paragraph_on_enter(
        &mut self,
        full_text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc_editing_table_cell.is_some() {
            self.commit_active_doc_editor(full_text, window, cx);
            return;
        }
        let Some(p_idx) = self.doc_editing_para else {
            return;
        };
        let split_at = self.doc_input.read(cx).cursor_offset().min(full_text.len());
        let split_at = if full_text.is_char_boundary(split_at) {
            split_at
        } else {
            full_text.len()
        };
        let left = full_text[..split_at].to_string();
        let right = full_text[split_at..].to_string();

        self.doc_editing_para = None;
        let next_idx = if let DocumentTab::Doc(doc) = self.current_tab_mut() {
            let _ = doc.commit_paragraph_text(p_idx, left);
            doc.active_paragraph = p_idx;
            doc.add_paragraph_after_active(&right);
            Some(doc.active_paragraph)
        } else {
            None
        };
        self.record_wal(
            "split_paragraph",
            serde_json::json!({ "paragraph": p_idx }),
        );
        if let Some(idx) = next_idx {
            self.begin_doc_paragraph_edit_at(idx, None, Some(0), window, cx);
        }
    }

    /// Word 段落段首按 `Backspace` 时无缝向上合并到前一段末尾。
    pub(super) fn merge_doc_paragraph_with_prev(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p_idx) = self.doc_editing_para else {
            return;
        };
        if p_idx == 0 {
            return;
        }
        let cur_text = self.doc_input.read(cx).text().to_string();
        self.doc_editing_para = None;
        let join_pos = if let DocumentTab::Doc(doc) = self.current_tab_mut() {
            let prev_text = doc.state.paragraph_text(p_idx - 1);
            let join_offset = prev_text.len();
            let merged = format!("{prev_text}{cur_text}");
            doc.active_paragraph = p_idx;
            let _ = doc.delete_active_paragraph();
            let _ = doc.commit_paragraph_text(p_idx - 1, merged);
            doc.active_paragraph = p_idx - 1;
            Some(join_offset)
        } else {
            None
        };
        if let Some(offset) = join_pos {
            self.begin_doc_paragraph_edit_at(p_idx - 1, None, Some(offset), window, cx);
        }
    }

    /// Word 段落按 `↑` / `↓` 到达首行/末行边界时平滑跨段移动光标。
    pub(super) fn step_doc_paragraph_vertical(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p_idx) = self.doc_editing_para else {
            return;
        };
        let para_count = match self.current_tab() {
            DocumentTab::Doc(doc) => doc.state.paragraph_count(),
            DocumentTab::Sheet(_) => return,
        };
        let target = p_idx as isize + delta;
        if target < 0 || target as usize >= para_count {
            return;
        }
        let target_idx = target as usize;
        // 向上进入前一段落末尾，向下进入下一段落开头
        let cursor_opt = if delta > 0 { Some(0) } else { None };
        self.begin_doc_paragraph_edit_at(target_idx, None, cursor_opt, window, cx);
    }

    /// 嵌入式 Word 表格编辑态按 `Tab` / `Shift+Tab` 自动跳转相邻单元格。
    pub(super) fn handle_doc_editor_tab(
        &mut self,
        value: String,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((t_idx, r, c)) = self.doc_editing_table_cell {
            self.commit_active_doc_editor(value, window, cx);
            let next_cell = match self.current_tab() {
                DocumentTab::Doc(doc) => doc
                    .state
                    .body_blocks_view()
                    .into_iter()
                    .find_map(|b| match b {
                        plume_doc::BodyBlockView::Table(t) if t.table_index == t_idx => {
                            let rows = t.rows.len();
                            let cols = t.rows.first().map(Vec::len).unwrap_or(0);
                            if rows == 0 || cols == 0 {
                                return None;
                            }
                            let flat = r * cols + c;
                            let next_flat = if shift {
                                flat.checked_sub(1)?
                            } else {
                                (flat + 1 < rows * cols).then_some(flat + 1)?
                            };
                            Some((t_idx, next_flat / cols, next_flat % cols))
                        }
                        _ => None,
                    }),
                DocumentTab::Sheet(_) => None,
            };
            if let Some((nt, nr, nc)) = next_cell {
                self.begin_doc_table_cell_edit(nt, nr, nc, window, cx);
            }
            return;
        }
        self.commit_active_doc_editor(value, window, cx);
    }

    /// 提交当前 Word 段落或嵌入式表格单元格编辑。
    pub(super) fn commit_active_doc_editor(
        &mut self,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((t_idx, row, col)) = self.doc_editing_table_cell.take() {
            if let DocumentTab::Doc(doc) = self.current_tab_mut() {
                match doc.commit_table_cell_text(t_idx, row, col, value.clone()) {
                    Ok(()) => {
                        self.status_hint =
                            format!("已更新表格 #{} 单元格 ({},{})", t_idx + 1, row + 1, col + 1);
                    }
                    Err(e) => {
                        self.status_hint = format!("编辑表格失败: {e}");
                    }
                }
            }
            self.record_wal(
                "edit_doc_table_cell",
                serde_json::json!({ "table": t_idx, "row": row, "col": col }),
            );
            window.focus(&self.workspace_focus, cx);
            cx.notify();
            return;
        }

        let Some(idx) = self.doc_editing_para.take() else {
            return;
        };
        if let DocumentTab::Doc(doc) = self.current_tab_mut() {
            if let Err(e) = doc.commit_paragraph_text(idx, value.clone()) {
                self.status_hint = format!("段落编辑失败: {e}");
            } else {
                self.status_hint = format!("已更新第 {} 段", idx + 1);
            }
        }
        self.record_wal(
            "edit_paragraph",
            serde_json::json!({ "paragraph": idx, "len": value.chars().count() }),
        );
        window.focus(&self.workspace_focus, cx);
        cx.notify();
    }

    /// 处理来自 A4 文档画布的段落、表格与懒分页回调事件。
    pub(super) fn handle_doc_canvas_action(
        &mut self,
        action: DocCanvasAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            DocCanvasAction::EditParagraph(idx, pos) => {
                self.begin_doc_paragraph_edit_at(idx, Some(pos), None, window, cx);
            }
            DocCanvasAction::EditTableCell(t_idx, r, c, pos) => {
                self.begin_doc_table_cell_edit_at(t_idx, r, c, Some(pos), window, cx);
            }
            DocCanvasAction::CommitActiveEdit => {
                if self.doc_editing_para.is_some() || self.doc_editing_table_cell.is_some() {
                    let cur_val = self.doc_input.read(cx).text().to_string();
                    self.commit_active_doc_editor(cur_val, window, cx);
                }
            }
            DocCanvasAction::AddTableRow(t_idx) => {
                if let DocumentTab::Doc(doc) = self.current_tab_mut() {
                    doc.active_table = Some(t_idx);
                    match doc.add_row_to_table(t_idx) {
                        Ok(rows) => {
                            self.status_hint =
                                format!("表格 #{} 已追加行（当前 {rows} 行）", t_idx + 1);
                        }
                        Err(e) => self.status_hint = format!("新增表格行失败: {e}"),
                    }
                }
                cx.notify();
            }
            DocCanvasAction::RemoveTableRow(t_idx) => {
                self.doc_editing_table_cell = None;
                if let DocumentTab::Doc(doc) = self.current_tab_mut() {
                    doc.active_table = Some(t_idx);
                    match doc.remove_last_row_from_table(t_idx) {
                        Ok(true) => {
                            self.status_hint = format!("表格 #{} 已删除末行", t_idx + 1);
                        }
                        Ok(false) => {
                            self.status_hint = "表格至少保留 1 行".to_string();
                        }
                        Err(e) => self.status_hint = format!("删除表格行失败: {e}"),
                    }
                }
                cx.notify();
            }
            DocCanvasAction::AddTableCol(t_idx) => {
                if let DocumentTab::Doc(doc) = self.current_tab_mut() {
                    doc.active_table = Some(t_idx);
                    match doc.add_col_to_table(t_idx) {
                        Ok(()) => {
                            self.status_hint = format!("表格 #{} 已新增一列", t_idx + 1);
                        }
                        Err(e) => self.status_hint = format!("新增表格列失败: {e}"),
                    }
                }
                cx.notify();
            }
            DocCanvasAction::DeleteTable(t_idx) => {
                self.doc_editing_table_cell = None;
                if let DocumentTab::Doc(doc) = self.current_tab_mut()
                    && doc.delete_table(t_idx)
                {
                    self.status_hint = format!("已删除嵌入式表格 #{}", t_idx + 1);
                }
                cx.notify();
            }
            DocCanvasAction::LoadMorePages => {
                if let DocumentTab::Doc(doc) = self.current_tab_mut() {
                    doc.load_more_pages();
                    self.status_hint = format!("已扩展懒分页窗口至前 {} 页", doc.rendered_page_limit);
                }
                cx.notify();
            }
        }
    }

    /// 切换文档标签页并自动同步主题色、Ribbon 页签与公式栏状态。
    pub(super) fn switch_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx >= self.tabs.len() {
            return;
        }
        self.cell_editing = false;
        self.doc_editing_para = None;
        self.doc_editing_table_cell = None;
        self.doc_find_open = false;
        self.sheet_comment_open = false;
        self.file_menu_open = false;
        self.filter_popup_col = None;
        self.format_painter = None;
        self.format_painter_locked = false;
        self.fill_dragging = false;
        self.fill_preview = None;
        self.resizing_col = None;
        self.resizing_row = None;
        self.resize_guide = None;
        self.grid_hover_cursor = None;
        self.renaming_sheet_idx = None;
        self.active_tab = idx;
        // 切换模式时若原 RibbonTab 在新模式不存在则回退至“开始”
        let mode = self.current_tab().mode();
        if !RibbonTab::tabs_for_mode(mode)
            .iter()
            .any(|(t, _)| *t == self.ribbon_tab)
        {
            self.ribbon_tab = RibbonTab::Home;
        }
        self.sync_formula_bar_from_active_cell(Some(window), cx);
        window.focus(&self.workspace_focus, cx);
        cx.notify();
    }

    /// 关闭指定文档标签页（保留至少一个空白标签）。
    pub(super) fn close_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx >= self.tabs.len() {
            return;
        }
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            let blank = SheetDocument::new_blank("工作簿1.xlsx").expect("创建空白工作簿");
            self.tabs.push(DocumentTab::Sheet(blank));
            self.active_tab = 0;
        } else if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        self.switch_tab(self.active_tab, window, cx);
    }

    /// 新建空白电子表格标签页。
    pub(super) fn create_new_sheet(&mut self, sample: bool, window: &mut Window, cx: &mut Context<Self>) {
        let doc = if sample {
            SheetDocument::new_welcome_sample()
        } else {
            let name = format!("工作簿{}.xlsx", self.next_untitled_seq);
            self.next_untitled_seq += 1;
            SheetDocument::new_blank(name)
        };
        match doc {
            Ok(s) => {
                self.tabs.push(DocumentTab::Sheet(s));
                let idx = self.tabs.len() - 1;
                self.status_hint = "已新建电子表格".to_string();
                self.switch_tab(idx, window, cx);
            }
            Err(e) => {
                self.status_hint = format!("新建表格失败: {e}");
                cx.notify();
            }
        }
    }

    /// 新建空白或示例 Word 文字文档标签页。
    pub(super) fn create_new_doc(&mut self, sample: bool, window: &mut Window, cx: &mut Context<Self>) {
        let doc = if sample {
            WordDocument::new_welcome_sample()
        } else {
            let name = format!("文档{}.docx", self.next_untitled_seq);
            self.next_untitled_seq += 1;
            WordDocument::new_blank(name)
        };
        self.tabs.push(DocumentTab::Doc(doc));
        let idx = self.tabs.len() - 1;
        self.status_hint = "已新建文字文档".to_string();
        self.switch_tab(idx, window, cx);
    }

    /// 弹出 Win32 原生打开文件对话框并加载 `.xlsx` / `.xls` / `.ods` / `.docx`。
    pub(super) fn open_file_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file_menu_open = false;
        let Some(path) = open_office_file_dialog() else {
            cx.notify();
            return;
        };
        match DocumentFormat::from_path(&path) {
            Some(fmt) if fmt.is_spreadsheet() => match SheetDocument::open(&path) {
                Ok(doc) => {
                    self.tabs.push(DocumentTab::Sheet(doc));
                    let idx = self.tabs.len() - 1;
                    self.status_hint = format!("已打开 {}", path.display());
                    self.switch_tab(idx, window, cx);
                }
                Err(e) => {
                    self.status_hint = format!("打开表格失败: {e}");
                    cx.notify();
                }
            },
            Some(fmt) if fmt.is_word() => match WordDocument::open(&path) {
                Ok(doc) => {
                    self.tabs.push(DocumentTab::Doc(doc));
                    let idx = self.tabs.len() - 1;
                    self.status_hint = format!("已打开 {}", path.display());
                    self.switch_tab(idx, window, cx);
                }
                Err(e) => {
                    self.status_hint = format!("打开文档失败: {e}");
                    cx.notify();
                }
            },
            _ => {
                self.status_hint = "不支持的文件格式".to_string();
                cx.notify();
            }
        }
    }

    /// 保存当前文档（未关联路径时自动触发另存为对话框）。
    pub(super) fn save_action(&mut self, save_as: bool, cx: &mut Context<Self>) {
        self.file_menu_open = false;
        let needs_dialog = save_as || self.current_tab().file_path().is_none();
        let target_path = if needs_dialog {
            let is_sheet = matches!(self.current_tab(), DocumentTab::Sheet(_));
            let default_name = self.current_tab().title().to_string();
            match save_office_file_dialog(&default_name, is_sheet) {
                Some(p) => Some(p),
                None => {
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };

        let res = match self.current_tab_mut() {
            DocumentTab::Sheet(s) => match target_path {
                Some(ref p) => s.save_as(p),
                None => s.save(),
            },
            DocumentTab::Doc(d) => match target_path {
                Some(ref p) => d.save_as(p),
                None => d.save(),
            },
        };

        match res {
            Ok(()) => {
                if let Some(wal) = self.wal.as_mut() {
                    let _ = wal.checkpoint_clear();
                    self.wal_entry_count = 0;
                }
                self.status_hint = format!("已保存 {}", self.current_tab().title());
            }
            Err(e) => {
                self.status_hint = format!("保存失败: {e}");
            }
        }
        cx.notify();
    }

    /// 执行撤销操作并刷新视图与公式栏。
    pub(super) fn undo_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let res = match self.current_tab_mut() {
            DocumentTab::Sheet(s) => s.undo(),
            DocumentTab::Doc(d) => d.undo(),
        };
        if let Ok(Some(label)) = res {
            self.status_hint = format!("已撤销: {label}");
            self.sync_formula_bar_from_active_cell(Some(window), cx);
        }
        cx.notify();
    }

    /// 执行重做操作并刷新视图与公式栏。
    pub(super) fn redo_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let res = match self.current_tab_mut() {
            DocumentTab::Sheet(s) => s.redo(),
            DocumentTab::Doc(d) => d.redo(),
        };
        if let Ok(Some(label)) = res {
            self.status_hint = format!("已重做: {label}");
            self.sync_formula_bar_from_active_cell(Some(window), cx);
        }
        cx.notify();
    }

    /// 复制选区内容到系统剪贴板（表格同时写入原生 `CF_HTML` 富表格与 `TSV` 文本）。
    pub(super) fn copy_action(&mut self, cx: &mut Context<Self>) {
        match self.current_tab() {
            DocumentTab::Sheet(s) => {
                let tsv = s.copy_selection_tsv();
                let html = s.copy_selection_html();
                if write_sheet_clipboard(&tsv, &html) {
                    self.status_hint = "已复制选区 (CF_HTML + TSV)".to_string();
                } else {
                    cx.write_to_clipboard(ClipboardItem::new_string(tsv));
                    self.status_hint = "已复制选区 (TSV)".to_string();
                }
            }
            DocumentTab::Doc(d) => {
                let txt = d.state.paragraph_text(d.active_paragraph);
                cx.write_to_clipboard(ClipboardItem::new_string(txt));
                self.status_hint = "已复制当前段落".to_string();
            }
        }
        cx.notify();
    }

    /// 剪切选区内容到系统剪贴板。
    pub(super) fn cut_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.copy_action(cx);
        if let DocumentTab::Sheet(s) = self.current_tab_mut() {
            let _ = s.clear_selection();
            self.sync_formula_bar_from_active_cell(Some(window), cx);
            self.status_hint = "已剪切选区".to_string();
            cx.notify();
        }
    }

    /// 从系统剪贴板粘贴（表格优先解析原生 `CF_HTML` 表格与 `TSV`，兼容 Excel / WPS 互通）。
    pub(super) fn paste_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current_tab_mut() {
            DocumentTab::Sheet(s) => {
                if let Some(rows) = read_sheet_clipboard() {
                    if s.paste_rows(&rows).is_ok() {
                        let count: usize = rows.iter().map(Vec::len).sum();
                        self.sync_formula_bar_from_active_cell(Some(window), cx);
                        self.record_wal(
                            "paste_clipboard",
                            serde_json::json!({ "rows": rows.len(), "cells": count }),
                        );
                        self.status_hint = format!("已从剪贴板粘贴 {count} 个单元格");
                    }
                } else if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
                    && s.paste_tsv(&text).is_ok()
                {
                    self.sync_formula_bar_from_active_cell(Some(window), cx);
                    self.status_hint = "已从剪贴板粘贴".to_string();
                }
            }
            DocumentTab::Doc(d) => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let cur = d.state.paragraph_text(d.active_paragraph);
                    let merged = format!("{cur}{text}");
                    let _ = d.commit_paragraph_text(d.active_paragraph, merged);
                    self.status_hint = "已粘贴文本至当前段落".to_string();
                }
            }
        }
        cx.notify();
    }

    /// 开始重命名当前激活工作表。
    pub(super) fn begin_sheet_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (idx, cur_name) = match self.current_tab() {
            DocumentTab::Sheet(s) => {
                let name = s
                    .sheets_meta()
                    .into_iter()
                    .find(|m| m.index == s.active_sheet)
                    .map(|m| m.name)
                    .unwrap_or_else(|| format!("Sheet{}", s.active_sheet + 1));
                (s.active_sheet, name)
            }
            DocumentTab::Doc(_) => return,
        };
        self.renaming_sheet_idx = Some(idx);
        self.sheet_rename_input.update(cx, |input, cx| {
            input.set_text(cur_name, Some(window), cx);
        });
        let handle = self.sheet_rename_input.focus_handle(cx);
        window.focus(&handle, cx);
        window.prevent_default();
        cx.notify();
    }

    /// 提交当前工作表重命名。
    pub(super) fn commit_sheet_rename(
        &mut self,
        new_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.renaming_sheet_idx = None;
        let trimmed = new_name.trim().to_string();
        if !trimmed.is_empty()
            && let DocumentTab::Sheet(s) = self.current_tab_mut()
        {
            match s.rename_active_sheet(&trimmed) {
                Ok(()) => {
                    self.status_hint = format!("已重命名工作表为「{trimmed}」");
                }
                Err(e) => {
                    self.status_hint = format!("重命名失败: {e}");
                }
            }
        }
        window.focus(&self.workspace_focus, cx);
        cx.notify();
    }

    /// 将公式补全候选函数插入公式输入框（替换末尾已输入的英文前缀）。
    pub(super) fn apply_formula_suggestion(
        &mut self,
        prefix_start: usize,
        func_name: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cur = self.formula_input.read(cx).text().to_string();
        let safe_start = prefix_start.min(cur.len());
        let next = format!("{}{func_name}(", &cur[..safe_start]);
        self.formula_input.update(cx, |input, cx| {
            input.set_text(next, Some(window), cx);
        });
        let handle = self.formula_input.focus_handle(cx);
        window.focus(&handle, cx);
        window.prevent_default();
        self.status_hint = format!("已补全函数 {func_name}()");
        cx.notify();
    }

    /// 打开或聚焦 Word 查找与替换浮动工具栏。
    pub(super) fn open_doc_find_bar(
        &mut self,
        focus_replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.doc_find_open = true;
        let query_empty = self.doc_find_input.read(cx).text().is_empty();
        let target = if focus_replace && !query_empty {
            self.doc_replace_input.focus_handle(cx)
        } else {
            self.doc_find_input.focus_handle(cx)
        };
        window.focus(&target, cx);
        window.prevent_default();
        cx.notify();
    }

    /// 根据当前查找关键字将活动段落定位到当前命中的段落（并按需展开懒分页）。
    pub(super) fn sync_doc_find_focus_paragraph(&mut self, cx: &mut Context<Self>) {
        let query = self.doc_find_input.read(cx).text().to_string();
        if query.is_empty() {
            return;
        }
        let case_sensitive = self.doc_find_case_sensitive;
        let mut active_idx = self.doc_find_active_match;
        if let DocumentTab::Doc(doc) = self.current_tab_mut() {
            let matches = doc.find_matches(&query, case_sensitive);
            if matches.is_empty() {
                self.doc_find_active_match = 0;
                self.status_hint = format!("未找到「{query}」");
                return;
            }
            if active_idx >= matches.len() {
                active_idx = 0;
            }
            let target_para = matches[active_idx].para_index;
            doc.active_paragraph = target_para;
            // 若命中段落超出首屏懒排范围则按需展开
            let layout = doc.layout_pages();
            let visible = layout.pages.iter().any(|p| {
                p.blocks.iter().any(|b| match b {
                    plume_doc::PageBlock::Paragraph { para, .. } => para.index == target_para,
                    _ => false,
                })
            });
            if !visible {
                doc.expand_all_pages();
            }
            self.doc_find_active_match = active_idx;
            self.status_hint = format!(
                "查找「{query}」：{}/{}（第 {} 段）",
                active_idx + 1,
                matches.len(),
                target_para + 1
            );
        }
    }

    /// 在查找结果中向前或向后跳转命中项。
    pub(super) fn doc_find_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let query = self.doc_find_input.read(cx).text().to_string();
        if query.is_empty() {
            return;
        }
        let case_sensitive = self.doc_find_case_sensitive;
        let total = match self.current_tab() {
            DocumentTab::Doc(doc) => doc.find_matches(&query, case_sensitive).len(),
            DocumentTab::Sheet(_) => 0,
        };
        if total == 0 {
            self.status_hint = format!("未找到「{query}」");
            cx.notify();
            return;
        }
        let cur = self.doc_find_active_match.min(total - 1) as isize;
        self.doc_find_active_match = (cur + delta).rem_euclid(total as isize) as usize;
        self.sync_doc_find_focus_paragraph(cx);
        cx.notify();
    }

    /// 替换当前定位到的单个查找命中项（支持撤销）。
    pub(super) fn doc_replace_current(&mut self, cx: &mut Context<Self>) {
        let query = self.doc_find_input.read(cx).text().to_string();
        if query.is_empty() {
            return;
        }
        let replacement = self.doc_replace_input.read(cx).text().to_string();
        let case_sensitive = self.doc_find_case_sensitive;
        let idx = self.doc_find_active_match;
        let mut replaced = false;
        if let DocumentTab::Doc(doc) = self.current_tab_mut() {
            let matches = doc.find_matches(&query, case_sensitive);
            if let Some(m) = matches.get(idx).or_else(|| matches.first())
                && doc.replace_single_match(m, &replacement).unwrap_or(false)
            {
                replaced = true;
            }
        }
        if replaced {
            self.record_wal(
                "doc_replace_one",
                serde_json::json!({ "needle": query, "replacement": replacement }),
            );
            self.status_hint = "已替换当前命中项".to_string();
            self.sync_doc_find_focus_paragraph(cx);
        } else {
            self.status_hint = format!("未找到可替换的「{query}」");
        }
        cx.notify();
    }

    /// 全文批量替换所有查找命中项（单次原子撤销可全部还原）。
    pub(super) fn doc_replace_all(&mut self, cx: &mut Context<Self>) {
        let query = self.doc_find_input.read(cx).text().to_string();
        if query.is_empty() {
            return;
        }
        let replacement = self.doc_replace_input.read(cx).text().to_string();
        let case_sensitive = self.doc_find_case_sensitive;
        let mut count = 0usize;
        if let DocumentTab::Doc(doc) = self.current_tab_mut() {
            count = doc
                .replace_all_undoable(&query, &replacement, case_sensitive)
                .unwrap_or(0);
        }
        if count > 0 {
            self.doc_find_active_match = 0;
            self.record_wal(
                "doc_replace_all",
                serde_json::json!({ "needle": query, "replacement": replacement, "count": count }),
            );
            self.status_hint = format!("已替换全部 {count} 处匹配（支持 Ctrl+Z 撤销）");
        } else {
            self.status_hint = format!("未找到「{query}」");
        }
        cx.notify();
    }

    // ==================== 表格查找替换与批注编辑 ====================

    /// 在电子表格中查找并跳转至第 `delta` 步匹配单元格（同时滚动视口确保可见）。
    pub(super) fn sheet_find_step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.doc_find_input.read(cx).text().to_string();
        if query.is_empty() {
            cx.notify();
            return;
        }
        let cs = self.doc_find_case_sensitive;
        let hits = match self.current_tab() {
            DocumentTab::Sheet(s) => s.state.find_all_matching_cells(s.active_sheet, &query, cs),
            DocumentTab::Doc(_) => Vec::new(),
        };
        if hits.is_empty() {
            self.doc_find_active_match = 0;
            self.status_hint = format!("表格中未找到「{query}」");
            cx.notify();
            return;
        }
        let cur = self.doc_find_active_match.min(hits.len() - 1) as isize;
        let next_idx = (cur + delta).rem_euclid(hits.len() as isize) as usize;
        self.doc_find_active_match = next_idx;
        let target = hits[next_idx];
        if let DocumentTab::Sheet(s) = self.current_tab_mut() {
            s.active_cell = target;
            s.selection = plume_sheet::CellRange::single(target);
            let cell_top = target.row as f32 * plume_sheet::DEFAULT_ROW_HEIGHT_PX * s.zoom;
            let cell_left = target.col as f32 * plume_sheet::DEFAULT_COL_WIDTH_PX * s.zoom;
            if cell_top < s.scroll_y || cell_top > s.scroll_y + 420.0 {
                s.scroll_y = (cell_top - 120.0).max(0.0);
            }
            if cell_left < s.scroll_x || cell_left > s.scroll_x + 860.0 {
                s.scroll_x = (cell_left - 160.0).max(0.0);
            }
        }
        self.sync_formula_bar_from_active_cell(Some(window), cx);
        self.status_hint = format!(
            "查找「{query}」：{}/{}（{}）",
            next_idx + 1,
            hits.len(),
            target.to_a1()
        );
        cx.notify();
    }

    /// 替换电子表格当前命中单元格内的匹配文本。
    pub(super) fn sheet_replace_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.doc_find_input.read(cx).text().to_string();
        if query.is_empty() {
            return;
        }
        let replacement = self.doc_replace_input.read(cx).text().to_string();
        let cs = self.doc_find_case_sensitive;
        let hits = match self.current_tab() {
            DocumentTab::Sheet(s) => s.state.find_all_matching_cells(s.active_sheet, &query, cs),
            DocumentTab::Doc(_) => Vec::new(),
        };
        let Some(&target) = hits.get(self.doc_find_active_match).or_else(|| hits.first()) else {
            self.status_hint = format!("未找到可替换的「{query}」");
            cx.notify();
            return;
        };
        let mut ok = false;
        if let DocumentTab::Sheet(s) = self.current_tab_mut() {
            let raw = s.state.get_cell_input(s.active_sheet, target.row, target.col);
            let next = replace_substring(&raw, &query, &replacement, cs);
            if next != raw && s.commit_cell_edit(target, next).is_ok() {
                ok = true;
            }
        }
        if ok {
            self.sync_formula_bar_from_active_cell(Some(window), cx);
            self.status_hint = format!("已替换 {} 内容", target.to_a1());
            self.sheet_find_step(0, window, cx);
        } else {
            self.status_hint = "当前命中单元为计算结果，未直接改写公式".to_string();
            cx.notify();
        }
    }

    /// 批量替换电子表格中所有命中单元格内容。
    pub(super) fn sheet_replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.doc_find_input.read(cx).text().to_string();
        if query.is_empty() {
            return;
        }
        let replacement = self.doc_replace_input.read(cx).text().to_string();
        let cs = self.doc_find_case_sensitive;
        let hits = match self.current_tab() {
            DocumentTab::Sheet(s) => s.state.find_all_matching_cells(s.active_sheet, &query, cs),
            DocumentTab::Doc(_) => Vec::new(),
        };
        let mut replaced = 0usize;
        if let DocumentTab::Sheet(s) = self.current_tab_mut() {
            for target in hits {
                let raw = s.state.get_cell_input(s.active_sheet, target.row, target.col);
                let next = replace_substring(&raw, &query, &replacement, cs);
                if next != raw && s.commit_cell_edit(target, next).is_ok() {
                    replaced += 1;
                }
            }
        }
        self.sync_formula_bar_from_active_cell(Some(window), cx);
        self.status_hint = if replaced > 0 {
            format!("已批量替换表格中 {replaced} 个单元格")
        } else {
            format!("未找到可替换的「{query}」")
        };
        cx.notify();
    }

    /// 打开当前活动单元格的批注编辑器（有批注时载入原文，无批注时新建）。
    pub(super) fn open_sheet_comment_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let existing = match self.current_tab() {
            DocumentTab::Sheet(s) => s
                .state
                .cell_comment(s.active_sheet, s.active_cell.row, s.active_cell.col)
                .unwrap_or("")
                .to_string(),
            DocumentTab::Doc(_) => return,
        };
        self.sheet_comment_open = true;
        self.sheet_comment_input.update(cx, |input, cx| {
            input.set_text(existing, Some(window), cx);
        });
        let h = self.sheet_comment_input.focus_handle(cx);
        window.focus(&h, cx);
        window.prevent_default();
        cx.notify();
    }

    /// 提交当前活动单元格批注文本。
    pub(super) fn commit_sheet_comment(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sheet_comment_open = false;
        if let DocumentTab::Sheet(s) = self.current_tab_mut() {
            let coord = s.active_cell;
            s.state
                .set_cell_comment(s.active_sheet, coord.row, coord.col, text.clone());
            self.status_hint = if text.trim().is_empty() {
                format!("已删除 {} 批注", coord.to_a1())
            } else {
                format!("已保存 {} 批注", coord.to_a1())
            };
        }
        window.focus(&self.workspace_focus, cx);
        cx.notify();
    }

    /// 在全部批注之间跳转（`delta = 1` 下一条 / `-1` 上一条）。
    pub(super) fn step_sheet_comment(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let target_opt = match self.current_tab() {
            DocumentTab::Sheet(s) => {
                let mut coords: Vec<plume_sheet::CellCoord> = s
                    .state
                    .comments_map(s.active_sheet)
                    .keys()
                    .map(|&(r, c)| plume_sheet::CellCoord::new(r, c))
                    .collect();
                coords.sort_by_key(|c| (c.row, c.col));
                if coords.is_empty() {
                    None
                } else {
                    let cur = s.active_cell;
                    let idx = if delta >= 0 {
                        coords
                            .iter()
                            .position(|c| (c.row, c.col) > (cur.row, cur.col))
                            .unwrap_or(0)
                    } else {
                        coords
                            .iter()
                            .rposition(|c| (c.row, c.col) < (cur.row, cur.col))
                            .unwrap_or(coords.len() - 1)
                    };
                    Some((coords[idx], coords.len(), idx + 1))
                }
            }
            DocumentTab::Doc(_) => None,
        };
        if let Some((coord, total, ord)) = target_opt {
            if let DocumentTab::Sheet(s) = self.current_tab_mut() {
                s.active_cell = coord;
                s.selection = plume_sheet::CellRange::single(coord);
                let comment_preview = s
                    .state
                    .cell_comment(s.active_sheet, coord.row, coord.col)
                    .unwrap_or("")
                    .to_string();
                self.status_hint = format!(
                    "批注 ({ord}/{total}) {}: {comment_preview}",
                    coord.to_a1()
                );
            }
            self.sync_formula_bar_from_active_cell(Some(window), cx);
        } else {
            self.status_hint = "当前工作表暂无批注".to_string();
        }
        cx.notify();
    }
}

/// 区分或不区分大小写的子串替换辅助函数。
fn replace_substring(src: &str, needle: &str, replacement: &str, case_sensitive: bool) -> String {
    if needle.is_empty() {
        return src.to_string();
    }
    if case_sensitive {
        return src.replace(needle, replacement);
    }
    let lower_src = src.to_lowercase();
    let lower_needle = needle.to_lowercase();
    if lower_src.len() != src.len() {
        return src.replace(needle, replacement);
    }
    let mut out = String::with_capacity(src.len());
    let mut last = 0;
    while let Some(pos) = lower_src[last..].find(&lower_needle) {
        let abs = last + pos;
        out.push_str(&src[last..abs]);
        out.push_str(replacement);
        last = abs + lower_needle.len();
    }
    out.push_str(&src[last..]);
    out
}
