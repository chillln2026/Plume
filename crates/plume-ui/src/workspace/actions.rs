//! 文档编辑、文件读写、多标签切换、剪贴板互通、工作表重命名与 Word 查找替换动作。

use std::path::PathBuf;

use gpui::{ClipboardItem, Context, Focusable, Pixels, Point, TextAlign, Window, rgb};
use plume_doc::{DocCursor, DocFontSettings, DocRange, DocUnderlineKind, WordDocument, WordState};
use plume_io::DocumentFormat;
use plume_sheet::{SheetDocument, lookup_formula_function, normalize_formula_on_commit};

use crate::clipboard::{read_sheet_clipboard, write_sheet_clipboard};
use crate::doc_canvas::DocCanvasAction;
use crate::doc_editor::DocEditorEvent;
use crate::native_dialog::{
    open_image_file_dialog, open_office_file_dialog, record_recent_file, save_office_file_dialog,
};

use super::{ClosePrompt, ContextMenuKind, DocumentTab, PlumeWorkspace, RibbonTab, TabCloseScope};

impl PlumeWorkspace {
    /// 同步公式栏文本为当前活动单元格的原始输入或公式。
    pub(super) fn sync_formula_bar_from_active_cell(&mut self, window: Option<&Window>, cx: &mut Context<Self>) {
        if let Some(DocumentTab::Sheet(sheet)) = self.current_tab() {
            let text = sheet.active_formula_bar_text();
            self.formula_input.update(cx, |input, cx| {
                input.set_text(text, window, cx);
            });
        }
    }

    /// 统一切换单元格原位编辑状态，同步调整输入框占位提示可见性与单元格字号匹配（避免空单元格露出公式栏占位提示语）。
    pub(super) fn set_cell_editing(&mut self, editing: bool, cx: &mut Context<Self>) {
        self.cell_editing = editing;
        let cell_font_px = if editing {
            match self.current_tab() {
                Some(DocumentTab::Sheet(sheet)) => {
                    let st = sheet.state.get_cell_style(
                        sheet.active_sheet,
                        self.editing_coord.row,
                        self.editing_coord.col,
                    );
                    (st.font_size_pt() * 1.18 * sheet.zoom).clamp(9.0, 48.0)
                }
                _ => 12.5,
            }
        } else {
            12.5
        };
        self.formula_input.update(cx, |input, _| {
            input.hide_placeholder = editing;
            input.font_size_px = cell_font_px;
        });
    }

    /// 启动表格单元格原位编辑（可选择保留原内容或直接键入首个字符覆盖）。
    pub(super) fn begin_cell_edit(
        &mut self,
        initial_override: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (coord, text) = match self.current_tab() {
            Some(DocumentTab::Sheet(sheet)) => {
                let c = sheet.active_cell;
                let t = initial_override.unwrap_or_else(|| sheet.active_formula_bar_text());
                (c, t)
            }
            _ => return,
        };
        self.editing_coord = coord;
        self.set_cell_editing(true, cx);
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
        } else if let Some(DocumentTab::Sheet(sheet)) = self.current_tab() {
            sheet.active_cell
        } else {
            return;
        };

        let normalized = normalize_formula_on_commit(&value);
        let mut committed_ok = false;
        if let Some(DocumentTab::Sheet(sheet)) = self.current_tab_mut() {
            match sheet.commit_cell_edit(target, normalized.clone()) {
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
                serde_json::json!({ "cell": target.to_a1(), "value": normalized }),
            );
            self.status_hint = format!("已更新 {}", target.to_a1());
        }

        self.set_cell_editing(false, cx);
        self.formula_point_anchor = None;
        self.formula_point_span = None;
        self.formula_ac_index = 0;
        self.sync_formula_bar_from_active_cell(Some(window), cx);
        window.focus(&self.workspace_focus, cx);
        cx.notify();
    }

    /// 将焦点平滑交回当前模式对应的主编辑容器（Word 交回整篇编辑器，表格或首页交回工作区焦点），保障快捷键与键入永不失效。
    pub(super) fn restore_primary_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current_tab() {
            Some(DocumentTab::Doc(_)) => {
                if self.doc_editing_table_cell.is_none() && !self.doc_find_open {
                    self.focus_doc_editor(window, cx);
                }
            }
            Some(DocumentTab::Sheet(_)) => {
                if !self.cell_editing && !self.doc_find_open && !self.sheet_comment_open {
                    window.focus(&self.workspace_focus, cx);
                }
            }
            None => {
                window.focus(&self.workspace_focus, cx);
            }
        }
    }

    /// 快捷键 `Ctrl+A` 全选（表格选中当前已用数据区，Word 全选整篇正文）。
    pub(super) fn select_all_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current_tab_mut() {
            Some(DocumentTab::Sheet(sheet)) => {
                let (max_r, max_c) = sheet.state.used_bounds(sheet.active_sheet);
                let end_r = max_r.max(20);
                let end_c = max_c.max(10);
                sheet.active_cell = plume_sheet::CellCoord::new(0, 0);
                sheet.selection = plume_sheet::CellRange::new(
                    plume_sheet::CellCoord::new(0, 0),
                    plume_sheet::CellCoord::new(end_r, end_c),
                );
                self.status_hint = format!("已全选工作表区域 {}", sheet.selection.to_a1());
                self.sync_formula_bar_from_active_cell(Some(window), cx);
            }
            Some(DocumentTab::Doc(_)) => {
                self.doc_editor
                    .update(cx, |ed, cx| ed.select_all_document(window, cx));
                self.focus_doc_editor(window, cx);
                self.status_hint = "已全选整篇文档".to_string();
            }
            None => return,
        }
        cx.notify();
    }

    /// 快捷键 `Ctrl+B` 切换加粗（表格作用于选区；Word 严格仅作用于选中字符或无选区时的当前段）。
    pub(super) fn toggle_bold_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current_tab() {
            Some(DocumentTab::Sheet(_)) => {
                if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
                    let _ = s.toggle_bold();
                }
            }
            Some(DocumentTab::Doc(_)) => {
                self.toggle_doc_bold_action(window, cx);
                return;
            }
            None => return,
        }
        cx.notify();
    }

    /// 快捷键 `Ctrl+I` 切换斜体（表格作用于选区；Word 严格仅作用于选中字符或无选区时的当前段）。
    pub(super) fn toggle_italic_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current_tab() {
            Some(DocumentTab::Sheet(_)) => {
                if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
                    let _ = s.toggle_italic();
                }
            }
            Some(DocumentTab::Doc(_)) => {
                self.toggle_doc_italic_action(window, cx);
                return;
            }
            None => return,
        }
        cx.notify();
    }

    /// 快捷键 `Ctrl+U` 切换下划线（表格作用于选区；Word 严格仅作用于选中字符或无选区时的当前段）。
    pub(super) fn toggle_underline_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current_tab() {
            Some(DocumentTab::Sheet(_)) => {
                if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
                    let _ = s.toggle_underline();
                }
            }
            Some(DocumentTab::Doc(_)) => {
                self.toggle_doc_underline_action(window, cx);
                return;
            }
            None => return,
        }
        cx.notify();
    }

    /// 查询当前 Word 选区起点（或光标处）的精确字符级字体设置（供功能区、迷你工具栏与「字体」对话框实时回显）。
    pub(super) fn active_doc_font_at_selection(&self, cx: &Context<Self>) -> DocFontSettings {
        let sel = self.doc_editor.read(cx).selection();
        match self.current_tab() {
            Some(DocumentTab::Doc(doc)) => doc.font_at_range(sel),
            _ => DocFontSettings::default(),
        }
    }

    /// 仅对当前 Word 选区（局部文字或跨段局部选区；若选区折叠则作用于光标所在段）应用字符级格式修改，保留选区与焦点以便连续叠加多项样式。
    pub(super) fn apply_doc_char_format_to_selection(
        &mut self,
        label: &str,
        f: impl FnMut(&mut DocFontSettings),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sel = self.doc_editor.read(cx).selection();
        if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
            doc.apply_char_format_to_range(label, sel, f);
        }
        self.focus_doc_editor(window, cx);
        cx.notify();
    }

    /// Word 切换加粗（以选区起点状态统一翻转整个选区，复刻 WPS/Word 选区加粗语义）。
    pub(super) fn toggle_doc_bold_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = !self.active_doc_font_at_selection(cx).bold;
        self.apply_doc_char_format_to_selection("设置加粗", |f| f.bold = next, window, cx);
    }

    /// Word 切换斜体（以选区起点状态统一翻转整个选区）。
    pub(super) fn toggle_doc_italic_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = !self.active_doc_font_at_selection(cx).italic;
        self.apply_doc_char_format_to_selection("设置斜体", |f| f.italic = next, window, cx);
    }

    /// Word 切换下划线（以选区起点状态统一翻转整个选区）。
    pub(super) fn toggle_doc_underline_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = if self.active_doc_font_at_selection(cx).underline_kind == DocUnderlineKind::None
        {
            DocUnderlineKind::Single
        } else {
            DocUnderlineKind::None
        };
        self.apply_doc_char_format_to_selection(
            "设置下划线",
            |f| f.underline_kind = next,
            window,
            cx,
        );
    }

    /// Word 切换删除线（以选区起点状态统一翻转整个选区）。
    pub(super) fn toggle_doc_strikethrough_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = !self.active_doc_font_at_selection(cx).strikethrough;
        self.apply_doc_char_format_to_selection(
            "设置删除线",
            |f| {
                f.strikethrough = next;
                if !next {
                    f.double_strikethrough = false;
                }
            },
            window,
            cx,
        );
    }

    /// Word 清除格式：有文本选区时仅还原选中字符的字体格式，无选区时还原整段格式（均支持 Ctrl+Z 撤销）。
    pub(super) fn clear_doc_format_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sel = self.doc_editor.read(cx).selection();
        if !sel.is_empty() {
            self.apply_doc_char_format_to_selection(
                "清除选中格式",
                |f| *f = DocFontSettings::default(),
                window,
                cx,
            );
            self.status_hint = "已清除选中文字的字符格式（Ctrl+Z 可撤销）".to_string();
        } else {
            self.apply_doc_format_to_selection(|st, p| st.clear_paragraph_format(p), window, cx);
            self.status_hint = "已清除当前段落自定义格式（Ctrl+Z 可撤销）".to_string();
        }
        cx.notify();
    }

    /// 将焦点平滑交回 Word 整篇直接编辑器（保持光标常驻可键入状态）。
    pub(super) fn focus_doc_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.current_tab(), Some(DocumentTab::Doc(_)))
            && self.doc_editing_table_cell.is_none()
        {
            let h = self.doc_editor.focus_handle(cx);
            window.focus(&h, cx);
            window.prevent_default();
        }
    }

    /// 将当前激活 `WordDocument` 的最新段落文本同步到 `doc_editor`（并可选重设光标选区）。
    pub(super) fn sync_doc_editor_from_active_doc(
        &mut self,
        override_sel: Option<DocRange>,
        window: Option<&Window>,
        cx: &mut Context<Self>,
    ) {
        let texts = match self.current_tab() {
            Some(DocumentTab::Doc(doc)) => (0..doc.state.paragraph_count())
                .map(|i| doc.state.paragraph_text(i))
                .collect::<Vec<_>>(),
            _ => return,
        };
        self.doc_editor.update(cx, |ed, cx| {
            ed.sync_from_paragraphs(texts, override_sel, window, cx);
        });
    }

    /// 对当前 Word 选区覆盖的全部段落（或光标所在段落）批量应用格式变更并保持编辑器焦点。
    pub(super) fn apply_doc_format_to_selection(
        &mut self,
        f: impl FnMut(&mut WordState, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let span = self.doc_editor.read(cx).selected_para_span();
        if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
            doc.apply_to_para_span(span, f);
        }
        self.focus_doc_editor(window, cx);
        cx.notify();
    }

    /// 在 Word 当前光标位置直接插入文本片段（支持符号、日期与模板文本，自动入撤销栈并更新光标）。
    pub(super) fn insert_text_into_doc(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sel = self.doc_editor.read(cx).selection();
        let next_cursor = match self.current_tab_mut() {
            Some(DocumentTab::Doc(doc)) => doc.replace_doc_range(sel, text).ok(),
            _ => None,
        };
        if let Some(cursor) = next_cursor {
            self.sync_doc_editor_from_active_doc(
                Some(DocRange::collapsed(cursor)),
                Some(window),
                cx,
            );
            self.focus_doc_editor(window, cx);
        }
        cx.notify();
    }

    /// 在 Word 文档中按方向跳转到上一个或下一个标题段落（`delta < 0` 上一标题，`delta > 0` 下一标题）。
    pub(super) fn jump_doc_heading(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = match self.current_tab() {
            Some(DocumentTab::Doc(doc)) => {
                let headings: Vec<usize> = doc
                    .paragraphs_view()
                    .into_iter()
                    .filter(|p| {
                        matches!(
                            p.style,
                            plume_doc::ParagraphStyleKind::Heading1
                                | plume_doc::ParagraphStyleKind::Heading2
                                | plume_doc::ParagraphStyleKind::Heading3
                        )
                    })
                    .map(|p| p.index)
                    .collect();
                if headings.is_empty() {
                    None
                } else {
                    let cur = doc.active_paragraph;
                    if delta < 0 {
                        headings
                            .iter()
                            .rev()
                            .copied()
                            .find(|&idx| idx < cur)
                            .or_else(|| headings.last().copied())
                    } else {
                        headings
                            .iter()
                            .copied()
                            .find(|&idx| idx > cur)
                            .or_else(|| headings.first().copied())
                    }
                }
            }
            _ => None,
        };

        if let Some(p_idx) = target {
            self.begin_doc_paragraph_edit(p_idx, window, cx);
            self.status_hint = format!("已定位至第 {} 段标题", p_idx + 1);
        } else {
            self.status_hint = "当前文档暂无标题 1/2/3 段落".to_string();
        }
        cx.notify();
    }

    /// 扫描文档全部标题层级并在当前光标后一键插入结构化目录摘要（支持 Ctrl+Z 撤销）。
    pub(super) fn insert_doc_toc_summary(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let toc_text = match self.current_tab() {
            Some(DocumentTab::Doc(doc)) => {
                let mut lines = vec!["目录".to_string()];
                for p in doc.paragraphs_view() {
                    let indent = match p.style {
                        plume_doc::ParagraphStyleKind::Heading1 => "",
                        plume_doc::ParagraphStyleKind::Heading2 => "    ",
                        plume_doc::ParagraphStyleKind::Heading3 => "        ",
                        plume_doc::ParagraphStyleKind::Normal => continue,
                    };
                    let title = p.text.trim();
                    if !title.is_empty() {
                        lines.push(format!("{indent}· {title}"));
                    }
                }
                if lines.len() <= 1 {
                    None
                } else {
                    Some(lines.join("\n"))
                }
            }
            _ => None,
        };

        if let Some(toc) = toc_text {
            self.insert_text_into_doc(&toc, window, cx);
            self.status_hint = "已在当前位置生成文档目录摘要（Ctrl+Z 可撤销）".to_string();
        } else {
            self.status_hint = "文档暂无标题 1/2/3，请先为章节应用标题样式".to_string();
            cx.notify();
        }
    }

    /// 对 Word 当前选区或活动段落执行中文简繁互转（支持 Ctrl+Z 撤销）。
    pub(super) fn convert_doc_trad_simp(
        &mut self,
        to_traditional: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sel = self.doc_editor.read(cx).selection();
        let target_range = if sel.anchor != sel.head {
            sel
        } else if let Some(DocumentTab::Doc(doc)) = self.current_tab() {
            let p = doc.active_paragraph;
            let len = doc.state.paragraph_text(p).len();
            DocRange::new(DocCursor::new(p, 0), DocCursor::new(p, len))
        } else {
            return;
        };

        let converted_opt = match self.current_tab() {
            Some(DocumentTab::Doc(doc)) => {
                let raw = doc.extract_range_text(target_range).replace("\r\n", "\n");
                let conv = plume_core::convert_zh_script(&raw, to_traditional);
                if conv != raw { Some(conv) } else { None }
            }
            _ => None,
        };

        if let Some(conv) = converted_opt {
            let next_cur = match self.current_tab_mut() {
                Some(DocumentTab::Doc(doc)) => doc.replace_doc_range(target_range, &conv).ok(),
                _ => None,
            };
            if let Some(cursor) = next_cur {
                self.sync_doc_editor_from_active_doc(
                    Some(DocRange::collapsed(cursor)),
                    Some(window),
                    cx,
                );
                self.focus_doc_editor(window, cx);
            }
            self.status_hint = if to_traditional {
                "已将当前段落/选区转换为繁体中文（Ctrl+Z 可撤销）".to_string()
            } else {
                "已将当前段落/选区转换为简体中文（Ctrl+Z 可撤销）".to_string()
            };
        } else {
            self.status_hint = "当前内容无需简繁转换".to_string();
        }
        cx.notify();
    }

    /// 将 Word 整篇直接编辑器光标定位到指定段落开头并聚焦（供任务窗格大纲与插入段落快捷调用）。
    pub(super) fn begin_doc_paragraph_edit(
        &mut self,
        para_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc_editing_table_cell.is_some() {
            let cur_val = self.doc_input.read(cx).text().to_string();
            self.commit_active_doc_editor(cur_val, window, cx);
        }
        let target = match self.current_tab_mut() {
            Some(DocumentTab::Doc(doc)) => {
                let clamped = para_idx.min(doc.state.paragraph_count().saturating_sub(1));
                doc.active_paragraph = clamped;
                doc.active_table = None;
                let end_off = doc.state.paragraph_text(clamped).len();
                DocCursor::new(clamped, end_off)
            }
            _ => return,
        };
        self.sync_doc_editor_from_active_doc(Some(DocRange::collapsed(target)), Some(window), cx);
        self.focus_doc_editor(window, cx);
        cx.notify();
    }

    /// 处理来自 `PlumeDocEditor` 的整篇连续编辑、中文 IME 组合、跨段选区、撤销与快捷格式事件。
    pub(super) fn handle_doc_editor_event(
        &mut self,
        event: DocEditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DocEditorEvent::ReplaceRange {
                restore_ime_base,
                range,
                text,
            } => {
                self.doc_mini_toolbar = None;
                let mut next_cursor = None;
                let saved_ime = self.doc_ime_saved_runs.take();
                if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
                    if let Some((base_p, base_txt)) = restore_ime_base {
                        if let Some((sp, sruns, sfallback)) = saved_ime
                            && sp == base_p
                        {
                            doc.state.restore_paragraph_runs(sp, &sruns, &sfallback);
                        } else {
                            let _ = doc.state.set_paragraph_text(base_p, &base_txt);
                        }
                    }
                    match doc.replace_doc_range(range, &text) {
                        Ok(cur) => {
                            next_cursor = Some(cur);
                        }
                        Err(e) => {
                            self.status_hint = format!("文档编辑失败: {e}");
                        }
                    }
                }
                if let Some(cur) = next_cursor {
                    let latest_para_text = match self.current_tab() {
                        Some(DocumentTab::Doc(doc)) => doc.state.paragraph_text(cur.para),
                        _ => String::new(),
                    };
                    self.record_wal(
                        "doc_edit",
                        serde_json::json!({ "para": cur.para, "text": latest_para_text }),
                    );
                    self.sync_doc_editor_from_active_doc(
                        Some(DocRange::collapsed(cur)),
                        Some(window),
                        cx,
                    );
                }
                cx.notify();
            }
            DocEditorEvent::ImePreview { para, text } => {
                let need_save = self.doc_ime_saved_runs.is_none();
                let mut captured = None;
                if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
                    if need_save {
                        let runs = doc.state.capture_paragraph_runs(para);
                        let fallback = doc
                            .state
                            .paragraph_view(para)
                            .map(|v| v.to_font_settings())
                            .unwrap_or_default();
                        captured = Some((para, runs, fallback));
                    }
                    let _ = doc.state.set_paragraph_text(para, &text);
                    doc.active_paragraph = para;
                }
                if let Some(snap) = captured {
                    self.doc_ime_saved_runs = Some(snap);
                }
                cx.notify();
            }
            DocEditorEvent::ImeRevert {
                para,
                original_text,
            } => {
                let saved_ime = self.doc_ime_saved_runs.take();
                if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
                    if let Some((sp, sruns, sfallback)) = saved_ime
                        && sp == para
                    {
                        doc.state.restore_paragraph_runs(sp, &sruns, &sfallback);
                    } else {
                        let _ = doc.state.set_paragraph_text(para, &original_text);
                    }
                }
                cx.notify();
            }
            DocEditorEvent::SelectionChanged(range) => {
                if range.is_empty() {
                    self.doc_mini_toolbar = None;
                }
                if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
                    let clamped = range
                        .head
                        .para
                        .min(doc.state.paragraph_count().saturating_sub(1));
                    doc.active_paragraph = clamped;
                    doc.active_table = None;
                }
                cx.notify();
            }
            DocEditorEvent::Undo => self.undo_action(window, cx),
            DocEditorEvent::Redo => self.redo_action(window, cx),
            DocEditorEvent::ToggleBold => {
                self.toggle_doc_bold_action(window, cx);
            }
            DocEditorEvent::ToggleItalic => {
                self.toggle_doc_italic_action(window, cx);
            }
            DocEditorEvent::ToggleUnderline => {
                self.toggle_doc_underline_action(window, cx);
            }
            DocEditorEvent::Save { save_as } => self.save_action(save_as, cx),
            DocEditorEvent::OpenFind { focus_replace } => {
                self.doc_mini_toolbar = None;
                self.open_doc_find_bar(focus_replace, window, cx);
            }
            DocEditorEvent::OpenFontDialog => {
                self.open_doc_font_dialog(window, cx);
            }
            DocEditorEvent::InsertHyperlink => {
                self.insert_doc_hyperlink_action(window, cx);
            }
            DocEditorEvent::Escape => {
                self.context_menu = None;
                self.doc_mini_toolbar = None;
                self.doc_font_dialog = None;
                self.doc_paragraph_dialog = None;
                self.doc_format_painter = None;
                self.file_menu_open = false;
                self.ribbon_popup = None;
                self.doc_find_open = false;
                self.close_prompt = None;
                cx.notify();
            }
        }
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
        if self.doc_editing_table_cell.is_some() {
            let cur_val = self.doc_input.read(cx).text().to_string();
            self.commit_active_doc_editor(cur_val, window, cx);
        }
        let (text, font_px, line_h) = match self.current_tab_mut() {
            Some(DocumentTab::Doc(doc)) => {
                doc.active_table = Some(table_idx);
                let zoom = doc.zoom.clamp(0.6, 1.8);
                let px_sz = (12.5 * zoom).clamp(10.0, 22.0);
                (
                    doc.state.table_cell_text(table_idx, row, col),
                    px_sz,
                    (px_sz * 1.45).max(px_sz + 4.0),
                )
            }
            _ => return,
        };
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
                Some(DocumentTab::Doc(doc)) => doc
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
                _ => None,
            };
            if let Some((nt, nr, nc)) = next_cell {
                self.begin_doc_table_cell_edit(nt, nr, nc, window, cx);
            }
            return;
        }
        self.commit_active_doc_editor(value, window, cx);
    }

    /// 提交当前嵌入式 Word 表格单元格编辑并将焦点无缝归还整篇正文编辑器。
    pub(super) fn commit_active_doc_editor(
        &mut self,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((t_idx, row, col)) = self.doc_editing_table_cell.take() {
            if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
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
            self.focus_doc_editor(window, cx);
            cx.notify();
        }
    }

    /// 处理来自 A4 文档画布的全文连续鼠标交互、嵌入式表格、右键菜单与懒分页回调事件。
    pub(super) fn handle_doc_canvas_action(
        &mut self,
        action: DocCanvasAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            DocCanvasAction::BodyMouseDown {
                position,
                click_count,
                shift,
            } => {
                self.context_menu = None;
                self.doc_mini_toolbar = None;
                self.selected_doc_image = None;
                self.file_menu_open = false;
                self.ribbon_popup = None;
                if self.doc_editing_table_cell.is_some() {
                    let cur_val = self.doc_input.read(cx).text().to_string();
                    self.commit_active_doc_editor(cur_val, window, cx);
                }
                self.doc_editor.update(cx, |ed, cx| {
                    ed.handle_mouse_down(position, click_count, shift, window, cx);
                });
                if self.doc_format_painter.is_none() && click_count >= 2 {
                    self.show_doc_mini_toolbar_for_selection(cx);
                    cx.notify();
                }
            }
            DocCanvasAction::BodyMouseMove { position, dragging } => {
                self.doc_editor.update(cx, |ed, cx| {
                    ed.handle_mouse_move(position, dragging, window, cx);
                });
            }
            DocCanvasAction::BodyMouseUp => {
                self.doc_editor.update(cx, |ed, _| ed.handle_mouse_up());
                if let Some(snap) = self.doc_format_painter.take() {
                    let sel = self.doc_editor.read(cx).selection();
                    if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
                        if !sel.is_empty() {
                            // 拖选局部文字刷格式：严格仅套用字符级字体格式，不误改整段
                            let brush_font = snap.font.clone();
                            doc.apply_char_format_to_range("文字格式刷", sel, |f| {
                                *f = brush_font.clone();
                            });
                        } else {
                            let p = sel.head.para;
                            doc.apply_to_para_span_labeled("文字格式刷", (p, p), |st, idx| {
                                st.restore_paragraph_format(idx, &snap);
                            });
                        }
                    }
                    self.status_hint = "已套用文字格式刷（Ctrl+Z 可撤销）".to_string();
                } else {
                    self.show_doc_mini_toolbar_for_selection(cx);
                }
                cx.notify();
            }
            DocCanvasAction::BodyContextMenu(position) => {
                self.ribbon_popup = None;
                self.doc_mini_toolbar = None;
                if self.doc_editing_table_cell.is_some() {
                    let cur_val = self.doc_input.read(cx).text().to_string();
                    self.commit_active_doc_editor(cur_val, window, cx);
                }
                self.doc_editor.update(cx, |ed, cx| {
                    ed.handle_right_mouse_down(position, window, cx);
                });
                self.open_context_menu(ContextMenuKind::DocBody, position, cx);
            }
            DocCanvasAction::EditTableCell(t_idx, r, c, pos) => {
                self.context_menu = None;
                self.selected_doc_image = None;
                self.begin_doc_table_cell_edit_at(t_idx, r, c, Some(pos), window, cx);
            }
            DocCanvasAction::TableCellContextMenu(t_idx, r, c, pos) => {
                if self.doc_editing_table_cell != Some((t_idx, r, c)) {
                    self.begin_doc_table_cell_edit_at(t_idx, r, c, None, window, cx);
                }
                self.open_context_menu(
                    ContextMenuKind::DocTableCell {
                        table_idx: t_idx,
                        row: r,
                        col: c,
                    },
                    pos,
                    cx,
                );
            }
            DocCanvasAction::AddTableRow(t_idx) => {
                if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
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
                if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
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
                if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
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
                if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut()
                    && doc.delete_table(t_idx)
                {
                    self.status_hint = format!("已删除嵌入式表格 #{}", t_idx + 1);
                }
                cx.notify();
            }
            DocCanvasAction::SelectImage(p_idx, img_idx) => {
                self.context_menu = None;
                self.doc_mini_toolbar = None;
                self.file_menu_open = false;
                self.ribbon_popup = None;
                if self.doc_editing_table_cell.is_some() {
                    let cur_val = self.doc_input.read(cx).text().to_string();
                    self.commit_active_doc_editor(cur_val, window, cx);
                }
                self.selected_doc_image = Some((p_idx, img_idx));
                if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
                    doc.active_paragraph = p_idx;
                    if let Some(im) = doc
                        .state
                        .paragraph_view(p_idx)
                        .and_then(|p| p.images.into_iter().nth(img_idx))
                    {
                        self.status_hint = format!(
                            "已选中图片（{:.0} × {:.0} px）· 支持悬浮栏缩放/对齐/替换或按 Delete 删除",
                            im.width_px, im.height_px
                        );
                    }
                }
                window.focus(&self.workspace_focus, cx);
                window.prevent_default();
                cx.notify();
            }
            DocCanvasAction::ImageContextMenu(p_idx, img_idx, pos) => {
                self.ribbon_popup = None;
                self.doc_mini_toolbar = None;
                self.selected_doc_image = Some((p_idx, img_idx));
                if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
                    doc.active_paragraph = p_idx;
                }
                window.focus(&self.workspace_focus, cx);
                self.open_context_menu(
                    ContextMenuKind::DocImage {
                        para_idx: p_idx,
                        img_idx,
                    },
                    pos,
                    cx,
                );
            }
            DocCanvasAction::ResizeImageScale(p_idx, img_idx, factor) => {
                if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
                    match doc.scale_image_by_factor(p_idx, img_idx, factor) {
                        Ok(()) => {
                            if let Some(im) = doc
                                .state
                                .paragraph_view(p_idx)
                                .and_then(|p| p.images.into_iter().nth(img_idx))
                            {
                                self.status_hint = format!(
                                    "已调整图片尺寸至 {:.0} × {:.0} px（Ctrl+Z 可撤销）",
                                    im.width_px, im.height_px
                                );
                            }
                        }
                        Err(e) => {
                            self.status_hint = format!("调整图片尺寸失败: {e}");
                        }
                    }
                }
                self.selected_doc_image = Some((p_idx, img_idx));
                window.focus(&self.workspace_focus, cx);
                cx.notify();
            }
            DocCanvasAction::ResizeImageWidthRatio(p_idx, img_idx, ratio) => {
                if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
                    match doc.set_image_width_ratio(p_idx, img_idx, ratio) {
                        Ok(()) => {
                            self.status_hint = format!(
                                "已将图片宽度设为页宽 {:.0}%（Ctrl+Z 可撤销）",
                                ratio * 100.0
                            );
                        }
                        Err(e) => {
                            self.status_hint = format!("调整图片比例失败: {e}");
                        }
                    }
                }
                self.selected_doc_image = Some((p_idx, img_idx));
                window.focus(&self.workspace_focus, cx);
                cx.notify();
            }
            DocCanvasAction::ResetImageSize(p_idx, img_idx) => {
                if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
                    match doc.reset_image_original_size(p_idx, img_idx) {
                        Ok(()) => {
                            self.status_hint = "已恢复图片原始尺寸（Ctrl+Z 可撤销）".to_string();
                        }
                        Err(e) => {
                            self.status_hint = format!("恢复图片尺寸失败: {e}");
                        }
                    }
                }
                self.selected_doc_image = Some((p_idx, img_idx));
                window.focus(&self.workspace_focus, cx);
                cx.notify();
            }
            DocCanvasAction::AlignImage(p_idx, align) => {
                if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
                    doc.set_image_alignment(p_idx, align);
                    let label = match align {
                        plume_doc::TextAlignKind::Left => "左对齐",
                        plume_doc::TextAlignKind::Center => "居中对齐",
                        plume_doc::TextAlignKind::Right => "右对齐",
                        plume_doc::TextAlignKind::Justify => "两端对齐",
                    };
                    self.status_hint = format!("已将图片设为{label}");
                }
                window.focus(&self.workspace_focus, cx);
                cx.notify();
            }
            DocCanvasAction::ReplaceImage(p_idx, img_idx) => {
                self.replace_doc_image_action(p_idx, img_idx, window, cx);
            }
            DocCanvasAction::DeleteImage(p_idx, img_idx) => {
                self.delete_doc_image_action(p_idx, img_idx, window, cx);
            }
            DocCanvasAction::LoadMorePages => {
                if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
                    doc.load_more_pages();
                    self.status_hint = format!("已扩展懒分页窗口至前 {} 页", doc.rendered_page_limit);
                }
                cx.notify();
            }
        }
    }

    /// 切换回固定 WPS「首页」标签（保留所有已打开文档在后台，不关闭任何文档）。
    pub(super) fn switch_to_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_inline_edits(window, cx);
        self.set_cell_editing(false, cx);
        self.doc_editing_table_cell = None;
        self.selected_doc_image = None;
        self.doc_find_open = false;
        self.sheet_comment_open = false;
        self.context_menu = None;
        self.doc_mini_toolbar = None;
        self.doc_font_dialog = None;
        self.doc_paragraph_dialog = None;
        self.doc_format_painter = None;
        self.file_menu_open = false;
        self.ribbon_popup = None;
        self.formula_menu = None;
        self.formula_dialog_open = false;
        self.formula_point_anchor = None;
        self.formula_point_span = None;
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
        self.active_tab = None;
        window.focus(&self.workspace_focus, cx);
        cx.notify();
    }

    /// 切换文档标签页并自动同步主题色、Ribbon 页签、公式栏及 Word 直接编辑焦点。
    pub(super) fn switch_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx >= self.tabs.len() {
            return;
        }
        self.flush_pending_inline_edits(window, cx);
        self.set_cell_editing(false, cx);
        self.doc_editing_table_cell = None;
        self.selected_doc_image = None;
        self.doc_find_open = false;
        self.sheet_comment_open = false;
        self.context_menu = None;
        self.doc_mini_toolbar = None;
        self.doc_font_dialog = None;
        self.doc_paragraph_dialog = None;
        self.doc_format_painter = None;
        self.file_menu_open = false;
        self.ribbon_popup = None;
        self.formula_menu = None;
        self.formula_dialog_open = false;
        self.formula_point_anchor = None;
        self.formula_point_span = None;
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
        self.active_tab = Some(idx);
        self.doc_tabs_scroll.scroll_to_item(idx);
        // 切换模式时若原 RibbonTab 在新模式不存在则回退至“开始”
        if let Some(tab) = self.current_tab() {
            let mode = tab.mode();
            if !RibbonTab::tabs_for_mode(mode)
                .iter()
                .any(|(t, _)| *t == self.ribbon_tab)
            {
                self.ribbon_tab = RibbonTab::Home;
            }
        }
        match self.current_tab() {
            Some(DocumentTab::Sheet(_)) => {
                self.sync_formula_bar_from_active_cell(Some(window), cx);
                window.focus(&self.workspace_focus, cx);
            }
            Some(DocumentTab::Doc(doc)) => {
                let p = doc
                    .active_paragraph
                    .min(doc.state.paragraph_count().saturating_sub(1));
                let init_cursor = DocCursor::new(p, 0);
                self.sync_doc_editor_from_active_doc(
                    Some(DocRange::collapsed(init_cursor)),
                    Some(window),
                    cx,
                );
                let dh = self.doc_editor.focus_handle(cx);
                window.focus(&dh, cx);
                window.prevent_default();
            }
            None => {
                window.focus(&self.workspace_focus, cx);
            }
        }
        cx.notify();
    }

    /// 在关闭标签或退出前提交尚未落盘的表格单元格/Word 表格原位编辑器文本，确保脏状态精确无误。
    pub(super) fn flush_pending_inline_edits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cell_editing {
            let val = self.formula_input.read(cx).text().to_string();
            self.commit_active_cell_input(val, 0, 0, window, cx);
        }
        if self.doc_editing_table_cell.is_some() {
            let val = self.doc_input.read(cx).text().to_string();
            self.commit_active_doc_editor(val, window, cx);
        }
    }

    /// 请求关闭指定文档标签页：若存在未保存修改则弹出确认弹窗，否则直接关闭。
    pub(super) fn request_close_tab(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if idx >= self.tabs.len() {
            return;
        }
        if self.active_tab == Some(idx) {
            self.flush_pending_inline_edits(window, cx);
        }
        if self.tabs[idx].is_dirty() {
            self.context_menu = None;
            self.file_menu_open = false;
            self.ribbon_popup = None;
            self.formula_menu = None;
            self.formula_dialog_open = false;
            self.close_prompt = Some(ClosePrompt::CloseTab(idx));
            cx.notify();
        } else {
            self.close_tab(idx, window, cx);
        }
    }

    /// 批量请求关闭指定范围的文档标签页（关闭其他 / 左侧 / 右侧 / 全部）：若目标内存在未保存修改则弹窗确认，否则直接关闭。
    pub(super) fn request_close_tabs_scope(
        &mut self,
        scope: TabCloseScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = scope.target_indices(self.tabs.len());
        if targets.is_empty() {
            return;
        }
        if let Some(cur) = self.active_tab
            && targets.contains(&cur)
        {
            self.flush_pending_inline_edits(window, cx);
        }
        if targets
            .iter()
            .any(|&i| self.tabs.get(i).is_some_and(DocumentTab::is_dirty))
        {
            self.context_menu = None;
            self.file_menu_open = false;
            self.ribbon_popup = None;
            self.formula_menu = None;
            self.formula_dialog_open = false;
            self.close_prompt = Some(ClosePrompt::CloseBatch(scope));
            cx.notify();
        } else {
            self.close_tabs_indices(&targets, window, cx);
        }
    }

    /// 按升序索引集合批量移除文档标签页，并平滑维护当前激活标签与横向滚动位置。
    pub(super) fn close_tabs_indices(
        &mut self,
        targets: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if targets.is_empty() {
            return;
        }
        let mut to_remove: Vec<usize> = targets
            .iter()
            .copied()
            .filter(|&i| i < self.tabs.len())
            .collect();
        to_remove.sort_unstable();
        to_remove.dedup();
        if to_remove.is_empty() {
            return;
        }

        let closed_count = to_remove.len();
        let prev_active = self.active_tab;
        let next_active_after = prev_active.map(|cur| {
            let removed_before = to_remove.iter().filter(|&&i| i < cur).count();
            cur.saturating_sub(removed_before)
        });

        for &idx in to_remove.iter().rev() {
            self.tabs.remove(idx);
        }

        if self.tabs.is_empty() {
            self.status_hint = format!("已关闭全部 {closed_count} 个标签页");
            self.switch_to_home(window, cx);
            return;
        }

        self.status_hint = format!("已关闭 {closed_count} 个标签页");
        match next_active_after {
            None => {
                cx.notify();
            }
            Some(candidate) => {
                let target_idx = candidate.min(self.tabs.len() - 1);
                self.switch_tab(target_idx, window, cx);
            }
        }
    }

    /// 请求退出整个应用（由标题栏关闭按钮 / 文件菜单退出触发）。
    pub(super) fn request_app_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file_menu_open = false;
        self.ribbon_popup = None;
        self.formula_menu = None;
        self.formula_dialog_open = false;
        self.context_menu = None;
        if self.handle_window_should_close(window, cx) {
            self.force_close_confirmed = true;
            window.remove_window();
        }
    }

    /// 系统 `WM_CLOSE` / `Alt+F4` / 关闭按钮统一拦截入口：返回 `true` 允许直接关闭，返回 `false` 阻断并弹出中文确认框。
    pub(super) fn handle_window_should_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.force_close_confirmed {
            return true;
        }
        self.flush_pending_inline_edits(window, cx);
        if self.tabs.iter().any(DocumentTab::is_dirty) {
            self.close_prompt = Some(ClosePrompt::ExitApp);
            cx.notify();
            false
        } else {
            true
        }
    }

    /// 用户在确认框点击「保存并关闭 / 保存并退出」：依次保存未保存文档，全部成功后完成关闭/退出。
    pub(super) fn confirm_save_and_close(
        &mut self,
        prompt: ClosePrompt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_prompt = None;
        match prompt {
            ClosePrompt::CloseTab(idx) => {
                if self.save_tab_at(idx, false, cx) {
                    self.close_tab(idx, window, cx);
                } else {
                    cx.notify();
                }
            }
            ClosePrompt::CloseBatch(scope) => {
                let targets = scope.target_indices(self.tabs.len());
                for &idx in &targets {
                    if self.tabs.get(idx).is_some_and(DocumentTab::is_dirty)
                        && !self.save_tab_at(idx, false, cx)
                    {
                        // 用户取消某个文档的保存对话框时中止批量关闭
                        cx.notify();
                        return;
                    }
                }
                self.close_tabs_indices(&targets, window, cx);
            }
            ClosePrompt::ExitApp => {
                let dirty_indices: Vec<usize> = self
                    .tabs
                    .iter()
                    .enumerate()
                    .filter_map(|(i, t)| t.is_dirty().then_some(i))
                    .collect();
                for idx in dirty_indices {
                    if !self.save_tab_at(idx, false, cx) {
                        // 用户取消了某个文档的另存为对话框，则中止退出留在应用中
                        cx.notify();
                        return;
                    }
                }
                self.force_close_confirmed = true;
                window.remove_window();
            }
        }
    }

    /// 用户在确认框点击「不保存 / 不保存退出」：放弃未保存更改并完成关闭/退出。
    pub(super) fn confirm_discard_and_close(
        &mut self,
        prompt: ClosePrompt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_prompt = None;
        match prompt {
            ClosePrompt::CloseTab(idx) => {
                self.close_tab(idx, window, cx);
            }
            ClosePrompt::CloseBatch(scope) => {
                let targets = scope.target_indices(self.tabs.len());
                self.close_tabs_indices(&targets, window, cx);
            }
            ClosePrompt::ExitApp => {
                self.force_close_confirmed = true;
                window.remove_window();
            }
        }
    }

    /// 直接关闭指定文档标签页（关闭最后一个文档标签时平滑返回 WPS「首页」）。
    pub(super) fn close_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx >= self.tabs.len() {
            return;
        }
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.switch_to_home(window, cx);
            return;
        }
        match self.active_tab {
            None => {
                cx.notify();
            }
            Some(cur) => {
                let next = if cur > idx {
                    cur - 1
                } else {
                    cur.min(self.tabs.len() - 1)
                };
                self.switch_tab(next, window, cx);
            }
        }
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

    /// 在 Word 文档当前光标段落后从本地选择并插入一张图片（支持 PNG/JPEG/GIF/WebP/BMP，完整支持撤销与 `.docx` 持久化）。
    pub(super) fn insert_doc_image_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file_menu_open = false;
        self.context_menu = None;
        self.ribbon_popup = None;
        if !matches!(self.current_tab(), Some(DocumentTab::Doc(_))) {
            return;
        }
        let Some(path) = open_image_file_dialog() else {
            cx.notify();
            return;
        };
        let bytes = match std::fs::read(&path) {
            Ok(b) if !b.is_empty() => b,
            Ok(_) => {
                self.status_hint = "所选图片文件为空".to_string();
                cx.notify();
                return;
            }
            Err(e) => {
                self.status_hint = format!("读取图片失败: {e}");
                cx.notify();
                return;
            }
        };
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image.png")
            .to_string();

        let inserted = match self.current_tab_mut() {
            Some(DocumentTab::Doc(doc)) => doc.insert_image_at_active(bytes, &filename),
            _ => return,
        };
        match inserted {
            Ok((p_idx, img_idx)) => {
                self.sync_doc_editor_from_active_doc(
                    Some(DocRange::collapsed(DocCursor::new(p_idx, 0))),
                    Some(window),
                    cx,
                );
                self.selected_doc_image = Some((p_idx, img_idx));
                self.record_wal(
                    "insert_doc_image",
                    serde_json::json!({ "para": p_idx, "file": filename }),
                );
                self.status_hint = format!(
                    "已插入图片 {filename}（点击图片可缩放/对齐/替换，Ctrl+Z 可撤销）"
                );
                window.focus(&self.workspace_focus, cx);
            }
            Err(e) => {
                self.status_hint = format!("插入图片失败: {e}");
            }
        }
        cx.notify();
    }

    /// 从本地选择新图片文件替换 Word 文档中的既有图片（保持当前显示宽度并按新图纵横比适配，支持撤销）。
    pub(super) fn replace_doc_image_action(
        &mut self,
        para_idx: usize,
        img_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        if !matches!(self.current_tab(), Some(DocumentTab::Doc(_))) {
            return;
        }
        let Some(path) = open_image_file_dialog() else {
            cx.notify();
            return;
        };
        let bytes = match std::fs::read(&path) {
            Ok(b) if !b.is_empty() => b,
            Ok(_) => {
                self.status_hint = "所选图片文件为空".to_string();
                cx.notify();
                return;
            }
            Err(e) => {
                self.status_hint = format!("读取替换图片失败: {e}");
                cx.notify();
                return;
            }
        };
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image.png")
            .to_string();
        if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
            match doc.replace_image(para_idx, img_idx, bytes) {
                Ok(()) => {
                    self.selected_doc_image = Some((para_idx, img_idx));
                    self.status_hint = format!("已将图片替换为 {filename}（Ctrl+Z 可撤销）");
                    window.focus(&self.workspace_focus, cx);
                }
                Err(e) => {
                    self.status_hint = format!("替换图片失败: {e}");
                }
            }
        }
        cx.notify();
    }

    /// 删除 Word 文档中的指定图片（同步段落编辑器并支持 Ctrl+Z 撤销恢复）。
    pub(super) fn delete_doc_image_action(
        &mut self,
        para_idx: usize,
        img_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        let deleted = match self.current_tab_mut() {
            Some(DocumentTab::Doc(doc)) => doc.delete_image(para_idx, img_idx),
            _ => return,
        };
        match deleted {
            Ok(true) => {
                self.selected_doc_image = None;
                let active_p = match self.current_tab() {
                    Some(DocumentTab::Doc(d)) => d.active_paragraph,
                    _ => 0,
                };
                self.sync_doc_editor_from_active_doc(
                    Some(DocRange::collapsed(DocCursor::new(active_p, 0))),
                    Some(window),
                    cx,
                );
                self.focus_doc_editor(window, cx);
                self.status_hint = "已删除图片（Ctrl+Z 可撤销恢复）".to_string();
            }
            Ok(false) => {
                self.selected_doc_image = None;
            }
            Err(e) => {
                self.status_hint = format!("删除图片失败: {e}");
            }
        }
        cx.notify();
    }

    /// 弹出 Win32 原生打开文件对话框并加载 `.xlsx` / `.xls` / `.ods` / `.docx`。
    pub(super) fn open_file_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file_menu_open = false;
        let Some(path) = open_office_file_dialog() else {
            cx.notify();
            return;
        };
        self.open_file_from_path(path, window, cx);
    }

    /// 接收单实例 IPC 转发的一批本地文档路径，在既有主窗口中以新标签页打开（已打开则直接切换）并激活窗口。
    pub fn open_external_files(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_prompt = None;
        for path in paths {
            self.open_file_from_path(path, window, cx);
        }
        window.activate_window();
        cx.notify();
    }

    /// 根据文件路径与底层错误信息生成面向用户的中文打开失败提示 `(标题, 详细说明)`。
    pub(super) fn classify_open_error(path: &std::path::Path, raw_err: &str) -> (String, String) {
        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("文档");
        let lower = raw_err.to_ascii_lowercase();

        // 嗅探文件头：扩展名为 .xlsx/.docx 但文件头为 OLE2（D0 CF 11 E0）说明是受密码加密的 OOXML 容器
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_ole2_header = std::fs::File::open(path)
            .ok()
            .and_then(|mut f| {
                use std::io::Read;
                let mut magic = [0u8; 8];
                f.read_exact(&mut magic).ok()?;
                Some(magic == [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1])
            })
            .unwrap_or(false);

        if (matches!(ext.as_str(), "xlsx" | "xlsm" | "docx") && is_ole2_header)
            || lower.contains("encrypt")
            || lower.contains("password")
            || lower.contains("drm")
        {
            return (
                format!("无法打开已加密文件「{fname}」"),
                "该文档受密码或权限保护（AES/OLE2 加密），Plume Office 暂不支持直接解密打开。".to_string(),
            );
        }
        if lower.contains("dos")
            || lower.contains("bomb")
            || lower.contains("limit")
            || lower.contains("too large")
        {
            return (
                format!("已拦截高风险异常文件「{fname}」"),
                "该文件包含异常超高重复行列或压缩炸弹结构，为保护系统稳定已中止加载。".to_string(),
            );
        }
        if lower.contains("not a valid zip")
            || lower.contains("invalid zip")
            || lower.contains("corrupt")
            || lower.contains("unexpected eof")
            || lower.contains("不包含任何有效工作表")
            || lower.contains("xml")
        {
            return (
                format!("文件已损坏或格式异常「{fname}」"),
                "无法解析文档内部压缩结构，文件可能未下载完整或已损坏。".to_string(),
            );
        }
        if lower.contains("不支持") {
            return (
                format!("不支持的文件格式「{fname}」"),
                "当前支持 .xlsx / .xls / .ods 电子表格与 .docx 文字文档。".to_string(),
            );
        }
        let short_err: String = raw_err.replace(['\r', '\n'], " ").chars().take(120).collect();
        (format!("无法打开文件「{fname}」"), short_err)
    }

    /// 规范化本地磁盘路径用于标签页去重比较（兼容大小写、相对路径与 Windows `\\?\` 长路径前缀）。
    fn canonical_compare_key(path: &std::path::Path) -> String {
        let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let raw = resolved.to_string_lossy();
        let clean = raw
            .strip_prefix(r"\\?\UNC\")
            .map(|s| format!(r"\\{s}"))
            .or_else(|| raw.strip_prefix(r"\\?\").map(ToString::to_string))
            .unwrap_or_else(|| raw.into_owned());
        clean.replace('/', r"\").to_lowercase()
    }

    /// 从指定磁盘路径打开本地 Office 文档（若已打开则直接切换，并自动记录至首页「最近打开」列表）。
    pub(super) fn open_file_from_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.file_menu_open = false;
        self.ribbon_popup = None;
        self.formula_menu = None;
        self.formula_dialog_open = false;
        let norm_key = Self::canonical_compare_key(&path);
        if let Some(existing_idx) = self.tabs.iter().position(|t| {
            t.file_path()
                .is_some_and(|p| Self::canonical_compare_key(p) == norm_key)
        }) {
            self.status_hint = format!("已切换至已打开的 {}", self.tabs[existing_idx].title());
            self.switch_tab(existing_idx, window, cx);
            return;
        }
        if !path.is_file() {
            let msg = format!("文件不存在或已移动：{}", path.display());
            self.open_error_banner = Some(("无法找到指定文件".to_string(), msg.clone()));
            self.status_hint = msg;
            cx.notify();
            return;
        }
        self.open_error_banner = None;
        let file_size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        match DocumentFormat::from_path(&path) {
            Some(fmt) if fmt.is_spreadsheet() && file_size > 2 * 1024 * 1024 => {
                if self.loading_paths.contains(&norm_key) {
                    self.status_hint = format!(
                        "正在后台加载 {}，请稍候...",
                        path.file_name().and_then(|s| s.to_str()).unwrap_or("表格")
                    );
                    cx.notify();
                    return;
                }
                let fname = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("电子表格")
                    .to_string();
                let mb = file_size as f64 / (1024.0 * 1024.0);
                let banner =
                    format!("正在后台解析大文件 {fname}（{mb:.1} MB），窗口仍可自由交互...");
                self.loading_paths.insert(norm_key.clone());
                self.loading_file_label = Some(banner.clone());
                self.status_hint = banner;
                cx.notify();

                let ws_weak = cx.entity().downgrade();
                let path_bg = path.clone();
                let bg_task = cx
                    .background_executor()
                    .spawn(async move { plume_sheet::WorkbookState::open_file(&path_bg) });
                window
                    .spawn(cx, async move |cx| {
                        let res = bg_task.await;
                        let _ = ws_weak.update_in(cx, |this, window, cx| {
                            this.loading_paths.remove(&norm_key);
                            if this.loading_paths.is_empty() {
                                this.loading_file_label = None;
                            }
                            match res {
                                Ok(state) => {
                                    let doc = SheetDocument::from_opened_state(state, path.clone());
                                    record_recent_file(&mut this.recent_files, &path, true);
                                    this.open_error_banner = None;
                                    this.tabs.push(DocumentTab::Sheet(doc));
                                    let idx = this.tabs.len() - 1;
                                    this.status_hint = format!("已打开 {}", path.display());
                                    this.switch_tab(idx, window, cx);
                                }
                                Err(e) => {
                                    let (title, detail) =
                                        Self::classify_open_error(&path, &e.to_string());
                                    this.status_hint = format!("{title}：{detail}");
                                    this.open_error_banner = Some((title, detail));
                                    cx.notify();
                                }
                            }
                        });
                    })
                    .detach();
            }
            Some(fmt) if fmt.is_spreadsheet() => match SheetDocument::open(&path) {
                Ok(doc) => {
                    record_recent_file(&mut self.recent_files, &path, true);
                    self.open_error_banner = None;
                    self.tabs.push(DocumentTab::Sheet(doc));
                    let idx = self.tabs.len() - 1;
                    self.status_hint = format!("已打开 {}", path.display());
                    self.switch_tab(idx, window, cx);
                }
                Err(e) => {
                    let (title, detail) = Self::classify_open_error(&path, &e.to_string());
                    self.status_hint = format!("{title}：{detail}");
                    self.open_error_banner = Some((title, detail));
                    cx.notify();
                }
            },
            Some(fmt) if fmt.is_word() => match WordDocument::open(&path) {
                Ok(doc) => {
                    record_recent_file(&mut self.recent_files, &path, false);
                    self.open_error_banner = None;
                    self.tabs.push(DocumentTab::Doc(doc));
                    let idx = self.tabs.len() - 1;
                    self.status_hint = format!("已打开 {}", path.display());
                    self.switch_tab(idx, window, cx);
                }
                Err(e) => {
                    let (title, detail) = Self::classify_open_error(&path, &e.to_string());
                    self.status_hint = format!("{title}：{detail}");
                    self.open_error_banner = Some((title, detail));
                    cx.notify();
                }
            },
            _ => {
                let (title, detail) = Self::classify_open_error(&path, "不支持的文件格式");
                self.status_hint = format!("{title}：{detail}");
                self.open_error_banner = Some((title, detail));
                cx.notify();
            }
        }
    }

    /// 保存指定索引的文档标签页（返回 `true` 表示保存成功，`false` 表示用户取消或保存失败）。
    pub(super) fn save_tab_at(&mut self, idx: usize, save_as: bool, _cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.tabs.get(idx) else {
            return false;
        };
        let needs_dialog = save_as || tab.file_path().is_none();
        let target_path = if needs_dialog {
            let is_sheet = matches!(tab, DocumentTab::Sheet(_));
            let default_name = tab.title().to_string();
            match save_office_file_dialog(&default_name, is_sheet) {
                Some(p) => Some(p),
                None => return false,
            }
        } else {
            None
        };

        let res = match &mut self.tabs[idx] {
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
                if let Some(saved_path) = self.tabs[idx].file_path().cloned() {
                    let is_sheet = matches!(self.tabs[idx], DocumentTab::Sheet(_));
                    record_recent_file(&mut self.recent_files, &saved_path, is_sheet);
                }
                if let Some(wal) = self.wal.as_mut() {
                    let _ = wal.checkpoint_clear();
                    self.wal_entry_count = 0;
                }
                self.status_hint = format!("已保存 {}", self.tabs[idx].title());
                true
            }
            Err(e) => {
                self.status_hint = format!("保存失败: {e}");
                false
            }
        }
    }

    /// 保存当前文档（未关联路径时自动触发另存为对话框；首页状态下安全忽略）。
    pub(super) fn save_action(&mut self, save_as: bool, cx: &mut Context<Self>) {
        self.file_menu_open = false;
        let Some(idx) = self.active_tab else {
            cx.notify();
            return;
        };
        self.save_tab_at(idx, save_as, cx);
        cx.notify();
    }

    /// 执行撤销操作并刷新视图、公式栏与 Word 连续编辑器镜像（保持输入焦点不丢失）。
    pub(super) fn undo_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(res) = self.current_tab_mut().map(|tab| match tab {
            DocumentTab::Sheet(s) => s.undo(),
            DocumentTab::Doc(d) => d.undo(),
        }) else {
            return;
        };
        if let Ok(Some(label)) = res {
            self.status_hint = format!("已撤销: {label}");
            match self.current_tab() {
                Some(DocumentTab::Sheet(_)) => self.sync_formula_bar_from_active_cell(Some(window), cx),
                Some(DocumentTab::Doc(d)) => {
                    let still_valid = self.selected_doc_image.is_some_and(|(p, i)| {
                        d.state
                            .paragraph_view(p)
                            .is_some_and(|pv| i < pv.images.len())
                    });
                    if !still_valid {
                        self.selected_doc_image = None;
                    }
                    self.sync_doc_editor_from_active_doc(None, Some(window), cx);
                    if self.selected_doc_image.is_some() {
                        window.focus(&self.workspace_focus, cx);
                    } else {
                        self.focus_doc_editor(window, cx);
                    }
                }
                None => {}
            }
        } else {
            self.restore_primary_focus(window, cx);
        }
        cx.notify();
    }

    /// 执行重做操作并刷新视图、公式栏与 Word 连续编辑器镜像（保持输入焦点不丢失）。
    pub(super) fn redo_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(res) = self.current_tab_mut().map(|tab| match tab {
            DocumentTab::Sheet(s) => s.redo(),
            DocumentTab::Doc(d) => d.redo(),
        }) else {
            return;
        };
        if let Ok(Some(label)) = res {
            self.status_hint = format!("已重做: {label}");
            match self.current_tab() {
                Some(DocumentTab::Sheet(_)) => self.sync_formula_bar_from_active_cell(Some(window), cx),
                Some(DocumentTab::Doc(d)) => {
                    let still_valid = self.selected_doc_image.is_some_and(|(p, i)| {
                        d.state
                            .paragraph_view(p)
                            .is_some_and(|pv| i < pv.images.len())
                    });
                    if !still_valid {
                        self.selected_doc_image = None;
                    }
                    self.sync_doc_editor_from_active_doc(None, Some(window), cx);
                    if self.selected_doc_image.is_some() {
                        window.focus(&self.workspace_focus, cx);
                    } else {
                        self.focus_doc_editor(window, cx);
                    }
                }
                None => {}
            }
        } else {
            self.restore_primary_focus(window, cx);
        }
        cx.notify();
    }

    /// 复制选区内容到系统剪贴板（表格写入 `CF_HTML` + `TSV`，Word 支持跨段选区精确复制）。
    pub(super) fn copy_action(&mut self, cx: &mut Context<Self>) {
        match self.current_tab() {
            Some(DocumentTab::Sheet(s)) => {
                let tsv = s.copy_selection_tsv();
                let html = s.copy_selection_html();
                if write_sheet_clipboard(&tsv, &html) {
                    self.status_hint = "已复制选区 (CF_HTML + TSV)".to_string();
                } else {
                    cx.write_to_clipboard(ClipboardItem::new_string(tsv));
                    self.status_hint = "已复制选区 (TSV)".to_string();
                }
            }
            Some(DocumentTab::Doc(_)) => {
                if self.doc_editing_table_cell.is_some() {
                    let txt = self.doc_input.read(cx).text().to_string();
                    cx.write_to_clipboard(ClipboardItem::new_string(txt));
                    self.status_hint = "已复制表格单元格文本".to_string();
                } else {
                    let copied = self
                        .doc_editor
                        .update(cx, |ed, cx| ed.copy_selection_to_clipboard(cx));
                    if copied {
                        self.status_hint = "已复制所选内容".to_string();
                    }
                }
            }
            None => return,
        }
        cx.notify();
    }

    /// 剪切选区内容到系统剪贴板。
    pub(super) fn cut_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current_tab() {
            Some(DocumentTab::Sheet(_)) => {
                self.copy_action(cx);
                if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
                    let _ = s.clear_selection();
                    self.sync_formula_bar_from_active_cell(Some(window), cx);
                    self.status_hint = "已剪切选区".to_string();
                }
            }
            Some(DocumentTab::Doc(_)) => {
                if self.doc_editing_table_cell.is_some() {
                    let txt = self.doc_input.read(cx).text().to_string();
                    cx.write_to_clipboard(ClipboardItem::new_string(txt));
                    self.doc_input.update(cx, |inp, cx| inp.set_text("", Some(window), cx));
                    self.status_hint = "已剪切单元格内容".to_string();
                } else {
                    let cut_ok = self
                        .doc_editor
                        .update(cx, |ed, cx| ed.cut_selection_to_clipboard(cx));
                    if cut_ok {
                        self.status_hint = "已剪切所选文本".to_string();
                    }
                }
            }
            None => return,
        }
        cx.notify();
    }

    /// 从系统剪贴板粘贴（表格解析 `CF_HTML` / `TSV`，Word 支持多行多段落直接粘贴）。
    pub(super) fn paste_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current_tab() {
            Some(DocumentTab::Sheet(_)) => {
                if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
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
                    } else if let Some(text) =
                        cx.read_from_clipboard().and_then(|item| item.text())
                        && s.paste_tsv(&text).is_ok()
                    {
                        self.sync_formula_bar_from_active_cell(Some(window), cx);
                        self.status_hint = "已从剪贴板粘贴".to_string();
                    }
                }
            }
            Some(DocumentTab::Doc(_)) => {
                if self.doc_editing_table_cell.is_some() {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        let clean = text.replace(['\r', '\n'], " ");
                        self.doc_input
                            .update(cx, |inp, cx| inp.insert_text_at_cursor(&clean, window, cx));
                        self.status_hint = "已粘贴到表格单元格".to_string();
                    }
                } else {
                    let pasted = self
                        .doc_editor
                        .update(cx, |ed, cx| ed.paste_from_clipboard(cx));
                    if pasted {
                        self.status_hint = "已粘贴文本至文档".to_string();
                    }
                }
            }
            None => return,
        }
        cx.notify();
    }

    /// 开始重命名当前激活工作表。
    pub(super) fn begin_sheet_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (idx, cur_name) = match self.current_tab() {
            Some(DocumentTab::Sheet(s)) => {
                let name = s
                    .sheets_meta()
                    .into_iter()
                    .find(|m| m.index == s.active_sheet)
                    .map(|m| m.name)
                    .unwrap_or_else(|| format!("Sheet{}", s.active_sheet + 1));
                (s.active_sheet, name)
            }
            _ => return,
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
            && let Some(DocumentTab::Sheet(s)) = self.current_tab_mut()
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

    /// 将公式补全候选函数插入光标处（精确替换 `prefix_start..prefix_end`，保留光标后已有文本并自动弹出参数提示条）。
    pub(super) fn apply_formula_suggestion_at(
        &mut self,
        prefix_start: usize,
        prefix_end: usize,
        func_name: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.record_recent_function(func_name);
        self.formula_ac_index = 0;
        let cur = self.formula_input.read(cx).text().to_string();
        let safe_start = prefix_start.min(cur.len());
        let safe_end = prefix_end.clamp(safe_start, cur.len());
        let zero_arg = lookup_formula_function(func_name).is_some_and(|f| f.params.is_empty());
        let snippet = if zero_arg {
            format!("{func_name}()")
        } else {
            format!("{func_name}(")
        };
        let next = format!("{}{snippet}{}", &cur[..safe_start], &cur[safe_end..]);
        let next_cursor = safe_start + snippet.len();
        self.formula_input.update(cx, |input, cx| {
            input.set_text_with_cursor(next, next_cursor, Some(window), cx);
        });
        let handle = self.formula_input.focus_handle(cx);
        window.focus(&handle, cx);
        window.prevent_default();
        self.status_hint = format!("已补全函数 {func_name}()（点选单元格可自动插入引用）");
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
        if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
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
            Some(DocumentTab::Doc(doc)) => doc.find_matches(&query, case_sensitive).len(),
            _ => 0,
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
        if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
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
            self.sync_doc_editor_from_active_doc(None, None, cx);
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
        if let Some(DocumentTab::Doc(doc)) = self.current_tab_mut() {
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
            self.sync_doc_editor_from_active_doc(None, None, cx);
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
            Some(DocumentTab::Sheet(s)) => s.state.find_all_matching_cells(s.active_sheet, &query, cs),
            _ => Vec::new(),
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
        if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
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
            Some(DocumentTab::Sheet(s)) => s.state.find_all_matching_cells(s.active_sheet, &query, cs),
            _ => Vec::new(),
        };
        let Some(&target) = hits.get(self.doc_find_active_match).or_else(|| hits.first()) else {
            self.status_hint = format!("未找到可替换的「{query}」");
            cx.notify();
            return;
        };
        let mut ok = false;
        if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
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
            Some(DocumentTab::Sheet(s)) => s.state.find_all_matching_cells(s.active_sheet, &query, cs),
            _ => Vec::new(),
        };
        let mut replaced = 0usize;
        if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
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
            Some(DocumentTab::Sheet(s)) => s
                .state
                .cell_comment(s.active_sheet, s.active_cell.row, s.active_cell.col)
                .unwrap_or("")
                .to_string(),
            _ => return,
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
        if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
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
            Some(DocumentTab::Sheet(s)) => {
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
            _ => None,
        };
        if let Some((coord, total, ord)) = target_opt {
            if let Some(DocumentTab::Sheet(s)) = self.current_tab_mut() {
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
