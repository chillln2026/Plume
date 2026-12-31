//! Plume Office GPUI 原生界面层：经典 WPS 7 区双模式主框架、虚拟化表格画布与 A4 文档画布。

pub mod clipboard;
pub mod doc_canvas;
pub mod native_dialog;
pub mod sheet_canvas;
pub mod text_input;
pub mod theme;
pub mod workspace;

use gpui::App;

pub use text_input::{PlumeTextInput, TextInputEvent, register_text_input_keybindings};
pub use theme::{OfficeMode, OfficeTheme};
pub use workspace::{DocumentTab, PlumeWorkspace, RibbonTab, TaskPaneKind};

/// 注册 Plume Office 界面所需的全部全局快捷键绑定。
pub fn register_keybindings(cx: &mut App) {
    register_text_input_keybindings(cx);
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
    fn grid_layout_hit_testing_maps_cells_and_headers() {
        let snap = GridLayoutSnapshot {
            bounds: Bounds::new(point(px(10.0), px(20.0)), size(px(800.0), px(600.0))),
            col_spans: vec![
                (0, ROW_HEADER_WIDTH, ROW_HEADER_WIDTH + 90.0),
                (1, ROW_HEADER_WIDTH + 90.0, ROW_HEADER_WIDTH + 180.0),
            ],
            row_spans: vec![
                (0, COL_HEADER_HEIGHT, COL_HEADER_HEIGHT + 24.0),
                (1, COL_HEADER_HEIGHT + 24.0, COL_HEADER_HEIGHT + 48.0),
            ],
            active_cell_rect: None,
        };

        // 命中第 1 行第 1 列（B2）
        let cell = snap.hit_test_cell(point(
            px(10.0 + ROW_HEADER_WIDTH + 100.0),
            px(20.0 + COL_HEADER_HEIGHT + 30.0),
        ));
        assert_eq!(cell, Some(CellCoord::new(1, 1)));

        // 命中列标题 B
        let col = snap.hit_test_col_header(point(
            px(10.0 + ROW_HEADER_WIDTH + 100.0),
            px(20.0 + 10.0),
        ));
        assert_eq!(col, Some(1));

        // 命中行标题 2
        let row = snap.hit_test_row_header(point(
            px(10.0 + 20.0),
            px(20.0 + COL_HEADER_HEIGHT + 30.0),
        ));
        assert_eq!(row, Some(1));
    }
}
