//! Plume Office GPUI 原生界面层：经典 WPS 7 区双模式主框架、虚拟化表格画布与 A4 文档画布。

pub mod clipboard;
pub mod doc_canvas;
pub mod doc_editor;
pub mod icons;
pub mod native_dialog;
pub mod sheet_canvas;
pub mod text_input;
pub mod theme;
pub mod workspace;

use gpui::App;

pub use doc_editor::{DocEditorEvent, PlumeDocEditor, register_doc_editor_keybindings};
pub use icons::{LucideIcon, PlumeAssets, lucide_icon};
pub use text_input::{PlumeTextInput, TextInputEvent, register_text_input_keybindings};
pub use theme::{AppearanceTheme, OfficeMode, OfficeTheme};
pub use workspace::{
    DocumentTab, PlumeWorkspace, RibbonTab, TaskPaneKind, register_workspace_keybindings,
};

/// 注册 Plume Office 界面所需的全部全局快捷键绑定。
pub fn register_keybindings(cx: &mut App) {
    register_workspace_keybindings(cx);
    register_text_input_keybindings(cx);
    register_doc_editor_keybindings(cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet_canvas::{
        COL_HEADER_HEIGHT, GridLayoutSnapshot, ROW_HEADER_WIDTH, SheetPaintPayload,
    };
    use gpui::{Bounds, point, px, rgb, size};
    use plume_sheet::{CellCoord, SheetDocument};

    #[test]
    fn dual_mode_theme_accents_match_wps_spec() {
        let sheet_theme = OfficeTheme::for_mode(OfficeMode::Sheet);
        let doc_theme = OfficeTheme::for_mode(OfficeMode::Doc);
        assert_eq!(sheet_theme.accent, rgb(0x1D6F42));
        assert_eq!(doc_theme.accent, rgb(0x2B579A));
        assert_eq!(RibbonTab::tabs_for_mode(OfficeMode::Sheet).len(), 7);
        assert_eq!(RibbonTab::tabs_for_mode(OfficeMode::Doc).len(), 6);

        // 验证全局 3 种外观主题（浅色 / 护眼 / 夜间）色板区分与夜间纯黑文字自动提亮
        let eye = OfficeTheme::for_mode_and_appearance(OfficeMode::Doc, AppearanceTheme::EyeCare);
        let dark = OfficeTheme::for_mode_and_appearance(OfficeMode::Sheet, AppearanceTheme::Dark);
        assert_ne!(sheet_theme.paper_bg, eye.paper_bg);
        assert_ne!(eye.paper_bg, dark.paper_bg);
        assert_eq!(
            dark.adapt_ink_color(Some(plume_core::ColorRgb::from_u32_rgb(0x000000)), false),
            dark.text_primary.into()
        );
    }

    #[test]
    fn global_ctrl_keybindings_parse_cleanly_on_windows() {
        for spec in [
            "ctrl-z",
            "ctrl-y",
            "ctrl-shift-z",
            "ctrl-s",
            "ctrl-shift-s",
            "ctrl-a",
            "ctrl-c",
            "ctrl-x",
            "ctrl-v",
            "ctrl-b",
            "ctrl-i",
            "ctrl-u",
            "ctrl-f",
            "ctrl-h",
            "ctrl-w",
        ] {
            let ks = gpui::Keystroke::parse(spec).unwrap_or_else(|e| panic!("{spec}: {e}"));
            assert!(ks.modifiers.control, "{spec} 应包含 control 修饰键");
        }
    }

    #[test]
    fn virtualized_viewport_samples_only_visible_rows_at_100k_scroll() {
        let mut doc = SheetDocument::new_blank("十万行性能测试.xlsx").unwrap();
        // 模拟滚动到第 100,000 行附近（100,000 * 24px = 2,400,000px）
        doc.scroll_y = 2_400_000.0;
        let payload = SheetPaintPayload::capture(
            &doc,
            OfficeTheme::for_mode(OfficeMode::Sheet),
            1440.0,
            900.0,
        );
        // 仅采样可见视口窗口内少量行，绝不遍历全量行
        assert!(payload.row_heights.len() < 80);
        assert!(payload.row_heights[0].0 >= 99_990);
    }

    #[test]
    fn grid_layout_hit_testing_maps_cells_headers_frozen_and_fill_handle() {
        let snap = GridLayoutSnapshot {
            bounds: Bounds::new(point(px(10.0), px(20.0)), size(px(800.0), px(600.0))),
            row_header_w: ROW_HEADER_WIDTH,
            col_header_h: COL_HEADER_HEIGHT,
            freeze_x: ROW_HEADER_WIDTH + 90.0,
            freeze_y: COL_HEADER_HEIGHT + 24.0,
            frozen_col_spans: vec![(0, ROW_HEADER_WIDTH, ROW_HEADER_WIDTH + 90.0)],
            scroll_col_spans: vec![(10, ROW_HEADER_WIDTH + 90.0, ROW_HEADER_WIDTH + 180.0)],
            frozen_row_spans: vec![(0, COL_HEADER_HEIGHT, COL_HEADER_HEIGHT + 24.0)],
            scroll_row_spans: vec![(500, COL_HEADER_HEIGHT + 24.0, COL_HEADER_HEIGHT + 48.0)],
            col_spans: vec![
                (0, ROW_HEADER_WIDTH, ROW_HEADER_WIDTH + 90.0),
                (10, ROW_HEADER_WIDTH + 90.0, ROW_HEADER_WIDTH + 180.0),
            ],
            row_spans: vec![
                (0, COL_HEADER_HEIGHT, COL_HEADER_HEIGHT + 24.0),
                (500, COL_HEADER_HEIGHT + 24.0, COL_HEADER_HEIGHT + 48.0),
            ],
            active_cell_rect: None,
            fill_handle_rect: Some((ROW_HEADER_WIDTH + 176.5, COL_HEADER_HEIGHT + 44.5, 7.0, 7.0)),
            filter_buttons: vec![(10, ROW_HEADER_WIDTH + 160.0, COL_HEADER_HEIGHT + 4.0, 16.0, 16.0)],
        };

        // 命中左上冻结角 A1
        assert_eq!(
            snap.hit_test_cell(point(
                px(10.0 + ROW_HEADER_WIDTH + 10.0),
                px(20.0 + COL_HEADER_HEIGHT + 10.0),
            )),
            Some(CellCoord::new(0, 0))
        );
        // 命中右下滚动区 K501
        assert_eq!(
            snap.hit_test_cell(point(
                px(10.0 + ROW_HEADER_WIDTH + 100.0),
                px(20.0 + COL_HEADER_HEIGHT + 30.0),
            )),
            Some(CellCoord::new(500, 10))
        );
        // 命中右下角填充柄
        assert!(snap.hit_test_fill_handle(point(
            px(10.0 + ROW_HEADER_WIDTH + 179.0),
            px(20.0 + COL_HEADER_HEIGHT + 47.0),
        )));
        // 命中筛选下拉箭头
        assert_eq!(
            snap.hit_test_filter_button(point(
                px(10.0 + ROW_HEADER_WIDTH + 166.0),
                px(20.0 + COL_HEADER_HEIGHT + 10.0),
            )),
            Some(10)
        );
        // 命中冻结列 A 右侧分隔线（调宽手柄）
        assert_eq!(
            snap.hit_test_col_resize(point(
                px(10.0 + ROW_HEADER_WIDTH + 90.0),
                px(20.0 + 10.0),
            )),
            Some((0, 90.0))
        );
        // 命中冻结行 1 底部分隔线（调高手柄）
        assert_eq!(
            snap.hit_test_row_resize(point(
                px(10.0 + 16.0),
                px(20.0 + COL_HEADER_HEIGHT + 24.0),
            )),
            Some((0, 24.0))
        );
    }
}
