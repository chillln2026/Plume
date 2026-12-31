//! 文档编辑、文件读写、多标签切换、剪贴板互通、工作表重命名与 Word 查找替换动作。

use gpui::{ClipboardItem, Context, Focusable, Window};
use plume_doc::WordDocument;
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

    /// 激活指定 Word 段落的所见即所得行内编辑（切换段落前自动提交当前未保存的段落/表格编辑）。
    pub(super) fn begin_doc_paragraph_edit(
        &mut self,
        para_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc_editing_para.is_some() || self.doc_editing_table_cell.is_some() {
            let cur_val = self.doc_input.read(cx).text().to_string();
            self.commit_active_doc_editor(cur_val, window, cx);
        }
        let (text, font_px) = match self.current_tab_mut() {
            DocumentTab::Doc(doc) => {
                doc.active_paragraph = para_idx;
                doc.active_table = None;
                let zoom = doc.zoom.clamp(0.6, 1.8);
                let sz_pt = doc
                    .state
                    .paragraph_view(para_idx)
                    .map(|p| p.font_size_tenth_pt as f32 / 10.0)
                    .unwrap_or(10.5);
                let px_sz = (sz_pt * 1.333 * zoom).clamp(12.0, 42.0);
                (doc.state.paragraph_text(para_idx), px_sz)
            }
            DocumentTab::Sheet(_) => return,
        };
        self.doc_editing_table_cell = None;
        self.doc_editing_para = Some(para_idx);
        self.doc_input.update(cx, |input, cx| {
            input.font_size_px = font_px;
            input.set_text(text, Some(window), cx);
        });
        let handle = self.doc_input.focus_handle(cx);
        window.focus(&handle, cx);
        // 阻止鼠标事件冒泡至 plume-root 时由 track_focus 抢走输入框焦点
        window.prevent_default();
        cx.notify();
    }

    /// 激活指定嵌入式 Word 表格单元格的行内编辑（切换前自动提交原编辑内容）。
    pub(super) fn begin_doc_table_cell_edit(
        &mut self,
        table_idx: usize,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc_editing_para.is_some() || self.doc_editing_table_cell.is_some() {
            let cur_val = self.doc_input.read(cx).text().to_string();
            self.commit_active_doc_editor(cur_val, window, cx);
        }
        let (text, font_px) = match self.current_tab_mut() {
            DocumentTab::Doc(doc) => {
                doc.active_table = Some(table_idx);
                let zoom = doc.zoom.clamp(0.6, 1.8);
                let px_sz = (12.5 * zoom).clamp(11.0, 22.0);
                (doc.state.table_cell_text(table_idx, row, col), px_sz)
            }
            DocumentTab::Sheet(_) => return,
        };
        self.doc_editing_para = None;
        self.doc_editing_table_cell = Some((table_idx, row, col));
        self.doc_input.update(cx, |input, cx| {
            input.font_size_px = font_px;
            input.set_text(text, Some(window), cx);
        });
        let handle = self.doc_input.focus_handle(cx);
        window.focus(&handle, cx);
        window.prevent_default();
        cx.notify();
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
            DocCanvasAction::EditParagraph(idx) => {
                self.begin_doc_paragraph_edit(idx, window, cx);
            }
            DocCanvasAction::EditTableCell(t_idx, r, c) => {
                self.begin_doc_table_cell_edit(t_idx, r, c, window, cx);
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
        self.file_menu_open = false;
        self.filter_popup_col = None;
        self.format_painter = None;
        self.format_painter_locked = false;
        self.fill_dragging = false;
        self.fill_preview = None;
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
}
