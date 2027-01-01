//! Word 与 Excel 全场景 WPS 风格右键上下文菜单以及未保存退出/关闭标签确认模态框。

use gpui::{
    AnyElement, Context, FontWeight, MouseButton, Pixels, Point, Rgba, Window, div, prelude::*, px,
    rgb, rgba,
};
use plume_io::col_to_name;

use crate::icons::{LucideIcon, lucide_icon};
use crate::theme::OfficeTheme;

use super::{DocumentTab, PlumeWorkspace};

/// 右键上下文菜单的目标类型（根据鼠标所在区域自动展示对应 WPS 菜单项）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextMenuKind {
    /// 顶部下置文档标签页右键（关闭当前/其他/左侧/右侧/全部、保存与定位目录）。
    DocTab { tab_idx: usize },
    /// Excel 数据区域单元格右键。
    SheetCell { row: u32, col: u32 },
    /// Excel 顶部列标（A/B/C...）右键。
    SheetColHeader { col: u32 },
    /// Excel 左侧行号（1/2/3...）右键。
    SheetRowHeader { row: u32 },
    /// Excel 底部工作表标签右键。
    SheetTab { sheet_idx: usize },
    /// Word 正文/纸面右键。
    DocBody,
    /// Word 嵌入式表格单元格右键。
    DocTableCell {
        table_idx: usize,
        row: usize,
        col: usize,
    },
    /// Word 纸面内嵌图片右键（缩放、百分比栏宽、对齐、替换与删除）。
    DocImage { para_idx: usize, img_idx: usize },
}

/// 当前打开的右键浮动菜单状态。
#[derive(Debug, Clone, Copy)]
pub struct ContextMenuState {
    pub kind: ContextMenuKind,
    pub position: Point<Pixels>,
}

/// 批量关闭文档标签页的范围定义（用于右键「关闭其他 / 左侧 / 右侧 / 全部」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabCloseScope {
    /// 关闭除指定索引外的所有标签页。
    Others(usize),
    /// 关闭指定索引左侧的所有标签页。
    LeftOf(usize),
    /// 关闭指定索引右侧的所有标签页。
    RightOf(usize),
    /// 关闭所有已打开的文档标签页。
    All,
}

impl TabCloseScope {
    /// 计算在当前标签总数下将被关闭的升序索引集合。
    pub fn target_indices(self, tab_count: usize) -> Vec<usize> {
        match self {
            Self::Others(idx) => (0..tab_count).filter(|&i| i != idx).collect(),
            Self::LeftOf(idx) => (0..idx.min(tab_count)).collect(),
            Self::RightOf(idx) => ((idx + 1).min(tab_count)..tab_count).collect(),
            Self::All => (0..tab_count).collect(),
        }
    }

    /// 返回用于未保存确认对话框的中文动作描述。
    pub fn title_label(self) -> &'static str {
        match self {
            Self::Others(_) => "关闭其他标签页",
            Self::LeftOf(_) => "关闭左侧标签页",
            Self::RightOf(_) => "关闭右侧标签页",
            Self::All => "关闭全部标签页",
        }
    }
}

/// 未保存变更关闭/退出确认模态框类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClosePrompt {
    /// 关闭指定索引的未保存标签页。
    CloseTab(usize),
    /// 批量关闭一批包含未保存修改的文档标签页。
    CloseBatch(TabCloseScope),
    /// 退出整个 Plume Office 窗口（存在一个或多个未保存文档）。
    ExitApp,
}

/// 单条右键菜单项渲染描述符。
enum MenuEntry {
    Item {
        id: &'static str,
        icon: LucideIcon,
        label: String,
        shortcut: &'static str,
        danger: bool,
        disabled: bool,
        handler: Box<dyn Fn(&mut PlumeWorkspace, &mut Window, &mut Context<PlumeWorkspace>)>,
    },
    Separator,
}

impl PlumeWorkspace {
    /// 在指定窗口坐标弹出右键上下文菜单（自动收起其它浮层）。
    pub(super) fn open_context_menu(
        &mut self,
        kind: ContextMenuKind,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.file_menu_open = false;
        self.filter_popup_col = None;
        self.context_menu = Some(ContextMenuState { kind, position });
        cx.notify();
    }

    /// 渲染 Word / Excel 通用 WPS 风格浮动右键菜单（自动防屏幕边缘溢出裁剪）。
    pub(super) fn render_context_menu_overlay(
        &self,
        menu: ContextMenuState,
        theme: OfficeTheme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entries = self.build_context_menu_entries(menu.kind);
        let is_doc_body = matches!(menu.kind, ContextMenuKind::DocBody);
        let menu_w = if is_doc_body { 232.0f32 } else { 216.0f32 };
        let est_h = entries
            .iter()
            .map(|e| match e {
                MenuEntry::Item { .. } => 28.0,
                MenuEntry::Separator => 9.0,
            })
            .sum::<f32>()
            + 12.0;

        let vp = window.viewport_size();
        let vw = f32::from(vp.width).max(320.0);
        let vh = f32::from(vp.height).max(240.0);
        let left = f32::from(menu.position.x)
            .min(vw - menu_w - 8.0)
            .max(6.0);
        // 工作表标签右键需避开底部 26px 标签栏 + 24px 状态栏；Word 正文右键需尽量为联动迷你工具栏留出空间
        let bottom_clearance = match menu.kind {
            ContextMenuKind::SheetTab { .. } => 56.0,
            ContextMenuKind::DocBody => 104.0,
            _ => 32.0,
        };
        let top = f32::from(menu.position.y)
            .min((vh - est_h - bottom_clearance).max(36.0))
            .max(36.0);

        let mut list = div()
            .id("plume-context-menu-card")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(menu_w))
            .bg(theme.surface_white)
            .border_1()
            .border_color(theme.border_subtle)
            .rounded(px(6.0))
            .shadow_lg()
            .p(px(4.0))
            .flex()
            .flex_col()
            .gap(px(1.0))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                cx.stop_propagation();
                window.prevent_default();
            })
            .on_mouse_down(MouseButton::Right, |_, window, cx| {
                cx.stop_propagation();
                window.prevent_default();
            });

        for entry in entries {
            match entry {
                MenuEntry::Separator => {
                    list = list.child(div().h(px(1.0)).w_full().bg(theme.border_subtle).my(px(3.0)));
                }
                MenuEntry::Item {
                    id,
                    icon,
                    label,
                    shortcut,
                    danger,
                    disabled,
                    handler,
                } => {
                    let danger_fg: Rgba = if theme.appearance.is_dark() {
                        rgb(0xF87171)
                    } else {
                        rgb(0xC62828)
                    };
                    let danger_hover = if theme.appearance.is_dark() {
                        rgba(0xF8717126)
                    } else {
                        rgb(0xFDECEA)
                    };
                    let fg: Rgba = if disabled {
                        theme.text_muted
                    } else if danger {
                        danger_fg
                    } else {
                        theme.text_primary
                    };
                    let icon_fg: Rgba = if disabled {
                        theme.text_muted
                    } else if danger {
                        danger_fg
                    } else {
                        theme.text_secondary
                    };
                    let row = div()
                        .id(id)
                        .h(px(27.0))
                        .px(px(8.0))
                        .rounded(px(4.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .text_size(px(11.5))
                        .text_color(fg)
                        .when(!disabled, |d| {
                            d.cursor_pointer()
                                .hover(move |s| {
                                    s.bg(if danger {
                                        danger_hover
                                    } else {
                                        theme.hover_bg
                                    })
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, w, cx| {
                                        cx.stop_propagation();
                                        w.prevent_default();
                                        this.context_menu = None;
                                        handler(this, w, cx);
                                        if matches!(this.current_tab(), Some(DocumentTab::Doc(_)))
                                            && this.doc_editing_table_cell.is_none()
                                            && !this.doc_find_open
                                            && this.doc_font_dialog.is_none()
                                            && this.doc_paragraph_dialog.is_none()
                                            && this.close_prompt.is_none()
                                        {
                                            this.focus_doc_editor(w, cx);
                                        }
                                    }),
                                )
                        })
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(lucide_icon(icon, 13.0, icon_fg))
                                .child(label),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme.text_muted)
                                .child(shortcut),
                        );
                    list = list.child(row);
                }
            }
        }

        // 全屏透明点击捕获层：阻断底层画布鼠标与滚轮穿透，点击菜单外部即刻关闭菜单
        let mut backdrop = div()
            .id("plume-context-menu-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.context_menu = None;
                    this.restore_primary_focus(w, cx);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, w, cx| {
                    this.context_menu = None;
                    this.restore_primary_focus(w, cx);
                    cx.notify();
                }),
            )
            .child(list);

        // 复刻 WPS 截图 2：Word 正文右键菜单下方（或贴底时上方）联动呈现紧凑迷你格式工具栏
        if is_doc_body {
            let mt_w = 266.0f32;
            let mt_h = 64.0f32;
            let mt_left = left.min((vw - mt_w - 8.0).max(6.0)).max(6.0);
            let below_y = top + est_h + 8.0;
            let mt_top = if below_y + mt_h <= vh - 28.0 {
                below_y
            } else {
                (top - mt_h - 8.0).max(36.0)
            };
            let mini_card = self.build_doc_mini_toolbar_card(false, None, mt_left, mt_top, theme, cx);
            backdrop = backdrop.child(
                div()
                    .id("plume-context-mini-toolbar")
                    .absolute()
                    .left(px(mt_left))
                    .top(px(mt_top))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, w, cx| {
                        cx.stop_propagation();
                        w.prevent_default();
                    })
                    .child(mini_card),
            );
        }

        backdrop.into_any_element()
    }

    /// 构造各类右键场景对应的 WPS 菜单项列表。
    fn build_context_menu_entries(&self, kind: ContextMenuKind) -> Vec<MenuEntry> {
        fn item(
            id: &'static str,
            icon: LucideIcon,
            label: impl Into<String>,
            shortcut: &'static str,
            danger: bool,
            f: impl Fn(&mut PlumeWorkspace, &mut Window, &mut Context<PlumeWorkspace>) + 'static,
        ) -> MenuEntry {
            MenuEntry::Item {
                id,
                icon,
                label: label.into(),
                shortcut,
                danger,
                disabled: false,
                handler: Box::new(f),
            }
        }

        fn item_state(
            id: &'static str,
            icon: LucideIcon,
            label: impl Into<String>,
            shortcut: &'static str,
            danger: bool,
            disabled: bool,
            f: impl Fn(&mut PlumeWorkspace, &mut Window, &mut Context<PlumeWorkspace>) + 'static,
        ) -> MenuEntry {
            MenuEntry::Item {
                id,
                icon,
                label: label.into(),
                shortcut,
                danger,
                disabled,
                handler: Box::new(f),
            }
        }

        match kind {
            ContextMenuKind::DocTab { tab_idx } => {
                let total = self.tabs.len();
                let has_others = total > 1;
                let has_left = tab_idx > 0 && total > 1;
                let has_right = tab_idx + 1 < total;
                let disk_path = self.tabs.get(tab_idx).and_then(|t| t.file_path().cloned());
                let has_disk_path = disk_path.is_some();
                let path_for_copy = disk_path.clone();
                let path_for_reveal = disk_path;

                vec![
                    item("cm-dt-close", LucideIcon::X, "关闭当前标签", "Ctrl+W", false, move |this, w, cx| {
                        this.request_close_tab(tab_idx, w, cx);
                    }),
                    item_state(
                        "cm-dt-close-others",
                        LucideIcon::X,
                        "关闭其他标签",
                        "",
                        false,
                        !has_others,
                        move |this, w, cx| {
                            this.request_close_tabs_scope(TabCloseScope::Others(tab_idx), w, cx);
                        },
                    ),
                    item_state(
                        "cm-dt-close-left",
                        LucideIcon::ChevronLeft,
                        "关闭左侧标签",
                        "",
                        false,
                        !has_left,
                        move |this, w, cx| {
                            this.request_close_tabs_scope(TabCloseScope::LeftOf(tab_idx), w, cx);
                        },
                    ),
                    item_state(
                        "cm-dt-close-right",
                        LucideIcon::ChevronRight,
                        "关闭右侧标签",
                        "",
                        false,
                        !has_right,
                        move |this, w, cx| {
                            this.request_close_tabs_scope(TabCloseScope::RightOf(tab_idx), w, cx);
                        },
                    ),
                    item("cm-dt-close-all", LucideIcon::Trash2, "关闭全部标签", "", true, |this, w, cx| {
                        this.request_close_tabs_scope(TabCloseScope::All, w, cx);
                    }),
                    MenuEntry::Separator,
                    item("cm-dt-save", LucideIcon::Save, "保存该文档", "Ctrl+S", false, move |this, w, cx| {
                        if this.active_tab == Some(tab_idx) {
                            this.flush_pending_inline_edits(w, cx);
                        }
                        let _ = this.save_tab_at(tab_idx, false, cx);
                        cx.notify();
                    }),
                    item_state(
                        "cm-dt-copy-path",
                        LucideIcon::Copy,
                        "复制文件路径",
                        "",
                        false,
                        !has_disk_path,
                        move |this, _, cx| {
                            if let Some(ref p) = path_for_copy {
                                let text = p.display().to_string();
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                                this.status_hint = format!("已复制路径：{text}");
                                cx.notify();
                            }
                        },
                    ),
                    item_state(
                        "cm-dt-reveal-dir",
                        LucideIcon::FolderOpen,
                        "打开所在文件夹",
                        "",
                        false,
                        !has_disk_path,
                        move |this, _, cx| {
                            if let Some(ref p) = path_for_reveal {
                                #[cfg(windows)]
                                {
                                    let _ = std::process::Command::new("explorer.exe")
                                        .arg(format!("/select,{}", p.display()))
                                        .spawn();
                                }
                                this.status_hint = format!("已在资源管理器定位 {}", p.display());
                                cx.notify();
                            }
                        },
                    ),
                ]
            }
            ContextMenuKind::SheetCell { row, col } => {
                let (is_merged, wrap_on, has_filter, has_comment) = match self.current_tab() {
                    Some(DocumentTab::Sheet(s)) => (
                        s.is_active_merged(),
                        s.active_cell_style().wrap_text,
                        s.auto_filter().is_some(),
                        s.state.cell_comment(s.active_sheet, row, col).is_some(),
                    ),
                    _ => (false, false, false, false),
                };

                let mut v = vec![
                    item("cm-sh-cut", LucideIcon::Scissors, "剪切", "Ctrl+X", false, |this, w, cx| {
                        this.cut_action(w, cx);
                    }),
                    item("cm-sh-copy", LucideIcon::Copy, "复制", "Ctrl+C", false, |this, _, cx| {
                        this.copy_action(cx);
                    }),
                    item(
                        "cm-sh-paste",
                        LucideIcon::ClipboardPaste,
                        "粘贴",
                        "Ctrl+V",
                        false,
                        |this, w, cx| this.paste_action(w, cx),
                    ),
                    MenuEntry::Separator,
                    item("cm-sh-ins-row", LucideIcon::Rows3, "在上方插入行", "", false, |this, w, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            match s.insert_row_at_active() {
                                Ok(()) => this.status_hint = "已在上方插入新行".to_string(),
                                Err(e) => this.status_hint = format!("插入行失败: {e}"),
                            }
                        }
                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                        cx.notify();
                    }),
                    item("cm-sh-ins-col", LucideIcon::Columns3, "在左侧插入列", "", false, |this, w, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            match s.insert_col_at_active() {
                                Ok(()) => this.status_hint = "已在左侧插入新列".to_string(),
                                Err(e) => this.status_hint = format!("插入列失败: {e}"),
                            }
                        }
                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                        cx.notify();
                    }),
                    item("cm-sh-del-row", LucideIcon::Trash2, "删除整行", "", true, |this, w, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            match s.delete_active_row() {
                                Ok(()) => this.status_hint = "已删除当前行".to_string(),
                                Err(e) => this.status_hint = format!("删除行失败: {e}"),
                            }
                        }
                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                        cx.notify();
                    }),
                    item("cm-sh-del-col", LucideIcon::Trash2, "删除整列", "", true, |this, w, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            match s.delete_active_col() {
                                Ok(()) => this.status_hint = "已删除当前列".to_string(),
                                Err(e) => this.status_hint = format!("删除列失败: {e}"),
                            }
                        }
                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                        cx.notify();
                    }),
                    item("cm-sh-clear", LucideIcon::Eraser, "清除内容", "Del", false, |this, w, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            let _ = s.clear_selection();
                        }
                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                        this.status_hint = "已清除选区内容".to_string();
                        cx.notify();
                    }),
                    MenuEntry::Separator,
                    item(
                        "cm-sh-merge",
                        LucideIcon::TableCellsMerge,
                        if is_merged { "取消合并单元格" } else { "合并居中" },
                        "",
                        false,
                        |this, w, cx| {
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                match s.toggle_merge_center() {
                                    Ok(true) => this.status_hint = "已合并居中选中区域".to_string(),
                                    Ok(false) => this.status_hint = "已取消合并单元格".to_string(),
                                    Err(e) => this.status_hint = format!("合并失败: {e}"),
                                }
                            }
                            this.sync_formula_bar_from_active_cell(Some(w), cx);
                            cx.notify();
                        },
                    ),
                    item(
                        "cm-sh-wrap",
                        LucideIcon::WrapText,
                        if wrap_on { "取消自动换行" } else { "自动换行" },
                        "",
                        false,
                        |this, _, cx| {
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                let _ = s.toggle_wrap_text();
                            }
                            cx.notify();
                        },
                    ),
                    item(
                        "cm-sh-autofit",
                        LucideIcon::Columns3,
                        format!("自适应 {} 列宽", col_to_name(col)),
                        "",
                        false,
                        move |this, _, cx| {
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                let fw = s.state.auto_fit_col_width(s.active_sheet, col);
                                this.status_hint =
                                    format!("已自适应 {} 列宽为 {:.0} px", col_to_name(col), fw);
                            }
                            cx.notify();
                        },
                    ),
                    MenuEntry::Separator,
                    item("cm-sh-sort-asc", LucideIcon::ArrowDownAZ, "升序排序 (A-Z)", "", false, |this, w, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut()
                            && let Ok(n) = s.sort_active_column(true)
                        {
                            this.status_hint = format!("已升序排序（变更 {n} 格）");
                        }
                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                        cx.notify();
                    }),
                    item("cm-sh-sort-desc", LucideIcon::ArrowDownZA, "降序排序 (Z-A)", "", false, |this, w, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut()
                            && let Ok(n) = s.sort_active_column(false)
                        {
                            this.status_hint = format!("已降序排序（变更 {n} 格）");
                        }
                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                        cx.notify();
                    }),
                    item(
                        "cm-sh-filter",
                        LucideIcon::Filter,
                        if has_filter { "关闭自动筛选" } else { "开启自动筛选" },
                        "",
                        false,
                        |this, _, cx| {
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                let on = s.toggle_auto_filter();
                                this.filter_popup_col = None;
                                this.status_hint = if on {
                                    "已开启自动筛选".to_string()
                                } else {
                                    "已关闭自动筛选".to_string()
                                };
                            }
                            cx.notify();
                        },
                    ),
                    item(
                        "cm-sh-comment",
                        LucideIcon::MessageSquarePlus,
                        if has_comment { "编辑批注" } else { "新建批注" },
                        "",
                        false,
                        |this, w, cx| this.open_sheet_comment_editor(w, cx),
                    ),
                ];
                if has_comment {
                    v.push(item(
                        "cm-sh-del-comment",
                        LucideIcon::Trash2,
                        "删除批注",
                        "",
                        true,
                        move |this, _, cx| {
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                s.state.delete_cell_comment(s.active_sheet, row, col);
                                this.status_hint = "已删除单元格批注".to_string();
                            }
                            cx.notify();
                        },
                    ));
                }
                v
            }

            ContextMenuKind::SheetColHeader { col } => {
                let col_name = col_to_name(col);
                vec![
                    item("cm-col-cut", LucideIcon::Scissors, "剪切整列", "Ctrl+X", false, |this, w, cx| {
                        this.cut_action(w, cx);
                    }),
                    item("cm-col-copy", LucideIcon::Copy, "复制整列", "Ctrl+C", false, |this, _, cx| {
                        this.copy_action(cx);
                    }),
                    item("cm-col-paste", LucideIcon::ClipboardPaste, "粘贴", "Ctrl+V", false, |this, w, cx| {
                        this.paste_action(w, cx);
                    }),
                    MenuEntry::Separator,
                    item(
                        "cm-col-ins",
                        LucideIcon::Columns3,
                        format!("在 {col_name} 列左侧插入列"),
                        "",
                        false,
                        |this, w, cx| {
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                let _ = s.insert_col_at_active();
                                this.status_hint = "已插入新列".to_string();
                            }
                            this.sync_formula_bar_from_active_cell(Some(w), cx);
                            cx.notify();
                        },
                    ),
                    item(
                        "cm-col-del",
                        LucideIcon::Trash2,
                        format!("删除 {col_name} 列"),
                        "",
                        true,
                        |this, w, cx| {
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                let _ = s.delete_active_col();
                                this.status_hint = "已删除整列".to_string();
                            }
                            this.sync_formula_bar_from_active_cell(Some(w), cx);
                            cx.notify();
                        },
                    ),
                    item("cm-col-clear", LucideIcon::Eraser, "清除整列内容", "Del", false, |this, w, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            let _ = s.clear_selection();
                        }
                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                        cx.notify();
                    }),
                    MenuEntry::Separator,
                    item(
                        "cm-col-autofit",
                        LucideIcon::Maximize2,
                        format!("自适应 {col_name} 列宽"),
                        "",
                        false,
                        move |this, _, cx| {
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                let fw = s.state.auto_fit_col_width(s.active_sheet, col);
                                this.status_hint =
                                    format!("已自适应 {} 列宽为 {:.0} px", col_to_name(col), fw);
                            }
                            cx.notify();
                        },
                    ),
                    item("cm-col-hide", LucideIcon::Eye, format!("隐藏 {col_name} 列"), "", false, move |this, _, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            s.state.set_col_hidden(s.active_sheet, col, true);
                            this.status_hint = format!("已隐藏 {} 列", col_to_name(col));
                        }
                        cx.notify();
                    }),
                    item("cm-col-unhide", LucideIcon::Eye, "取消隐藏所有列", "", false, |this, _, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            let n = s.state.unhide_all_cols(s.active_sheet);
                            this.status_hint = format!("已取消隐藏 {n} 列");
                        }
                        cx.notify();
                    }),
                    MenuEntry::Separator,
                    item("cm-col-sort-asc", LucideIcon::ArrowDownAZ, "按此列升序排序", "", false, |this, w, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            let _ = s.sort_active_column(true);
                        }
                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                        cx.notify();
                    }),
                    item("cm-col-sort-desc", LucideIcon::ArrowDownZA, "按此列降序排序", "", false, |this, w, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            let _ = s.sort_active_column(false);
                        }
                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                        cx.notify();
                    }),
                ]
            }

            ContextMenuKind::SheetRowHeader { row } => {
                let r_num = row + 1;
                vec![
                    item("cm-row-cut", LucideIcon::Scissors, "剪切整行", "Ctrl+X", false, |this, w, cx| {
                        this.cut_action(w, cx);
                    }),
                    item("cm-row-copy", LucideIcon::Copy, "复制整行", "Ctrl+C", false, |this, _, cx| {
                        this.copy_action(cx);
                    }),
                    item("cm-row-paste", LucideIcon::ClipboardPaste, "粘贴", "Ctrl+V", false, |this, w, cx| {
                        this.paste_action(w, cx);
                    }),
                    MenuEntry::Separator,
                    item("cm-row-ins", LucideIcon::Rows3, format!("在第 {r_num} 行上方插入行"), "", false, |this, w, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            let _ = s.insert_row_at_active();
                            this.status_hint = "已在上方插入新行".to_string();
                        }
                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                        cx.notify();
                    }),
                    item("cm-row-del", LucideIcon::Trash2, format!("删除第 {r_num} 行"), "", true, |this, w, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            let _ = s.delete_active_row();
                            this.status_hint = "已删除整行".to_string();
                        }
                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                        cx.notify();
                    }),
                    item("cm-row-clear", LucideIcon::Eraser, "清除整行内容", "Del", false, |this, w, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            let _ = s.clear_selection();
                        }
                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                        cx.notify();
                    }),
                    MenuEntry::Separator,
                    item("cm-row-autofit", LucideIcon::Maximize2, format!("自适应第 {r_num} 行高"), "", false, move |this, _, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            let fh = s.state.auto_fit_row_height(s.active_sheet, row);
                            this.status_hint = format!("已自适应第 {} 行高为 {:.0} px", row + 1, fh);
                        }
                        cx.notify();
                    }),
                    item("cm-row-hide", LucideIcon::Eye, format!("隐藏第 {r_num} 行"), "", false, move |this, _, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            s.state.set_row_hidden(s.active_sheet, row, true);
                            this.status_hint = format!("已隐藏第 {} 行", row + 1);
                        }
                        cx.notify();
                    }),
                    item("cm-row-unhide", LucideIcon::Eye, "取消隐藏所有行", "", false, |this, _, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            let n = s.state.unhide_all_rows(s.active_sheet);
                            this.status_hint = format!("已取消隐藏 {n} 行");
                        }
                        cx.notify();
                    }),
                ]
            }

            ContextMenuKind::SheetTab { sheet_idx } => {
                let can_del = match self.current_tab() {
                    Some(DocumentTab::Sheet(s)) => s.sheets_meta().len() > 1,
                    _ => false,
                };
                let mut v = vec![
                    item("cm-st-new", LucideIcon::Plus, "新建工作表", "", false, |this, w, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            let idx = s.add_sheet();
                            this.status_hint = format!("已新建工作表 Sheet{}", idx + 1);
                        }
                        this.sync_formula_bar_from_active_cell(Some(w), cx);
                        cx.notify();
                    }),
                    item("cm-st-rename", LucideIcon::Pencil, "重命名工作表", "", false, move |this, w, cx| {
                        if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                            s.select_sheet(sheet_idx);
                        }
                        this.begin_sheet_rename(w, cx);
                    }),
                ];
                if can_del {
                    v.push(MenuEntry::Separator);
                    v.push(item(
                        "cm-st-del",
                        LucideIcon::Trash2,
                        "删除工作表",
                        "",
                        true,
                        move |this, w, cx| {
                            if let Some(DocumentTab::Sheet(s)) = this.current_tab_mut() {
                                s.select_sheet(sheet_idx);
                                if s.delete_active_sheet().is_ok() {
                                    this.status_hint = "已删除工作表".to_string();
                                }
                            }
                            this.sync_formula_bar_from_active_cell(Some(w), cx);
                            cx.notify();
                        },
                    ));
                }
                v
            }

            // 复刻 WPS 截图 2：经典 Word 右键上下文菜单（剪贴板/只粘贴文本 + 字体/段落/项目符号/超链接 + 快捷插入）
            ContextMenuKind::DocBody => vec![
                item("cm-doc-copy", LucideIcon::Copy, "复制(C)", "Ctrl+C", false, |this, _, cx| {
                    this.copy_action(cx);
                }),
                item("cm-doc-cut", LucideIcon::Scissors, "剪切(T)", "Ctrl+X", false, |this, w, cx| {
                    this.cut_action(w, cx);
                }),
                item("cm-doc-paste", LucideIcon::ClipboardPaste, "粘贴", "Ctrl+V", false, |this, w, cx| {
                    this.paste_action(w, cx);
                }),
                item("cm-doc-paste-plain", LucideIcon::FileText, "只粘贴文本(T)", "", false, |this, w, cx| {
                    this.paste_plain_text_doc(w, cx);
                }),
                MenuEntry::Separator,
                item("cm-doc-font-dlg", LucideIcon::Type, "字体(F)...", "Ctrl+D", false, |this, w, cx| {
                    this.open_doc_font_dialog(w, cx);
                }),
                item("cm-doc-para-dlg", LucideIcon::Pilcrow, "段落(P)...", "", false, |this, w, cx| {
                    this.open_doc_paragraph_dialog(w, cx);
                }),
                item("cm-doc-bullets", LucideIcon::List, "项目符号和编号(N)...", "", false, |this, w, cx| {
                    this.toggle_doc_list_prefix(false, w, cx);
                }),
                item("cm-doc-hyperlink", LucideIcon::Link2, "超链接(H)...", "Ctrl+K", false, |this, w, cx| {
                    this.insert_doc_hyperlink_action(w, cx);
                }),
                MenuEntry::Separator,
                item("cm-doc-clear-fmt", LucideIcon::Eraser, "清除格式", "", false, |this, w, cx| {
                    this.clear_doc_format_action(w, cx);
                }),
                item("cm-doc-selall", LucideIcon::ListTree, "全选文档", "Ctrl+A", false, |this, w, cx| {
                    this.doc_editor.update(cx, |ed, cx| ed.select_all_document(w, cx));
                }),
                item("cm-doc-ins-img", LucideIcon::Image, "插入图片...", "", false, |this, w, cx| {
                    this.insert_doc_image_action(w, cx);
                }),
                item("cm-doc-ins-tbl", LucideIcon::Table, "插入 3×3 表格", "", false, |this, w, cx| {
                    if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                        let idx = d.insert_table_after_active(3, 3);
                        this.status_hint = format!("已插入 3×3 表格 #{}", idx + 1);
                    }
                    this.focus_doc_editor(w, cx);
                    cx.notify();
                }),
                item("cm-doc-pagebreak", LucideIcon::SeparatorHorizontal, "插入/取消分页符", "", false, |this, w, cx| {
                    if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                        let on = d.toggle_active_page_break();
                        this.status_hint = if on {
                            "已在当前段前插入分页符".to_string()
                        } else {
                            "已取消分页符".to_string()
                        };
                    }
                    this.focus_doc_editor(w, cx);
                    cx.notify();
                }),
            ],

            ContextMenuKind::DocTableCell { table_idx, .. } => vec![
                item("cm-dt-cut", LucideIcon::Scissors, "剪切单元格内容", "Ctrl+X", false, |this, w, cx| {
                    this.cut_action(w, cx);
                }),
                item("cm-dt-copy", LucideIcon::Copy, "复制单元格内容", "Ctrl+C", false, |this, _, cx| {
                    this.copy_action(cx);
                }),
                item("cm-dt-paste", LucideIcon::ClipboardPaste, "粘贴", "Ctrl+V", false, |this, w, cx| {
                    this.paste_action(w, cx);
                }),
                MenuEntry::Separator,
                item("cm-dt-add-row", LucideIcon::Plus, "在下方新增行", "", false, move |this, _, cx| {
                    if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                        let _ = d.add_row_to_table(table_idx);
                        this.status_hint = format!("表格 #{} 已新增一行", table_idx + 1);
                    }
                    cx.notify();
                }),
                item("cm-dt-del-row", LucideIcon::Minus, "删除表格末行", "", false, move |this, _, cx| {
                    this.doc_editing_table_cell = None;
                    if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                        let _ = d.remove_last_row_from_table(table_idx);
                        this.status_hint = format!("表格 #{} 已删除末行", table_idx + 1);
                    }
                    cx.notify();
                }),
                item("cm-dt-add-col", LucideIcon::Plus, "在右侧新增列", "", false, move |this, _, cx| {
                    if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                        let _ = d.add_col_to_table(table_idx);
                        this.status_hint = format!("表格 #{} 已新增一列", table_idx + 1);
                    }
                    cx.notify();
                }),
                MenuEntry::Separator,
                item("cm-dt-del-tbl", LucideIcon::Trash2, "删除整个表格", "", true, move |this, w, cx| {
                    this.doc_editing_table_cell = None;
                    if let Some(DocumentTab::Doc(d)) = this.current_tab_mut() {
                        d.delete_table(table_idx);
                        this.status_hint = format!("已删除表格 #{}", table_idx + 1);
                    }
                    this.focus_doc_editor(w, cx);
                    cx.notify();
                }),
            ],

            ContextMenuKind::DocImage { para_idx, img_idx } => vec![
                item("cm-img-grow", LucideIcon::Plus, "放大图片 (+15%)", "+", false, move |this, w, cx| {
                    this.handle_doc_canvas_action(
                        crate::doc_canvas::DocCanvasAction::ResizeImageScale(para_idx, img_idx, 1.15),
                        w,
                        cx,
                    );
                }),
                item("cm-img-shrink", LucideIcon::Minus, "缩小图片 (-15%)", "-", false, move |this, w, cx| {
                    this.handle_doc_canvas_action(
                        crate::doc_canvas::DocCanvasAction::ResizeImageScale(para_idx, img_idx, 0.85),
                        w,
                        cx,
                    );
                }),
                item("cm-img-50", LucideIcon::Maximize2, "半栏宽度 (50%)", "", false, move |this, w, cx| {
                    this.handle_doc_canvas_action(
                        crate::doc_canvas::DocCanvasAction::ResizeImageWidthRatio(para_idx, img_idx, 0.50),
                        w,
                        cx,
                    );
                }),
                item("cm-img-100", LucideIcon::Maximize2, "适应页宽 (100%)", "", false, move |this, w, cx| {
                    this.handle_doc_canvas_action(
                        crate::doc_canvas::DocCanvasAction::ResizeImageWidthRatio(para_idx, img_idx, 1.0),
                        w,
                        cx,
                    );
                }),
                item("cm-img-orig", LucideIcon::RotateCcw, "恢复原始尺寸", "", false, move |this, w, cx| {
                    this.handle_doc_canvas_action(
                        crate::doc_canvas::DocCanvasAction::ResetImageSize(para_idx, img_idx),
                        w,
                        cx,
                    );
                }),
                MenuEntry::Separator,
                item("cm-img-al", LucideIcon::AlignLeft, "图片左对齐", "", false, move |this, w, cx| {
                    this.handle_doc_canvas_action(
                        crate::doc_canvas::DocCanvasAction::AlignImage(para_idx, plume_doc::TextAlignKind::Left),
                        w,
                        cx,
                    );
                }),
                item("cm-img-ac", LucideIcon::AlignCenter, "图片居中对齐", "", false, move |this, w, cx| {
                    this.handle_doc_canvas_action(
                        crate::doc_canvas::DocCanvasAction::AlignImage(para_idx, plume_doc::TextAlignKind::Center),
                        w,
                        cx,
                    );
                }),
                item("cm-img-ar", LucideIcon::AlignRight, "图片右对齐", "", false, move |this, w, cx| {
                    this.handle_doc_canvas_action(
                        crate::doc_canvas::DocCanvasAction::AlignImage(para_idx, plume_doc::TextAlignKind::Right),
                        w,
                        cx,
                    );
                }),
                MenuEntry::Separator,
                item("cm-img-replace", LucideIcon::Image, "替换图片...", "", false, move |this, w, cx| {
                    this.replace_doc_image_action(para_idx, img_idx, w, cx);
                }),
                item("cm-img-delete", LucideIcon::Trash2, "删除图片", "Delete", true, move |this, w, cx| {
                    this.delete_doc_image_action(para_idx, img_idx, w, cx);
                }),
            ],
        }
    }

    /// 渲染未保存变更退出确认 / 关闭标签确认模态对话框（Win11 / WPS 风格三按钮确认）。
    pub(super) fn render_close_confirm_modal(
        &self,
        prompt: ClosePrompt,
        theme: OfficeTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, body, save_label, discard_label) = match prompt {
            ClosePrompt::CloseTab(idx) => {
                let name = self
                    .tabs
                    .get(idx)
                    .map(|t| t.title().to_string())
                    .unwrap_or_else(|| "未命名文档".to_string());
                (
                    "是否保存对文档的更改？".to_string(),
                    format!("文档「{name}」包含尚未保存的修改。如果直接关闭，未保存的内容将会丢失。"),
                    "保存并关闭",
                    "不保存",
                )
            }
            ClosePrompt::CloseBatch(scope) => {
                let targets = scope.target_indices(self.tabs.len());
                let dirty_names: Vec<String> = targets
                    .iter()
                    .filter_map(|&i| self.tabs.get(i))
                    .filter(|t| t.is_dirty())
                    .map(|t| format!("「{}」", t.title()))
                    .collect();
                let count = dirty_names.len();
                let list_str = dirty_names.join("、");
                (
                    format!("{}前是否保存修改？", scope.title_label()),
                    format!(
                        "待关闭标签中有 {count} 个文档尚未保存：{list_str}。请选择保存后关闭，或放弃修改直接关闭。"
                    ),
                    "保存并关闭",
                    "不保存关闭",
                )
            }
            ClosePrompt::ExitApp => {
                let dirty_names: Vec<String> = self
                    .tabs
                    .iter()
                    .filter(|t| t.is_dirty())
                    .map(|t| format!("「{}」", t.title()))
                    .collect();
                let count = dirty_names.len();
                let list_str = dirty_names.join("、");
                (
                    "退出 Plume Office 前是否保存修改？".to_string(),
                    format!(
                        "当前有 {count} 个文档尚未保存：{list_str}。请选择保存后再退出，或放弃未保存更改直接退出。"
                    ),
                    "保存并退出",
                    "不保存退出",
                )
            }
        };

        let is_dark = theme.appearance.is_dark();
        let warn_bg = if is_dark { rgba(0xF59E0B28) } else { rgb(0xFEF3C7) };
        let warn_fg = if is_dark { rgb(0xFBBF24) } else { rgb(0xD97706) };
        let discard_bg = if is_dark { rgba(0xEF444424) } else { rgb(0xFEF2F2) };
        let discard_hover = if is_dark { rgba(0xEF44443A) } else { rgb(0xFEE2E2) };
        let discard_border = if is_dark { rgba(0xEF444455) } else { rgb(0xFECACA) };
        let discard_fg = if is_dark { rgb(0xFCA5A5) } else { rgb(0xB91C1C) };

        div()
            .id("plume-close-confirm-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .bg(rgba(0x0F172A58))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_prompt = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("plume-close-confirm-dialog")
                    .w(px(430.0))
                    .bg(theme.surface_white)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .rounded(px(8.0))
                    .shadow_lg()
                    .p(px(20.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        cx.stop_propagation();
                        window.prevent_default();
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .w(px(34.0))
                                    .h(px(34.0))
                                    .rounded(px(8.0))
                                    .bg(warn_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(lucide_icon(
                                        LucideIcon::AlertTriangle,
                                        18.0,
                                        warn_fg,
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(title),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .line_height(px(20.0))
                            .text_color(theme.text_secondary)
                            .child(body),
                    )
                    .child(
                        div()
                            .pt(px(6.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("close-confirm-cancel")
                                    .h(px(30.0))
                                    .px(px(14.0))
                                    .rounded(px(5.0))
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .bg(theme.surface_white)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_primary)
                                    .hover(move |s| s.bg(theme.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.close_prompt = None;
                                            cx.notify();
                                        }),
                                    )
                                    .child("取消"),
                            )
                            .child(
                                div()
                                    .id("close-confirm-discard")
                                    .h(px(30.0))
                                    .px(px(14.0))
                                    .rounded(px(5.0))
                                    .border_1()
                                    .border_color(discard_border)
                                    .bg(discard_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(discard_fg)
                                    .hover(move |s| s.bg(discard_hover))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, w, cx| {
                                            this.confirm_discard_and_close(prompt, w, cx);
                                        }),
                                    )
                                    .child(discard_label),
                            )
                            .child({
                                let is_doc_prompt = match prompt {
                                    ClosePrompt::CloseTab(idx) => {
                                        matches!(self.tabs.get(idx), Some(DocumentTab::Doc(_)))
                                    }
                                    ClosePrompt::CloseBatch(_) | ClosePrompt::ExitApp => {
                                        matches!(self.current_tab(), Some(DocumentTab::Doc(_)))
                                    }
                                };
                                let primary_bg = if theme.appearance.is_dark() {
                                    if is_doc_prompt { rgb(0x2B6CB0) } else { rgb(0x238652) }
                                } else {
                                    theme.accent
                                };
                                let primary_hover = if theme.appearance.is_dark() {
                                    if is_doc_prompt { rgb(0x3681CE) } else { rgb(0x2BA062) }
                                } else {
                                    theme.accent_hover
                                };
                                div()
                                    .id("close-confirm-save")
                                    .h(px(30.0))
                                    .px(px(16.0))
                                    .rounded(px(5.0))
                                    .bg(primary_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui::white())
                                    .hover(move |s| s.bg(primary_hover))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, w, cx| {
                                            this.confirm_save_and_close(prompt, w, cx);
                                        }),
                                    )
                                    .child(save_label)
                            }),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::TabCloseScope;

    #[test]
    fn tab_close_scope_computes_exact_indices_for_left_right_others_and_all() {
        assert_eq!(TabCloseScope::LeftOf(0).target_indices(5), Vec::<usize>::new());
        assert_eq!(TabCloseScope::LeftOf(2).target_indices(5), vec![0, 1]);
        assert_eq!(TabCloseScope::RightOf(2).target_indices(5), vec![3, 4]);
        assert_eq!(TabCloseScope::RightOf(4).target_indices(5), Vec::<usize>::new());
        assert_eq!(TabCloseScope::Others(2).target_indices(5), vec![0, 1, 3, 4]);
        assert_eq!(TabCloseScope::Others(0).target_indices(1), Vec::<usize>::new());
        assert_eq!(TabCloseScope::All.target_indices(4), vec![0, 1, 2, 3]);
        assert_eq!(TabCloseScope::All.target_indices(0), Vec::<usize>::new());
    }
}

