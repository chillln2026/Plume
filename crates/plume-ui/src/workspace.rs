//! 经典 WPS 7 区单窗口多标签主工作台界面（支持 `.xlsx` 表格与 `.docx` 文字无缝切换）。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClipboardItem, Context, CursorStyle, ElementId, Entity, FocusHandle,
    Focusable, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ScrollDelta, ScrollEvent, SharedString, Subscription, Window,
    WindowControlArea, div, prelude::*, px, rgb, rgba,
};
use plume_core::{
    CHINESE_FONT_SIZES, ColorRgb, HorizontalAlign, WalJournal, format_font_size_label,
};
use plume_doc::{ParagraphStyleKind, TextAlignKind, WordDocument};
use plume_io::DocumentFormat;
use plume_sheet::{CellCoord, CellRange, DEFAULT_COL_WIDTH_PX, DEFAULT_ROW_HEIGHT_PX, SheetDocument};

use crate::doc_canvas::{render_doc_canvas, render_horizontal_ruler};
use crate::native_dialog::{open_office_file_dialog, save_office_file_dialog};
use crate::sheet_canvas::{GridLayoutSnapshot, SheetPaintPayload, build_sheet_canvas};
use crate::text_input::{PlumeTextInput, TextInputEvent};
use crate::theme::{OfficeMode, OfficeTheme};

/// 单个已打开的文档标签页。
pub enum DocumentTab {
    /// 电子表格文档。
    Sheet(SheetDocument),
    /// Word 文字文档。
    Doc(WordDocument),
}

impl DocumentTab {
    /// 返回文档所属模式（决定顶部强调色与功能区）。
    pub fn mode(&self) -> OfficeMode {
        match self {
            Self::Sheet(_) => OfficeMode::Sheet,
            Self::Doc(_) => OfficeMode::Doc,
        }
    }

    /// 返回文档显示标题。
    pub fn title(&self) -> &str {
        match self {
            Self::Sheet(s) => &s.title,
            Self::Doc(d) => &d.title,
        }
    }

    /// 返回是否存在未保存变更。
    pub fn is_dirty(&self) -> bool {
        match self {
            Self::Sheet(s) => s.is_dirty(),
            Self::Doc(d) => d.is_dirty(),
        }
    }

    /// 返回本地磁盘路径。
    pub fn file_path(&self) -> Option<&PathBuf> {
        match self {
            Self::Sheet(s) => s.file_path.as_ref(),
            Self::Doc(d) => d.file_path.as_ref(),
        }
    }

    /// 返回是否可撤销。
    pub fn can_undo(&self) -> bool {
        match self {
            Self::Sheet(s) => s.can_undo(),
            Self::Doc(d) => d.can_undo(),
        }
    }

    /// 返回是否可重做。
    pub fn can_redo(&self) -> bool {
        match self {
            Self::Sheet(s) => s.can_redo(),
            Self::Doc(d) => d.can_redo(),
        }
    }

    /// 返回当前视图缩放比例。
    pub fn zoom(&self) -> f32 {
        match self {
            Self::Sheet(s) => s.zoom,
            Self::Doc(d) => d.zoom,
        }
    }

    /// 设置视图缩放比例。
    pub fn set_zoom(&mut self, z: f32) {
        let clamped = z.clamp(0.5, 2.0);
        match self {
            Self::Sheet(s) => s.zoom = clamped,
            Self::Doc(d) => d.zoom = clamped,
        }
    }
}

/// 顶部 Ribbon 一级导航标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RibbonTab {
    Home,
    Insert,
    PageLayout,
    FormulasOrRefs,
    Data,
    Review,
    View,
}

impl RibbonTab {
    /// 返回指定文档模式下的一级导航标签序列（严格对齐经典 WPS 规范）。
    pub fn tabs_for_mode(mode: OfficeMode) -> &'static [(RibbonTab, &'static str)] {
        match mode {
            OfficeMode::Sheet => &[
                (RibbonTab::Home, "开始"),
                (RibbonTab::Insert, "插入"),
                (RibbonTab::PageLayout, "页面布局"),
                (RibbonTab::FormulasOrRefs, "公式"),
                (RibbonTab::Data, "数据"),
                (RibbonTab::Review, "审阅"),
                (RibbonTab::View, "视图"),
            ],
            OfficeMode::Doc => &[
                (RibbonTab::Home, "开始"),
                (RibbonTab::Insert, "插入"),
                (RibbonTab::PageLayout, "页面布局"),
                (RibbonTab::FormulasOrRefs, "引用"),
                (RibbonTab::Review, "审阅"),
                (RibbonTab::View, "视图"),
            ],
        }
    }
}

/// 右侧可折叠 260px 任务窗格类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskPaneKind {
    NewDoc,
    Styles,
    Selection,
    Properties,
    Backup,
}

impl TaskPaneKind {
    /// 返回垂直图标轨按钮定义 `(类型, 简短图标字, 中文名称)`。
    pub fn all() -> &'static [(TaskPaneKind, &'static str, &'static str)] {
        &[
            (TaskPaneKind::NewDoc, "新", "新建"),
            (TaskPaneKind::Styles, "样", "样式"),
            (TaskPaneKind::Selection, "选", "选区"),
            (TaskPaneKind::Properties, "属", "属性"),
            (TaskPaneKind::Backup, "备", "备份"),
        ]
    }
}

/// Plume Office 主窗口根视图，统一调度 7 区布局、双模式画布与键盘/鼠标交互。
pub struct PlumeWorkspace {
    /// 主工作区焦点句柄（接收表格导航、快捷键与直接键入事件）。
    workspace_focus: FocusHandle,
    /// 已打开的多文档标签页列表。
    tabs: Vec<DocumentTab>,
    /// 当前激活标签页索引。
    active_tab: usize,
    /// 新建文档递增编号。
    next_untitled_seq: usize,
    /// 当前 Ribbon 一级标签。
    ribbon_tab: RibbonTab,
    /// Ribbon 是否处于折叠状态。
    ribbon_collapsed: bool,
    /// 左上角品牌下拉菜单是否展开。
    file_menu_open: bool,
    /// 右侧任务窗格当前展开的面板（默认 `None` 收起，仅露 32px 垂直图标轨）。
    task_pane: Option<TaskPaneKind>,
    /// 表格公式栏与单元格原位编辑共用的单行输入框实体。
    formula_input: Entity<PlumeTextInput>,
    /// Word 段落原位编辑输入框实体。
    doc_input: Entity<PlumeTextInput>,
    /// 当前是否正处于表格单元格原位编辑状态。
    cell_editing: bool,
    /// 当前正在编辑的单元格坐标。
    editing_coord: CellCoord,
    /// 表格鼠标拖选状态标志。
    grid_dragging: bool,
    /// 最近一帧表格画布可见行列布局快照（用于精确命中测试）。
    grid_layout: Rc<RefCell<GridLayoutSnapshot>>,
    /// 当前正在编辑的 Word 段落索引。
    doc_editing_para: Option<usize>,
    /// 状态栏即时提示消息（如保存成功、已撤销、公式插入等）。
    status_hint: String,
    /// 本地 WAL 预写日志器。
    wal: Option<WalJournal>,
    /// 最近记录的 WAL 条数。
    wal_entry_count: usize,
    /// GPUI 事件订阅句柄集合。
    _subscriptions: Vec<Subscription>,
}

impl Focusable for PlumeWorkspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.workspace_focus.clone()
    }
}

impl PlumeWorkspace {
    /// 初始化主工作台，默认预载 1 份销售汇总表格与 1 份架构白皮书文字文档便于即刻体验双模式。
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace_focus = cx.focus_handle();
        let formula_input = cx.new(|cx| PlumeTextInput::new("输入数值、文本或 =公式...", cx));
        let doc_input = cx.new(|cx| {
            let mut input = PlumeTextInput::new("在此输入段落内容，Enter 确认，Esc 取消...", cx);
            input.font_size_px = 14.0;
            input
        });

        let sheet_doc = SheetDocument::new_welcome_sample()
            .unwrap_or_else(|_| SheetDocument::new_blank("工作簿1.xlsx").expect("创建空白工作簿"));
        let initial_formula = sheet_doc.active_formula_bar_text();
        let word_doc = WordDocument::new_welcome_sample();

        formula_input.update(cx, |input, cx| {
            input.set_text(initial_formula, Some(window), cx);
        });

        // 订阅公式栏 / 单元格原位输入框事件
        let sub_formula = cx.subscribe_in(
            &formula_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed(_) => {
                    cx.notify();
                }
                TextInputEvent::Submitted(val) => {
                    this.commit_active_cell_input(val.clone(), 1, 0, window, cx);
                }
                TextInputEvent::TabSubmitted { value, shift } => {
                    let dc = if *shift { -1 } else { 1 };
                    this.commit_active_cell_input(value.clone(), 0, dc, window, cx);
                }
                TextInputEvent::Cancelled => {
                    this.cell_editing = false;
                    this.sync_formula_bar_from_active_cell(Some(window), cx);
                    window.focus(&this.workspace_focus, cx);
                    cx.notify();
                }
            },
        );

        // 订阅 Word 段落原位编辑器事件
        let sub_doc = cx.subscribe_in(
            &doc_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed(_) => {
                    cx.notify();
                }
                TextInputEvent::Submitted(val) => {
                    this.commit_active_doc_paragraph(val.clone(), window, cx);
                }
                TextInputEvent::TabSubmitted { value, .. } => {
                    this.commit_active_doc_paragraph(value.clone(), window, cx);
                }
                TextInputEvent::Cancelled => {
                    this.doc_editing_para = None;
                    window.focus(&this.workspace_focus, cx);
                    cx.notify();
                }
            },
        );

        let wal_path = std::env::temp_dir().join("plume-office").join("autosave.wal.jsonl");
        let wal = WalJournal::open(&wal_path).ok();
        let wal_entry_count = wal
            .as_ref()
            .and_then(|w| w.read_all().ok())
            .map(|r| r.len())
            .unwrap_or(0);

        window.focus(&workspace_focus, cx);

        Self {
            workspace_focus,
            tabs: vec![DocumentTab::Sheet(sheet_doc), DocumentTab::Doc(word_doc)],
            active_tab: 0,
            next_untitled_seq: 1,
            ribbon_tab: RibbonTab::Home,
            ribbon_collapsed: false,
            file_menu_open: false,
            task_pane: None,
            formula_input,
            doc_input,
            cell_editing: false,
            editing_coord: CellCoord::new(2, 4),
            grid_dragging: false,
            grid_layout: Rc::new(RefCell::new(GridLayoutSnapshot::default())),
            doc_editing_para: None,
            status_hint: "就绪".to_string(),
            wal,
            wal_entry_count,
            _subscriptions: vec![sub_formula, sub_doc],
        }
    }

    /// 返回当前激活文档引用。
    fn current_tab(&self) -> &DocumentTab {
        &self.tabs[self.active_tab.min(self.tabs.len() - 1)]
    }

    /// 返回当前激活文档可变引用。
    fn current_tab_mut(&mut self) -> &mut DocumentTab {
        let idx = self.active_tab.min(self.tabs.len() - 1);
        &mut self.tabs[idx]
    }

    /// 返回当前模式与对应色板。
    fn current_theme(&self) -> (OfficeMode, OfficeTheme) {
        let mode = self.current_tab().mode();
        (mode, OfficeTheme::for_mode(mode))
    }

    /// 记录一条本地 WAL 变更日志。
    fn record_wal(&mut self, op: &str, payload: serde_json::Value) {
        let doc_id = self.current_tab().title().to_string();
        if let Some(wal) = self.wal.as_mut()
            && wal.append(doc_id, op, payload).is_ok()
        {
            self.wal_entry_count += 1;
        }
    }

    /// 同步公式栏文本为当前活动单元格的原始输入或公式。
    fn sync_formula_bar_from_active_cell(&mut self, window: Option<&Window>, cx: &mut Context<Self>) {
        if let DocumentTab::Sheet(sheet) = self.current_tab() {
            let text = sheet.active_formula_bar_text();
            self.formula_input.update(cx, |input, cx| {
                input.set_text(text, window, cx);
            });
        }
    }

    /// 启动表格单元格原位编辑（可选择保留原内容或直接键入首个字符覆盖）。
    fn begin_cell_edit(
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
        cx.notify();
    }

    /// 提交单元格编辑，更新 IronCalc 引擎，写入 WAL，并按方向移动焦点单元格。
    fn commit_active_cell_input(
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

    /// 激活指定 Word 段落的所见即所得行内编辑。
    fn begin_doc_paragraph_edit(
        &mut self,
        para_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = match self.current_tab_mut() {
            DocumentTab::Doc(doc) => {
                doc.active_paragraph = para_idx;
                doc.state.paragraph_text(para_idx)
            }
            DocumentTab::Sheet(_) => return,
        };
        self.doc_editing_para = Some(para_idx);
        self.doc_input.update(cx, |input, cx| {
            input.set_text(text, Some(window), cx);
        });
        let handle = self.doc_input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// 提交当前 Word 段落编辑。
    fn commit_active_doc_paragraph(
        &mut self,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    /// 切换文档标签页并自动同步主题色、Ribbon 页签与公式栏状态。
    fn switch_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx >= self.tabs.len() {
            return;
        }
        self.cell_editing = false;
        self.doc_editing_para = None;
        self.file_menu_open = false;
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
    fn close_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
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
    fn create_new_sheet(&mut self, sample: bool, window: &mut Window, cx: &mut Context<Self>) {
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
    fn create_new_doc(&mut self, sample: bool, window: &mut Window, cx: &mut Context<Self>) {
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
    fn open_file_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
    fn save_action(&mut self, save_as: bool, cx: &mut Context<Self>) {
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
    fn undo_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
    fn redo_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    /// 复制选区内容到系统剪贴板（表格为 TSV 格式）。
    fn copy_action(&mut self, cx: &mut Context<Self>) {
        match self.current_tab() {
            DocumentTab::Sheet(s) => {
                let tsv = s.copy_selection_tsv();
                cx.write_to_clipboard(ClipboardItem::new_string(tsv));
                self.status_hint = "已复制选区 (TSV)".to_string();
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
    fn cut_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.copy_action(cx);
        if let DocumentTab::Sheet(s) = self.current_tab_mut() {
            let _ = s.clear_selection();
            self.sync_formula_bar_from_active_cell(Some(window), cx);
            self.status_hint = "已剪切选区".to_string();
            cx.notify();
        }
    }

    /// 从系统剪贴板粘贴（表格自动解析多行 TSV）。
    fn paste_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        match self.current_tab_mut() {
            DocumentTab::Sheet(s) => {
                if s.paste_tsv(&text).is_ok() {
                    self.sync_formula_bar_from_active_cell(Some(window), cx);
                    self.status_hint = "已从剪贴板粘贴".to_string();
                }
            }
            DocumentTab::Doc(d) => {
                let cur = d.state.paragraph_text(d.active_paragraph);
                let merged = format!("{cur}{text}");
                let _ = d.commit_paragraph_text(d.active_paragraph, merged);
                self.status_hint = "已粘贴文本至当前段落".to_string();
            }
        }
        cx.notify();
    }

    /// 表格键盘导航、快捷键与直接键入编辑处理。
    fn on_workspace_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        let ctrl = ks.modifiers.control;
        let shift = ks.modifiers.shift;

        if ctrl {
            match ks.key.as_str() {
                "s" => {
                    self.save_action(shift, cx);
                    return;
                }
                "o" => {
                    self.open_file_action(window, cx);
                    return;
                }
                "z" => {
                    if shift {
                        self.redo_action(window, cx);
                    } else {
                        self.undo_action(window, cx);
                    }
                    return;
                }
                "y" => {
                    self.redo_action(window, cx);
                    return;
                }
                "c" => {
                    self.copy_action(cx);
                    return;
                }
                "x" => {
                    self.cut_action(window, cx);
                    return;
                }
                "v" => {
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
                _ => {}
            }
        }

        if ks.key == "escape" {
            self.file_menu_open = false;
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
    fn move_sheet_selection(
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

    /// 表格画布鼠标按下事件（单击选格、双击编辑、点击行列头整行整列选中）。
    fn on_grid_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.file_menu_open = false;
        // 若正在原位编辑，先提交当前编辑内容
        if self.cell_editing {
            let text = self.formula_input.read(cx).text().to_string();
            self.commit_active_cell_input(text, 0, 0, window, cx);
        }

        let snap = self.grid_layout.borrow().clone();
        if let Some(coord) = snap.hit_test_cell(event.position) {
            if let DocumentTab::Sheet(sheet) = self.current_tab_mut() {
                if event.modifiers.shift {
                    sheet.selection.end = coord;
                } else {
                    sheet.active_cell = coord;
                    sheet.selection = CellRange::single(coord);
                    self.grid_dragging = true;
                }
            }
            self.sync_formula_bar_from_active_cell(Some(window), cx);
            if event.click_count >= 2 {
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

    /// 表格画布鼠标拖动框选。
    fn on_grid_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.grid_dragging || !event.dragging() {
            return;
        }
        let snap = self.grid_layout.borrow().clone();
        if let Some(coord) = snap.hit_test_cell(event.position)
            && let DocumentTab::Sheet(sheet) = self.current_tab_mut()
            && sheet.selection.end != coord
        {
            sheet.selection.end = coord;
            cx.notify();
        }
    }

    /// 结束鼠标框选。
    fn on_grid_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.grid_dragging = false;
    }

    /// 表格滚轮滚动与 `Ctrl+滚轮` 缩放。
    fn on_grid_scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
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

    // ==================== 区域 1：顶部融合标题栏（32px） ====================

    fn render_titlebar(
        &self,
        mode: OfficeMode,
        theme: OfficeTheme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let doc_title = self.current_tab().title().to_string();
        let dirty_mark = if self.current_tab().is_dirty() { " *" } else { "" };
        let is_max = window.is_maximized();
        let menu_open = self.file_menu_open;

        let mut ribbon_nav = div().flex().flex_row().items_end().h_full().gap(px(2.0)).pl_2();
        for &(tab, label) in RibbonTab::tabs_for_mode(mode) {
            let active = self.ribbon_tab == tab && !self.ribbon_collapsed;
            let btn = div()
                .id(("ribbon-nav", tab as usize))
                .h(px(26.0))
                .px(px(10.0))
                .rounded_t(px(4.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(12.0))
                .when(active, |d| {
                    d.bg(theme.ribbon_bg)
                        .text_color(theme.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!active, |d| {
                    d.text_color(rgba(0xFFFFFFE8))
                        .hover(|s| s.bg(rgba(0xFFFFFF22)))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if this.ribbon_tab == tab && !this.ribbon_collapsed {
                            // 保持当前展开
                        } else {
                            this.ribbon_tab = tab;
                            this.ribbon_collapsed = false;
                        }
                        this.file_menu_open = false;
                        cx.notify();
                    }),
                )
                .child(label);
            ribbon_nav = ribbon_nav.child(btn);
        }

        div()
            .h(px(32.0))
            .w_full()
            .bg(theme.accent)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            // 左侧：品牌下拉菜单 + Ribbon 一级导航
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .h_full()
                    .child(
                        div()
                            .id("brand-file-menu-btn")
                            .h_full()
                            .px(px(12.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .bg(if menu_open {
                                theme.accent_hover
                            } else {
                                theme.accent
                            })
                            .hover(|s| s.bg(theme.accent_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.file_menu_open = !this.file_menu_open;
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded(px(4.0))
                                    .bg(rgba(0xFFFFFF28))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(gpui::white())
                                    .child(if mode == OfficeMode::Sheet { "P" } else { "P" }),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(gpui::white())
                                    .child("文件 ▾"),
                            ),
                    )
                    .child(ribbon_nav),
            )
            // 居中：可拖拽窗口标题区（原生 Win11 DWM Drag）
            .child(
                div()
                    .id("window-drag-title")
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag)
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .overflow_hidden()
                    .px_3()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(gpui::white())
                            .child(format!("{doc_title}{dirty_mark}")),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgba(0xFFFFFFA8))
                            .child("— Plume Office"),
                    ),
            )
            // 右侧：Ribbon 折叠按钮 + 原生窗口控制按钮
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .h_full()
                    .child(
                        div()
                            .id("ribbon-collapse-btn")
                            .w(px(34.0))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(10.0))
                            .text_color(rgba(0xFFFFFFD8))
                            .hover(|s| s.bg(rgba(0xFFFFFF22)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.ribbon_collapsed = !this.ribbon_collapsed;
                                    cx.notify();
                                }),
                            )
                            .child(if self.ribbon_collapsed { "▼" } else { "▲" }),
                    )
                    .child(
                        div()
                            .id("win-min-btn")
                            .w(px(42.0))
                            .h_full()
                            .window_control_area(WindowControlArea::Min)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(gpui::white())
                            .hover(|s| s.bg(rgba(0xFFFFFF22)))
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.minimize_window();
                            })
                            .child("─"),
                    )
                    .child(
                        div()
                            .id("win-max-btn")
                            .w(px(42.0))
                            .h_full()
                            .window_control_area(WindowControlArea::Max)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(gpui::white())
                            .hover(|s| s.bg(rgba(0xFFFFFF22)))
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.zoom_window();
                            })
                            .child(if is_max { "❐" } else { "□" }),
                    )
                    .child(
                        div()
                            .id("win-close-btn")
                            .w(px(44.0))
                            .h_full()
                            .window_control_area(WindowControlArea::Close)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(12.5))
                            .text_color(gpui::white())
                            .hover(move |s| s.bg(theme.close_red))
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.remove_window();
                            })
                            .child("✕"),
                    ),
            )
    }

    /// 品牌“文件”下拉浮层菜单。
    fn render_file_menu_overlay(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> AnyElement {
        let menu_item = |id: &'static str,
                         title: &'static str,
                         shortcut: &'static str,
                         handler: Box<dyn Fn(&mut Self, &mut Window, &mut Context<Self>)>| {
            div()
                .id(id)
                .h(px(30.0))
                .px_3()
                .rounded(px(4.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .text_size(px(12.0))
                .text_color(theme.text_primary)
                .hover(move |s| s.bg(theme.hover_bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        handler(this, window, cx);
                    }),
                )
                .child(title)
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(shortcut),
                )
        };

        div()
            .absolute()
            .top(px(32.0))
            .left(px(4.0))
            .w(px(216.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(6.0))
            .shadow_lg()
            .p(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(menu_item(
                "menu-new-sheet",
                "新建空白表格 (.xlsx)",
                "",
                Box::new(|this, w, cx| this.create_new_sheet(false, w, cx)),
            ))
            .child(menu_item(
                "menu-new-doc",
                "新建空白文档 (.docx)",
                "",
                Box::new(|this, w, cx| this.create_new_doc(false, w, cx)),
            ))
            .child(div().h(px(1.0)).w_full().bg(theme.border_subtle).my(px(2.0)))
            .child(menu_item(
                "menu-open",
                "打开本地文件...",
                "Ctrl+O",
                Box::new(|this, w, cx| this.open_file_action(w, cx)),
            ))
            .child(menu_item(
                "menu-save",
                "保存",
                "Ctrl+S",
                Box::new(|this, _, cx| this.save_action(false, cx)),
            ))
            .child(menu_item(
                "menu-save-as",
                "另存为...",
                "Ctrl+Shift+S",
                Box::new(|this, _, cx| this.save_action(true, cx)),
            ))
            .into_any_element()
    }

    // ==================== 区域 2：紧凑功能区 Ribbon（~78px） ====================

    fn render_ribbon(
        &self,
        mode: OfficeMode,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.ribbon_collapsed {
            return div().into_any_element();
        }
        let body = match mode {
            OfficeMode::Sheet => self.render_sheet_ribbon(theme, cx),
            OfficeMode::Doc => self.render_doc_ribbon(theme, cx),
        };
        div()
            .h(px(78.0))
            .w_full()
            .bg(theme.ribbon_bg)
            .border_b_1()
            .border_color(theme.border_subtle)
            .px_2()
            .py(px(4.0))
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(4.0))
            .child(body)
            .into_any_element()
    }

    fn ribbon_group(title: &'static str, theme: OfficeTheme, content: AnyElement) -> AnyElement {
        div()
            .h_full()
            .px(px(6.0))
            .border_r_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .justify_between()
            .child(div().flex_1().flex().items_center().child(content))
            .child(
                div()
                    .w_full()
                    .text_center()
                    .text_size(px(10.0))
                    .text_color(theme.text_muted)
                    .child(title),
            )
            .into_any_element()
    }

    fn ribbon_small_btn(
        id: &'static str,
        label: &'static str,
        active: bool,
        theme: OfficeTheme,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .h(px(23.0))
            .px(px(7.0))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_size(px(11.5))
            .when(active, |d| {
                d.bg(theme.accent_tint)
                    .border_1()
                    .border_color(theme.accent)
                    .text_color(theme.accent)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |d| {
                d.text_color(theme.text_primary)
                    .hover(move |s| s.bg(theme.hover_bg))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, w, cx| on_click(this, w, cx)),
            )
            .child(label)
            .into_any_element()
    }

    fn ribbon_tall_btn(
        id: &'static str,
        icon: &'static str,
        label: &'static str,
        theme: OfficeTheme,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .h(px(50.0))
            .min_w(px(44.0))
            .px(px(8.0))
            .rounded(px(4.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(2.0))
            .cursor_pointer()
            .text_color(theme.text_primary)
            .hover(move |s| s.bg(theme.hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, w, cx| on_click(this, w, cx)),
            )
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.accent)
                    .child(icon),
            )
            .child(div().text_size(px(10.5)).child(label))
            .into_any_element()
    }

    /// 电子表格模式 Ribbon 工具栏。
    fn render_sheet_ribbon(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> AnyElement {
        let (style, frozen_rows, show_grid) = match self.current_tab() {
            DocumentTab::Sheet(s) => (
                s.active_cell_style(),
                s.state.frozen_rows(s.active_sheet),
                s.show_gridlines,
            ),
            DocumentTab::Doc(_) => return div().into_any_element(),
        };

        let row = match self.ribbon_tab {
            RibbonTab::FormulasOrRefs => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "一键函数",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "fx-autosum",
                            "Σ",
                            "自动求和",
                            theme,
                            |this, w, cx| {
                                if let DocumentTab::Sheet(s) = this.current_tab_mut()
                                    && let Ok(f) = s.apply_auto_sum()
                                {
                                    this.status_hint = format!("已插入公式 {f}");
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .gap(px(3.0))
                                        .child(Self::ribbon_small_btn(
                                            "fx-sum",
                                            "SUM",
                                            false,
                                            theme,
                                            |this, w, cx| this.begin_cell_edit(Some("=SUM(".into()), w, cx),
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-avg",
                                            "AVERAGE",
                                            false,
                                            theme,
                                            |this, w, cx| this.begin_cell_edit(Some("=AVERAGE(".into()), w, cx),
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-if",
                                            "IF",
                                            false,
                                            theme,
                                            |this, w, cx| this.begin_cell_edit(Some("=IF(".into()), w, cx),
                                            cx,
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .gap(px(3.0))
                                        .child(Self::ribbon_small_btn(
                                            "fx-countif",
                                            "COUNTIF",
                                            false,
                                            theme,
                                            |this, w, cx| this.begin_cell_edit(Some("=COUNTIF(".into()), w, cx),
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-vlookup",
                                            "VLOOKUP",
                                            false,
                                            theme,
                                            |this, w, cx| this.begin_cell_edit(Some("=VLOOKUP(".into()), w, cx),
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-today",
                                            "TODAY()",
                                            false,
                                            theme,
                                            |this, w, cx| this.commit_active_cell_input("=TODAY()".into(), 0, 0, w, cx),
                                            cx,
                                        )),
                                ),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "计算引擎",
                    theme,
                    Self::ribbon_tall_btn(
                        "fx-recalc",
                        "↻",
                        "立即重算",
                        theme,
                        |this, _, cx| {
                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                s.state.evaluate();
                                this.status_hint = "IronCalc 依赖图重算完成".to_string();
                            }
                            cx.notify();
                        },
                        cx,
                    ),
                )),
            RibbonTab::View => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "显示选项",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_small_btn(
                            "view-gridlines",
                            "网格线",
                            show_grid,
                            theme,
                            |this, _, cx| {
                                if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                    s.show_gridlines = !s.show_gridlines;
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_small_btn(
                            "view-freeze-top",
                            if frozen_rows > 0 { "取消冻结" } else { "冻结首行" },
                            frozen_rows > 0,
                            theme,
                            |this, _, cx| {
                                if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                    let next = if s.state.frozen_rows(s.active_sheet) > 0 { 0 } else { 1 };
                                    s.state.set_frozen_panes(s.active_sheet, next, 0);
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_small_btn(
                            "view-zoom-100",
                            "100% 缩放",
                            false,
                            theme,
                            |this, _, cx| {
                                this.current_tab_mut().set_zoom(1.0);
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                )),
            _ => {
                // 默认渲染高信息密度“开始”核心功能区
                let fmt = style.number_format.as_deref().unwrap_or("");
                div()
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .gap(px(2.0))
                    // 1. 剪贴板
                    .child(Self::ribbon_group(
                        "剪贴板",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(3.0))
                            .child(Self::ribbon_tall_btn(
                                "rb-paste",
                                "📋",
                                "粘贴",
                                theme,
                                |this, w, cx| this.paste_action(w, cx),
                                cx,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(Self::ribbon_small_btn(
                                        "rb-copy",
                                        "复制",
                                        false,
                                        theme,
                                        |this, _, cx| this.copy_action(cx),
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-cut",
                                        "剪切",
                                        false,
                                        theme,
                                        |this, w, cx| this.cut_action(w, cx),
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
                    // 2. 字体与填充
                    .child(Self::ribbon_group(
                        "字体",
                        theme,
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .h(px(22.0))
                                            .w(px(74.0))
                                            .px(px(6.0))
                                            .rounded(px(3.0))
                                            .bg(theme.surface_white)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .flex()
                                            .items_center()
                                            .text_size(px(11.0))
                                            .text_color(theme.text_primary)
                                            .child(if style.font_family == "SimSun" {
                                                "宋体"
                                            } else {
                                                &style.font_family
                                            }.to_string()),
                                    )
                                    .child(
                                        div()
                                            .h(px(22.0))
                                            .w(px(36.0))
                                            .px(px(5.0))
                                            .rounded(px(3.0))
                                            .bg(theme.surface_white)
                                            .border_1()
                                            .border_color(theme.border_subtle)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(11.0))
                                            .text_color(theme.text_primary)
                                            .child(format_font_size_label(
                                                style.font_size_tenth_pt,
                                                false,
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(3.0))
                                    .child(Self::ribbon_small_btn(
                                        "rb-bold",
                                        "B",
                                        style.bold,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.toggle_bold();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-italic",
                                        "I",
                                        style.italic,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.toggle_italic();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-underline",
                                        "U",
                                        style.underline,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.toggle_underline();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-fill-green",
                                        "绿底",
                                        style.fill_color == Some(ColorRgb::from_u32_rgb(0xE8F3EC)),
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let cur = s.active_cell_style().fill_color;
                                                let target = ColorRgb::from_u32_rgb(0xE8F3EC);
                                                let _ = s.set_fill_color(if cur == Some(target) {
                                                    None
                                                } else {
                                                    Some(target)
                                                });
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-fill-yellow",
                                        "黄底",
                                        style.fill_color == Some(ColorRgb::from_u32_rgb(0xFFF7D6)),
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let cur = s.active_cell_style().fill_color;
                                                let target = ColorRgb::from_u32_rgb(0xFFF7D6);
                                                let _ = s.set_fill_color(if cur == Some(target) {
                                                    None
                                                } else {
                                                    Some(target)
                                                });
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
                    // 3. 对齐方式
                    .child(Self::ribbon_group(
                        "对齐方式",
                        theme,
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(3.0))
                                    .child(Self::ribbon_small_btn(
                                        "rb-align-left",
                                        "左对齐",
                                        style.h_align == HorizontalAlign::Left,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.set_horizontal_align(HorizontalAlign::Left);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-align-center",
                                        "居中",
                                        style.h_align == HorizontalAlign::Center,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.set_horizontal_align(HorizontalAlign::Center);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-align-right",
                                        "右对齐",
                                        style.h_align == HorizontalAlign::Right,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.set_horizontal_align(HorizontalAlign::Right);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(3.0))
                                    .child(Self::ribbon_small_btn(
                                        "rb-wrap",
                                        "自动换行",
                                        style.wrap_text,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.toggle_wrap_text();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-freeze",
                                        if frozen_rows > 0 { "取消冻结" } else { "冻结首行" },
                                        frozen_rows > 0,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let next = if s.state.frozen_rows(s.active_sheet) > 0 {
                                                    0
                                                } else {
                                                    1
                                                };
                                                s.state.set_frozen_panes(s.active_sheet, next, 0);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
                    // 4. 数字格式
                    .child(Self::ribbon_group(
                        "数字",
                        theme,
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(3.0))
                                    .child(Self::ribbon_small_btn(
                                        "rb-fmt-general",
                                        "常规",
                                        fmt.is_empty(),
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.set_number_format(None);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-fmt-currency",
                                        "¥ 货币",
                                        fmt.contains('¥'),
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.set_number_format(Some(
                                                    "\"¥\"#,##0.00".to_string(),
                                                ));
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(3.0))
                                    .child(Self::ribbon_small_btn(
                                        "rb-fmt-percent",
                                        "% 百分比",
                                        fmt.contains('%'),
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.set_number_format(Some("0.0%".to_string()));
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-fmt-comma",
                                        ", 千分位",
                                        fmt == "#,##0.00",
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ =
                                                    s.set_number_format(Some("#,##0.00".to_string()));
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
                    // 5. 编辑与公式快捷
                    .child(Self::ribbon_group(
                        "编辑与公式",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(3.0))
                            .child(Self::ribbon_tall_btn(
                                "rb-autosum",
                                "Σ",
                                "一键求和",
                                theme,
                                |this, w, cx| {
                                    if let DocumentTab::Sheet(s) = this.current_tab_mut()
                                        && let Ok(f) = s.apply_auto_sum()
                                    {
                                        this.status_hint = format!("已自动求和 {f}");
                                    }
                                    this.sync_formula_bar_from_active_cell(Some(w), cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(Self::ribbon_small_btn(
                                        "rb-clear",
                                        "清除内容",
                                        false,
                                        theme,
                                        |this, w, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.clear_selection();
                                            }
                                            this.sync_formula_bar_from_active_cell(Some(w), cx);
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-grid-toggle",
                                        "网格线",
                                        show_grid,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                s.show_gridlines = !s.show_gridlines;
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
            }
        };

        row.into_any_element()
    }

    /// 文字处理模式 Ribbon 工具栏（含中文字号与 WPS 经典样式缩略卡）。
    fn render_doc_ribbon(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> AnyElement {
        let (active_para_view, show_ruler) = match self.current_tab() {
            DocumentTab::Doc(d) => {
                let list = d.paragraphs_view();
                (list.get(d.active_paragraph).cloned(), d.show_ruler)
            }
            DocumentTab::Sheet(_) => return div().into_any_element(),
        };

        let cur_style = active_para_view
            .as_ref()
            .map(|p| p.style)
            .unwrap_or(ParagraphStyleKind::Normal);
        let cur_align = active_para_view
            .as_ref()
            .map(|p| p.alignment)
            .unwrap_or(TextAlignKind::Left);
        let cur_size = active_para_view
            .as_ref()
            .map(|p| p.font_size_tenth_pt)
            .unwrap_or(105);
        let cur_bold = active_para_view.as_ref().is_some_and(|p| p.bold);
        let cur_italic = active_para_view.as_ref().is_some_and(|p| p.italic);
        let cur_underline = active_para_view.as_ref().is_some_and(|p| p.underline);

        let style_card = |id: &'static str,
                          kind: ParagraphStyleKind,
                          sample_sz: f32,
                          sample_bold: bool,
                          cx: &mut Context<Self>| {
            let selected = cur_style == kind;
            div()
                .id(id)
                .w(px(64.0))
                .h(px(48.0))
                .rounded(px(4.0))
                .bg(if selected {
                    theme.accent_tint
                } else {
                    theme.surface_white
                })
                .border_1()
                .border_color(if selected {
                    theme.accent
                } else {
                    theme.border_subtle
                })
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(2.0))
                .cursor_pointer()
                .hover(move |s| s.border_color(theme.accent))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if let DocumentTab::Doc(d) = this.current_tab_mut() {
                            d.set_active_style(kind);
                            this.status_hint = format!("已应用样式: {}", kind.display_name());
                        }
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .text_size(px(sample_sz))
                        .when(sample_bold, |d| d.font_weight(FontWeight::BOLD))
                        .text_color(if selected {
                            theme.accent
                        } else {
                            theme.text_primary
                        })
                        .child("AaBb"),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme.text_secondary)
                        .child(kind.display_name()),
                )
        };

        div()
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(2.0))
            // 剪贴板
            .child(Self::ribbon_group(
                "剪贴板",
                theme,
                div()
                    .flex()
                    .flex_row()
                    .gap(px(3.0))
                    .child(Self::ribbon_tall_btn(
                        "doc-paste",
                        "📋",
                        "粘贴",
                        theme,
                        |this, w, cx| this.paste_action(w, cx),
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(Self::ribbon_small_btn(
                                "doc-copy",
                                "复制",
                                false,
                                theme,
                                |this, _, cx| this.copy_action(cx),
                                cx,
                            ))
                            .child(Self::ribbon_small_btn(
                                "doc-add-para",
                                "+ 段落",
                                false,
                                theme,
                                |this, w, cx| {
                                    let next_idx = if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                        d.add_paragraph_after_active("");
                                        Some(d.active_paragraph)
                                    } else {
                                        None
                                    };
                                    if let Some(idx) = next_idx {
                                        this.begin_doc_paragraph_edit(idx, w, cx);
                                    }
                                },
                                cx,
                            )),
                    )
                    .into_any_element(),
            ))
            // 字体与中文字号
            .child(Self::ribbon_group(
                "字体与中文字号",
                theme,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(3.0))
                            .child(Self::ribbon_small_btn(
                                "doc-sz-wuhao",
                                "五号",
                                cur_size == 105,
                                theme,
                                |this, _, cx| {
                                    if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                        d.set_active_font_size(105);
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_small_btn(
                                "doc-sz-xiaosi",
                                "小四",
                                cur_size == 120,
                                theme,
                                |this, _, cx| {
                                    if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                        d.set_active_font_size(120);
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_small_btn(
                                "doc-sz-sihao",
                                "四号",
                                cur_size == 140,
                                theme,
                                |this, _, cx| {
                                    if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                        d.set_active_font_size(140);
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_small_btn(
                                "doc-sz-sanhao",
                                "三号",
                                cur_size == 160,
                                theme,
                                |this, _, cx| {
                                    if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                        d.set_active_font_size(160);
                                    }
                                    cx.notify();
                                },
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(3.0))
                            .child(Self::ribbon_small_btn(
                                "doc-bold",
                                "B",
                                cur_bold,
                                theme,
                                |this, _, cx| {
                                    if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                        d.toggle_bold();
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_small_btn(
                                "doc-italic",
                                "I",
                                cur_italic,
                                theme,
                                |this, _, cx| {
                                    if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                        d.toggle_italic();
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_small_btn(
                                "doc-underline",
                                "U",
                                cur_underline,
                                theme,
                                |this, _, cx| {
                                    if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                        d.toggle_underline();
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(
                                div()
                                    .px_2()
                                    .flex()
                                    .items_center()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .child(format!(
                                        "当前: {}",
                                        format_font_size_label(cur_size, true)
                                    )),
                            ),
                    )
                    .into_any_element(),
            ))
            // 段落对齐
            .child(Self::ribbon_group(
                "段落",
                theme,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(3.0))
                            .child(Self::ribbon_small_btn(
                                "doc-al-left",
                                "左对齐",
                                cur_align == TextAlignKind::Left,
                                theme,
                                |this, _, cx| {
                                    if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                        d.set_active_alignment(TextAlignKind::Left);
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_small_btn(
                                "doc-al-center",
                                "居中",
                                cur_align == TextAlignKind::Center,
                                theme,
                                |this, _, cx| {
                                    if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                        d.set_active_alignment(TextAlignKind::Center);
                                    }
                                    cx.notify();
                                },
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(3.0))
                            .child(Self::ribbon_small_btn(
                                "doc-al-right",
                                "右对齐",
                                cur_align == TextAlignKind::Right,
                                theme,
                                |this, _, cx| {
                                    if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                        d.set_active_alignment(TextAlignKind::Right);
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::ribbon_small_btn(
                                "doc-ruler-toggle",
                                "标尺",
                                show_ruler,
                                theme,
                                |this, _, cx| {
                                    if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                        d.show_ruler = !d.show_ruler;
                                    }
                                    cx.notify();
                                },
                                cx,
                            )),
                    )
                    .into_any_element(),
            ))
            // 样式缩略卡
            .child(Self::ribbon_group(
                "样式",
                theme,
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(style_card(
                        "doc-style-normal",
                        ParagraphStyleKind::Normal,
                        12.0,
                        false,
                        cx,
                    ))
                    .child(style_card(
                        "doc-style-h1",
                        ParagraphStyleKind::Heading1,
                        15.0,
                        true,
                        cx,
                    ))
                    .child(style_card(
                        "doc-style-h2",
                        ParagraphStyleKind::Heading2,
                        13.5,
                        true,
                        cx,
                    ))
                    .into_any_element(),
            ))
            .into_any_element()
    }

    // ==================== 区域 3：快捷工具栏 + 下置文档标签栏（28px） ====================

    fn render_quick_and_doc_tabs(
        &self,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let can_undo = self.current_tab().can_undo();
        let can_redo = self.current_tab().can_redo();

        let mut tabs_row = div()
            .flex_1()
            .h_full()
            .flex()
            .flex_row()
            .items_end()
            .gap(px(3.0))
            .overflow_hidden()
            .pl_2();

        for (idx, tab) in self.tabs.iter().enumerate() {
            let active = idx == self.active_tab;
            let tab_mode = tab.mode();
            let badge_color = match tab_mode {
                OfficeMode::Sheet => rgb(0x1D6F42),
                OfficeMode::Doc => rgb(0x2B579A),
            };
            let badge_char = match tab_mode {
                OfficeMode::Sheet => "X",
                OfficeMode::Doc => "W",
            };
            let label = if tab.is_dirty() {
                format!("{} *", tab.title())
            } else {
                tab.title().to_string()
            };

            let tab_el = div()
                .id(("doc-tab", idx))
                .h(px(24.0))
                .max_w(px(210.0))
                .px(px(8.0))
                .rounded_t(px(4.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .when(active, |d| {
                    d.bg(theme.surface_white)
                        .border_t_2()
                        .border_l_1()
                        .border_r_1()
                        .border_color(badge_color)
                        .text_color(theme.text_primary)
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!active, |d| {
                    d.bg(rgb(0xE6EBF1))
                        .text_color(theme.text_secondary)
                        .hover(|s| s.bg(rgb(0xECEFF4)))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, w, cx| this.switch_tab(idx, w, cx)),
                )
                .child(
                    div()
                        .w(px(14.0))
                        .h(px(14.0))
                        .rounded(px(3.0))
                        .bg(badge_color)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(gpui::white())
                        .child(badge_char),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .overflow_hidden()
                        .child(label),
                )
                .child(
                    div()
                        .id(("doc-tab-close", idx))
                        .w(px(16.0))
                        .h(px(16.0))
                        .rounded(px(3.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.0))
                        .text_color(theme.text_muted)
                        .hover(|s| s.bg(rgb(0xD8DEE8)).text_color(rgb(0x1F2329)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.close_tab(idx, w, cx);
                            }),
                        )
                        .child("×"),
                );
            tabs_row = tabs_row.child(tab_el);
        }

        // `+` 快捷新建表格 / 新建文字按钮
        tabs_row = tabs_row
            .child(
                div()
                    .id("new-sheet-tab-btn")
                    .h(px(22.0))
                    .px(px(7.0))
                    .mb(px(2.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .text_color(rgb(0x1D6F42))
                    .hover(|s| s.bg(rgb(0xDFECE4)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| this.create_new_sheet(false, w, cx)),
                    )
                    .child("+ 表格"),
            )
            .child(
                div()
                    .id("new-doc-tab-btn")
                    .h(px(22.0))
                    .px(px(7.0))
                    .mb(px(2.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .text_color(rgb(0x2B579A))
                    .hover(|s| s.bg(rgb(0xDEE8F7)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| this.create_new_doc(false, w, cx)),
                    )
                    .child("+ 文档"),
            );

        div()
            .h(px(28.0))
            .w_full()
            .bg(theme.app_bg)
            .border_b_1()
            .border_color(theme.border_subtle)
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            // 左侧固定快捷工具栏：保存 / 撤销 / 重做
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .pr_2()
                    .border_r_1()
                    .border_color(theme.border_subtle)
                    .child(
                        div()
                            .id("qat-save")
                            .h(px(22.0))
                            .px(px(6.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(theme.text_primary)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.save_action(false, cx)),
                            )
                            .child("保存"),
                    )
                    .child(
                        div()
                            .id("qat-undo")
                            .h(px(22.0))
                            .px(px(6.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .text_size(px(11.5))
                            .when(can_undo, |d| {
                                d.cursor_pointer()
                                    .text_color(theme.text_primary)
                                    .hover(move |s| s.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| this.undo_action(w, cx)),
                                    )
                            })
                            .when(!can_undo, |d| d.text_color(theme.text_muted))
                            .child("↶ 撤销"),
                    )
                    .child(
                        div()
                            .id("qat-redo")
                            .h(px(22.0))
                            .px(px(6.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .text_size(px(11.5))
                            .when(can_redo, |d| {
                                d.cursor_pointer()
                                    .text_color(theme.text_primary)
                                    .hover(move |s| s.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| this.redo_action(w, cx)),
                                    )
                            })
                            .when(!can_redo, |d| d.text_color(theme.text_muted))
                            .child("↷ 重做"),
                    ),
            )
            .child(tabs_row)
    }

    // ==================== 区域 4：上下文栏（公式栏 / 水平标尺） ====================

    fn render_context_bar(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> AnyElement {
        match self.current_tab() {
            DocumentTab::Sheet(sheet) => {
                let name_box = if sheet.selection.is_single() {
                    sheet.active_cell.to_a1()
                } else {
                    sheet.selection.to_a1()
                };
                let live_preview = self.formula_input.read(cx).text().to_string();

                div()
                    .h(px(28.0))
                    .w_full()
                    .bg(theme.surface_white)
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .px_2()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    // 名称框
                    .child(
                        div()
                            .w(px(76.0))
                            .h(px(22.0))
                            .px_2()
                            .rounded(px(3.0))
                            .bg(theme.header_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .child(name_box),
                    )
                    // 取消 / 确认 / fx 函数按钮
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .border_r_1()
                            .border_color(theme.border_subtle)
                            .pr_2()
                            .child(
                                div()
                                    .id("fb-cancel")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded(px(3.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .text_color(rgb(0xC62828))
                                    .hover(move |s| s.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            this.cell_editing = false;
                                            this.sync_formula_bar_from_active_cell(Some(w), cx);
                                            w.focus(&this.workspace_focus, cx);
                                            cx.notify();
                                        }),
                                    )
                                    .child("✕"),
                            )
                            .child(
                                div()
                                    .id("fb-commit")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded(px(3.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(theme.accent)
                                    .hover(move |s| s.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            let val =
                                                this.formula_input.read(cx).text().to_string();
                                            this.commit_active_cell_input(val, 0, 0, w, cx);
                                        }),
                                    )
                                    .child("✓"),
                            )
                            .child(
                                div()
                                    .id("fb-fx")
                                    .w(px(26.0))
                                    .h(px(22.0))
                                    .rounded(px(3.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .italic()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.accent)
                                    .hover(move |s| s.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            this.begin_cell_edit(Some("=SUM(".into()), w, cx);
                                        }),
                                    )
                                    .child("fx"),
                            ),
                    )
                    // 公式输入区（原位编辑时同步回显实时文本，非原位编辑时直接承载可编辑输入框）
                    .child(
                        div()
                            .flex_1()
                            .h(px(22.0))
                            .px_1()
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .text_size(px(12.5))
                            .text_color(theme.text_primary)
                            .child(if self.cell_editing {
                                div().size_full().flex().items_center().child(live_preview).into_any_element()
                            } else {
                                self.formula_input.clone().into_any_element()
                            }),
                    )
                    .into_any_element()
            }
            DocumentTab::Doc(doc) => {
                if doc.show_ruler {
                    render_horizontal_ruler(theme, doc.zoom)
                } else {
                    div().into_any_element()
                }
            }
        }
    }

    // ==================== 区域 5：核心 GPU 画布 ====================

    fn render_main_canvas(
        &self,
        theme: OfficeTheme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.current_tab() {
            DocumentTab::Sheet(sheet) => {
                let vp = window.viewport_size();
                let payload = SheetPaintPayload::capture(
                    sheet,
                    theme,
                    f32::from(vp.width),
                    f32::from(vp.height),
                );
                let grid_canvas = build_sheet_canvas(payload, self.grid_layout.clone());

                let mut container = div()
                    .id("sheet-gpu-canvas-host")
                    .relative()
                    .flex_1()
                    .size_full()
                    .overflow_hidden()
                    .cursor(CursorStyle::Crosshair)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_grid_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_grid_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_grid_mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_grid_mouse_up))
                    .on_scroll(cx.listener(Self::on_grid_scroll))
                    .child(grid_canvas);

                // 单元格原位浮层编辑器（精确覆盖活动单元格，支持中文 IME 组合框跟随）
                if self.cell_editing
                    && let Some((ax, ay, aw, ah)) = self.grid_layout.borrow().active_cell_rect
                {
                    container = container.child(
                        div()
                            .absolute()
                            .left(px(ax))
                            .top(px(ay))
                            .w(px(aw.max(120.0)))
                            .h(px(ah.max(24.0)))
                            .bg(theme.surface_white)
                            .border_2()
                            .border_color(theme.accent)
                            .px(px(4.0))
                            .flex()
                            .items_center()
                            .shadow_sm()
                            .child(self.formula_input.clone()),
                    );
                }

                container.into_any_element()
            }
            DocumentTab::Doc(doc) => {
                let ws_entity = cx.entity().downgrade();
                render_doc_canvas(
                    doc,
                    theme,
                    self.doc_editing_para,
                    &self.doc_input,
                    move |para_idx, window, cx| {
                        let _ = ws_entity.update(cx, |this, cx| {
                            this.begin_doc_paragraph_edit(para_idx, window, cx);
                        });
                    },
                )
            }
        }
    }

    // ==================== 区域 6：右侧可折叠任务窗格 + 32px 垂直图标轨 ====================

    fn render_right_dock(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rail = div()
            .w(px(32.0))
            .h_full()
            .bg(theme.header_bg)
            .border_l_1()
            .border_color(theme.border_subtle)
            .py_2()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.0));

        for &(kind, glyph, name) in TaskPaneKind::all() {
            let active = self.task_pane == Some(kind);
            rail = rail.child(
                div()
                    .id(("rail-btn", kind as usize))
                    .w(px(26.0))
                    .h(px(36.0))
                    .rounded(px(4.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(active, |d| {
                        d.bg(theme.accent_tint)
                            .border_l_2()
                            .border_color(theme.accent)
                            .text_color(theme.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!active, |d| {
                        d.text_color(theme.text_secondary)
                            .hover(move |s| s.bg(theme.hover_bg))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.task_pane = if this.task_pane == Some(kind) {
                                None
                            } else {
                                Some(kind)
                            };
                            cx.notify();
                        }),
                    )
                    .child(div().text_size(px(11.5)).child(glyph))
                    .child(div().text_size(px(8.5)).child(name)),
            );
        }

        let mut dock = div().h_full().flex().flex_row();
        if let Some(kind) = self.task_pane {
            dock = dock.child(self.render_task_pane_content(kind, theme, cx));
        }
        dock.child(rail)
    }

    fn render_task_pane_content(
        &self,
        kind: TaskPaneKind,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let heading = match kind {
            TaskPaneKind::NewDoc => "新建与模板",
            TaskPaneKind::Styles => "快捷样式库",
            TaskPaneKind::Selection => "选区与文档大纲",
            TaskPaneKind::Properties => "文档属性与引擎",
            TaskPaneKind::Backup => "本地 WAL 自动备份",
        };

        let body: AnyElement = match kind {
            TaskPaneKind::NewDoc => div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(self.pane_action_card(
                    "pane-new-sheet",
                    "新建空白电子表格 (.xlsx)",
                    "基于 IronCalc 稀疏引擎",
                    theme,
                    |this, w, cx| this.create_new_sheet(false, w, cx),
                    cx,
                ))
                .child(self.pane_action_card(
                    "pane-new-sample-sheet",
                    "新建销售汇总示例表",
                    "包含 SUM / AVERAGE / IF 公式",
                    theme,
                    |this, w, cx| this.create_new_sheet(true, w, cx),
                    cx,
                ))
                .child(self.pane_action_card(
                    "pane-new-doc",
                    "新建空白文字文档 (.docx)",
                    "基于 rdocx 无损透传引擎",
                    theme,
                    |this, w, cx| this.create_new_doc(false, w, cx),
                    cx,
                ))
                .child(self.pane_action_card(
                    "pane-open-local",
                    "打开本地 Office 文件...",
                    "支持 .xlsx / .xls / .ods / .docx",
                    theme,
                    |this, w, cx| this.open_file_action(w, cx),
                    cx,
                ))
                .into_any_element(),

            TaskPaneKind::Styles => match self.current_tab() {
                DocumentTab::Sheet(_) => div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(self.pane_action_card(
                        "pane-st-header",
                        "表头强调（绿底加粗居中）",
                        "适用于财务/汇总表首行",
                        theme,
                        |this, _, cx| {
                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                let _ = s.modify_selection_style("应用表头样式", |st| {
                                    st.bold = true;
                                    st.fill_color = Some(ColorRgb::from_u32_rgb(0xE8F3EC));
                                    st.h_align = HorizontalAlign::Center;
                                });
                            }
                            cx.notify();
                        },
                        cx,
                    ))
                    .child(self.pane_action_card(
                        "pane-st-warn",
                        "警示标注（淡红底红字）",
                        "突出异常数据或超标项",
                        theme,
                        |this, _, cx| {
                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                let _ = s.modify_selection_style("应用警示样式", |st| {
                                    st.bold = true;
                                    st.fill_color = Some(ColorRgb::from_u32_rgb(0xFDECEA));
                                    st.text_color = Some(ColorRgb::from_u32_rgb(0xC62828));
                                });
                            }
                            cx.notify();
                        },
                        cx,
                    ))
                    .child(self.pane_action_card(
                        "pane-st-reset",
                        "还原默认宋体 11pt",
                        "清除填充色与自定义格式",
                        theme,
                        |this, _, cx| {
                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                let _ = s.modify_selection_style("还原默认样式", |st| {
                                    *st = plume_core::CellStyle::default();
                                });
                            }
                            cx.notify();
                        },
                        cx,
                    ))
                    .into_any_element(),
                DocumentTab::Doc(_) => {
                    let mut col = div().flex().flex_col().gap(px(6.0));
                    for &(label, sz) in CHINESE_FONT_SIZES.iter().take(10) {
                        col = col.child(self.pane_action_card(
                            ("pane-doc-sz", sz as usize),
                            format!("字号：{label} ({:.1} pt)", sz as f32 / 10.0),
                            "应用至当前活动段落",
                            theme,
                            move |this, _, cx| {
                                if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                    d.set_active_font_size(sz);
                                }
                                cx.notify();
                            },
                            cx,
                        ));
                    }
                    col.into_any_element()
                }
            },

            TaskPaneKind::Selection => match self.current_tab() {
                DocumentTab::Sheet(s) => {
                    let stats = s.selection_stats();
                    let raw = s.active_formula_bar_text();
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .text_size(px(12.0))
                        .text_color(theme.text_primary)
                        .child(format!("活动单元格：{}", s.active_cell.to_a1()))
                        .child(format!("选中区域：{}", s.selection.to_a1()))
                        .child(format!(
                            "内容/公式：{}",
                            if raw.is_empty() { "（空）" } else { &raw }
                        ))
                        .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
                        .child(format!("非空计数：{}", stats.count))
                        .child(format!("数值计数：{}", stats.numeric_count))
                        .child(format!("求和：{:.2}", stats.sum))
                        .child(format!(
                            "平均值：{}",
                            stats
                                .average
                                .map(|a| format!("{a:.2}"))
                                .unwrap_or_else(|| "-".to_string())
                        ))
                        .into_any_element()
                }
                DocumentTab::Doc(d) => {
                    let mut col = div().flex().flex_col().gap(px(4.0));
                    for p in d.paragraphs_view() {
                        let p_idx = p.index;
                        let preview: String = p.text.chars().take(18).collect();
                        col = col.child(
                            div()
                                .id(("outline-p", p_idx))
                                .px_2()
                                .py_1()
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .text_color(theme.text_primary)
                                .hover(move |s| s.bg(theme.hover_bg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, w, cx| {
                                        this.begin_doc_paragraph_edit(p_idx, w, cx);
                                    }),
                                )
                                .child(format!(
                                    "[{}] {}",
                                    p.style.display_name(),
                                    if preview.is_empty() { "空段" } else { &preview }
                                )),
                        );
                    }
                    col.into_any_element()
                }
            },

            TaskPaneKind::Properties => {
                let path_str = self
                    .current_tab()
                    .file_path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "尚未保存到磁盘".to_string());
                let engine_str = match self.current_tab() {
                    DocumentTab::Sheet(s) => format!(
                        "IronCalc 0.10 稀疏公式引擎 · {} 个工作表",
                        s.sheets_meta().len()
                    ),
                    DocumentTab::Doc(d) => {
                        format!("rdocx 0.19 无损文档引擎 · {} 个段落", d.stats().paragraph_count)
                    }
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_primary)
                    .child(format!("文件名：{}", self.current_tab().title()))
                    .child(format!("路径：{path_str}"))
                    .child(format!("引擎：{engine_str}"))
                    .child("渲染后端：GPUI 0.3 Direct3D 11 + DirectWrite")
                    .child("内存分配器：mimalloc 全局分配器")
                    .into_any_element()
            }

            TaskPaneKind::Backup => {
                let wal_path = self
                    .wal
                    .as_ref()
                    .map(|w| w.path().display().to_string())
                    .unwrap_or_else(|| "未初始化".to_string());
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_primary)
                    .child("WAL 自动备份状态：已开启")
                    .child(format!("未归档日志条数：{}", self.wal_entry_count))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(format!("日志位置：{wal_path}")),
                    )
                    .child(self.pane_action_card(
                        "pane-save-checkpoint",
                        "立即保存并清理 WAL 检查点",
                        "将当前改动持久化到目标文档",
                        theme,
                        |this, _, cx| this.save_action(false, cx),
                        cx,
                    ))
                    .into_any_element()
            }
        };

        div()
            .w(px(260.0))
            .h_full()
            .bg(theme.surface_white)
            .border_l_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(34.0))
                    .px_3()
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(heading),
                    )
                    .child(
                        div()
                            .id("close-task-pane")
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.task_pane = None;
                                    cx.notify();
                                }),
                            )
                            .child("✕"),
                    ),
            )
            .child(div().flex_1().p_3().overflow_hidden().child(body))
    }

    fn pane_action_card(
        &self,
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        theme: OfficeTheme,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let title: SharedString = title.into();
        let subtitle: SharedString = subtitle.into();
        div()
            .id(id)
            .w_full()
            .p_2()
            .rounded(px(5.0))
            .bg(theme.ribbon_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .cursor_pointer()
            .hover(move |s| s.bg(theme.accent_tint).border_color(theme.accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, w, cx| on_click(this, w, cx)),
            )
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_primary)
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme.text_muted)
                    .child(subtitle),
            )
    }

    // ==================== 区域 7：工作表切换栏 + 状态栏（24px） ====================

    fn render_sheet_tab_bar(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> AnyElement {
        let DocumentTab::Sheet(sheet) = self.current_tab() else {
            return div().into_any_element();
        };
        let active_idx = sheet.active_sheet;
        let metas = sheet.sheets_meta();

        let mut tabs = div().flex().flex_row().items_end().h_full().gap(px(2.0));
        for meta in metas {
            let idx = meta.index;
            let active = idx == active_idx;
            tabs = tabs.child(
                div()
                    .id(("sheet-tab", idx))
                    .h(px(22.0))
                    .px(px(12.0))
                    .rounded_t(px(3.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .when(active, |d| {
                        d.bg(theme.surface_white)
                            .border_b_2()
                            .border_color(theme.accent)
                            .text_color(theme.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!active, |d| {
                        d.text_color(theme.text_secondary)
                            .hover(move |s| s.bg(theme.hover_bg))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                s.select_sheet(idx);
                            }
                            this.cell_editing = false;
                            this.sync_formula_bar_from_active_cell(Some(w), cx);
                            cx.notify();
                        }),
                    )
                    .child(meta.name),
            );
        }

        // 水平滚动快捷控制与指示轨
        let scroll_pct = (sheet.scroll_x / 2000.0).clamp(0.0, 0.8);

        div()
            .h(px(26.0))
            .w_full()
            .bg(theme.header_bg)
            .border_t_1()
            .border_color(theme.border_subtle)
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .h_full()
                    .gap(px(4.0))
                    .child(
                        div()
                            .id("sheet-scroll-left")
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(10.0))
                            .text_color(theme.text_secondary)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                        s.scroll_x = (s.scroll_x - 180.0).max(0.0);
                                    }
                                    cx.notify();
                                }),
                            )
                            .child("◀"),
                    )
                    .child(
                        div()
                            .id("sheet-scroll-right")
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(10.0))
                            .text_color(theme.text_secondary)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                        s.scroll_x += 180.0;
                                    }
                                    cx.notify();
                                }),
                            )
                            .child("▶"),
                    )
                    .child(tabs)
                    .child(
                        div()
                            .id("sheet-add-btn")
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(13.0))
                            .text_color(theme.text_secondary)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                        s.add_sheet();
                                    }
                                    this.sync_formula_bar_from_active_cell(Some(w), cx);
                                    cx.notify();
                                }),
                            )
                            .child("+"),
                    ),
            )
            .child(
                div()
                    .w(px(220.0))
                    .h(px(8.0))
                    .rounded(px(4.0))
                    .bg(rgb(0xE1E6EE))
                    .relative()
                    .child(
                        div()
                            .absolute()
                            .left(px(scroll_pct * 220.0))
                            .top_0()
                            .w(px(48.0))
                            .h_full()
                            .rounded(px(4.0))
                            .bg(rgb(0xB3BDC9)),
                    ),
            )
            .into_any_element()
    }

    fn render_status_bar(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> impl IntoElement {
        let zoom_pct = (self.current_tab().zoom() * 100.0).round() as i32;

        let left_info = match self.current_tab() {
            DocumentTab::Sheet(sheet) => {
                let stats = sheet.selection_stats();
                let mut text = self.status_hint.clone();
                if stats.numeric_count > 0 {
                    text.push_str(&format!(
                        "   |   平均值: {:.2}   计数: {}   求和: {:.2}",
                        stats.average.unwrap_or(0.0),
                        stats.count,
                        stats.sum
                    ));
                } else if stats.count > 1 {
                    text.push_str(&format!("   |   计数: {}", stats.count));
                }
                text
            }
            DocumentTab::Doc(doc) => {
                let st = doc.stats();
                format!(
                    "第 1/{} 页   第 1 节   第 {} 段   共 {} 字   |   {}",
                    st.page_count,
                    doc.active_paragraph + 1,
                    st.word_count,
                    self.status_hint
                )
            }
        };

        div()
            .h(px(24.0))
            .w_full()
            .bg(theme.app_bg)
            .border_t_1()
            .border_color(theme.border_subtle)
            .px_3()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .text_size(px(11.0))
            .text_color(theme.text_secondary)
            .child(left_info)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child(match self.current_tab() {
                                DocumentTab::Sheet(_) => "普通视图",
                                DocumentTab::Doc(_) => "页面视图",
                            }),
                    )
                    .child(
                        div()
                            .id("zoom-out-btn")
                            .w(px(18.0))
                            .h(px(18.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    let z = this.current_tab().zoom();
                                    this.current_tab_mut().set_zoom(z - 0.1);
                                    cx.notify();
                                }),
                            )
                            .child("−"),
                    )
                    .child(
                        div()
                            .id("zoom-reset-btn")
                            .w(px(40.0))
                            .text_center()
                            .cursor_pointer()
                            .rounded(px(3.0))
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.current_tab_mut().set_zoom(1.0);
                                    cx.notify();
                                }),
                            )
                            .child(format!("{zoom_pct}%")),
                    )
                    .child(
                        div()
                            .id("zoom-in-btn")
                            .w(px(18.0))
                            .h(px(18.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    let z = this.current_tab().zoom();
                                    this.current_tab_mut().set_zoom(z + 0.1);
                                    cx.notify();
                                }),
                            )
                            .child("+"),
                    ),
            )
    }
}

impl Render for PlumeWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (mode, theme) = self.current_theme();

        let mut root = div()
            .id("plume-root")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.app_bg)
            .font_family("Microsoft YaHei")
            .text_color(theme.text_primary)
            .track_focus(&self.workspace_focus)
            .on_key_down(cx.listener(Self::on_workspace_key_down))
            // 1. 顶部融合标题栏（32px）
            .child(self.render_titlebar(mode, theme, window, cx))
            // 2. 紧凑功能区 Ribbon（~78px，可折叠）
            .child(self.render_ribbon(mode, theme, cx))
            // 3. 快捷工具栏 + 下置文档标签栏（28px）
            .child(self.render_quick_and_doc_tabs(theme, cx))
            // 4. 上下文栏（表格公式栏 / 文字水平标尺）
            .child(self.render_context_bar(theme, cx))
            // 5 & 6. 核心画布 + 右侧可折叠任务窗格/垂直图标轨
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .child(self.render_main_canvas(theme, window, cx))
                    .child(self.render_right_dock(theme, cx)),
            )
            // 7a. 表格工作表切换栏
            .child(self.render_sheet_tab_bar(theme, cx))
            // 7b. 底部状态栏（24px）
            .child(self.render_status_bar(theme, cx));

        if self.file_menu_open {
            root = root.child(self.render_file_menu_overlay(theme, cx));
        }

        root
    }
}
