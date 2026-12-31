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
    CHINESE_FONT_SIZES, CellStyle, ColorRgb, HorizontalAlign, WalJournal, WalRecord,
    format_font_size_label,
};
use plume_doc::{
    BodyBlockView, PageMargins, ParagraphStyleKind, TextAlignKind, WordDocument,
};
use plume_io::{DocumentFormat, col_to_name, parse_cell_ref};
use plume_sheet::{
    CellCoord, CellRange, DEFAULT_COL_WIDTH_PX, DEFAULT_ROW_HEIGHT_PX, SheetDocument, SortKey,
    extract_formula_references, suggest_formula_functions,
};

use crate::clipboard::{read_sheet_clipboard, write_sheet_clipboard};
use crate::doc_canvas::{
    DocCanvasAction, DocCanvasOptions, render_doc_canvas, render_horizontal_ruler,
};
use crate::icons::{LucideIcon, lucide_icon};
use crate::native_dialog::{
    current_process_memory_mb, default_wal_journal_path, open_office_file_dialog,
    save_office_file_dialog,
};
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
    /// 返回垂直图标轨按钮定义 `(类型, Lucide 图标, 中文名称)`。
    pub fn all() -> &'static [(TaskPaneKind, LucideIcon, &'static str)] {
        &[
            (TaskPaneKind::NewDoc, LucideIcon::FilePlus, "新建"),
            (TaskPaneKind::Styles, LucideIcon::Palette, "样式"),
            (TaskPaneKind::Selection, LucideIcon::ListTree, "选区"),
            (TaskPaneKind::Properties, LucideIcon::Info, "属性"),
            (TaskPaneKind::Backup, LucideIcon::HardDrive, "备份"),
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
    /// 智能填充柄是否正在拖拽。
    fill_dragging: bool,
    /// 智能填充柄拖拽过程中的虚线预览目标区域。
    fill_preview: Option<CellRange>,
    /// 格式刷采集的单元格样式（`Some` 表示格式刷处于激活态）。
    format_painter: Option<CellStyle>,
    /// 是否锁定连续格式刷（双击格式刷进入，Esc 或再次点击退出）。
    format_painter_locked: bool,
    /// 当前展开的自动筛选列下拉面板对应的列索引。
    filter_popup_col: Option<u32>,
    /// 工作表底部标签重命名输入框实体。
    sheet_rename_input: Entity<PlumeTextInput>,
    /// 当前处于内联重命名态的工作表索引。
    renaming_sheet_idx: Option<usize>,
    /// 最近一帧表格画布可见行列布局快照（用于精确命中测试）。
    grid_layout: Rc<RefCell<GridLayoutSnapshot>>,
    /// 当前正在编辑的 Word 段落索引。
    doc_editing_para: Option<usize>,
    /// 当前正在编辑的 Word 嵌入式表格单元格 `(表格序号, 行, 列)`。
    doc_editing_table_cell: Option<(usize, usize, usize)>,
    /// Word 查找与替换浮动工具栏是否展开。
    doc_find_open: bool,
    /// Word 查找关键字输入框实体。
    doc_find_input: Entity<PlumeTextInput>,
    /// Word 替换文本输入框实体。
    doc_replace_input: Entity<PlumeTextInput>,
    /// Word 查找是否区分大小写。
    doc_find_case_sensitive: bool,
    /// 当前定位到的查找命中序号。
    doc_find_active_match: usize,
    /// 状态栏即时提示消息（如保存成功、已撤销、公式插入等）。
    status_hint: String,
    /// 本地 WAL 预写日志器。
    wal: Option<WalJournal>,
    /// 最近记录的 WAL 条数。
    wal_entry_count: usize,
    /// 启动时检测到的上次未归档 WAL 崩溃恢复队列。
    pending_wal_recovery: Vec<WalRecord>,
    /// 本次窗口冷启动耗时（毫秒）。
    startup_ms: u128,
    /// GPUI 事件订阅句柄集合。
    _subscriptions: Vec<Subscription>,
}

impl Focusable for PlumeWorkspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.workspace_focus.clone()
    }
}

impl PlumeWorkspace {
    /// 初始化主工作台（默认加载内置示例表格与示例文字文档）。
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_startup(Vec::new(), 0, window, cx)
    }

    /// 带命令行关联文件与冷启动耗时统计的工作台初始化入口。
    pub fn new_with_startup(
        initial_files: Vec<PathBuf>,
        startup_ms: u128,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let workspace_focus = cx.focus_handle();
        let formula_input = cx.new(|cx| PlumeTextInput::new("输入数值、文本或 =公式...", cx));
        let doc_input = cx.new(|cx| {
            let mut input = PlumeTextInput::new("在此输入段落内容，Enter 确认，Esc 取消...", cx);
            input.font_size_px = 14.0;
            input
        });
        let sheet_rename_input = cx.new(|cx| {
            let mut input = PlumeTextInput::new("工作表名称", cx);
            input.font_size_px = 11.5;
            input
        });
        let doc_find_input = cx.new(|cx| {
            let mut input = PlumeTextInput::new("查找内容...", cx);
            input.font_size_px = 12.0;
            input
        });
        let doc_replace_input = cx.new(|cx| {
            let mut input = PlumeTextInput::new("替换为...", cx);
            input.font_size_px = 12.0;
            input
        });

        let mut tabs: Vec<DocumentTab> = Vec::new();
        let mut initial_status = "就绪".to_string();
        for path in initial_files {
            match DocumentFormat::from_path(&path) {
                Some(fmt) if fmt.is_spreadsheet() => {
                    if let Ok(doc) = SheetDocument::open(&path) {
                        initial_status = format!("已打开 {}", path.display());
                        tabs.push(DocumentTab::Sheet(doc));
                    }
                }
                Some(fmt) if fmt.is_word() => {
                    if let Ok(doc) = WordDocument::open(&path) {
                        initial_status = format!("已打开 {}", path.display());
                        tabs.push(DocumentTab::Doc(doc));
                    }
                }
                _ => {}
            }
        }
        if tabs.is_empty() {
            let sheet_doc = SheetDocument::new_welcome_sample().unwrap_or_else(|_| {
                SheetDocument::new_blank("工作簿1.xlsx").expect("创建空白工作簿")
            });
            let word_doc = WordDocument::new_welcome_sample();
            tabs.push(DocumentTab::Sheet(sheet_doc));
            tabs.push(DocumentTab::Doc(word_doc));
        }

        let initial_formula = match &tabs[0] {
            DocumentTab::Sheet(s) => s.active_formula_bar_text(),
            DocumentTab::Doc(_) => String::new(),
        };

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

        // 订阅 Word 段落与表格单元格原位编辑器事件
        let sub_doc = cx.subscribe_in(
            &doc_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed(_) => {
                    cx.notify();
                }
                TextInputEvent::Submitted(val) => {
                    this.commit_active_doc_editor(val.clone(), window, cx);
                }
                TextInputEvent::TabSubmitted { value, .. } => {
                    this.commit_active_doc_editor(value.clone(), window, cx);
                }
                TextInputEvent::Cancelled => {
                    this.doc_editing_para = None;
                    this.doc_editing_table_cell = None;
                    window.focus(&this.workspace_focus, cx);
                    cx.notify();
                }
            },
        );

        // 订阅工作表标签重命名输入框事件
        let sub_sheet_rename = cx.subscribe_in(
            &sheet_rename_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed(_) => {
                    cx.notify();
                }
                TextInputEvent::Submitted(name) => {
                    this.commit_sheet_rename(name.clone(), window, cx);
                }
                TextInputEvent::TabSubmitted { value, .. } => {
                    this.commit_sheet_rename(value.clone(), window, cx);
                }
                TextInputEvent::Cancelled => {
                    this.renaming_sheet_idx = None;
                    window.focus(&this.workspace_focus, cx);
                    cx.notify();
                }
            },
        );

        // 订阅 Word 查找框与替换框事件
        let sub_doc_find = cx.subscribe_in(
            &doc_find_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed(_) => {
                    this.doc_find_active_match = 0;
                    this.sync_doc_find_focus_paragraph(cx);
                    cx.notify();
                }
                TextInputEvent::Submitted(_) => {
                    this.doc_find_step(1, cx);
                }
                TextInputEvent::TabSubmitted { .. } => {
                    let h = this.doc_replace_input.focus_handle(cx);
                    window.focus(&h, cx);
                }
                TextInputEvent::Cancelled => {
                    this.doc_find_open = false;
                    window.focus(&this.workspace_focus, cx);
                    cx.notify();
                }
            },
        );
        let sub_doc_replace = cx.subscribe_in(
            &doc_replace_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed(_) => {
                    cx.notify();
                }
                TextInputEvent::Submitted(_) => {
                    this.doc_replace_current(cx);
                }
                TextInputEvent::TabSubmitted { .. } => {
                    let h = this.doc_find_input.focus_handle(cx);
                    window.focus(&h, cx);
                }
                TextInputEvent::Cancelled => {
                    this.doc_find_open = false;
                    window.focus(&this.workspace_focus, cx);
                    cx.notify();
                }
            },
        );

        let wal_path = default_wal_journal_path();
        let wal = WalJournal::open(&wal_path).ok();
        let pending_wal_recovery = wal
            .as_ref()
            .and_then(|w| w.read_all().ok())
            .unwrap_or_default();
        let wal_entry_count = pending_wal_recovery.len();

        window.focus(&workspace_focus, cx);

        Self {
            workspace_focus,
            tabs,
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
            fill_dragging: false,
            fill_preview: None,
            format_painter: None,
            format_painter_locked: false,
            filter_popup_col: None,
            sheet_rename_input,
            renaming_sheet_idx: None,
            grid_layout: Rc::new(RefCell::new(GridLayoutSnapshot::default())),
            doc_editing_para: None,
            doc_editing_table_cell: None,
            doc_find_open: false,
            doc_find_input,
            doc_replace_input,
            doc_find_case_sensitive: false,
            doc_find_active_match: 0,
            status_hint: initial_status,
            wal,
            wal_entry_count,
            pending_wal_recovery,
            startup_ms,
            _subscriptions: vec![
                sub_formula,
                sub_doc,
                sub_sheet_rename,
                sub_doc_find,
                sub_doc_replace,
            ],
        }
    }

    /// 重放本地 WAL 未归档日志记录以恢复异常退出前的未保存变更。
    fn replay_wal_recovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let records = if !self.pending_wal_recovery.is_empty() {
            std::mem::take(&mut self.pending_wal_recovery)
        } else {
            self.wal
                .as_ref()
                .and_then(|w| w.read_all().ok())
                .unwrap_or_default()
        };
        if records.is_empty() {
            self.status_hint = "当前没有可恢复的 WAL 日志记录".to_string();
            cx.notify();
            return;
        }

        let mut replayed = 0usize;
        for rec in &records {
            match rec.op.as_str() {
                "set_cell" => {
                    if let (Some(cell_ref), Some(val)) = (
                        rec.payload.get("cell").and_then(|v| v.as_str()),
                        rec.payload.get("value").and_then(|v| v.as_str()),
                    ) && let Some((r, c)) = parse_cell_ref(cell_ref)
                    {
                        let target_idx = self
                            .tabs
                            .iter()
                            .position(|t| matches!(t, DocumentTab::Sheet(s) if s.title == rec.doc_id))
                            .or_else(|| {
                                self.tabs
                                    .iter()
                                    .position(|t| matches!(t, DocumentTab::Sheet(_)))
                            });
                        if let Some(idx) = target_idx
                            && let Some(DocumentTab::Sheet(sheet)) = self.tabs.get_mut(idx)
                            && sheet.commit_cell_edit(CellCoord::new(r, c), val).is_ok()
                        {
                            replayed += 1;
                        }
                    }
                }
                "doc_replace_all" => {
                    if let (Some(needle), Some(rep)) = (
                        rec.payload.get("needle").and_then(|v| v.as_str()),
                        rec.payload.get("replacement").and_then(|v| v.as_str()),
                    ) {
                        let target_doc = self.tabs.iter_mut().find_map(|t| match t {
                            DocumentTab::Doc(d) => Some(d),
                            _ => None,
                        });
                        if let Some(doc) = target_doc
                            && doc.replace_all_undoable(needle, rep, false).is_ok()
                        {
                            replayed += 1;
                        }
                    }
                }
                _ => {}
            }
        }

        self.sync_formula_bar_from_active_cell(Some(window), cx);
        self.status_hint = format!(
            "已完成 WAL 自动恢复（共扫描 {} 条日志，重放 {} 项变更）",
            records.len(),
            replayed
        );
        cx.notify();
    }

    /// 忽略并清空当前本地 WAL 检查点日志。
    fn clear_wal_journal(&mut self, cx: &mut Context<Self>) {
        self.pending_wal_recovery.clear();
        if let Some(wal) = self.wal.as_mut() {
            let _ = wal.checkpoint_clear();
        }
        self.wal_entry_count = 0;
        self.status_hint = "已清空本地 WAL 备份检查点".to_string();
        cx.notify();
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
                doc.active_table = None;
                doc.state.paragraph_text(para_idx)
            }
            DocumentTab::Sheet(_) => return,
        };
        self.doc_editing_table_cell = None;
        self.doc_editing_para = Some(para_idx);
        self.doc_input.update(cx, |input, cx| {
            input.set_text(text, Some(window), cx);
        });
        let handle = self.doc_input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// 激活指定嵌入式 Word 表格单元格的行内编辑。
    fn begin_doc_table_cell_edit(
        &mut self,
        table_idx: usize,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = match self.current_tab_mut() {
            DocumentTab::Doc(doc) => {
                doc.active_table = Some(table_idx);
                doc.state.table_cell_text(table_idx, row, col)
            }
            DocumentTab::Sheet(_) => return,
        };
        self.doc_editing_para = None;
        self.doc_editing_table_cell = Some((table_idx, row, col));
        self.doc_input.update(cx, |input, cx| {
            input.set_text(text, Some(window), cx);
        });
        let handle = self.doc_input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// 提交当前 Word 段落或嵌入式表格单元格编辑。
    fn commit_active_doc_editor(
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
    fn handle_doc_canvas_action(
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
    fn switch_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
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

    /// 复制选区内容到系统剪贴板（表格同时写入原生 `CF_HTML` 富表格与 `TSV` 文本）。
    fn copy_action(&mut self, cx: &mut Context<Self>) {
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
    fn cut_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.copy_action(cx);
        if let DocumentTab::Sheet(s) = self.current_tab_mut() {
            let _ = s.clear_selection();
            self.sync_formula_bar_from_active_cell(Some(window), cx);
            self.status_hint = "已剪切选区".to_string();
            cx.notify();
        }
    }

    /// 从系统剪贴板粘贴（表格优先解析原生 `CF_HTML` 表格与 `TSV`，兼容 Excel / WPS 互通）。
    fn paste_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
    fn begin_sheet_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        cx.notify();
    }

    /// 提交当前工作表重命名。
    fn commit_sheet_rename(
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
    fn apply_formula_suggestion(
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
        self.status_hint = format!("已补全函数 {func_name}()");
        cx.notify();
    }

    /// 打开或聚焦 Word 查找与替换浮动工具栏。
    fn open_doc_find_bar(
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
        cx.notify();
    }

    /// 根据当前查找关键字将活动段落定位到当前命中的段落（并按需展开懒分页）。
    fn sync_doc_find_focus_paragraph(&mut self, cx: &mut Context<Self>) {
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
    fn doc_find_step(&mut self, delta: isize, cx: &mut Context<Self>) {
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
    fn doc_replace_current(&mut self, cx: &mut Context<Self>) {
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
    fn doc_replace_all(&mut self, cx: &mut Context<Self>) {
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

    /// 计算智能填充柄从源选区向右下拖拽时的单轴扩展预览矩形。
    fn compute_fill_preview(src: CellRange, hovered: CellCoord) -> CellRange {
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
                "f" => {
                    if matches!(self.current_tab(), DocumentTab::Doc(_)) {
                        self.open_doc_find_bar(false, window, cx);
                        return;
                    }
                }
                "h" => {
                    if matches!(self.current_tab(), DocumentTab::Doc(_)) {
                        self.open_doc_find_bar(true, window, cx);
                        return;
                    }
                }
                "enter" => {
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

        if ks.key == "escape" {
            self.file_menu_open = false;
            self.filter_popup_col = None;
            self.format_painter = None;
            self.format_painter_locked = false;
            self.fill_dragging = false;
            self.fill_preview = None;
            self.renaming_sheet_idx = None;
            self.doc_find_open = false;
            self.doc_editing_para = None;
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

    /// 表格画布鼠标按下事件（筛选下拉按钮、填充柄拖拽、单击选格/格式刷、双击编辑、行列头选中）。
    fn on_grid_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.file_menu_open = false;
        self.renaming_sheet_idx = None;

        let snap = self.grid_layout.borrow().clone();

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

    /// 表格画布鼠标拖动（区分智能填充柄预览与常规框选）。
    fn on_grid_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !event.dragging() {
            return;
        }
        let snap = self.grid_layout.borrow().clone();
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

    /// 结束鼠标框选、提交智能填充柄扩展或落地格式刷样式。
    fn on_grid_mouse_up(
        &mut self,
        _: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded(px(5.0))
                                    .bg(rgba(0xFFFFFF28))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(lucide_icon(LucideIcon::Feather, 13.0, gpui::white())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(3.0))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(gpui::white())
                                    .child("文件")
                                    .child(lucide_icon(
                                        LucideIcon::ChevronDown,
                                        12.0,
                                        rgba(0xFFFFFFD8),
                                    )),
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
                            .hover(|s| s.bg(rgba(0xFFFFFF22)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.ribbon_collapsed = !this.ribbon_collapsed;
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(
                                if self.ribbon_collapsed {
                                    LucideIcon::ChevronDown
                                } else {
                                    LucideIcon::ChevronUp
                                },
                                14.0,
                                rgba(0xFFFFFFE0),
                            )),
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
                            .hover(|s| s.bg(rgba(0xFFFFFF22)))
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.minimize_window();
                            })
                            .child(lucide_icon(LucideIcon::Minus, 14.0, gpui::white())),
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
                            .hover(|s| s.bg(rgba(0xFFFFFF22)))
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.zoom_window();
                            })
                            .child(lucide_icon(
                                if is_max {
                                    LucideIcon::Copy
                                } else {
                                    LucideIcon::Square
                                },
                                12.0,
                                gpui::white(),
                            )),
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
                            .hover(move |s| s.bg(theme.close_red))
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.remove_window();
                            })
                            .child(lucide_icon(LucideIcon::X, 14.0, gpui::white())),
                    ),
            )
    }

    /// 品牌“文件”下拉浮层菜单（配备 Lucide Icons 矢量图标）。
    fn render_file_menu_overlay(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> AnyElement {
        let menu_item = |id: &'static str,
                         icon: LucideIcon,
                         icon_color: gpui::Rgba,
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
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(lucide_icon(icon, 14.0, icon_color))
                        .child(title),
                )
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
            .w(px(236.0))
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
                LucideIcon::FileSpreadsheet,
                rgb(0x1D6F42),
                "新建空白表格 (.xlsx)",
                "",
                Box::new(|this, w, cx| this.create_new_sheet(false, w, cx)),
            ))
            .child(menu_item(
                "menu-new-doc",
                LucideIcon::FileText,
                rgb(0x2B579A),
                "新建空白文档 (.docx)",
                "",
                Box::new(|this, w, cx| this.create_new_doc(false, w, cx)),
            ))
            .child(div().h(px(1.0)).w_full().bg(theme.border_subtle).my(px(2.0)))
            .child(menu_item(
                "menu-open",
                LucideIcon::FolderOpen,
                theme.text_secondary,
                "打开本地文件...",
                "Ctrl+O",
                Box::new(|this, w, cx| this.open_file_action(w, cx)),
            ))
            .child(menu_item(
                "menu-save",
                LucideIcon::Save,
                theme.text_secondary,
                "保存",
                "Ctrl+S",
                Box::new(|this, _, cx| this.save_action(false, cx)),
            ))
            .child(menu_item(
                "menu-save-as",
                LucideIcon::SaveAll,
                theme.text_secondary,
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

    fn ribbon_icon_btn(
        id: &'static str,
        icon: LucideIcon,
        label: &'static str,
        active: bool,
        theme: OfficeTheme,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fg = if active {
            theme.accent
        } else {
            theme.text_primary
        };
        let mut btn = div()
            .id(id)
            .h(px(23.0))
            .px(px(6.0))
            .rounded(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(3.5))
            .cursor_pointer()
            .text_size(px(11.0))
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
            .child(lucide_icon(icon, 12.5, fg));

        if !label.is_empty() {
            btn = btn.child(label);
        }
        btn.into_any_element()
    }

    fn ribbon_tall_btn(
        id: &'static str,
        icon: LucideIcon,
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
            .gap(px(4.0))
            .cursor_pointer()
            .text_color(theme.text_primary)
            .hover(move |s| s.bg(theme.hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, w, cx| on_click(this, w, cx)),
            )
            .child(lucide_icon(icon, 18.0, theme.accent))
            .child(div().text_size(px(10.5)).child(label))
            .into_any_element()
    }

    /// 电子表格模式 Ribbon 工具栏。
    fn render_sheet_ribbon(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> AnyElement {
        let (style, frozen_rows, frozen_cols, show_grid, is_merged, has_filter) =
            match self.current_tab() {
                DocumentTab::Sheet(s) => (
                    s.active_cell_style(),
                    s.state.frozen_rows(s.active_sheet),
                    s.state.frozen_cols(s.active_sheet),
                    s.show_gridlines,
                    s.is_active_merged(),
                    s.auto_filter().is_some(),
                ),
                DocumentTab::Doc(_) => return div().into_any_element(),
            };
        let painter_active = self.format_painter.is_some();
        let painter_locked = self.format_painter_locked;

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
                            LucideIcon::Sigma,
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
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=SUM(".into()), w, cx)
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-sumifs",
                                            "SUMIFS",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=SUMIFS(".into()), w, cx)
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-avg",
                                            "AVERAGE",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=AVERAGE(".into()), w, cx)
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-if",
                                            "IF",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=IF(".into()), w, cx)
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
                                            "fx-countif",
                                            "COUNTIF",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=COUNTIF(".into()), w, cx)
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-vlookup",
                                            "VLOOKUP",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=VLOOKUP(".into()), w, cx)
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-xlookup",
                                            "XLOOKUP",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.begin_cell_edit(Some("=XLOOKUP(".into()), w, cx)
                                            },
                                            cx,
                                        ))
                                        .child(Self::ribbon_small_btn(
                                            "fx-today",
                                            "TODAY()",
                                            false,
                                            theme,
                                            |this, w, cx| {
                                                this.commit_active_cell_input(
                                                    "=TODAY()".into(),
                                                    0,
                                                    0,
                                                    w,
                                                    cx,
                                                )
                                            },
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
                        LucideIcon::RefreshCw,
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
            RibbonTab::Data => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "排序",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "data-sort-asc",
                            LucideIcon::ArrowDownAZ,
                            "升序排序",
                            theme,
                            |this, w, cx| {
                                if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                    match s.sort_active_column(true) {
                                        Ok(n) => {
                                            this.status_hint =
                                                format!("已按当前列升序排序（变更 {n} 格）");
                                        }
                                        Err(e) => {
                                            this.status_hint = format!("排序失败: {e}");
                                        }
                                    }
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "data-sort-desc",
                            LucideIcon::ArrowDownZA,
                            "降序排序",
                            theme,
                            |this, w, cx| {
                                if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                    match s.sort_active_column(false) {
                                        Ok(n) => {
                                            this.status_hint =
                                                format!("已按当前列降序排序（变更 {n} 格）");
                                        }
                                        Err(e) => {
                                            this.status_hint = format!("排序失败: {e}");
                                        }
                                    }
                                }
                                this.sync_formula_bar_from_active_cell(Some(w), cx);
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "筛选",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "data-filter-toggle",
                            LucideIcon::Filter,
                            if has_filter { "关闭筛选" } else { "自动筛选" },
                            theme,
                            |this, _, cx| {
                                if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                    let on = s.toggle_auto_filter();
                                    this.filter_popup_col = None;
                                    this.status_hint = if on {
                                        "已开启自动筛选（点击表头 ▾ 选择过滤值）".to_string()
                                    } else {
                                        "已关闭自动筛选".to_string()
                                    };
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(Self::ribbon_small_btn(
                                    "data-filter-col",
                                    "筛选当前列",
                                    self.filter_popup_col.is_some(),
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            if s.auto_filter().is_none() {
                                                s.toggle_auto_filter();
                                            }
                                            this.filter_popup_col = Some(s.active_cell.col);
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_icon_btn(
                                    "data-filter-clear",
                                    LucideIcon::FilterX,
                                    "清除筛选",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            s.state.clear_all_filters(s.active_sheet);
                                            this.filter_popup_col = None;
                                            this.status_hint = "已清除全部列筛选条件".to_string();
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "数据可视化",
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
                                    "data-cf-bar",
                                    "数据条",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            s.add_cf_data_bar(ColorRgb::from_u32_rgb(0x1D6F42));
                                            this.status_hint = "已添加绿色数据条条件格式".to_string();
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "data-cf-scale",
                                    "三色阶",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            s.add_cf_color_scale();
                                            this.status_hint = "已添加三色阶热力图条件格式".to_string();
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
                                    "data-cf-avg",
                                    "高于均值",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            s.add_cf_highlight_above_average();
                                            this.status_hint = "已高亮选区高于平均值的数值".to_string();
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "data-cf-clear",
                                    "清除规则",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            s.clear_cf_in_selection();
                                            this.status_hint = "已清除选区条件格式规则".to_string();
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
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
                        .child(Self::ribbon_icon_btn(
                            "view-gridlines",
                            LucideIcon::Grid3x3,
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
                ))
                .child(Self::ribbon_group(
                    "4 象限冻结窗格",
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
                                    "view-freeze-row",
                                    "冻结首行",
                                    frozen_rows == 1 && frozen_cols == 0,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            s.state.set_frozen_panes(s.active_sheet, 1, 0);
                                            this.status_hint = "已冻结首行".to_string();
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "view-freeze-col",
                                    "冻结首列",
                                    frozen_rows == 0 && frozen_cols == 1,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            s.state.set_frozen_panes(s.active_sheet, 0, 1);
                                            this.status_hint = "已冻结首列".to_string();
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
                                    "view-freeze-cur",
                                    "冻结至当前格",
                                    frozen_rows > 0 && frozen_cols > 0,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            let r = s.active_cell.row;
                                            let c = s.active_cell.col;
                                            s.state.set_frozen_panes(s.active_sheet, r, c);
                                            this.status_hint =
                                                format!("已冻结前 {r} 行、前 {c} 列（4 象限裁剪）");
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "view-freeze-none",
                                    "取消冻结",
                                    frozen_rows == 0 && frozen_cols == 0,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            s.state.set_frozen_panes(s.active_sheet, 0, 0);
                                            this.status_hint = "已取消冻结窗格".to_string();
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                )),
            _ => {
                // 默认渲染高信息密度“开始”核心功能区
                let fmt = style.number_format.as_deref().unwrap_or("");
                let format_painter_btn = div()
                    .id("rb-format-painter")
                    .h(px(23.0))
                    .px(px(7.0))
                    .rounded(px(4.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .when(painter_active, |d| {
                        d.bg(theme.accent_tint)
                            .border_1()
                            .border_color(theme.accent)
                            .text_color(theme.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!painter_active, |d| {
                        d.text_color(theme.text_primary)
                            .hover(move |s| s.bg(theme.hover_bg))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            if this.format_painter.is_some() && event.click_count == 1 {
                                this.format_painter = None;
                                this.format_painter_locked = false;
                                this.status_hint = "已退出格式刷".to_string();
                            } else if let DocumentTab::Sheet(s) = this.current_tab() {
                                this.format_painter = Some(s.active_cell_style());
                                this.format_painter_locked = event.click_count >= 2;
                                this.status_hint = if this.format_painter_locked {
                                    "格式刷已锁定（连续刷取，Esc 退出）".to_string()
                                } else {
                                    "格式刷已激活（点选或拖选目标单元格应用样式）".to_string()
                                };
                            }
                            cx.notify();
                        }),
                    )
                    .child(lucide_icon(
                        LucideIcon::Paintbrush,
                        12.5,
                        if painter_active {
                            theme.accent
                        } else {
                            theme.text_primary
                        },
                    ))
                    .child(if painter_locked { "格式刷(锁)" } else { "格式刷" });

                div()
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .gap(px(2.0))
                    // 1. 剪贴板与格式刷
                    .child(Self::ribbon_group(
                        "剪贴板",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(3.0))
                            .child(Self::ribbon_tall_btn(
                                "rb-paste",
                                LucideIcon::ClipboardPaste,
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
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .gap(px(2.0))
                                            .child(Self::ribbon_icon_btn(
                                                "rb-copy",
                                                LucideIcon::Copy,
                                                "复制",
                                                false,
                                                theme,
                                                |this, _, cx| this.copy_action(cx),
                                                cx,
                                            ))
                                            .child(Self::ribbon_icon_btn(
                                                "rb-cut",
                                                LucideIcon::Scissors,
                                                "剪切",
                                                false,
                                                theme,
                                                |this, w, cx| this.cut_action(w, cx),
                                                cx,
                                            )),
                                    )
                                    .child(format_painter_btn),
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
                                            .child(
                                                if style.font_family == "SimSun" {
                                                    "宋体"
                                                } else {
                                                    &style.font_family
                                                }
                                                .to_string(),
                                            ),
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
                                    .child(Self::ribbon_icon_btn(
                                        "rb-bold",
                                        LucideIcon::Bold,
                                        "",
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
                                    .child(Self::ribbon_icon_btn(
                                        "rb-italic",
                                        LucideIcon::Italic,
                                        "",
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
                                    .child(Self::ribbon_icon_btn(
                                        "rb-underline",
                                        LucideIcon::Underline,
                                        "",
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
                                    .child(Self::ribbon_icon_btn(
                                        "rb-fill-green",
                                        LucideIcon::PaintBucket,
                                        "绿",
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
                    // 3. 对齐与合并居中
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
                                    .child(Self::ribbon_icon_btn(
                                        "rb-align-left",
                                        LucideIcon::AlignLeft,
                                        "",
                                        style.h_align == HorizontalAlign::Left,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ =
                                                    s.set_horizontal_align(HorizontalAlign::Left);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "rb-align-center",
                                        LucideIcon::AlignCenter,
                                        "",
                                        style.h_align == HorizontalAlign::Center,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ =
                                                    s.set_horizontal_align(HorizontalAlign::Center);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "rb-align-right",
                                        LucideIcon::AlignRight,
                                        "",
                                        style.h_align == HorizontalAlign::Right,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ =
                                                    s.set_horizontal_align(HorizontalAlign::Right);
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
                                    .child(Self::ribbon_icon_btn(
                                        "rb-merge-center",
                                        LucideIcon::TableCellsMerge,
                                        "合并",
                                        is_merged,
                                        theme,
                                        |this, w, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                match s.toggle_merge_center() {
                                                    Ok(true) => {
                                                        this.status_hint =
                                                            "已合并居中选中区域".to_string();
                                                    }
                                                    Ok(false) => {
                                                        this.status_hint =
                                                            "已取消合并单元格".to_string();
                                                    }
                                                    Err(e) => {
                                                        this.status_hint = format!("合并失败: {e}");
                                                    }
                                                }
                                            }
                                            this.sync_formula_bar_from_active_cell(Some(w), cx);
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "rb-wrap",
                                        LucideIcon::WrapText,
                                        "换行",
                                        style.wrap_text,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.toggle_wrap_text();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
                    // 4. 数字格式（含日期与增减小数位）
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
                                    .gap(px(2.0))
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
                                        "¥",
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
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-fmt-percent",
                                        "%",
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
                                        ",",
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
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(2.0))
                                    .child(Self::ribbon_small_btn(
                                        "rb-fmt-date",
                                        "日期",
                                        fmt.contains("yyyy"),
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.set_number_format(Some(
                                                    "yyyy-mm-dd".to_string(),
                                                ));
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-dec-inc",
                                        ".0+",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.adjust_decimals(true);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-dec-dec",
                                        ".0-",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                let _ = s.adjust_decimals(false);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
                    // 5. 条件格式
                    .child(Self::ribbon_group(
                        "条件格式",
                        theme,
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(2.0))
                                    .child(Self::ribbon_icon_btn(
                                        "rb-cf-bar",
                                        LucideIcon::BarChart2,
                                        "数据条",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                s.add_cf_data_bar(ColorRgb::from_u32_rgb(0x1D6F42));
                                                this.status_hint = "已添加数据条条件格式".to_string();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-cf-scale",
                                        "色阶",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                s.add_cf_color_scale();
                                                this.status_hint = "已添加三色阶条件格式".to_string();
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
                                    .gap(px(2.0))
                                    .child(Self::ribbon_small_btn(
                                        "rb-cf-avg",
                                        "高于均值",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                s.add_cf_highlight_above_average();
                                                this.status_hint = "已高亮高于均值单元格".to_string();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "rb-cf-clear",
                                        "清除",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                                s.clear_cf_in_selection();
                                                this.status_hint = "已清除条件格式".to_string();
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    )),
                            )
                            .into_any_element(),
                    ))
                    // 6. 求和、排序、筛选与冻结
                    .child(Self::ribbon_group(
                        "分析与编辑",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(3.0))
                            .child(Self::ribbon_tall_btn(
                                "rb-autosum",
                                LucideIcon::Sigma,
                                "求和",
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
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .gap(px(2.0))
                                            .child(Self::ribbon_icon_btn(
                                                "rb-sort-asc",
                                                LucideIcon::ArrowDownAZ,
                                                "升序",
                                                false,
                                                theme,
                                                |this, w, cx| {
                                                    if let DocumentTab::Sheet(s) =
                                                        this.current_tab_mut()
                                                        && let Ok(n) = s.sort_active_column(true)
                                                    {
                                                        this.status_hint =
                                                            format!("已升序排序（变更 {n} 格）");
                                                    }
                                                    this.sync_formula_bar_from_active_cell(
                                                        Some(w),
                                                        cx,
                                                    );
                                                    cx.notify();
                                                },
                                                cx,
                                            ))
                                            .child(Self::ribbon_icon_btn(
                                                "rb-sort-desc",
                                                LucideIcon::ArrowDownZA,
                                                "降序",
                                                false,
                                                theme,
                                                |this, w, cx| {
                                                    if let DocumentTab::Sheet(s) =
                                                        this.current_tab_mut()
                                                        && let Ok(n) = s.sort_active_column(false)
                                                    {
                                                        this.status_hint =
                                                            format!("已降序排序（变更 {n} 格）");
                                                    }
                                                    this.sync_formula_bar_from_active_cell(
                                                        Some(w),
                                                        cx,
                                                    );
                                                    cx.notify();
                                                },
                                                cx,
                                            ))
                                            .child(Self::ribbon_icon_btn(
                                                "rb-filter",
                                                LucideIcon::Filter,
                                                "筛选",
                                                has_filter,
                                                theme,
                                                |this, _, cx| {
                                                    if let DocumentTab::Sheet(s) =
                                                        this.current_tab_mut()
                                                    {
                                                        let on = s.toggle_auto_filter();
                                                        this.filter_popup_col = None;
                                                        this.status_hint = if on {
                                                            "已开启自动筛选（点击表头 ▾ 过滤）"
                                                                .to_string()
                                                        } else {
                                                            "已关闭自动筛选".to_string()
                                                        };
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
                                            .gap(px(2.0))
                                            .child(Self::ribbon_icon_btn(
                                                "rb-freeze",
                                                LucideIcon::Snowflake,
                                                if frozen_rows > 0 || frozen_cols > 0 {
                                                    "取消冻结"
                                                } else {
                                                    "冻结"
                                                },
                                                frozen_rows > 0 || frozen_cols > 0,
                                                theme,
                                                |this, _, cx| {
                                                    if let DocumentTab::Sheet(s) =
                                                        this.current_tab_mut()
                                                    {
                                                        if s.state.frozen_rows(s.active_sheet) > 0
                                                            || s.state.frozen_cols(s.active_sheet) > 0
                                                        {
                                                            s.state.set_frozen_panes(
                                                                s.active_sheet,
                                                                0,
                                                                0,
                                                            );
                                                            this.status_hint =
                                                                "已取消冻结窗格".to_string();
                                                        } else {
                                                            let r = s.active_cell.row.max(1);
                                                            let c = s.active_cell.col;
                                                            s.state.set_frozen_panes(
                                                                s.active_sheet,
                                                                r,
                                                                c,
                                                            );
                                                            this.status_hint = format!(
                                                                "已冻结前 {r} 行、前 {c} 列"
                                                            );
                                                        }
                                                    }
                                                    cx.notify();
                                                },
                                                cx,
                                            ))
                                            .child(Self::ribbon_icon_btn(
                                                "rb-clear",
                                                LucideIcon::Eraser,
                                                "清除",
                                                false,
                                                theme,
                                                |this, w, cx| {
                                                    if let DocumentTab::Sheet(s) =
                                                        this.current_tab_mut()
                                                    {
                                                        let _ = s.clear_selection();
                                                    }
                                                    this.sync_formula_bar_from_active_cell(
                                                        Some(w),
                                                        cx,
                                                    );
                                                    cx.notify();
                                                },
                                                cx,
                                            )),
                                    ),
                            )
                            .into_any_element(),
                    ))
            }
        };

        row.into_any_element()
    }

    /// 文字处理模式 Ribbon 工具栏（覆盖开始 / 插入 / 页面布局 / 视图多页签、中文字号、缩进行距、表格插入与查找替换）。
    fn render_doc_ribbon(&self, theme: OfficeTheme, cx: &mut Context<Self>) -> AnyElement {
        let (active_para_view, show_ruler, margins, active_table) = match self.current_tab() {
            DocumentTab::Doc(d) => (
                d.state.paragraph_view(d.active_paragraph),
                d.show_ruler,
                d.page_margins,
                d.active_table,
            ),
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
        let cur_font = active_para_view
            .as_ref()
            .map(|p| p.font_family.as_str())
            .unwrap_or("SimSun");
        let cur_size = active_para_view
            .as_ref()
            .map(|p| p.font_size_tenth_pt)
            .unwrap_or(105);
        let cur_bold = active_para_view.as_ref().is_some_and(|p| p.bold);
        let cur_italic = active_para_view.as_ref().is_some_and(|p| p.italic);
        let cur_underline = active_para_view.as_ref().is_some_and(|p| p.underline);
        let cur_color = active_para_view.as_ref().and_then(|p| p.text_color);
        let cur_line_sp = active_para_view
            .as_ref()
            .map(|p| p.line_spacing_multiple)
            .unwrap_or(1.5);
        let has_first_indent = active_para_view
            .as_ref()
            .is_some_and(|p| p.first_line_indent_pt > 0.5);
        let has_page_break = active_para_view
            .as_ref()
            .is_some_and(|p| p.page_break_before);

        match self.ribbon_tab {
            RibbonTab::Insert => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "嵌入式表格",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "doc-ins-tbl-3x3",
                            LucideIcon::Table,
                            "表格 3×3",
                            theme,
                            |this, _, cx| {
                                if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                    let idx = d.insert_table_after_active(3, 3);
                                    this.status_hint =
                                        format!("已插入 3×3 表格 #{}（点击单元格可直接编辑）", idx + 1);
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_tall_btn(
                            "doc-ins-tbl-4x4",
                            LucideIcon::Table2,
                            "表格 4×4",
                            theme,
                            |this, _, cx| {
                                if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                    let idx = d.insert_table_after_active(4, 4);
                                    this.status_hint =
                                        format!("已插入 4×4 表格 #{}（点击单元格可直接编辑）", idx + 1);
                                }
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
                                    "doc-ins-tbl-row",
                                    "活动表 +行",
                                    active_table.is_some(),
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                            let target = d.active_table.unwrap_or(0);
                                            if d.state.table_count() > target {
                                                let _ = d.add_row_to_table(target);
                                                this.status_hint =
                                                    format!("已为表格 #{} 追加新行", target + 1);
                                            }
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-ins-tbl-col",
                                    "活动表 +列",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                            let target = d.active_table.unwrap_or(0);
                                            if d.state.table_count() > target {
                                                let _ = d.add_col_to_table(target);
                                                this.status_hint =
                                                    format!("已为表格 #{} 追加新列", target + 1);
                                            }
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "分页与段落",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_tall_btn(
                            "doc-ins-pagebreak",
                            LucideIcon::SeparatorHorizontal,
                            if has_page_break { "取消分页" } else { "分页符" },
                            theme,
                            |this, _, cx| {
                                if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                    let on = d.toggle_active_page_break();
                                    this.status_hint = if on {
                                        "已在当前段前插入强制分页符".to_string()
                                    } else {
                                        "已取消当前段前分页符".to_string()
                                    };
                                }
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
                                    "doc-ins-para",
                                    "+ 插入段落",
                                    false,
                                    theme,
                                    |this, w, cx| {
                                        let next_idx =
                                            if let DocumentTab::Doc(d) = this.current_tab_mut() {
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
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-del-para-ins",
                                    "删除当前段",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        this.doc_editing_para = None;
                                        if let DocumentTab::Doc(d) = this.current_tab_mut()
                                            && d.delete_active_paragraph().unwrap_or(false)
                                        {
                                            this.status_hint = "已删除当前段落（Ctrl+Z 可恢复）".to_string();
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                ))
                .into_any_element(),

            RibbonTab::PageLayout => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "页边距（A4）",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(Self::ribbon_small_btn(
                            "doc-margin-normal",
                            "常规边距",
                            margins.label == PageMargins::NORMAL.label,
                            theme,
                            |this, _, cx| {
                                if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                    d.page_margins = PageMargins::NORMAL;
                                    this.status_hint = "已切换为常规 A4 页边距".to_string();
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_small_btn(
                            "doc-margin-narrow",
                            "窄边距",
                            margins.label == PageMargins::NARROW.label,
                            theme,
                            |this, _, cx| {
                                if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                    d.page_margins = PageMargins::NARROW;
                                    this.status_hint = "已切换为窄页边距（增大正文版心）".to_string();
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_small_btn(
                            "doc-margin-wide",
                            "宽边距",
                            margins.label == PageMargins::WIDE.label,
                            theme,
                            |this, _, cx| {
                                if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                    d.page_margins = PageMargins::WIDE;
                                    this.status_hint = "已切换为宽页边距（适合阅读与公文）".to_string();
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .child(Self::ribbon_group(
                    "缩进与行距",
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
                                    "doc-pl-first-ind",
                                    "首行缩进 2 字",
                                    has_first_indent,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                            let on = d.toggle_active_first_line_indent();
                                            this.status_hint = if on {
                                                "已开启首行缩进 2 字符".to_string()
                                            } else {
                                                "已取消首行缩进".to_string()
                                            };
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-pl-ind-inc",
                                    "缩进+",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                            d.adjust_active_left_indent(true);
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-pl-ind-dec",
                                    "缩进-",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                            d.adjust_active_left_indent(false);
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
                                    "doc-pl-ls-1",
                                    "单倍行距",
                                    (cur_line_sp - 1.0).abs() < 0.1,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                            d.set_active_line_spacing(1.0);
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-pl-ls-15",
                                    "1.5 倍行距",
                                    (cur_line_sp - 1.5).abs() < 0.1,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                            d.set_active_line_spacing(1.5);
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "doc-pl-ls-2",
                                    "2.0 倍行距",
                                    (cur_line_sp - 2.0).abs() < 0.1,
                                    theme,
                                    |this, _, cx| {
                                        if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                            d.set_active_line_spacing(2.0);
                                        }
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element(),
                ))
                .into_any_element(),

            RibbonTab::View => div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(4.0))
                .child(Self::ribbon_group(
                    "页面视图选项",
                    theme,
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.0))
                        .child(Self::ribbon_icon_btn(
                            "doc-view-ruler",
                            LucideIcon::Ruler,
                            "水平标尺",
                            show_ruler,
                            theme,
                            |this, _, cx| {
                                if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                    d.show_ruler = !d.show_ruler;
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_small_btn(
                            "doc-view-zoom-100",
                            "100% 缩放",
                            false,
                            theme,
                            |this, _, cx| {
                                this.current_tab_mut().set_zoom(1.0);
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(Self::ribbon_icon_btn(
                            "doc-view-expand-pages",
                            LucideIcon::Maximize2,
                            "展开全部懒分页",
                            false,
                            theme,
                            |this, _, cx| {
                                if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                    d.expand_all_pages();
                                    this.status_hint = "已展开全部 A4 页面".to_string();
                                }
                                cx.notify();
                            },
                            cx,
                        ))
                        .into_any_element(),
                ))
                .into_any_element(),

            _ => {
                // 默认渲染经典 WPS 高信息密度“开始”文字排版功能区
                let style_card = |id: &'static str,
                                  kind: ParagraphStyleKind,
                                  sample_sz: f32,
                                  sample_bold: bool,
                                  cx: &mut Context<Self>| {
                    let selected = cur_style == kind;
                    div()
                        .id(id)
                        .w(px(58.0))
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
                                    this.status_hint =
                                        format!("已应用样式: {}", kind.display_name());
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

                let color_dot = |id: &'static str,
                                 swatch: u32,
                                 target: Option<ColorRgb>,
                                 cx: &mut Context<Self>| {
                    let selected = cur_color == target;
                    div()
                        .id(id)
                        .w(px(18.0))
                        .h(px(18.0))
                        .rounded(px(3.0))
                        .bg(rgb(swatch))
                        .border_1()
                        .border_color(if selected {
                            theme.accent
                        } else {
                            rgb(0xCBD5E1)
                        })
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                    d.set_active_text_color(target);
                                }
                                cx.notify();
                            }),
                        )
                };

                div()
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .gap(px(2.0))
                    // 1. 剪贴板与段落增删
                    .child(Self::ribbon_group(
                        "剪贴板",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(3.0))
                            .child(Self::ribbon_tall_btn(
                                "doc-paste",
                                LucideIcon::ClipboardPaste,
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
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .gap(px(2.0))
                                            .child(Self::ribbon_icon_btn(
                                                "doc-copy",
                                                LucideIcon::Copy,
                                                "复制",
                                                false,
                                                theme,
                                                |this, _, cx| this.copy_action(cx),
                                                cx,
                                            ))
                                            .child(Self::ribbon_icon_btn(
                                                "doc-del-para",
                                                LucideIcon::Trash2,
                                                "删段",
                                                false,
                                                theme,
                                                |this, _, cx| {
                                                    this.doc_editing_para = None;
                                                    if let DocumentTab::Doc(d) =
                                                        this.current_tab_mut()
                                                        && d.delete_active_paragraph()
                                                            .unwrap_or(false)
                                                    {
                                                        this.status_hint = "已删除当前段落".to_string();
                                                    }
                                                    cx.notify();
                                                },
                                                cx,
                                            )),
                                    )
                                    .child(Self::ribbon_icon_btn(
                                        "doc-add-para",
                                        LucideIcon::Plus,
                                        "新增段落",
                                        false,
                                        theme,
                                        |this, w, cx| {
                                            let next_idx = if let DocumentTab::Doc(d) =
                                                this.current_tab_mut()
                                            {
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
                    // 2. 字体、中文字号与文字颜色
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
                                    .gap(px(2.0))
                                    .child(Self::ribbon_small_btn(
                                        "doc-fn-song",
                                        "宋体",
                                        cur_font.eq_ignore_ascii_case("SimSun")
                                            || cur_font == "宋体",
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                                d.set_active_font_family("SimSun");
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-fn-yahei",
                                        "雅黑",
                                        cur_font.contains("YaHei"),
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                                d.set_active_font_family("Microsoft YaHei");
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-fn-hei",
                                        "黑体",
                                        cur_font.eq_ignore_ascii_case("SimHei"),
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                                d.set_active_font_family("SimHei");
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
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
                                    .items_center()
                                    .gap(px(3.0))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-bold",
                                        LucideIcon::Bold,
                                        "",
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
                                    .child(Self::ribbon_icon_btn(
                                        "doc-italic",
                                        LucideIcon::Italic,
                                        "",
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
                                    .child(Self::ribbon_icon_btn(
                                        "doc-underline",
                                        LucideIcon::Underline,
                                        "",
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
                                    .child(div().w(px(4.0)))
                                    .child(color_dot("doc-col-black", 0x1F2329, None, cx))
                                    .child(color_dot(
                                        "doc-col-blue",
                                        0x2B579A,
                                        Some(ColorRgb::from_u32_rgb(0x2B579A)),
                                        cx,
                                    ))
                                    .child(color_dot(
                                        "doc-col-red",
                                        0xC62828,
                                        Some(ColorRgb::from_u32_rgb(0xC62828)),
                                        cx,
                                    ))
                                    .child(color_dot(
                                        "doc-col-green",
                                        0x1D6F42,
                                        Some(ColorRgb::from_u32_rgb(0x1D6F42)),
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .pl_1()
                                            .text_size(px(10.5))
                                            .text_color(theme.text_muted)
                                            .child(format_font_size_label(cur_size, true)),
                                    ),
                            )
                            .into_any_element(),
                    ))
                    // 3. 段落对齐、行距与缩进
                    .child(Self::ribbon_group(
                        "段落与行距",
                        theme,
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(2.0))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-al-left",
                                        LucideIcon::AlignLeft,
                                        "",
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
                                    .child(Self::ribbon_icon_btn(
                                        "doc-al-center",
                                        LucideIcon::AlignCenter,
                                        "",
                                        cur_align == TextAlignKind::Center,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                                d.set_active_alignment(TextAlignKind::Center);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-al-right",
                                        LucideIcon::AlignRight,
                                        "",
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
                                    .child(Self::ribbon_icon_btn(
                                        "doc-al-justify",
                                        LucideIcon::AlignJustify,
                                        "",
                                        cur_align == TextAlignKind::Justify,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                                d.set_active_alignment(TextAlignKind::Justify);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-first-ind",
                                        LucideIcon::Pilcrow,
                                        "首行缩进",
                                        has_first_indent,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                                d.toggle_active_first_line_indent();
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
                                    .gap(px(2.0))
                                    .child(Self::ribbon_small_btn(
                                        "doc-ls-1",
                                        "1.0x",
                                        (cur_line_sp - 1.0).abs() < 0.1,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                                d.set_active_line_spacing(1.0);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-ls-15",
                                        "1.5x",
                                        (cur_line_sp - 1.5).abs() < 0.1,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                                d.set_active_line_spacing(1.5);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_small_btn(
                                        "doc-ls-2",
                                        "2.0x",
                                        (cur_line_sp - 2.0).abs() < 0.1,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                                d.set_active_line_spacing(2.0);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-ind-inc",
                                        LucideIcon::IndentIncrease,
                                        "",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                                d.adjust_active_left_indent(true);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-ind-dec",
                                        LucideIcon::IndentDecrease,
                                        "",
                                        false,
                                        theme,
                                        |this, _, cx| {
                                            if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                                d.adjust_active_left_indent(false);
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .child(Self::ribbon_icon_btn(
                                        "doc-ruler-toggle",
                                        LucideIcon::Ruler,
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
                    // 4. 样式缩略卡
                    .child(Self::ribbon_group(
                        "样式",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(4.0))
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
                    // 5. 查找替换与快捷插表
                    .child(Self::ribbon_group(
                        "查找与表格",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(3.0))
                            .child(Self::ribbon_tall_btn(
                                "doc-open-find",
                                LucideIcon::Search,
                                "查找替换",
                                theme,
                                |this, w, cx| this.open_doc_find_bar(false, w, cx),
                                cx,
                            ))
                            .child(Self::ribbon_tall_btn(
                                "doc-quick-table",
                                LucideIcon::Table,
                                "插表格",
                                theme,
                                |this, _, cx| {
                                    if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                        let idx = d.insert_table_after_active(3, 3);
                                        this.status_hint =
                                            format!("已插入 3×3 表格 #{}", idx + 1);
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .into_any_element(),
                    ))
                    .into_any_element()
            }
        }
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
            let badge_icon = match tab_mode {
                OfficeMode::Sheet => LucideIcon::FileSpreadsheet,
                OfficeMode::Doc => LucideIcon::FileText,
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
                .child(lucide_icon(badge_icon, 13.0, badge_color))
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
                        .hover(|s| s.bg(rgb(0xD8DEE8)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.close_tab(idx, w, cx);
                            }),
                        )
                        .child(lucide_icon(LucideIcon::X, 11.0, theme.text_muted)),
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
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .text_color(rgb(0x1D6F42))
                    .hover(|s| s.bg(rgb(0xDFECE4)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| this.create_new_sheet(false, w, cx)),
                    )
                    .child(lucide_icon(LucideIcon::Plus, 11.5, rgb(0x1D6F42)))
                    .child("表格"),
            )
            .child(
                div()
                    .id("new-doc-tab-btn")
                    .h(px(22.0))
                    .px(px(7.0))
                    .mb(px(2.0))
                    .rounded(px(4.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .text_color(rgb(0x2B579A))
                    .hover(|s| s.bg(rgb(0xDEE8F7)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| this.create_new_doc(false, w, cx)),
                    )
                    .child(lucide_icon(LucideIcon::Plus, 11.5, rgb(0x2B579A)))
                    .child("文档"),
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
            // 左侧固定快捷工具栏：保存 / 撤销 / 重做（Lucide 矢量图标）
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
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(theme.text_primary)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.save_action(false, cx)),
                            )
                            .child(lucide_icon(LucideIcon::Save, 13.0, theme.accent))
                            .child("保存"),
                    )
                    .child(
                        div()
                            .id("qat-undo")
                            .h(px(22.0))
                            .px(px(6.0))
                            .rounded(px(3.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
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
                            .child(lucide_icon(
                                LucideIcon::Undo2,
                                13.0,
                                if can_undo {
                                    theme.text_primary
                                } else {
                                    theme.text_muted
                                },
                            ))
                            .child("撤销"),
                    )
                    .child(
                        div()
                            .id("qat-redo")
                            .h(px(22.0))
                            .px(px(6.0))
                            .rounded(px(3.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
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
                            .child(lucide_icon(
                                LucideIcon::Redo2,
                                13.0,
                                if can_redo {
                                    theme.text_primary
                                } else {
                                    theme.text_muted
                                },
                            ))
                            .child("重做"),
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
                                    .child(lucide_icon(LucideIcon::X, 13.0, rgb(0xC62828))),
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
                                    .hover(move |s| s.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            let val =
                                                this.formula_input.read(cx).text().to_string();
                                            this.commit_active_cell_input(val, 0, 0, w, cx);
                                        }),
                                    )
                                    .child(lucide_icon(LucideIcon::Check, 13.5, theme.accent)),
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
                                    .hover(move |s| s.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            this.begin_cell_edit(Some("=SUM(".into()), w, cx);
                                        }),
                                    )
                                    .child(lucide_icon(LucideIcon::SquareFunction, 15.0, theme.accent)),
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
                    let active_p = doc.state.paragraph_view(doc.active_paragraph);
                    let left_ind = active_p.as_ref().map(|p| p.indent_left_pt).unwrap_or(0.0);
                    let first_ind = active_p
                        .as_ref()
                        .map(|p| p.first_line_indent_pt)
                        .unwrap_or(0.0);
                    render_horizontal_ruler(theme, doc.zoom, doc.page_margins, left_ind, first_ind)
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
                let editing_formula = self.cell_editing
                    || self.formula_input.focus_handle(cx).is_focused(window);
                let formula_refs = if editing_formula {
                    extract_formula_references(self.formula_input.read(cx).text())
                } else {
                    Vec::new()
                };

                let payload = SheetPaintPayload::capture_with_overlays(
                    sheet,
                    theme,
                    f32::from(vp.width),
                    f32::from(vp.height),
                    formula_refs,
                    self.fill_preview,
                );
                let grid_canvas = build_sheet_canvas(payload, self.grid_layout.clone());
                let grid_cursor = if self.format_painter.is_some() {
                    CursorStyle::PointingHand
                } else {
                    CursorStyle::Crosshair
                };

                let mut container = div()
                    .id("sheet-gpu-canvas-host")
                    .relative()
                    .flex_1()
                    .size_full()
                    .overflow_hidden()
                    .cursor(grid_cursor)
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

                // 自动筛选列下拉浮层（精确定位于表头 ▾ 下方）
                if let Some(filter_col) = self.filter_popup_col {
                    container =
                        container.child(self.render_filter_popup_overlay(filter_col, theme, cx));
                }

                container.into_any_element()
            }
            DocumentTab::Doc(doc) => {
                let ws_entity = cx.entity().downgrade();
                let find_query = if self.doc_find_open {
                    self.doc_find_input.read(cx).text().to_string()
                } else {
                    String::new()
                };
                let find_matches = if !find_query.is_empty() {
                    doc.find_matches(&find_query, self.doc_find_case_sensitive)
                } else {
                    Vec::new()
                };
                let match_total = find_matches.len();
                let opts = DocCanvasOptions {
                    editing_para: self.doc_editing_para,
                    editing_table_cell: self.doc_editing_table_cell,
                    editor: &self.doc_input,
                    find_query: &find_query,
                    find_matches: &find_matches,
                    active_match_index: self.doc_find_active_match,
                };
                let doc_body = render_doc_canvas(doc, theme, opts, move |action, window, cx| {
                    let _ = ws_entity.update(cx, |this, cx| {
                        this.handle_doc_canvas_action(action, window, cx);
                    });
                });

                let mut host = div()
                    .id("doc-canvas-host")
                    .relative()
                    .flex_1()
                    .size_full()
                    .overflow_hidden()
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                        if event.modifiers.control {
                            let dy = match event.delta {
                                ScrollDelta::Pixels(pt) => f32::from(pt.y),
                                ScrollDelta::Lines(pt) => pt.y * 48.0,
                            };
                            let z = this.current_tab().zoom();
                            let step = if dy > 0.0 { 0.1 } else { -0.1 };
                            this.current_tab_mut().set_zoom(z + step);
                            cx.notify();
                        }
                    }))
                    .child(doc_body);

                if self.doc_find_open {
                    host = host.child(self.render_doc_find_overlay(match_total, theme, cx));
                }

                host.into_any_element()
            }
        }
    }

    /// 渲染 Word 右上角浮动查找与替换工具面板（支持上下跳转、单处替换、全部替换与区分大小写）。
    fn render_doc_find_overlay(
        &self,
        match_total: usize,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let counter_label = if match_total == 0 {
            "0 / 0".to_string()
        } else {
            format!(
                "{} / {}",
                self.doc_find_active_match.min(match_total - 1) + 1,
                match_total
            )
        };
        let cs_active = self.doc_find_case_sensitive;

        div()
            .id("doc-find-replace-bar")
            .absolute()
            .top(px(12.0))
            .right(px(20.0))
            .w(px(360.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.accent)
            .rounded(px(6.0))
            .shadow_lg()
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            // 标题行
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.accent)
                            .child(lucide_icon(LucideIcon::Search, 13.0, theme.accent))
                            .child("查找与替换（Ctrl+F / Ctrl+H）"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme.text_muted)
                                    .child(counter_label),
                            )
                            .child(
                                div()
                                    .id("doc-find-close")
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded(px(3.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(10.5))
                                    .text_color(theme.text_muted)
                                    .hover(move |s| s.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            this.doc_find_open = false;
                                            w.focus(&this.workspace_focus, cx);
                                            cx.notify();
                                        }),
                                    )
                                    .child(lucide_icon(LucideIcon::X, 12.0, theme.text_muted)),
                            ),
                    ),
            )
            // 查找行
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex_1()
                            .h(px(24.0))
                            .px(px(6.0))
                            .rounded(px(4.0))
                            .bg(theme.ribbon_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .child(self.doc_find_input.clone()),
                    )
                    .child(Self::ribbon_icon_btn(
                        "doc-find-prev",
                        LucideIcon::ArrowUp,
                        "",
                        false,
                        theme,
                        |this, _, cx| this.doc_find_step(-1, cx),
                        cx,
                    ))
                    .child(Self::ribbon_icon_btn(
                        "doc-find-next",
                        LucideIcon::ArrowDown,
                        "",
                        false,
                        theme,
                        |this, _, cx| this.doc_find_step(1, cx),
                        cx,
                    ))
                    .child(Self::ribbon_small_btn(
                        "doc-find-cs",
                        "Aa",
                        cs_active,
                        theme,
                        |this, _, cx| {
                            this.doc_find_case_sensitive = !this.doc_find_case_sensitive;
                            this.doc_find_active_match = 0;
                            this.sync_doc_find_focus_paragraph(cx);
                            cx.notify();
                        },
                        cx,
                    )),
            )
            // 替换行
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex_1()
                            .h(px(24.0))
                            .px(px(6.0))
                            .rounded(px(4.0))
                            .bg(theme.ribbon_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .child(self.doc_replace_input.clone()),
                    )
                    .child(Self::ribbon_small_btn(
                        "doc-replace-one",
                        "替换",
                        false,
                        theme,
                        |this, _, cx| this.doc_replace_current(cx),
                        cx,
                    ))
                    .child(Self::ribbon_small_btn(
                        "doc-replace-all",
                        "全替换",
                        false,
                        theme,
                        |this, _, cx| this.doc_replace_all(cx),
                        cx,
                    )),
            )
            .into_any_element()
    }

    /// 渲染自动筛选列的下拉过滤与快捷排序浮层面板。
    fn render_filter_popup_overlay(
        &self,
        col: u32,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let DocumentTab::Sheet(sheet) = self.current_tab() else {
            return div().into_any_element();
        };
        let active_kw = sheet
            .auto_filter()
            .and_then(|af| af.column_filters.get(&col))
            .cloned();
        let values = sheet.state.distinct_column_values(sheet.active_sheet, col);
        let col_label = col_to_name(col);

        let (px_left, px_top) = self
            .grid_layout
            .borrow()
            .filter_buttons
            .iter()
            .find(|(c, _, _, _, _)| *c == col)
            .map(|(_, bx, by, _, bh)| ((bx - 160.0).max(52.0), by + bh + 4.0))
            .unwrap_or((80.0, 52.0));

        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .id("filter-opt-all")
                    .h(px(26.0))
                    .px_2()
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .when(active_kw.is_none(), |d| {
                        d.bg(theme.accent_tint)
                            .text_color(theme.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(active_kw.is_some(), |d| {
                        d.text_color(theme.text_primary)
                            .hover(move |s| s.bg(theme.hover_bg))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                s.state.set_column_filter(s.active_sheet, col, None);
                                this.status_hint =
                                    format!("已清除 {} 列筛选条件", col_to_name(col));
                            }
                            this.filter_popup_col = None;
                            cx.notify();
                        }),
                    )
                    .child("✓ 全部显示（清除本列筛选）"),
            );

        for (i, val) in values.into_iter().take(12).enumerate() {
            let selected = active_kw.as_deref() == Some(val.as_str());
            let val_for_click = val.clone();
            list = list.child(
                div()
                    .id(("filter-opt-val", i))
                    .h(px(24.0))
                    .px_2()
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .when(selected, |d| {
                        d.bg(theme.accent_tint)
                            .text_color(theme.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!selected, |d| {
                        d.text_color(theme.text_primary)
                            .hover(move |s| s.bg(theme.hover_bg))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                s.state.set_column_filter(
                                    s.active_sheet,
                                    col,
                                    Some(val_for_click.clone()),
                                );
                                this.status_hint = format!(
                                    "已按 {} 列筛选「{}」",
                                    col_to_name(col),
                                    val_for_click
                                );
                            }
                            this.filter_popup_col = None;
                            cx.notify();
                        }),
                    )
                    .child(if selected {
                        format!("● {val}")
                    } else {
                        format!("○ {val}")
                    }),
            );
        }

        div()
            .id("auto-filter-popover")
            .absolute()
            .left(px(px_left))
            .top(px(px_top))
            .w(px(220.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(6.0))
            .shadow_lg()
            .p_2()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .pb_1()
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(format!("筛选与排序：{col_label} 列")),
                    )
                    .child(
                        div()
                            .id("filter-popover-close")
                            .w(px(18.0))
                            .h(px(18.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(10.0))
                            .text_color(theme.text_muted)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.filter_popup_col = None;
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::X, 12.0, theme.text_muted)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .child(
                        div()
                            .id("filter-sort-asc")
                            .flex_1()
                            .h(px(24.0))
                            .rounded(px(4.0))
                            .bg(theme.ribbon_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(theme.text_primary)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                        let _ = s.sort_by_columns(&[SortKey {
                                            col,
                                            ascending: true,
                                        }]);
                                        this.status_hint =
                                            format!("已按 {} 列升序排序", col_to_name(col));
                                    }
                                    this.filter_popup_col = None;
                                    this.sync_formula_bar_from_active_cell(Some(w), cx);
                                    cx.notify();
                                }),
                            )
                            .child("↑ 升序 A-Z"),
                    )
                    .child(
                        div()
                            .id("filter-sort-desc")
                            .flex_1()
                            .h(px(24.0))
                            .rounded(px(4.0))
                            .bg(theme.ribbon_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(theme.text_primary)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                        let _ = s.sort_by_columns(&[SortKey {
                                            col,
                                            ascending: false,
                                        }]);
                                        this.status_hint =
                                            format!("已按 {} 列降序排序", col_to_name(col));
                                    }
                                    this.filter_popup_col = None;
                                    this.sync_formula_bar_from_active_cell(Some(w), cx);
                                    cx.notify();
                                }),
                            )
                            .child("↓ 降序 Z-A"),
                    ),
            )
            .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
            .child(list)
            .into_any_element()
    }

    /// 渲染公式函数名自动补全提示浮层（输入 `=SUM...`、`=VL...` 等即时联想）。
    fn render_formula_autocomplete_overlay(
        &self,
        theme: OfficeTheme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !matches!(self.current_tab(), DocumentTab::Sheet(_)) {
            return None;
        }
        let editing = self.cell_editing || self.formula_input.focus_handle(cx).is_focused(window);
        if !editing {
            return None;
        }
        let text = self.formula_input.read(cx).text();
        let (prefix_start, suggestions) = suggest_formula_functions(text)?;

        let top_offset = 32.0 + if self.ribbon_collapsed { 0.0 } else { 78.0 } + 28.0 + 28.0;
        let mut panel = div()
            .id("formula-autocomplete-popup")
            .absolute()
            .top(px(top_offset))
            .left(px(164.0))
            .w(px(410.0))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.accent)
            .rounded(px(6.0))
            .shadow_lg()
            .p(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .px_2()
                    .pb(px(3.0))
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .text_size(px(10.5))
                    .text_color(theme.text_muted)
                    .child("函数自动补全（点击插入函数与左括号）"),
            );

        for (i, item) in suggestions.into_iter().enumerate() {
            let fn_name = item.name;
            panel = panel.child(
                div()
                    .id(("fx-sug", i))
                    .px_2()
                    .py(px(4.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .hover(move |s| s.bg(theme.accent_tint))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            this.apply_formula_suggestion(prefix_start, fn_name, w, cx);
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.accent)
                                    .child(item.name),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_secondary)
                                    .child(item.signature),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.text_muted)
                            .child(item.description),
                    ),
            );
        }

        Some(panel.into_any_element())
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

        for &(kind, icon, name) in TaskPaneKind::all() {
            let active = self.task_pane == Some(kind);
            rail = rail.child(
                div()
                    .id(("rail-btn", kind as usize))
                    .w(px(26.0))
                    .h(px(38.0))
                    .rounded(px(4.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(2.0))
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
                    .child(lucide_icon(
                        icon,
                        14.0,
                        if active {
                            theme.accent
                        } else {
                            theme.text_secondary
                        },
                    ))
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
                    let mut col = div()
                        .id("pane-doc-sizes-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(5.0));
                    for &(label, sz) in CHINESE_FONT_SIZES {
                        col = col.child(self.pane_action_card(
                            ("pane-doc-sz", sz as usize),
                            format!("字号：{label} ({:.1} pt)", sz as f32 / 10.0),
                            "应用至当前活动段落",
                            theme,
                            move |this, _, cx| {
                                if let DocumentTab::Doc(d) = this.current_tab_mut() {
                                    d.set_active_font_size(sz);
                                    this.status_hint = format!("已应用字号：{label}");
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
                    let fr = s.state.frozen_rows(s.active_sheet);
                    let fc = s.state.frozen_cols(s.active_sheet);
                    let merges = s.merged_regions().len();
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
                        .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
                        .child(format!("冻结窗格：{fr} 行 × {fc} 列"))
                        .child(format!("合并区域数：{merges}"))
                        .child(format!(
                            "格式刷状态：{}",
                            if self.format_painter.is_some() {
                                "已激活"
                            } else {
                                "未开启"
                            }
                        ))
                        .into_any_element()
                }
                DocumentTab::Doc(d) => {
                    let mut col = div()
                        .id("pane-doc-outline-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(4.0));
                    for block in d.body_blocks_view() {
                        match block {
                            BodyBlockView::Paragraph(p) => {
                                let p_idx = p.index;
                                let preview: String = p.text.chars().take(18).collect();
                                let is_cur = p_idx == d.active_paragraph;
                                col = col.child(
                                    div()
                                        .id(("outline-p", p_idx))
                                        .px_2()
                                        .py_1()
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .when(is_cur, |el| {
                                            el.bg(theme.accent_tint)
                                                .text_color(theme.accent)
                                                .font_weight(FontWeight::SEMIBOLD)
                                        })
                                        .when(!is_cur, |el| {
                                            el.text_color(theme.text_primary)
                                                .hover(move |s| s.bg(theme.hover_bg))
                                        })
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
                            BodyBlockView::Table(t) => {
                                let t_idx = t.table_index;
                                let r = t.rows.len();
                                let c = t.rows.first().map(Vec::len).unwrap_or(0);
                                col = col.child(
                                    div()
                                        .id(("outline-t", t_idx))
                                        .px_2()
                                        .py_1()
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .text_color(theme.accent)
                                        .bg(rgb(0xEEF3FA))
                                        .hover(move |s| s.bg(theme.accent_tint))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, w, cx| {
                                                this.begin_doc_table_cell_edit(t_idx, 0, 0, w, cx);
                                            }),
                                        )
                                        .child(format!("[表格 #{}] {r} 行 × {c} 列", t_idx + 1)),
                                );
                            }
                        }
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
                        let st = d.stats();
                        format!(
                            "rdocx 0.19 无损文档引擎 · {} 段 / {} 表",
                            st.paragraph_count, st.table_count
                        )
                    }
                };
                let mem_str = current_process_memory_mb()
                    .map(|mb| format!("{mb:.1} MB（工作集常驻）"))
                    .unwrap_or_else(|| "实时采集就绪".to_string());
                let boot_str = if self.startup_ms > 0 {
                    format!("{} ms", self.startup_ms)
                } else {
                    "< 300 ms".to_string()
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
                    .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
                    .child(format!("实时内存：{mem_str}"))
                    .child(format!("窗口冷启动：{boot_str}"))
                    .child("渲染后端：GPUI 0.3 Direct3D 11 + DirectWrite")
                    .child("矢量图标：Lucide Icons (内嵌零 I/O)")
                    .child("内存分配器：mimalloc 全局分配器")
                    .into_any_element()
            }

            TaskPaneKind::Backup => {
                let wal_path = self
                    .wal
                    .as_ref()
                    .map(|w| w.path().display().to_string())
                    .unwrap_or_else(|| "未初始化".to_string());
                let recent_records: Vec<WalRecord> = self
                    .wal
                    .as_ref()
                    .and_then(|w| w.read_all().ok())
                    .unwrap_or_default();

                let mut timeline = div()
                    .id("pane-wal-timeline")
                    .flex_1()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(4.0));

                if recent_records.is_empty() {
                    timeline = timeline.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child("暂无未归档 WAL 变更日志（文档已处于干净检查点）"),
                    );
                } else {
                    for rec in recent_records.iter().rev().take(10) {
                        timeline = timeline.child(
                            div()
                                .px_2()
                                .py(px(4.0))
                                .rounded(px(4.0))
                                .bg(theme.ribbon_bg)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .text_size(px(10.5))
                                .text_color(theme.text_secondary)
                                .child(format!("#{} [{}] {}", rec.seq, rec.op, rec.doc_id)),
                        );
                    }
                }

                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_primary)
                    .child("WAL 自动备份状态：已开启（实时落盘）")
                    .child(format!("未归档日志条数：{}", self.wal_entry_count))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.text_muted)
                            .child(format!("日志位置：{wal_path}")),
                    )
                    .child(self.pane_action_card(
                        "pane-wal-replay",
                        "重放本地 WAL 恢复记录",
                        "将未保存的 WAL 编辑回放到当前工作区",
                        theme,
                        |this, w, cx| this.replay_wal_recovery(w, cx),
                        cx,
                    ))
                    .child(self.pane_action_card(
                        "pane-save-checkpoint",
                        "立即保存并归档检查点",
                        "持久化文档并截断清空 WAL 日志",
                        theme,
                        |this, _, cx| this.save_action(false, cx),
                        cx,
                    ))
                    .child(self.pane_action_card(
                        "pane-wal-clear",
                        "清空历史备份日志",
                        "丢弃未归档的旧 WAL 缓存记录",
                        theme,
                        |this, _, cx| this.clear_wal_journal(cx),
                        cx,
                    ))
                    .child(div().h(px(1.0)).w_full().bg(theme.border_subtle))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child("最近预写日志记录"),
                    )
                    .child(timeline)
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
                            .child(lucide_icon(LucideIcon::X, 13.0, theme.text_muted)),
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
        let can_delete_sheet = metas.len() > 1;
        let active_filter_count = sheet
            .auto_filter()
            .map(|af| af.column_filters.len())
            .unwrap_or(0);

        let mut tabs = div().flex().flex_row().items_end().h_full().gap(px(2.0));
        for meta in metas {
            let idx = meta.index;
            let active = idx == active_idx;
            if self.renaming_sheet_idx == Some(idx) {
                tabs = tabs.child(
                    div()
                        .id(("sheet-tab-renaming", idx))
                        .h(px(22.0))
                        .w(px(96.0))
                        .px(px(6.0))
                        .rounded_t(px(3.0))
                        .bg(theme.surface_white)
                        .border_1()
                        .border_color(theme.accent)
                        .flex()
                        .items_center()
                        .child(self.sheet_rename_input.clone()),
                );
                continue;
            }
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
                        cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                            if active && event.click_count >= 2 {
                                this.begin_sheet_rename(w, cx);
                                return;
                            }
                            if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                s.select_sheet(idx);
                            }
                            this.cell_editing = false;
                            this.filter_popup_col = None;
                            this.renaming_sheet_idx = None;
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
                            .child(lucide_icon(LucideIcon::ChevronLeft, 13.0, theme.text_secondary)),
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
                            .child(lucide_icon(LucideIcon::ChevronRight, 13.0, theme.text_secondary)),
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
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                        s.add_sheet();
                                        this.status_hint = "已新建工作表".to_string();
                                    }
                                    this.sync_formula_bar_from_active_cell(Some(w), cx);
                                    cx.notify();
                                }),
                            )
                            .child(lucide_icon(LucideIcon::Plus, 13.0, theme.text_secondary)),
                    )
                    .child(
                        div()
                            .id("sheet-rename-btn")
                            .h(px(20.0))
                            .px(px(6.0))
                            .rounded(px(3.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(3.0))
                            .cursor_pointer()
                            .text_size(px(10.5))
                            .text_color(theme.text_secondary)
                            .hover(move |s| s.bg(theme.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, w, cx| {
                                    this.begin_sheet_rename(w, cx);
                                }),
                            )
                            .child(lucide_icon(LucideIcon::Pencil, 11.0, theme.text_secondary))
                            .child("重命名"),
                    )
                    .when(can_delete_sheet, |d| {
                        d.child(
                            div()
                                .id("sheet-delete-btn")
                                .h(px(20.0))
                                .px(px(6.0))
                                .rounded(px(3.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(3.0))
                                .cursor_pointer()
                                .text_size(px(10.5))
                                .text_color(rgb(0xC62828))
                                .hover(|s| s.bg(rgb(0xFDECEA)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, w, cx| {
                                        if let DocumentTab::Sheet(s) = this.current_tab_mut() {
                                            match s.delete_active_sheet() {
                                                Ok(()) => {
                                                    this.status_hint =
                                                        "已删除当前工作表".to_string();
                                                }
                                                Err(e) => {
                                                    this.status_hint = format!("删除失败: {e}");
                                                }
                                            }
                                        }
                                        this.filter_popup_col = None;
                                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                                        cx.notify();
                                    }),
                                )
                                .child(lucide_icon(LucideIcon::Trash2, 11.0, rgb(0xC62828)))
                                .child("删表"),
                        )
                    })
                    .when(active_filter_count > 0, |d| {
                        d.child(
                            div()
                                .h(px(18.0))
                                .px(px(6.0))
                                .rounded(px(9.0))
                                .bg(theme.accent_tint)
                                .text_size(px(10.0))
                                .text_color(theme.accent)
                                .flex()
                                .items_center()
                                .child(format!("已筛选 {active_filter_count} 列")),
                        )
                    }),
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
                let char_col = if self.doc_editing_para.is_some() {
                    self.doc_input.read(cx).text().chars().count()
                } else {
                    0
                };
                let loc = doc.cursor_location(char_col);
                format!(
                    "第 {}/{} 页   第 {} 节   第 {} 行 第 {} 列   共 {} 字（{} 段 / {} 表）   |   {}",
                    loc.page,
                    loc.total_pages,
                    loc.section,
                    loc.line,
                    loc.col,
                    st.word_count,
                    st.paragraph_count,
                    st.table_count,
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
                            .child(lucide_icon(LucideIcon::Minus, 12.0, theme.text_secondary)),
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
                            .child(lucide_icon(LucideIcon::Plus, 12.0, theme.text_secondary)),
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
            // 4b. 可选 WAL 崩溃恢复提示条（仅在启动检测到上次未归档备份记录时展示）
            .when(!self.pending_wal_recovery.is_empty(), |d| {
                let count = self.pending_wal_recovery.len();
                d.child(
                    div()
                        .h(px(30.0))
                        .w_full()
                        .bg(rgb(0xFFFBEB))
                        .border_b_1()
                        .border_color(rgb(0xFCD34D))
                        .px_3()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(11.5))
                                .text_color(rgb(0x92400E))
                                .child(lucide_icon(LucideIcon::RotateCcw, 13.5, rgb(0xD97706)))
                                .child(format!(
                                    "检测到上次异常退出前的 {count} 条本地 WAL 自动备份记录，是否立即恢复？"
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(Self::ribbon_icon_btn(
                                    "wal-banner-recover",
                                    LucideIcon::RotateCcw,
                                    "一键恢复",
                                    true,
                                    theme,
                                    |this, w, cx| this.replay_wal_recovery(w, cx),
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "wal-banner-detail",
                                    "查看备份",
                                    false,
                                    theme,
                                    |this, _, cx| {
                                        this.task_pane = Some(TaskPaneKind::Backup);
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(Self::ribbon_small_btn(
                                    "wal-banner-clear",
                                    "清空忽略",
                                    false,
                                    theme,
                                    |this, _, cx| this.clear_wal_journal(cx),
                                    cx,
                                )),
                        ),
                )
            })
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

        if let Some(ac_popup) = self.render_formula_autocomplete_overlay(theme, window, cx) {
            root = root.child(ac_popup);
        }

        root
    }
}
