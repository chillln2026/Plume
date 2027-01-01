//! Plume Office 程序入口：全局 `mimalloc` 分配器、Win32 单实例保护与跨进程标签转发、命令行文件打开与 Win11 DWM 融合主窗口。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod single_instance;

use std::time::Instant;

use gpui::{
    App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};
use mimalloc::MiMalloc;
use plume_ui::{PlumeAssets, PlumeWorkspace, register_keybindings};

use self::single_instance::{
    SingleInstanceOutcome, acquire_or_forward, bring_current_process_window_to_front,
    collect_cli_files,
};

/// 全局启用高性能 `mimalloc` 内存分配器以压低常驻内存并加速高频小对象分配。
#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

fn main() {
    let launch_start = Instant::now();

    // 收集通过命令行参数或资源管理器双击关联传入的规范化文档路径
    let cli_files = collect_cli_files();

    // 单实例协商：若已有主窗口运行，将文件路径通过 WM_COPYDATA 转发至既有窗口并以新标签打开，本进程直接退出
    let (_single_instance_guard, ipc_rx) = match acquire_or_forward(&cli_files) {
        SingleInstanceOutcome::Primary { guard, ipc_rx } => (guard, ipc_rx),
        SingleInstanceOutcome::ForwardedToPrimary => return,
    };

    gpui_platform::application()
        .with_assets(PlumeAssets)
        .run(move |cx: &mut App| {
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

            let files_for_win = cli_files.clone();
            let ipc_rx_for_win = ipc_rx.clone();
            cx.open_window(options, move |window, cx| {
                let startup_ms = launch_start.elapsed().as_millis();
                let workspace = cx.new(|cx| {
                    PlumeWorkspace::new_with_startup(files_for_win, startup_ms, window, cx)
                });

                // 监听后续次级进程转发来的外部文档打开与窗口唤醒请求，直接在当前窗口内新增/切换标签页
                let ws_for_ipc = workspace.clone();
                window
                    .spawn(cx, async move |cx| {
                        while let Some(paths) = ipc_rx_for_win.recv().await {
                            let _ = cx.update(|window, cx| {
                                ws_for_ipc.update(cx, |ws, cx| {
                                    ws.open_external_files(paths, window, cx);
                                });
                                cx.activate(true);
                                window.activate_window();
                                bring_current_process_window_to_front();
                            });
                        }
                    })
                    .detach();

                workspace
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
