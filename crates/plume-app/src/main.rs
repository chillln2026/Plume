//! Plume Office 程序入口：配置全局 `mimalloc` 内存分配器与 Win11 DWM 融合主窗口。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gpui::{
    App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};
use mimalloc::MiMalloc;
use plume_ui::{PlumeAssets, PlumeWorkspace, register_keybindings};

/// 全局启用高性能 `mimalloc` 内存分配器以压低常驻内存并加速高频小对象分配。
#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

fn main() {
    gpui_platform::application()
        .with_assets(PlumeAssets)
        .run(|cx: &mut App| {
        register_keybindings(cx);

        let bounds = Bounds::centered(None, size(px(1380.0), px(860.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Plume Office".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            focus: true,
            show: true,
            ..Default::default()
        };

        cx.open_window(options, |window, cx| {
            cx.new(|cx| PlumeWorkspace::new(window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
