//! Plume Office 程序入口：全局 `mimalloc` 分配器、Win32 单实例保护、命令行文件打开与 Win11 DWM 融合主窗口。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::time::Instant;

use gpui::{
    App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};
use mimalloc::MiMalloc;
use plume_ui::{PlumeAssets, PlumeWorkspace, register_keybindings};

/// 全局启用高性能 `mimalloc` 内存分配器以压低常驻内存并加速高频小对象分配。
#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

/// Windows 单实例互斥锁守卫（进程存活期间保持命名 Mutex 句柄有效）。
#[cfg(windows)]
struct SingleInstanceGuard(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// 尝试获取单实例命名互斥锁；若已有实例运行且无命令行文件参数，则激活既有窗口并返回 `None`。
#[cfg(windows)]
fn acquire_single_instance(has_cli_files: bool) -> Option<SingleInstanceGuard> {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    use windows::core::w;

    unsafe {
        let handle = CreateMutexW(None, false, w!("Local\\PlumeOffice.SingleInstance.v1")).ok()?;
        let already = GetLastError() == ERROR_ALREADY_EXISTS;
        if already && !has_cli_files {
            if let Ok(hwnd) = FindWindowW(None, w!("Plume Office"))
                && !hwnd.0.is_null()
            {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
            let _ = windows::Win32::Foundation::CloseHandle(handle);
            return None;
        }
        Some(SingleInstanceGuard(handle))
    }
}

fn main() {
    let launch_start = Instant::now();

    // 收集通过命令行参数或资源管理器双击关联传入的文档路径
    let cli_files: Vec<PathBuf> = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .collect();

    #[cfg(windows)]
    let _single_instance_guard = match acquire_single_instance(!cli_files.is_empty()) {
        Some(guard) => guard,
        None => return,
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
            cx.open_window(options, move |window, cx| {
                let startup_ms = launch_start.elapsed().as_millis();
                cx.new(|cx| PlumeWorkspace::new_with_startup(files_for_win, startup_ms, window, cx))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
