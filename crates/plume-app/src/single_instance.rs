//! Windows 单实例进程守护与 `WM_COPYDATA` 跨进程文件路径转发模块。
//!
//! 当已有 Plume Office 主窗口运行时，用户再次通过资源管理器双击 `.xlsx`/`.docx`
//! 或点击桌面快捷方式启动程序，新进程会自动将规范化后的文档路径列表通过隐藏消息窗口
//! （`HWND_MESSAGE` + `WM_COPYDATA`）实时转发给首个实例，由既有窗口以新标签页打开并激活到前台，
//! 彻底避免重复弹出多个主窗口。

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

/// 将文件路径规范化为绝对路径，并去除 Windows `\\?\` 长路径前缀以保持标签页去重与显示整洁。
pub fn normalize_cli_path(path: PathBuf) -> PathBuf {
    let abs = std::fs::canonicalize(&path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(&path))
                .unwrap_or(path)
        }
    });
    #[cfg(windows)]
    {
        let raw = abs.to_string_lossy();
        if let Some(stripped) = raw.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{stripped}"));
        }
        if let Some(stripped) = raw.strip_prefix(r"\\?\") {
            return PathBuf::from(stripped);
        }
    }
    abs
}

/// 将待转发的文件路径列表编码为以 NUL（`\0`）分隔的 UTF-8 字节载荷（Windows 路径严禁包含 `\0`）。
pub fn encode_paths_payload(paths: &[PathBuf]) -> Vec<u8> {
    let mut out = Vec::new();
    for (idx, p) in paths.iter().enumerate() {
        if idx > 0 {
            out.push(0);
        }
        out.extend_from_slice(p.to_string_lossy().as_bytes());
    }
    out
}

/// 从 `WM_COPYDATA` UTF-8 字节载荷中解码文件路径列表（空载荷表示仅唤醒既有主窗口）。
pub fn decode_paths_payload(bytes: &[u8]) -> Vec<PathBuf> {
    if bytes.is_empty() {
        return Vec::new();
    }
    bytes
        .split(|&b| b == 0)
        .filter(|part| !part.is_empty())
        .filter_map(|part| std::str::from_utf8(part).ok())
        .map(|s| normalize_cli_path(PathBuf::from(s)))
        .collect()
}

/// 轻量零依赖异步 IPC 队列（由 Win32 消息线程写入并零延迟唤醒 GPUI 主线程任务）。
#[derive(Clone, Default)]
pub struct IpcQueue {
    inner: Arc<Mutex<IpcQueueState>>,
}

#[derive(Default)]
struct IpcQueueState {
    items: VecDeque<Vec<PathBuf>>,
    waker: Option<Waker>,
    closed: bool,
}

impl IpcQueue {
    /// 创建全新的异步接收队列。
    pub fn new() -> Self {
        Self::default()
    }

    /// 从任意后台线程投递一批外部请求打开的文件路径并立即唤醒等待者。
    pub fn push(&self, paths: Vec<PathBuf>) {
        let waker = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.closed {
                return;
            }
            guard.items.push_back(paths);
            guard.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }

    /// 关闭队列并唤醒尚未退出的异步接收任务。
    pub fn close(&self) {
        let waker = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.closed = true;
            guard.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }

    /// 异步等待下一批外部转发的文件路径（空列表代表仅唤醒并前置既有窗口）。
    pub fn recv(&self) -> impl Future<Output = Option<Vec<PathBuf>>> + '_ {
        IpcRecvFuture { queue: self }
    }
}

struct IpcRecvFuture<'a> {
    queue: &'a IpcQueue,
}

impl Future for IpcRecvFuture<'_> {
    type Output = Option<Vec<PathBuf>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut guard = self.queue.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(paths) = guard.items.pop_front() {
            return Poll::Ready(Some(paths));
        }
        if guard.closed {
            return Poll::Ready(None);
        }
        guard.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

/// 单实例协商结果。
pub enum SingleInstanceOutcome {
    /// 本进程为主实例：持有互斥锁守卫，并通过 `ipc_rx` 接收后续次级进程转发的文档路径。
    Primary {
        guard: SingleInstanceGuard,
        ipc_rx: IpcQueue,
    },
    /// 已将文档路径（或唤醒请求）成功转发至既有主实例，本进程可直接静默退出。
    ForwardedToPrimary,
}

/// 单实例生命周期守卫（主进程退出时自动释放命名互斥锁并关闭隐藏 IPC 窗口）。
pub struct SingleInstanceGuard {
    #[cfg(windows)]
    mutex_handle: isize,
    #[cfg(windows)]
    ipc_hwnd: Arc<std::sync::atomic::AtomicIsize>,
    ipc_queue: IpcQueue,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.ipc_queue.close();
        #[cfg(windows)]
        unsafe {
            use std::sync::atomic::Ordering;
            use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

            let raw_hwnd = self.ipc_hwnd.load(Ordering::Acquire);
            if raw_hwnd != 0 {
                let _ = PostMessageW(
                    Some(HWND(raw_hwnd as *mut core::ffi::c_void)),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            if self.mutex_handle != 0 {
                let _ = CloseHandle(HANDLE(self.mutex_handle as *mut core::ffi::c_void));
            }
        }
    }
}

/// 判断传入路径列表是否包含有效本地文件并返回规范化后的集合。
pub fn collect_cli_files() -> Vec<PathBuf> {
    std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .filter(|p| Path::new(p).is_file())
        .map(normalize_cli_path)
        .collect()
}

/// 协商单实例角色：若已有主实例运行，立即通过 `WM_COPYDATA` 转发文件并前置既有窗口；
/// 若本进程为首个实例，立即拉起隐藏 `HWND_MESSAGE` IPC 监听线程并返回接收队列。
pub fn acquire_or_forward(cli_files: &[PathBuf]) -> SingleInstanceOutcome {
    // 允许开发/自动化调试显式通过环境变量开启多实例
    if std::env::var_os("PLUME_ALLOW_MULTI_INSTANCE").is_some() {
        let ipc_rx = IpcQueue::new();
        return SingleInstanceOutcome::Primary {
            guard: SingleInstanceGuard {
                #[cfg(windows)]
                mutex_handle: 0,
                #[cfg(windows)]
                ipc_hwnd: Arc::new(std::sync::atomic::AtomicIsize::new(0)),
                ipc_queue: ipc_rx.clone(),
            },
            ipc_rx,
        };
    }

    #[cfg(windows)]
    {
        win32_impl::acquire_or_forward_win32(cli_files)
    }

    #[cfg(not(windows))]
    {
        let _ = cli_files;
        let ipc_rx = IpcQueue::new();
        SingleInstanceOutcome::Primary {
            guard: SingleInstanceGuard {
                ipc_queue: ipc_rx.clone(),
            },
            ipc_rx,
        }
    }
}

/// 在 Windows 上还原（若处于最小化状态）并将当前进程的可见主窗口置顶激活到前台。
pub fn bring_current_process_window_to_front() {
    #[cfg(windows)]
    win32_impl::bring_current_process_window_to_front_win32();
}

#[cfg(windows)]
mod win32_impl {
    use super::*;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::time::Duration;

    use windows::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM,
        LRESULT, WPARAM,
    };
    use windows::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId};
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW,
        DestroyWindow, DispatchMessageW, EnumWindows, FindWindowExW, GetClassNameW, GetMessageW,
        GetWindowThreadProcessId, HWND_MESSAGE, IsIconic, IsWindowVisible, MSG, MSGFLT_ALLOW,
        PostQuitMessage, RegisterClassExW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SW_RESTORE,
        SendMessageTimeoutW, SetForegroundWindow, ShowWindow, TranslateMessage, WINDOW_EX_STYLE,
        WINDOW_STYLE, WM_CLOSE, WM_COPYDATA, WM_DESTROY, WNDCLASSEXW,
    };
    use windows::core::{BOOL, w};

    /// `WM_COPYDATA` 自定义协议魔数（ASCII `"PLUM"`）。
    const PLUME_COPYDATA_OPEN_FILES: usize = 0x504C_554D;

    /// 全局单实例 IPC 接收队列句柄（供 Win32 回调函数投递收到的路径）。
    static IPC_SENDER: OnceLock<IpcQueue> = OnceLock::new();

    pub(super) fn acquire_or_forward_win32(cli_files: &[PathBuf]) -> SingleInstanceOutcome {
        unsafe {
            let handle = match CreateMutexW(None, false, w!("Local\\PlumeOffice.SingleInstance.v1"))
            {
                Ok(h) => h,
                Err(_) => {
                    // 当既有主实例以管理员权限运行（例如安装器「立即启动」）时，普通权限次级进程会收到 ERROR_ACCESS_DENIED，
                    // 仍应通过已放行 UIPI 的 WM_COPYDATA 将文档路径转发给主实例
                    if GetLastError() == ERROR_ACCESS_DENIED
                        && forward_to_existing_primary(cli_files)
                    {
                        return SingleInstanceOutcome::ForwardedToPrimary;
                    }
                    return fallback_primary();
                }
            };

            let already = GetLastError() == ERROR_ALREADY_EXISTS;
            if already {
                if forward_to_existing_primary(cli_files) {
                    let _ = CloseHandle(handle);
                    return SingleInstanceOutcome::ForwardedToPrimary;
                }
                // 极少数场景（原进程刚退出或未响应）降级允许启动，不阻塞用户打开文档
            }

            let ipc_rx = IpcQueue::new();
            let _ = IPC_SENDER.set(ipc_rx.clone());
            let ipc_hwnd = Arc::new(AtomicIsize::new(0));
            spawn_ipc_listener_thread(ipc_hwnd.clone());

            SingleInstanceOutcome::Primary {
                guard: SingleInstanceGuard {
                    mutex_handle: handle.0 as isize,
                    ipc_hwnd,
                    ipc_queue: ipc_rx.clone(),
                },
                ipc_rx,
            }
        }
    }

    fn fallback_primary() -> SingleInstanceOutcome {
        let ipc_rx = IpcQueue::new();
        SingleInstanceOutcome::Primary {
            guard: SingleInstanceGuard {
                mutex_handle: 0,
                ipc_hwnd: Arc::new(AtomicIsize::new(0)),
                ipc_queue: ipc_rx.clone(),
            },
            ipc_rx,
        }
    }

    /// 查找主实例的隐藏 IPC 消息窗口，授权其前台切换权限并通过 `WM_COPYDATA` 转发路径。
    fn forward_to_existing_primary(cli_files: &[PathBuf]) -> bool {
        let payload = encode_paths_payload(cli_files);

        // 资源管理器同时双击多文件时，首个实例可能正在初始化隐藏窗口，最多重试等待约 1.2 秒
        for attempt in 0..24 {
            let ipc_hwnd = unsafe {
                FindWindowExW(
                    Some(HWND_MESSAGE),
                    None,
                    w!("PlumeOffice.SingleInstance.IPC.v1"),
                    None,
                )
            };
            if let Ok(hwnd) = ipc_hwnd
                && !hwnd.0.is_null()
            {
                unsafe {
                    let mut primary_pid: u32 = 0;
                    let _ = GetWindowThreadProcessId(hwnd, Some(&mut primary_pid));
                    if primary_pid != 0 {
                        let _ = AllowSetForegroundWindow(primary_pid);
                    }

                    let cds = COPYDATASTRUCT {
                        dwData: PLUME_COPYDATA_OPEN_FILES,
                        cbData: payload.len() as u32,
                        lpData: if payload.is_empty() {
                            core::ptr::null_mut()
                        } else {
                            payload.as_ptr() as *mut core::ffi::c_void
                        },
                    };
                    let mut result: usize = 0;
                    let sent = SendMessageTimeoutW(
                        hwnd,
                        WM_COPYDATA,
                        WPARAM(0),
                        LPARAM(&cds as *const COPYDATASTRUCT as isize),
                        SMTO_ABORTIFHUNG | SMTO_BLOCK,
                        3000,
                        Some(&mut result),
                    );
                    if sent.0 != 0 {
                        return true;
                    }
                }
            }
            if attempt < 23 {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        false
    }

    /// 启动独立 Win32 消息线程并创建 `HWND_MESSAGE` 隐藏窗口，实时接收次级进程投递的 `WM_COPYDATA`。
    fn spawn_ipc_listener_thread(ipc_hwnd_slot: Arc<AtomicIsize>) {
        let _ = std::thread::Builder::new()
            .name("plume-single-instance-ipc".to_string())
            .spawn(move || unsafe {
                let class_name = w!("PlumeOffice.SingleInstance.IPC.v1");
                let wc = WNDCLASSEXW {
                    cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(ipc_wnd_proc),
                    lpszClassName: class_name,
                    ..Default::default()
                };
                let _ = RegisterClassExW(&wc);

                let Ok(hwnd) = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class_name,
                    w!("PlumeOfficeIPC"),
                    WINDOW_STYLE(0),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    None,
                    None,
                ) else {
                    return;
                };

                // 放行跨权限级别（UIPI）的 WM_COPYDATA，确保从安装器提权启动后仍能接收资源管理器双击转发的文档
                let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, None);
                ipc_hwnd_slot.store(hwnd.0 as isize, Ordering::Release);

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                ipc_hwnd_slot.store(0, Ordering::Release);
            });
    }

    /// 隐藏 IPC 窗口消息处理过程：解析 `WM_COPYDATA` 载荷并立即投递给 GPUI 主工作台。
    unsafe extern "system" fn ipc_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe {
            match msg {
                WM_COPYDATA => {
                    let cds_ptr = lparam.0 as *const COPYDATASTRUCT;
                    if !cds_ptr.is_null() {
                        let cds = &*cds_ptr;
                        if cds.dwData == PLUME_COPYDATA_OPEN_FILES {
                            let bytes = if cds.cbData > 0 && !cds.lpData.is_null() {
                                core::slice::from_raw_parts(
                                    cds.lpData as *const u8,
                                    cds.cbData as usize,
                                )
                            } else {
                                &[]
                            };
                            let paths = decode_paths_payload(bytes);
                            if let Some(queue) = IPC_SENDER.get() {
                                queue.push(paths);
                            }
                            return LRESULT(1);
                        }
                    }
                    LRESULT(0)
                }
                WM_CLOSE => {
                    let _ = DestroyWindow(hwnd);
                    LRESULT(0)
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
    }

    /// 枚举当前进程的所有可见顶层窗口，将其从最小化状态还原并切换至前台。
    pub(super) fn bring_current_process_window_to_front_win32() {
        unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            unsafe {
                let target_pid = lparam.0 as u32;
                let mut pid: u32 = 0;
                let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if pid == target_pid && IsWindowVisible(hwnd).as_bool() {
                    // 调试构建下跳过控制台宿主窗口，确保精准唤醒 GPUI 图形主窗口
                    let mut cls = [0u16; 64];
                    let cls_len = GetClassNameW(hwnd, &mut cls) as usize;
                    if cls_len > 0 && String::from_utf16_lossy(&cls[..cls_len]) == "ConsoleWindowClass" {
                        return BOOL(1);
                    }
                    if IsIconic(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(hwnd);
                    return BOOL(0);
                }
                BOOL(1)
            }
        }

        unsafe {
            let pid = GetCurrentProcessId();
            let _ = EnumWindows(Some(enum_cb), LPARAM(pid as isize));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_payload_roundtrip_handles_multiple_chinese_paths_and_empty_wakeup() {
        assert!(decode_paths_payload(&encode_paths_payload(&[])).is_empty());

        let inputs = vec![
            PathBuf::from(r"C:\Users\Test\Documents\2026财务报表.xlsx"),
            PathBuf::from(r"D:\项目资料\架构说明文档.docx"),
        ];
        let encoded = encode_paths_payload(&inputs);
        let decoded = decode_paths_payload(&encoded);
        assert_eq!(decoded, inputs);
    }

    #[test]
    fn ipc_queue_delivers_fifo_batches_and_closes_cleanly() {
        let q = IpcQueue::new();
        q.push(vec![PathBuf::from("a.docx")]);
        q.push(vec![]);
        q.close();

        // 使用空唤醒器同步轮询验证队列 FIFO 语义
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);

        let mut f1 = Box::pin(q.recv());
        assert_eq!(
            f1.as_mut().poll(&mut cx),
            Poll::Ready(Some(vec![PathBuf::from("a.docx")]))
        );

        let mut f2 = Box::pin(q.recv());
        assert_eq!(f2.as_mut().poll(&mut cx), Poll::Ready(Some(vec![])));

        let mut f3 = Box::pin(q.recv());
        assert_eq!(f3.as_mut().poll(&mut cx), Poll::Ready(None));
    }
}
