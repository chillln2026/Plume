//! 经典 WPS 7 区单窗口多标签主工作台模块入口（支持 `.xlsx` 表格与 `.docx` 文字无缝切换）。
//!
//! 按功能职责拆分为以下子模块：
//! - `actions`：文件/标签/剪贴板/编辑/查找替换/公式补全动作
//! - `events`：全局键盘快捷键与表格画布鼠标/滚轮交互
//! - `titlebar`：区域 1 顶部融合标题栏与品牌文件菜单
//! - `ribbon_sheet`：区域 2 电子表格功能区与通用 Ribbon 控件
//! - `ribbon_doc`：区域 2 文字处理功能区与样式缩略卡
//! - `chrome_bars`：区域 3/4/7 快捷工具栏、文档标签栏、上下文栏、工作表栏与状态栏
//! - `overlays`：区域 5 核心 GPU 画布挂载与查找/筛选/补全浮层
//! - `task_pane`：区域 6 右侧 32px 垂直图标轨与 5 大任务窗格

mod actions;
mod chrome_bars;
mod context_menu;
mod doc_dialogs;
mod events;
mod formula_ui;
mod home_page;
mod overlays;
mod ribbon_doc;
mod ribbon_popups;
mod ribbon_sheet;
mod task_pane;
mod titlebar;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    App, Context, CursorStyle, Entity, FocusHandle, Focusable, FontWeight, KeyBinding, MouseButton,
    ScrollHandle, Subscription, Window, actions, div, prelude::*, px, rgb,
};
use plume_core::{CellStyle, ColorRgb, WalJournal, WalRecord};
use plume_doc::{DocHighlightColor, ParagraphFormatSnapshot, WordDocument};
use plume_io::{DocumentFormat, parse_cell_ref};
use plume_sheet::{
    CellCoord, CellRange, FunctionCategory, SheetDocument, cycle_formula_ref_abs_at,
    search_formula_functions, suggest_formula_functions_at,
};

use crate::doc_editor::{DocEditorEvent, PlumeDocEditor};
use crate::icons::{LucideIcon, lucide_icon};
use crate::native_dialog::{
    RecentFileEntry, default_wal_journal_path, load_recent_files, record_recent_file,
};
use crate::sheet_canvas::{GridLayoutSnapshot, ResizeGuide};
use crate::text_input::{PlumeTextInput, TextInputEvent};
use crate::theme::{AppearanceTheme, OfficeMode, OfficeTheme};

pub(super) use self::context_menu::{ClosePrompt, ContextMenuKind, ContextMenuState, TabCloseScope};
use self::doc_dialogs::{DocFontDialogState, DocMiniToolbarState, DocParagraphDialogState};
use self::formula_ui::{FormulaMenuKind, FormulaMenuState};
use self::home_page::RecentFilter;
use self::ribbon_popups::{
    RibbonPopupState, display_font_name_cn, render_popup_scrollbar_indicator,
};

actions!(
    plume_workspace,
    [
        WsUndo,
        WsRedo,
        WsSave,
        WsSaveAs,
        WsOpen,
        WsCloseTab,
        WsCopy,
        WsCut,
        WsPaste,
        WsSelectAll,
        WsBold,
        WsItalic,
        WsUnderline,
        WsFind,
        WsReplace,
        WsFontDialog,
        WsHyperlink,
        WsNewSheet,
        WsNewDoc,
    ]
);

/// 注册 Plume Office 主工作台级全局快捷键（无论表格、文字、功能区或侧栏聚焦均可稳定响应 Ctrl+Z / Ctrl+Y 等快捷键）。
pub fn register_workspace_keybindings(cx: &mut App) {
    let ctx = Some("PlumeWorkspace");
    cx.bind_keys([
        KeyBinding::new("ctrl-z", WsUndo, ctx),
        KeyBinding::new("ctrl-y", WsRedo, ctx),
        KeyBinding::new("ctrl-shift-z", WsRedo, ctx),
        KeyBinding::new("ctrl-s", WsSave, ctx),
        KeyBinding::new("ctrl-shift-s", WsSaveAs, ctx),
        KeyBinding::new("ctrl-o", WsOpen, ctx),
        KeyBinding::new("ctrl-w", WsCloseTab, ctx),
        KeyBinding::new("ctrl-c", WsCopy, ctx),
        KeyBinding::new("ctrl-x", WsCut, ctx),
        KeyBinding::new("ctrl-v", WsPaste, ctx),
        KeyBinding::new("ctrl-a", WsSelectAll, ctx),
        KeyBinding::new("ctrl-b", WsBold, ctx),
        KeyBinding::new("ctrl-i", WsItalic, ctx),
        KeyBinding::new("ctrl-u", WsUnderline, ctx),
        KeyBinding::new("ctrl-f", WsFind, ctx),
        KeyBinding::new("ctrl-h", WsReplace, ctx),
        KeyBinding::new("ctrl-d", WsFontDialog, ctx),
        KeyBinding::new("ctrl-k", WsHyperlink, ctx),
        KeyBinding::new("ctrl-n", WsNewSheet, ctx),
        KeyBinding::new("ctrl-shift-n", WsNewDoc, ctx),
    ]);
}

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
            OfficeMode::Home => &[],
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
    /// 当前激活标签页索引（`None` 表示当前处于固定的 WPS「首页」标签）。
    active_tab: Option<usize>,
    /// 本地持久化保存的最近打开/保存文档记录。
    recent_files: Vec<RecentFileEntry>,
    /// 首页「最近打开」筛选类型。
    home_recent_filter: RecentFilter,
    /// 新建文档递增编号。
    next_untitled_seq: usize,
    /// 全局应用外观主题（浅色 / 护眼 / 夜间，同时作用于首页、表格、文字与全部工具栏浮层）。
    appearance: AppearanceTheme,
    /// 当前 Ribbon 一级标签。
    ribbon_tab: RibbonTab,
    /// Ribbon 是否处于折叠状态。
    ribbon_collapsed: bool,
    /// 左上角品牌下拉菜单是否展开。
    file_menu_open: bool,
    /// 当前展开的功能区下拉弹窗（字体 / 字号 / 填充色 / 字体色）。
    ribbon_popup: Option<RibbonPopupState>,
    /// 最近使用字体列表（置顶于 WPS 字体下拉面板）。
    recent_fonts: Vec<String>,
    /// 本机 Windows DirectWrite 已安装系统字体缓存（首次展开字体下拉时惰性加载）。
    system_fonts: Vec<String>,
    /// 填充颜色分体按钮的最近一次实色（显示在桶图标下方色条中，单击直接套用）。
    last_fill_color: ColorRgb,
    /// 字体颜色分体按钮的最近一次实色（显示在 `A` 图标下方色条中，单击直接套用）。
    last_text_color: ColorRgb,
    /// 调色板「其他颜色(M)...」内的自定义 HEX 输入框实体。
    custom_color_input: Entity<PlumeTextInput>,
    /// 字体/字号下拉浮层专用滚动句柄（隔离页面滚动并绘制实时滚动条）。
    ribbon_popup_scroll: ScrollHandle,
    /// 当前展开的 WPS「公式」页签下拉菜单（自动求和 / 分类函数 / 其他函数级联）。
    formula_menu: Option<FormulaMenuState>,
    /// 公式分类下拉菜单专用滚动句柄。
    formula_menu_scroll: ScrollHandle,
    /// WPS「插入函数」搜索向导弹窗是否打开。
    formula_dialog_open: bool,
    /// 「插入函数」向导当前选中的函数分类（`None` 表示「全部」）。
    formula_dialog_category: Option<FunctionCategory>,
    /// 「插入函数」向导当前高亮选中的函数名。
    formula_dialog_selected: &'static str,
    /// 「插入函数」向导搜索框实体。
    formula_dialog_search: Entity<PlumeTextInput>,
    /// 「插入函数」向导函数列表专用滚动句柄。
    formula_dialog_scroll: ScrollHandle,
    /// 最近使用过的公式函数列表（置顶展示于「常用函数 ▾」）。
    recent_functions: Vec<&'static str>,
    /// 公式自动补全弹窗中键盘当前高亮的候选项索引。
    formula_ac_index: usize,
    /// 公式编辑时鼠标点选/框选单元格插入引用的起始锚格。
    formula_point_anchor: Option<CellCoord>,
    /// 公式编辑时鼠标点选/框选单元格正在实时改写的公式字节区间。
    formula_point_span: Option<std::ops::Range<usize>>,
    /// 右侧任务窗格当前展开的面板（默认 `None` 收起，仅露 32px 垂直图标轨）。
    task_pane: Option<TaskPaneKind>,
    /// 表格公式栏与单元格原位编辑共用的单行输入框实体。
    formula_input: Entity<PlumeTextInput>,
    /// Word 整篇文档连续直接编辑器实体（支持全篇直接打字、跨段拖选、全选、多行粘贴与中文 IME）。
    doc_editor: Entity<PlumeDocEditor>,
    /// Word 嵌入式表格单元格原位编辑输入框实体。
    doc_input: Entity<PlumeTextInput>,
    /// 当前是否正处于表格单元格原位编辑状态。
    cell_editing: bool,
    /// 当前正在编辑的单元格坐标。
    editing_coord: CellCoord,
    /// 表格鼠标拖选状态标志。
    grid_dragging: bool,
    /// 水平滚动条拇指拖拽状态：`(拖拽起始鼠标 X, 起始 scroll_x, 轨道可用行程 px, 当前滚动范围上限 px)`。
    h_scroll_drag: Option<(f32, f32, f32, f32)>,
    /// 垂直滚动条拇指拖拽状态：`(拖拽起始鼠标 Y, 起始 scroll_y, 轨道可用行程 px, 当前滚动范围上限 px)`。
    v_scroll_drag: Option<(f32, f32, f32, f32)>,
    /// 正在拖拽列标题右侧分隔线调宽：`(列索引, 起始鼠标 X, 起始未缩放列宽 px)`。
    resizing_col: Option<(u32, f32, f32)>,
    /// 正在拖拽行号底部分隔线调高：`(行索引, 起始鼠标 Y, 起始未缩放行高 px)`。
    resizing_row: Option<(u32, f32, f32)>,
    /// 列宽/行高拖拽时的全画布虚线辅助指示线。
    resize_guide: Option<ResizeGuide>,
    /// 表格画布动态悬停光标（列分隔线 `↔` / 行分隔线 `↕` / 默认网格光标）。
    grid_hover_cursor: Option<CursorStyle>,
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
    /// 自动筛选列值列表专用滚动句柄。
    filter_popup_scroll: ScrollHandle,
    /// 右侧任务窗格列表/WAL 日志时间线专用滚动句柄。
    task_pane_scroll: ScrollHandle,
    /// 顶部下置文档标签栏水平滚动句柄（支持打开数十个文档时滚轮/左右箭头顺滑切换）。
    doc_tabs_scroll: ScrollHandle,
    /// 底部 Excel 工作表标签栏水平滚动句柄（支持多 Sheet 工作簿顺滑横向浏览）。
    sheet_tabs_scroll: ScrollHandle,
    /// 工作表底部标签重命名输入框实体。
    sheet_rename_input: Entity<PlumeTextInput>,
    /// 当前处于内联重命名态的工作表索引。
    renaming_sheet_idx: Option<usize>,
    /// 最近一帧表格画布可见行列布局快照（用于精确命中测试）。
    grid_layout: Rc<RefCell<GridLayoutSnapshot>>,
    /// 当前正在编辑的 Word 嵌入式表格单元格 `(表格序号, 行, 列)`。
    doc_editing_table_cell: Option<(usize, usize, usize)>,
    /// 当前在 Word 纸面上选中的内嵌图片 `(段落序号, 段内图片序号)`。
    selected_doc_image: Option<(usize, usize)>,
    /// Word / Excel 右键上下文菜单状态。
    context_menu: Option<ContextMenuState>,
    /// Word 选中文本时弹出的 WPS 浮动迷你工具栏状态。
    doc_mini_toolbar: Option<DocMiniToolbarState>,
    /// Word「字体」设置对话框状态（`Ctrl+D` / 右键「字体(F)...」）。
    doc_font_dialog: Option<DocFontDialogState>,
    /// Word「段落」设置对话框状态（右键「段落(P)...」/ 功能区段落入口）。
    doc_paragraph_dialog: Option<DocParagraphDialogState>,
    /// 「字体」对话框中文字体列表滚动句柄。
    font_dialog_cn_scroll: ScrollHandle,
    /// 「字体」对话框字号列表滚动句柄。
    font_dialog_sz_scroll: ScrollHandle,
    /// Word 格式刷采集的完整段落与字体格式快照。
    doc_format_painter: Option<ParagraphFormatSnapshot>,
    /// Word 中文 IME 拼音组合前暂存的段落原始多 Run 快照（确保组合输入不破坏段内其他局部格式）。
    doc_ime_saved_runs: Option<(usize, Vec<(String, plume_doc::DocFontSettings)>, plume_doc::DocFontSettings)>,
    /// Word 荧光笔最近使用的突出显示颜色（默认黄色）。
    last_doc_highlight: DocHighlightColor,
    /// 未保存关闭标签页 / 退出程序确认模态框状态。
    close_prompt: Option<ClosePrompt>,
    /// 用户已确认放弃未保存变更或已完成全部保存，允许窗口直接关闭。
    force_close_confirmed: bool,
    /// 查找与替换浮动工具栏是否展开（表格/文字双模式共用）。
    doc_find_open: bool,
    /// 查找关键字输入框实体。
    doc_find_input: Entity<PlumeTextInput>,
    /// 替换文本输入框实体。
    doc_replace_input: Entity<PlumeTextInput>,
    /// 查找是否区分大小写。
    doc_find_case_sensitive: bool,
    /// 当前定位到的查找命中序号。
    doc_find_active_match: usize,
    /// 表格批注编辑浮动气泡是否展开。
    sheet_comment_open: bool,
    /// 表格批注输入框实体。
    sheet_comment_input: Entity<PlumeTextInput>,
    /// 状态栏即时提示消息（如保存成功、已撤销、公式插入等）。
    status_hint: String,
    /// 大文件后台异步加载提示文案（非空时在画布顶部展示非阻塞加载进度条）。
    loading_file_label: Option<String>,
    /// 打开损坏、加密或不支持文件失败时的醒目错误提示横幅 `(标题, 详细说明)`。
    open_error_banner: Option<(String, String)>,
    /// 正在后台异步解析的文件规范化路径集合（防止重复并发打开同一大文件）。
    loading_paths: rustc_hash::FxHashSet<String>,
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
        let formula_input = cx.new(|cx| {
            let mut input = PlumeTextInput::new("输入数值、文本或 =公式...", cx);
            input.formula_highlight = true;
            input.intercept_up_down = true;
            input
        });
        let doc_editor = cx.new(PlumeDocEditor::new);
        let doc_input = cx.new(|cx| {
            let mut input = PlumeTextInput::new("", cx);
            input.font_size_px = 14.0;
            input.multiline = true;
            input.accent_color = rgb(0x1F2329);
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
        let sheet_comment_input = cx.new(|cx| {
            let mut input = PlumeTextInput::new("输入单元格批注内容，Enter 保存...", cx);
            input.font_size_px = 12.0;
            input.multiline = true;
            input.accent_color = rgb(0x1D6F42);
            input
        });
        let custom_color_input = cx.new(|cx| {
            let mut input = PlumeTextInput::new("#1D6F42", cx);
            input.font_size_px = 11.5;
            input
        });
        let formula_dialog_search = cx.new(|cx| {
            let mut input =
                PlumeTextInput::new("输入函数名或中文关键词搜索（如 SUM / 求和 / 查找）...", cx);
            input.font_size_px = 12.0;
            input
        });

        let mut recent_files = load_recent_files();
        let mut tabs: Vec<DocumentTab> = Vec::new();
        let mut deferred_large_files: Vec<PathBuf> = Vec::new();
        let mut initial_status = "就绪".to_string();
        let mut initial_error_banner: Option<(String, String)> = None;
        for path in initial_files {
            let file_size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            match DocumentFormat::from_path(&path) {
                Some(fmt) if fmt.is_spreadsheet() && file_size > 2 * 1024 * 1024 => {
                    deferred_large_files.push(path);
                }
                Some(fmt) if fmt.is_spreadsheet() => match SheetDocument::open(&path) {
                    Ok(doc) => {
                        record_recent_file(&mut recent_files, &path, true);
                        initial_status = format!("已打开 {}", path.display());
                        tabs.push(DocumentTab::Sheet(doc));
                    }
                    Err(e) => {
                        let (title, detail) = Self::classify_open_error(&path, &e.to_string());
                        initial_status = format!("{title}：{detail}");
                        initial_error_banner = Some((title, detail));
                    }
                },
                Some(fmt) if fmt.is_word() => match WordDocument::open(&path) {
                    Ok(doc) => {
                        record_recent_file(&mut recent_files, &path, false);
                        initial_status = format!("已打开 {}", path.display());
                        tabs.push(DocumentTab::Doc(doc));
                    }
                    Err(e) => {
                        let (title, detail) = Self::classify_open_error(&path, &e.to_string());
                        initial_status = format!("{title}：{detail}");
                        initial_error_banner = Some((title, detail));
                    }
                },
                _ => {
                    let (title, detail) = Self::classify_open_error(&path, "不支持的文件格式");
                    initial_status = format!("{title}：{detail}");
                    initial_error_banner = Some((title, detail));
                }
            }
        }

        // 无命令行传入文件时默认进入简洁 WPS「首页」（不自动创建示例表格/示例文档）
        let active_tab = if tabs.is_empty() { None } else { Some(0) };

        let initial_formula = match tabs.first() {
            Some(DocumentTab::Sheet(s)) => s.active_formula_bar_text(),
            _ => String::new(),
        };

        formula_input.update(cx, |input, cx| {
            input.set_text(initial_formula, Some(window), cx);
        });

        // 订阅公式栏 / 单元格原位输入框事件（含自动补全上下选择/Tab 补全、F4 切换 $ 绝对引用与点击同步）
        let sub_formula = cx.subscribe_in(
            &formula_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed(_) => {
                    this.formula_ac_index = 0;
                    this.formula_point_anchor = None;
                    this.formula_point_span = None;
                    cx.notify();
                }
                TextInputEvent::Focused => {
                    if let Some(DocumentTab::Sheet(s)) = this.current_tab() {
                        this.editing_coord = s.active_cell;
                    }
                    cx.notify();
                }
                TextInputEvent::Submitted(val) => {
                    this.commit_active_cell_input(val.clone(), 1, 0, window, cx);
                }
                TextInputEvent::TabSubmitted { value, shift } => {
                    let cursor = this.formula_input.read(cx).cursor_offset();
                    if !*shift
                        && let Some((ps, pe, list)) = suggest_formula_functions_at(value, cursor)
                        && let Some(item) = list
                            .get(this.formula_ac_index.min(list.len().saturating_sub(1)))
                            .or_else(|| list.first())
                    {
                        this.apply_formula_suggestion_at(ps, pe, item.name, window, cx);
                        return;
                    }
                    let dc = if *shift { -1 } else { 1 };
                    this.commit_active_cell_input(value.clone(), 0, dc, window, cx);
                }
                TextInputEvent::Cancelled => {
                    this.set_cell_editing(false, cx);
                    this.formula_point_anchor = None;
                    this.formula_point_span = None;
                    this.formula_ac_index = 0;
                    this.sync_formula_bar_from_active_cell(Some(window), cx);
                    window.focus(&this.workspace_focus, cx);
                    cx.notify();
                }
                TextInputEvent::MoveOutUp => {
                    let (txt, cur) = {
                        let inp = this.formula_input.read(cx);
                        (inp.text().to_string(), inp.cursor_offset())
                    };
                    if let Some((_, _, list)) = suggest_formula_functions_at(&txt, cur)
                        && !list.is_empty()
                    {
                        let len = list.len();
                        this.formula_ac_index = (this.formula_ac_index + len - 1) % len;
                        cx.notify();
                    }
                }
                TextInputEvent::MoveOutDown => {
                    let (txt, cur) = {
                        let inp = this.formula_input.read(cx);
                        (inp.text().to_string(), inp.cursor_offset())
                    };
                    if let Some((_, _, list)) = suggest_formula_functions_at(&txt, cur)
                        && !list.is_empty()
                    {
                        this.formula_ac_index = (this.formula_ac_index + 1) % list.len();
                        cx.notify();
                    }
                }
                TextInputEvent::CycleRefAbs => {
                    let (txt, cur) = {
                        let inp = this.formula_input.read(cx);
                        (inp.text().to_string(), inp.cursor_offset())
                    };
                    if let Some((next, next_cur)) = cycle_formula_ref_abs_at(&txt, cur) {
                        this.formula_input.update(cx, |inp, cx| {
                            inp.set_text_with_cursor(next, next_cur, Some(window), cx);
                        });
                        this.status_hint = "已切换公式绝对/相对引用模式 (F4)".to_string();
                        cx.notify();
                    }
                }
                TextInputEvent::BackspaceAtStart => {}
                TextInputEvent::Undo => {
                    let cur_txt = this.formula_input.read(cx).text().to_string();
                    let orig_txt = match this.current_tab() {
                        Some(DocumentTab::Sheet(s)) => s.active_formula_bar_text(),
                        _ => String::new(),
                    };
                    if this.cell_editing && cur_txt != orig_txt {
                        this.set_cell_editing(false, cx);
                        this.formula_point_anchor = None;
                        this.formula_point_span = None;
                        this.sync_formula_bar_from_active_cell(Some(window), cx);
                        window.focus(&this.workspace_focus, cx);
                        this.status_hint = "已取消当前单元格编辑".to_string();
                        cx.notify();
                    } else {
                        this.set_cell_editing(false, cx);
                        this.undo_action(window, cx);
                        window.focus(&this.workspace_focus, cx);
                    }
                }
                TextInputEvent::Redo => {
                    this.set_cell_editing(false, cx);
                    this.redo_action(window, cx);
                    window.focus(&this.workspace_focus, cx);
                }
            },
        );

        // 订阅 Word 整篇文档连续直接编辑器事件
        let sub_doc_editor = cx.subscribe_in(
            &doc_editor,
            window,
            |this, _, event: &DocEditorEvent, window, cx| {
                this.handle_doc_editor_event(event.clone(), window, cx);
            },
        );

        // 订阅 Word 嵌入式表格单元格原位编辑器事件（支持 Enter 确认与 Tab/Shift+Tab 切格）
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
                TextInputEvent::TabSubmitted { value, shift } => {
                    this.handle_doc_editor_tab(value.clone(), *shift, window, cx);
                }
                TextInputEvent::Cancelled => {
                    let cur_val = this.doc_input.read(cx).text().to_string();
                    this.commit_active_doc_editor(cur_val, window, cx);
                }
                TextInputEvent::BackspaceAtStart
                | TextInputEvent::MoveOutUp
                | TextInputEvent::MoveOutDown
                | TextInputEvent::CycleRefAbs
                | TextInputEvent::Focused => {}
                TextInputEvent::Undo => {
                    let cur_val = this.doc_input.read(cx).text().to_string();
                    this.commit_active_doc_editor(cur_val, window, cx);
                    this.undo_action(window, cx);
                }
                TextInputEvent::Redo => {
                    let cur_val = this.doc_input.read(cx).text().to_string();
                    this.commit_active_doc_editor(cur_val, window, cx);
                    this.redo_action(window, cx);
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
                TextInputEvent::BackspaceAtStart
                | TextInputEvent::MoveOutUp
                | TextInputEvent::MoveOutDown
                | TextInputEvent::Undo
                | TextInputEvent::Redo
                | TextInputEvent::CycleRefAbs
                | TextInputEvent::Focused => {}
            },
        );

        // 订阅 Word/Sheet 共用查找框与替换框事件
        let sub_doc_find = cx.subscribe_in(
            &doc_find_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed(_) => {
                    this.doc_find_active_match = 0;
                    if matches!(this.current_tab(), Some(DocumentTab::Sheet(_))) {
                        this.sheet_find_step(0, window, cx);
                    } else {
                        this.sync_doc_find_focus_paragraph(cx);
                        cx.notify();
                    }
                }
                TextInputEvent::Submitted(_) => {
                    if matches!(this.current_tab(), Some(DocumentTab::Sheet(_))) {
                        this.sheet_find_step(1, window, cx);
                    } else {
                        this.doc_find_step(1, cx);
                    }
                }
                TextInputEvent::TabSubmitted { .. } => {
                    let h = this.doc_replace_input.focus_handle(cx);
                    window.focus(&h, cx);
                }
                TextInputEvent::Cancelled => {
                    this.doc_find_open = false;
                    if matches!(this.current_tab(), Some(DocumentTab::Doc(_))) {
                        this.focus_doc_editor(window, cx);
                    } else {
                        window.focus(&this.workspace_focus, cx);
                    }
                    cx.notify();
                }
                TextInputEvent::BackspaceAtStart
                | TextInputEvent::MoveOutUp
                | TextInputEvent::MoveOutDown
                | TextInputEvent::CycleRefAbs
                | TextInputEvent::Focused => {}
                TextInputEvent::Undo => this.undo_action(window, cx),
                TextInputEvent::Redo => this.redo_action(window, cx),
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
                    if matches!(this.current_tab(), Some(DocumentTab::Sheet(_))) {
                        this.sheet_replace_current(window, cx);
                    } else {
                        this.doc_replace_current(cx);
                    }
                }
                TextInputEvent::TabSubmitted { .. } => {
                    let h = this.doc_find_input.focus_handle(cx);
                    window.focus(&h, cx);
                }
                TextInputEvent::Cancelled => {
                    this.doc_find_open = false;
                    if matches!(this.current_tab(), Some(DocumentTab::Doc(_))) {
                        this.focus_doc_editor(window, cx);
                    } else {
                        window.focus(&this.workspace_focus, cx);
                    }
                    cx.notify();
                }
                TextInputEvent::BackspaceAtStart
                | TextInputEvent::MoveOutUp
                | TextInputEvent::MoveOutDown
                | TextInputEvent::CycleRefAbs
                | TextInputEvent::Focused => {}
                TextInputEvent::Undo => this.undo_action(window, cx),
                TextInputEvent::Redo => this.redo_action(window, cx),
            },
        );
        let sub_sheet_comment = cx.subscribe_in(
            &sheet_comment_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed(_) => {
                    cx.notify();
                }
                TextInputEvent::Submitted(val) => {
                    this.commit_sheet_comment(val.clone(), window, cx);
                }
                TextInputEvent::TabSubmitted { value, .. } => {
                    this.commit_sheet_comment(value.clone(), window, cx);
                }
                TextInputEvent::Cancelled => {
                    this.sheet_comment_open = false;
                    window.focus(&this.workspace_focus, cx);
                    cx.notify();
                }
                TextInputEvent::BackspaceAtStart
                | TextInputEvent::MoveOutUp
                | TextInputEvent::MoveOutDown
                | TextInputEvent::Undo
                | TextInputEvent::Redo
                | TextInputEvent::CycleRefAbs
                | TextInputEvent::Focused => {}
            },
        );
        // 订阅调色板自定义 HEX 色值输入框事件
        let sub_custom_color = cx.subscribe_in(
            &custom_color_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed(_) => {
                    cx.notify();
                }
                TextInputEvent::Submitted(val) => {
                    this.apply_custom_hex_color(val, window, cx);
                }
                TextInputEvent::Cancelled => {
                    this.ribbon_popup = None;
                    this.restore_primary_focus(window, cx);
                    cx.notify();
                }
                TextInputEvent::TabSubmitted { .. }
                | TextInputEvent::BackspaceAtStart
                | TextInputEvent::MoveOutUp
                | TextInputEvent::MoveOutDown
                | TextInputEvent::Undo
                | TextInputEvent::Redo
                | TextInputEvent::CycleRefAbs
                | TextInputEvent::Focused => {}
            },
        );
        // 订阅「插入函数」向导搜索框事件
        let sub_formula_dialog = cx.subscribe_in(
            &formula_dialog_search,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed(q) => {
                    if let Some(first) =
                        search_formula_functions(q, this.formula_dialog_category).first()
                    {
                        this.formula_dialog_selected = first.name;
                    }
                    cx.notify();
                }
                TextInputEvent::Submitted(_) => {
                    let q = this.formula_dialog_search.read(cx).text().to_string();
                    let list = search_formula_functions(&q, this.formula_dialog_category);
                    let target = list
                        .iter()
                        .find(|f| f.name == this.formula_dialog_selected)
                        .or_else(|| list.first())
                        .map(|f| f.name);
                    if let Some(name) = target {
                        this.insert_formula_function_call(name, window, cx);
                    }
                }
                TextInputEvent::Cancelled => {
                    this.formula_dialog_open = false;
                    this.restore_primary_focus(window, cx);
                    cx.notify();
                }
                TextInputEvent::TabSubmitted { .. }
                | TextInputEvent::BackspaceAtStart
                | TextInputEvent::MoveOutUp
                | TextInputEvent::MoveOutDown
                | TextInputEvent::Undo
                | TextInputEvent::Redo
                | TextInputEvent::CycleRefAbs
                | TextInputEvent::Focused => {}
            },
        );

        let wal_path = default_wal_journal_path();
        let wal = WalJournal::open(&wal_path).ok();
        let pending_wal_recovery = wal
            .as_ref()
            .and_then(|w| w.read_all().ok())
            .unwrap_or_default();
        let wal_entry_count = pending_wal_recovery.len();

        // 拦截系统级窗口关闭（Alt+F4 / 任务栏关闭 / WM_CLOSE），若存在未保存文档则弹出中文退出确认
        let ws_for_close = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            ws_for_close
                .update(cx, |this, cx| this.handle_window_should_close(window, cx))
                .unwrap_or(true)
        });

        // 若命令行传入超大电子表格（> 2 MB），窗口先以冷启动毫秒级展示，随后立即在后台线程异步加载
        if !deferred_large_files.is_empty() {
            let ws_for_deferred = cx.entity().downgrade();
            window
                .spawn(cx, async move |cx| {
                    let _ = ws_for_deferred.update_in(cx, |this, window, cx| {
                        for p in deferred_large_files {
                            this.open_file_from_path(p, window, cx);
                        }
                    });
                })
                .detach();
        }

        // 若启动首个标签即文字文档，立即同步段落并默认进入直接可键入状态
        if let Some(DocumentTab::Doc(doc)) = tabs.first() {
            let texts: Vec<String> = (0..doc.state.paragraph_count())
                .map(|i| doc.state.paragraph_text(i))
                .collect();
            doc_editor.update(cx, |ed, cx| {
                ed.sync_from_paragraphs(
                    texts,
                    Some(plume_doc::DocRange::default()),
                    Some(window),
                    cx,
                );
            });
            let dh = doc_editor.focus_handle(cx);
            window.focus(&dh, cx);
        } else {
            window.focus(&workspace_focus, cx);
        }

        Self {
            workspace_focus,
            tabs,
            active_tab,
            recent_files,
            home_recent_filter: RecentFilter::All,
            next_untitled_seq: 1,
            appearance: AppearanceTheme::Light,
            ribbon_tab: RibbonTab::Home,
            ribbon_collapsed: false,
            file_menu_open: false,
            ribbon_popup: None,
            recent_fonts: vec!["SimSun".to_string(), "Microsoft YaHei".to_string()],
            system_fonts: Vec::new(),
            last_fill_color: ColorRgb::from_u32_rgb(0xFFFF00),
            last_text_color: ColorRgb::from_u32_rgb(0xC00000),
            custom_color_input,
            ribbon_popup_scroll: ScrollHandle::new(),
            formula_menu: None,
            formula_menu_scroll: ScrollHandle::new(),
            formula_dialog_open: false,
            formula_dialog_category: Some(FunctionCategory::Common),
            formula_dialog_selected: "SUM",
            formula_dialog_search,
            formula_dialog_scroll: ScrollHandle::new(),
            recent_functions: vec!["SUM", "AVERAGE", "IF", "COUNT", "MAX", "SUMIF"],
            formula_ac_index: 0,
            formula_point_anchor: None,
            formula_point_span: None,
            task_pane: None,
            formula_input,
            doc_editor,
            doc_input,
            cell_editing: false,
            editing_coord: CellCoord::new(2, 4),
            grid_dragging: false,
            h_scroll_drag: None,
            v_scroll_drag: None,
            resizing_col: None,
            resizing_row: None,
            resize_guide: None,
            grid_hover_cursor: None,
            fill_dragging: false,
            fill_preview: None,
            format_painter: None,
            format_painter_locked: false,
            filter_popup_col: None,
            filter_popup_scroll: ScrollHandle::new(),
            task_pane_scroll: ScrollHandle::new(),
            doc_tabs_scroll: ScrollHandle::new(),
            sheet_tabs_scroll: ScrollHandle::new(),
            sheet_rename_input,
            renaming_sheet_idx: None,
            grid_layout: Rc::new(RefCell::new(GridLayoutSnapshot::default())),
            doc_editing_table_cell: None,
            selected_doc_image: None,
            context_menu: None,
            doc_mini_toolbar: None,
            doc_font_dialog: None,
            doc_paragraph_dialog: None,
            font_dialog_cn_scroll: ScrollHandle::new(),
            font_dialog_sz_scroll: ScrollHandle::new(),
            doc_format_painter: None,
            doc_ime_saved_runs: None,
            last_doc_highlight: DocHighlightColor::Yellow,
            close_prompt: None,
            force_close_confirmed: false,
            doc_find_open: false,
            doc_find_input,
            doc_replace_input,
            doc_find_case_sensitive: false,
            doc_find_active_match: 0,
            sheet_comment_open: false,
            sheet_comment_input,
            status_hint: initial_status,
            loading_file_label: None,
            open_error_banner: initial_error_banner,
            loading_paths: rustc_hash::FxHashSet::default(),
            wal,
            wal_entry_count,
            pending_wal_recovery,
            startup_ms,
            _subscriptions: vec![
                sub_formula,
                sub_doc_editor,
                sub_doc,
                sub_sheet_rename,
                sub_doc_find,
                sub_doc_replace,
                sub_sheet_comment,
                sub_custom_color,
                sub_formula_dialog,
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
                "doc_edit" => {
                    if let (Some(para), Some(txt)) = (
                        rec.payload.get("para").and_then(|v| v.as_u64()),
                        rec.payload.get("text").and_then(|v| v.as_str()),
                    ) {
                        let target_idx = self
                            .tabs
                            .iter()
                            .position(|t| matches!(t, DocumentTab::Doc(d) if d.title == rec.doc_id))
                            .or_else(|| {
                                self.tabs
                                    .iter()
                                    .position(|t| matches!(t, DocumentTab::Doc(_)))
                            });
                        if let Some(idx) = target_idx
                            && let Some(DocumentTab::Doc(doc)) = self.tabs.get_mut(idx)
                            && doc.commit_paragraph_text(para as usize, txt).is_ok()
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

        // 恢复完成后自动归档清空旧 WAL 队列，避免重复提示
        if let Some(wal) = self.wal.as_mut() {
            let _ = wal.checkpoint_clear();
        }
        self.wal_entry_count = 0;

        self.sync_formula_bar_from_active_cell(Some(window), cx);
        self.sync_doc_editor_from_active_doc(None, Some(window), cx);
        self.status_hint = if replayed > 0 {
            format!("已完成 WAL 自动恢复（成功重放 {replayed} 项未保存变更）")
        } else {
            "已清理上次旧会话的备份日志".to_string()
        };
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

    /// 返回当前激活文档引用（处于「首页」或无已打开文档时返回 `None`）。
    fn current_tab(&self) -> Option<&DocumentTab> {
        let idx = self.active_tab?;
        self.tabs.get(idx)
    }

    /// 返回当前激活文档可变引用（处于「首页」或无已打开文档时返回 `None`）。
    fn current_tab_mut(&mut self) -> Option<&mut DocumentTab> {
        let idx = self.active_tab?;
        self.tabs.get_mut(idx)
    }

    /// 返回当前模式与对应色板（无激活文档时返回 `OfficeMode::Home`，并叠加全局外观主题）。
    fn current_theme(&self) -> (OfficeMode, OfficeTheme) {
        let mode = self
            .current_tab()
            .map(DocumentTab::mode)
            .unwrap_or(OfficeMode::Home);
        (
            mode,
            OfficeTheme::for_mode_and_appearance(mode, self.appearance),
        )
    }

    /// 切换全局应用外观主题（标准浅色 / 护眼模式 / 夜间模式，覆盖首页、表格、文字与全部功能区浮层）。
    pub(super) fn set_appearance_theme(
        &mut self,
        next: AppearanceTheme,
        cx: &mut Context<Self>,
    ) {
        self.appearance = next;
        self.status_hint = match next {
            AppearanceTheme::Light => "已切换全局外观为「标准浅色模式」".to_string(),
            AppearanceTheme::EyeCare => {
                "已开启全局「护眼模式」（低蓝光豆沙绿覆盖全部界面与文档）".to_string()
            }
            AppearanceTheme::Dark => {
                "已开启全局「夜间深色模式」（覆盖全部界面、表格与文档）".to_string()
            }
        };
        cx.notify();
    }

    /// 记录一条本地 WAL 变更日志。
    fn record_wal(&mut self, op: &str, payload: serde_json::Value) {
        let doc_id = self
            .current_tab()
            .map(|t| t.title().to_string())
            .unwrap_or_else(|| "PlumeOffice".to_string());
        if let Some(wal) = self.wal.as_mut()
            && wal.append(doc_id, op, payload).is_ok()
        {
            self.wal_entry_count += 1;
        }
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
            .key_context("PlumeWorkspace")
            .track_focus(&self.workspace_focus)
            .on_action(cx.listener(|this, _: &WsUndo, w, cx| this.undo_action(w, cx)))
            .on_action(cx.listener(|this, _: &WsRedo, w, cx| this.redo_action(w, cx)))
            .on_action(cx.listener(|this, _: &WsSave, w, cx| {
                this.flush_pending_inline_edits(w, cx);
                this.save_action(false, cx);
            }))
            .on_action(cx.listener(|this, _: &WsSaveAs, w, cx| {
                this.flush_pending_inline_edits(w, cx);
                this.save_action(true, cx);
            }))
            .on_action(cx.listener(|this, _: &WsOpen, w, cx| this.open_file_action(w, cx)))
            .on_action(cx.listener(|this, _: &WsCloseTab, w, cx| {
                if let Some(idx) = this.active_tab {
                    this.request_close_tab(idx, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &WsCopy, _, cx| this.copy_action(cx)))
            .on_action(cx.listener(|this, _: &WsCut, w, cx| this.cut_action(w, cx)))
            .on_action(cx.listener(|this, _: &WsPaste, w, cx| this.paste_action(w, cx)))
            .on_action(cx.listener(|this, _: &WsSelectAll, w, cx| this.select_all_action(w, cx)))
            .on_action(cx.listener(|this, _: &WsBold, w, cx| this.toggle_bold_shortcut(w, cx)))
            .on_action(cx.listener(|this, _: &WsItalic, w, cx| this.toggle_italic_shortcut(w, cx)))
            .on_action(cx.listener(|this, _: &WsUnderline, w, cx| this.toggle_underline_shortcut(w, cx)))
            .on_action(cx.listener(|this, _: &WsFind, w, cx| this.open_doc_find_bar(false, w, cx)))
            .on_action(cx.listener(|this, _: &WsReplace, w, cx| this.open_doc_find_bar(true, w, cx)))
            .on_action(cx.listener(|this, _: &WsFontDialog, w, cx| {
                if matches!(this.current_tab(), Some(DocumentTab::Doc(_))) {
                    this.open_doc_font_dialog(w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &WsHyperlink, w, cx| {
                if matches!(this.current_tab(), Some(DocumentTab::Doc(_))) {
                    this.insert_doc_hyperlink_action(w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &WsNewSheet, w, cx| this.create_new_sheet(false, w, cx)))
            .on_action(cx.listener(|this, _: &WsNewDoc, w, cx| this.create_new_doc(false, w, cx)))
            .on_mouse_move(cx.listener(Self::on_root_scrollbar_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_root_scrollbar_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_root_scrollbar_mouse_up))
            .on_key_down(cx.listener(Self::on_workspace_key_down))
            // 1. 顶部融合标题栏（32px）
            .child(self.render_titlebar(mode, theme, window, cx))
            // 2. 紧凑功能区 Ribbon（~78px，可折叠）
            .child(self.render_ribbon(mode, theme, cx))
            // 3. 快捷工具栏 + 下置文档标签栏（28px）
            .child(self.render_quick_and_doc_tabs(theme, cx))
            // 4. 上下文栏（表格公式栏 / 文字水平标尺）
            .child(self.render_context_bar(theme, cx))
            // 4b. 可选 WAL 崩溃恢复提示条（仅在启动检测到上次未归档备份记录时展示，适配浅色/护眼/夜间）
            .when(!self.pending_wal_recovery.is_empty(), |d| {
                let count = self.pending_wal_recovery.len();
                let (wal_bg, wal_border, wal_fg, wal_icon) = if theme.appearance.is_dark() {
                    (rgb(0x2E271A), rgb(0x854D0E), rgb(0xFDE68A), rgb(0xFBBF24))
                } else {
                    (rgb(0xFFFBEB), rgb(0xFCD34D), rgb(0x92400E), rgb(0xD97706))
                };
                d.child(
                    div()
                        .h(px(30.0))
                        .w_full()
                        .bg(wal_bg)
                        .border_b_1()
                        .border_color(wal_border)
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
                                .text_color(wal_fg)
                                .child(lucide_icon(LucideIcon::RotateCcw, 13.5, wal_icon))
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
            // 4c. 可选大文件后台异步加载提示条（不阻塞主窗口消息循环与多标签页交互）
            .when_some(self.loading_file_label.clone(), |d, label| {
                let (bg, border, fg) = if theme.appearance.is_dark() {
                    (rgb(0x19283B), rgb(0x2D5986), rgb(0xBFDBFE))
                } else {
                    (rgb(0xEFF6FF), rgb(0x93C5FD), rgb(0x1E40AF))
                };
                d.child(
                    div()
                        .h(px(28.0))
                        .w_full()
                        .bg(bg)
                        .border_b_1()
                        .border_color(border)
                        .px_3()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(11.5))
                        .text_color(fg)
                        .child(lucide_icon(LucideIcon::Sparkles, 13.0, fg))
                        .child(label),
                )
            })
            // 4d. 可选文档打开失败错误提示横幅（损坏、加密、安全拦截或格式异常时醒目提示并支持一键关闭）
            .when_some(self.open_error_banner.clone(), |d, (title, detail)| {
                let (bg, border, title_fg, detail_fg, icon_fg) = if theme.appearance.is_dark() {
                    (
                        rgb(0x361B1D),
                        rgb(0x991B1B),
                        rgb(0xFCA5A5),
                        rgb(0xFECACA),
                        rgb(0xF87171),
                    )
                } else {
                    (
                        rgb(0xFEF2F2),
                        rgb(0xFCA5A5),
                        rgb(0x991B1B),
                        rgb(0xB91C1C),
                        rgb(0xDC2626),
                    )
                };
                d.child(
                    div()
                        .min_h(px(34.0))
                        .w_full()
                        .bg(bg)
                        .border_b_1()
                        .border_color(border)
                        .px_3()
                        .py(px(5.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(lucide_icon(LucideIcon::AlertTriangle, 14.5, icon_fg))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(title_fg)
                                        .whitespace_nowrap()
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(11.5))
                                        .text_color(detail_fg)
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(detail),
                                ),
                        )
                        .child(
                            div()
                                .id("open-error-banner-dismiss")
                                .flex_shrink_0()
                                .h(px(22.0))
                                .px(px(8.0))
                                .rounded(px(4.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .text_color(title_fg)
                                .hover(move |s| s.bg(theme.hover_bg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, w, cx| {
                                        w.prevent_default();
                                        this.open_error_banner = None;
                                        cx.notify();
                                    }),
                                )
                                .child(lucide_icon(LucideIcon::X, 12.0, title_fg))
                                .child("关闭"),
                        ),
                )
            })
            // 5 & 6. 核心画布 + 右侧可折叠任务窗格/垂直图标轨（首页模式下隐藏侧栏保持宽敞纯净）
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .child(self.render_main_canvas(theme, window, cx))
                    .when(mode != OfficeMode::Home, |d| {
                        d.child(self.render_right_dock(theme, cx))
                    }),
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
        } else if let Some(param_tip) = self.render_formula_param_tooltip(theme, window, cx) {
            root = root.child(param_tip);
        }

        if let Some(mt) = self.doc_mini_toolbar {
            root = root.child(self.render_doc_mini_toolbar_overlay(mt, theme, window, cx));
        }

        if let Some(popup) = self.ribbon_popup {
            root = root.child(self.render_ribbon_popup_overlay(popup, theme, window, cx));
        }

        if let Some(fmenu) = self.formula_menu {
            root = root.child(self.render_formula_menu_overlay(fmenu, theme, window, cx));
        }

        if let Some(menu) = self.context_menu {
            root = root.child(self.render_context_menu_overlay(menu, theme, window, cx));
        }

        if let Some(ref dlg) = self.doc_font_dialog {
            root = root.child(self.render_doc_font_dialog(dlg, theme, cx));
        }

        if let Some(ref dlg) = self.doc_paragraph_dialog {
            root = root.child(self.render_doc_paragraph_dialog(dlg, theme, cx));
        }

        if self.formula_dialog_open {
            root = root.child(self.render_insert_function_dialog(theme, cx));
        }

        if let Some(prompt) = self.close_prompt {
            root = root.child(self.render_close_confirm_modal(prompt, theme, cx));
        }

        root
    }
}
