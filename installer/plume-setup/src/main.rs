//! Plume Office 全中文 Win11 Fluent 风格原生 Windows 安装向导与卸载程序。
//!
//! - 交互安装：无边框 DWM 圆角阴影卡片、翡翠绿×钴蓝品牌渐变头图、内嵌高分 Logo、Per-Monitor High-DPI 自适应、
//!   实时磁盘容量提示、异步后台解压与流光胶囊进度条、一键启动完成页。
//! - 图形卸载：`--uninstall` 弹出同款现代中文确认与卸载进度界面，安全保留用户文档。
//! - 静默模式：支持 `/S [/D=安装目录]` 与 `--uninstall /S`。

#![windows_subsystem = "windows"]

mod gfx;
mod install_ops;

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, HBRUSH, HFONT, InvalidateRect,
    PAINTSTRUCT, ScreenToClient, SetBkColor, SetTextColor, DT_CENTER, DT_LEFT, DT_NOPREFIX,
    DT_PATH_ELLIPSIS, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EN_CHANGE, EN_KILLFOCUS,
    EN_SETFOCUS, ES_AUTOHSCROLL, GetClientRect, GetMessageW, GetSystemMetrics,
    GetWindowTextLengthW, GetWindowTextW, HICON, HMENU, HTCLIENT, HTCAPTION, ICON_BIG, ICON_SMALL,
    IDC_ARROW, IDC_HAND, IDI_APPLICATION, IMAGE_ICON, KillTimer, LR_DEFAULTSIZE, LoadCursorW,
    LoadIconW, LoadImageW, MSG, MoveWindow, PostMessageW, PostQuitMessage, RegisterClassW,
    SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_MINIMIZE, SW_SHOW, SendMessageW, SetCursor, SetTimer,
    SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, WM_APP, WM_COMMAND, WM_CREATE,
    WM_CTLCOLOREDIT, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST, WM_PAINT, WM_SETCURSOR, WM_SETFONT, WM_TIMER,
    WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_TABSTOP,
    SWP_NOACTIVATE, SWP_NOZORDER,
};
use windows::core::{PCWSTR, w};

use crate::gfx::{
    BackBuffer, GdiplusGuard, LogoBitmap, VectorCanvas, argb, draw_text, make_ui_font,
    measure_text_width, rgb_argb, rgb_cref,
};
use crate::install_ops::{
    APP_NAME, APP_VERSION, InstallOptions, default_install_dir, detect_installed_dir,
    estimate_required_bytes, format_size_human, perform_install, perform_uninstall,
    pick_install_folder_dialog, query_disk_free_bytes, to_wide,
};

/// 嵌入编译期打包生成的压缩载荷（`PlumeOffice.exe` + `plume-office.ico` + `使用说明.txt`）。
const PAYLOAD_ZIP: &[u8] = include_bytes!(env!("PLUME_PAYLOAD_ZIP"));

/// 嵌入 256×256 品牌主徽标（用于在安装向导头图中高清抗锯齿呈现）。
const LOGO_PNG: &[u8] = include_bytes!("../../../assets/brand/plume-logo-256.png");

/// 窗口逻辑基准尺寸（96 DPI 下 DIPs）。
const BASE_WIN_W: f32 = 580.0;
const BASE_WIN_H: f32 = 472.0;

const ID_EDIT_DIR: isize = 2001;
const TIMER_ANIM_ID: usize = 1;

const WM_SETICON_MSG: u32 = 0x0080;
const WM_APP_PROGRESS: u32 = WM_APP + 10;
const WM_APP_DONE: u32 = WM_APP + 11;
const WM_APP_ERROR: u32 = WM_APP + 12;

/// 后台安装/卸载线程向主 UI 线程传递的状态快照。
struct WorkerBridge {
    status_text: String,
    result_path: Option<PathBuf>,
    error_text: Option<String>,
}

static WORKER_BRIDGE: Mutex<WorkerBridge> = Mutex::new(WorkerBridge {
    status_text: String::new(),
    result_path: None,
    error_text: None,
});

/// 安装/卸载向导交互阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WizardPhase {
    /// 安装选项配置页。
    Ready,
    /// 后台异步安装进行中。
    Installing,
    /// 安装成功完成页。
    Completed,
    /// 卸载确认页。
    UninstallConfirm,
    /// 后台异步卸载进行中。
    Uninstalling,
    /// 卸载完成页。
    UninstallDone,
    /// 安装或卸载失败提示页。
    Error,
}

/// 所有自定义绘制的可交互热区标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HitZone {
    Minimize,
    Close,
    Browse,
    CheckDesktop,
    CheckStartMenu,
    CheckAssoc,
    PrimaryBtn,
    SecondaryBtn,
}

/// 逻辑矩形（单位：DIP，绘制与命中测试时统一按当前窗口 DPI 缩放）。
#[derive(Debug, Clone, Copy)]
struct DipRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl DipRect {
    const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    fn contains(&self, px_x: f32, px_y: f32, scale: f32) -> bool {
        let sx = self.x * scale;
        let sy = self.y * scale;
        let sw = self.w * scale;
        let sh = self.h * scale;
        px_x >= sx && px_x <= sx + sw && px_y >= sy && px_y <= sy + sh
    }

    fn to_rect(&self, scale: f32) -> RECT {
        RECT {
            left: (self.x * scale).round() as i32,
            top: (self.y * scale).round() as i32,
            right: ((self.x + self.w) * scale).round() as i32,
            bottom: ((self.y + self.h) * scale).round() as i32,
        }
    }
}

/// DPI 适配字号集合（DPI 变更时重建释放）。
struct UiFonts {
    hero_title: HFONT,
    hero_sub: HFONT,
    pill: HFONT,
    section_title: HFONT,
    body: HFONT,
    body_semi: HFONT,
    caption: HFONT,
    percent: HFONT,
    done_title: HFONT,
    edit: HFONT,
}

impl UiFonts {
    unsafe fn create(scale: f32) -> Self {
        let s = |dip: f32| (dip * scale).round().max(10.0) as i32;
        unsafe {
            Self {
                hero_title: make_ui_font(s(23.0), 700),
                hero_sub: make_ui_font(s(13.0), 400),
                pill: make_ui_font(s(11.0), 600),
                section_title: make_ui_font(s(13.0), 600),
                body: make_ui_font(s(13.0), 400),
                body_semi: make_ui_font(s(13.5), 600),
                caption: make_ui_font(s(11.5), 400),
                percent: make_ui_font(s(20.0), 700),
                done_title: make_ui_font(s(18.5), 700),
                edit: make_ui_font(s(13.0), 400),
            }
        }
    }

    unsafe fn destroy(&mut self) {
        let all = [
            self.hero_title,
            self.hero_sub,
            self.pill,
            self.section_title,
            self.body,
            self.body_semi,
            self.caption,
            self.percent,
            self.done_title,
            self.edit,
        ];
        unsafe {
            for f in all {
                if !f.0.is_null() {
                    let _ = DeleteObject(f.into());
                }
            }
        }
    }
}

/// 安装向导完整运行时 UI 状态。
struct WizardState {
    uninstall_mode: bool,
    phase: WizardPhase,
    dpi: u32,
    edit_dir: HWND,
    edit_focused: bool,
    edit_bg_brush: HBRUSH,
    fonts: UiFonts,
    logo: Option<LogoBitmap>,

    // 安装选项
    install_dir: PathBuf,
    chk_desktop: bool,
    chk_startmenu: bool,
    chk_assoc: bool,
    required_bytes: u64,
    free_bytes: Option<u64>,

    // 进度与动画状态
    target_progress: f32,
    display_progress: f32,
    shimmer_phase: f32,
    status_text: String,
    installed_exe: Option<PathBuf>,
    uninstalled_dir: Option<PathBuf>,
    error_message: String,

    // 鼠标悬停与按压反馈
    hover_zone: Option<HitZone>,
    pressed_zone: Option<HitZone>,
    tracking_mouse: bool,
}

impl WizardState {
    #[inline]
    fn scale(&self) -> f32 {
        (self.dpi as f32 / 96.0).clamp(1.0, 3.0)
    }

    /// 刷新目标安装目录所在磁盘分区的可用空间。
    fn refresh_disk_space(&mut self) {
        self.free_bytes = query_disk_free_bytes(&self.install_dir);
    }

    /// 返回当前阶段所有可点击热区及其逻辑矩形。
    fn hit_zones(&self) -> Vec<(HitZone, DipRect)> {
        let mut zones = vec![
            (HitZone::Minimize, RECT_BTN_MIN),
            (HitZone::Close, RECT_BTN_CLOSE),
        ];
        match self.phase {
            WizardPhase::Ready => {
                zones.push((HitZone::Browse, RECT_BTN_BROWSE));
                zones.push((HitZone::CheckDesktop, RECT_CHK_DESKTOP));
                zones.push((HitZone::CheckStartMenu, RECT_CHK_STARTMENU));
                zones.push((HitZone::CheckAssoc, RECT_CHK_ASSOC));
                zones.push((HitZone::SecondaryBtn, RECT_BTN_SECONDARY));
                zones.push((HitZone::PrimaryBtn, RECT_BTN_PRIMARY));
            }
            WizardPhase::Completed => {
                zones.push((HitZone::SecondaryBtn, RECT_BTN_DONE_SECONDARY));
                zones.push((HitZone::PrimaryBtn, RECT_BTN_DONE_PRIMARY));
            }
            WizardPhase::UninstallConfirm => {
                zones.push((HitZone::SecondaryBtn, RECT_BTN_SECONDARY));
                zones.push((HitZone::PrimaryBtn, RECT_BTN_PRIMARY));
            }
            WizardPhase::UninstallDone => {
                zones.push((HitZone::PrimaryBtn, RECT_BTN_SINGLE_CLOSE));
            }
            WizardPhase::Error => {
                zones.push((HitZone::SecondaryBtn, RECT_BTN_SECONDARY));
                zones.push((HitZone::PrimaryBtn, RECT_BTN_PRIMARY));
            }
            WizardPhase::Installing | WizardPhase::Uninstalling => {}
        }
        zones
    }

    /// 执行热区命中测试。
    fn hit_test(&self, px_x: f32, px_y: f32) -> Option<HitZone> {
        let scale = self.scale();
        for (zone, rect) in self.hit_zones() {
            if rect.contains(px_x, px_y, scale) {
                // 安装/卸载执行期间禁用右上角关闭按钮，防止半途中断损坏文件
                if zone == HitZone::Close
                    && matches!(
                        self.phase,
                        WizardPhase::Installing | WizardPhase::Uninstalling
                    )
                {
                    return None;
                }
                return Some(zone);
            }
        }
        None
    }
}

// ==================== 逻辑坐标常量（96 DPI 基准，渲染时自动乘 DPI 缩放因子） ====================

const HERO_HEIGHT: f32 = 132.0;
const FOOTER_TOP: f32 = 406.0;

const RECT_BTN_MIN: DipRect = DipRect::new(500.0, 10.0, 34.0, 28.0);
const RECT_BTN_CLOSE: DipRect = DipRect::new(538.0, 10.0, 34.0, 28.0);

const RECT_CARD_PATH: DipRect = DipRect::new(24.0, 148.0, 532.0, 92.0);
const RECT_INPUT_BOX: DipRect = DipRect::new(40.0, 188.0, 404.0, 36.0);
const RECT_BTN_BROWSE: DipRect = DipRect::new(452.0, 188.0, 88.0, 36.0);

const RECT_CARD_OPTS: DipRect = DipRect::new(24.0, 252.0, 532.0, 138.0);
const RECT_CHK_DESKTOP: DipRect = DipRect::new(34.0, 286.0, 512.0, 30.0);
const RECT_CHK_STARTMENU: DipRect = DipRect::new(34.0, 318.0, 512.0, 30.0);
const RECT_CHK_ASSOC: DipRect = DipRect::new(34.0, 350.0, 512.0, 30.0);

const RECT_BTN_SECONDARY: DipRect = DipRect::new(324.0, 421.0, 88.0, 36.0);
const RECT_BTN_PRIMARY: DipRect = DipRect::new(422.0, 421.0, 134.0, 36.0);

const RECT_BTN_DONE_SECONDARY: DipRect = DipRect::new(300.0, 421.0, 88.0, 36.0);
const RECT_BTN_DONE_PRIMARY: DipRect = DipRect::new(398.0, 421.0, 158.0, 36.0);
const RECT_BTN_SINGLE_CLOSE: DipRect = DipRect::new(446.0, 421.0, 110.0, 36.0);

thread_local! {
    static WIZARD_STATE: RefCell<Option<WizardState>> = const { RefCell::new(None) };
    static START_UNINSTALL_MODE: RefCell<bool> = const { RefCell::new(false) };
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let silent = args
        .iter()
        .any(|a| a.eq_ignore_ascii_case("/S") || a == "--silent");
    let uninstall_mode = args
        .iter()
        .any(|a| a.eq_ignore_ascii_case("--uninstall") || a.eq_ignore_ascii_case("/U"));

    // 静默卸载模式
    if uninstall_mode && silent {
        if let Err(err) = perform_uninstall() {
            eprintln!("静默卸载失败: {err}");
            std::process::exit(1);
        }
        return;
    }

    // 静默安装模式（支持 `/S /D=路径`）
    if !uninstall_mode && silent {
        let mut opts = InstallOptions::default();
        if let Some(d_arg) = args
            .iter()
            .find(|a| a.starts_with("/D=") || a.starts_with("/d="))
        {
            let custom = d_arg[3..].trim_matches('"');
            if !custom.is_empty() {
                opts.install_dir = PathBuf::from(custom);
            }
        }
        if let Err(err) = perform_install(PAYLOAD_ZIP, &opts, |_, _| {}) {
            eprintln!("静默安装失败: {err}");
            std::process::exit(1);
        }
        return;
    }

    // 交互式 Win11 Fluent 全中文安装 / 卸载向导
    START_UNINSTALL_MODE.with(|m| *m.borrow_mut() = uninstall_mode);
    run_gui_wizard(uninstall_mode);
}

/// 启动无边框 Win11 圆角阴影 Fluent 安装 / 卸载向导主循环。
fn run_gui_wizard(uninstall_mode: bool) {
    let _gdip = GdiplusGuard::startup();

    unsafe {
        let hinstance: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let class_name = w!("PlumeOfficeFluentSetupWnd");

        let app_icon = LoadImageW(
            Some(hinstance),
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            48,
            48,
            LR_DEFAULTSIZE,
        )
        .ok()
        .map(|h| HICON(h.0))
        .unwrap_or_else(|| LoadIconW(None, IDI_APPLICATION).unwrap_or_default());

        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            hIcon: app_icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let title = to_wide(&if uninstall_mode {
            format!("卸载 {APP_NAME}")
        } else {
            format!("{APP_NAME} {APP_VERSION} 安装向导")
        });

        // 先按默认尺寸创建，随后在 WM_CREATE 中读取精确窗口 DPI 并居中定位
        let hwnd = CreateWindowExW(
            Default::default(),
            class_name,
            PCWSTR(title.as_ptr()),
            WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU | WS_CLIPCHILDREN,
            0,
            0,
            BASE_WIN_W as i32,
            BASE_WIN_H as i32,
            None,
            None,
            Some(hinstance),
            None,
        )
        .expect("创建 Plume Office 安装向导窗口失败");

        // 启用 Win11 原生 8px 圆角窗口与柔和 DWM 投影
        let round_pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round_pref as *const _ as *const _,
            std::mem::size_of_val(&round_pref) as u32,
        );
        let margins = MARGINS {
            cxLeftWidth: 0,
            cxRightWidth: 0,
            cyTopHeight: 0,
            cyBottomHeight: 1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

        let _ = SendMessageW(
            hwnd,
            WM_SETICON_MSG,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(app_icon.0 as isize)),
        );
        let _ = SendMessageW(
            hwnd,
            WM_SETICON_MSG,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(app_icon.0 as isize)),
        );

        // 按真实 Per-Monitor DPI 精确调整窗口尺寸并屏幕居中
        let dpi = GetDpiForWindow(hwnd).max(96);
        let scale = dpi as f32 / 96.0;
        let phys_w = (BASE_WIN_W * scale).round() as i32;
        let phys_h = (BASE_WIN_H * scale).round() as i32;
        let sx = ((GetSystemMetrics(SM_CXSCREEN) - phys_w) / 2).max(0);
        let sy = ((GetSystemMetrics(SM_CYSCREEN) - phys_h) / 2).max(0);
        let _ = SetWindowPos(
            hwnd,
            None,
            sx,
            sy,
            phys_w,
            phys_h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        sync_edit_box_layout(hwnd);

        let _ = ShowWindow(hwnd, SW_SHOW);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// 同步内嵌路径输入框的可见性、DPI 位置与字体（严格先释放 `WIZARD_STATE` 借用再发送 Win32 控件消息，杜绝 `EN_KILLFOCUS` 重入 panic）。
unsafe fn sync_edit_box_layout(hwnd: HWND) {
    let layout_info = WIZARD_STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|st| (st.edit_dir, st.fonts.edit, st.scale(), st.phase == WizardPhase::Ready))
    });
    let Some((edit_dir, edit_font, scale, visible)) = layout_info else {
        return;
    };
    unsafe {
        let _ = ShowWindow(edit_dir, if visible { SW_SHOW } else { SW_HIDE });
        if visible {
            let pad_x = (11.0 * scale).round() as i32;
            let edit_h = (18.0 * scale).round() as i32;
            let box_r = RECT_INPUT_BOX.to_rect(scale);
            let top_y = box_r.top + ((box_r.bottom - box_r.top - edit_h) / 2).max(2);
            let _ = MoveWindow(
                edit_dir,
                box_r.left + pad_x,
                top_y,
                (box_r.right - box_r.left - pad_x * 2).max(60),
                edit_h,
                true,
            );
            let _ = SendMessageW(
                edit_dir,
                WM_SETFONT,
                Some(WPARAM(edit_font.0 as usize)),
                Some(LPARAM(1)),
            );
        }
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// 读取 Win32 控件当前文本。
unsafe fn get_window_string(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

/// 触发重绘。
#[inline]
unsafe fn request_repaint(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// 启动后台异步安装线程，通过消息实时驱动流光进度条与步骤状态。
fn start_background_install(hwnd: HWND) {
    let opts = WIZARD_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let st = borrow.as_mut().unwrap();
        let raw_dir = unsafe { get_window_string(st.edit_dir) };
        let chosen = if raw_dir.trim().is_empty() {
            default_install_dir()
        } else {
            PathBuf::from(raw_dir.trim())
        };
        st.install_dir = chosen.clone();
        st.phase = WizardPhase::Installing;
        st.target_progress = 4.0;
        st.display_progress = 2.0;
        st.shimmer_phase = 0.0;
        st.status_text = "正在准备安装目录与释放环境...".to_string();
        st.hover_zone = None;
        st.pressed_zone = None;
        InstallOptions {
            install_dir: chosen,
            create_desktop_shortcut: st.chk_desktop,
            create_start_menu: st.chk_startmenu,
            register_file_assoc: st.chk_assoc,
        }
    });

    unsafe {
        sync_edit_box_layout(hwnd);
        let _ = SetTimer(Some(hwnd), TIMER_ANIM_ID, 30, None);
    }

    let hwnd_raw = hwnd.0 as usize;
    std::thread::spawn(move || {
        let target_hwnd = HWND(hwnd_raw as *mut _);
        let res = perform_install(PAYLOAD_ZIP, &opts, |pct, msg| {
            if let Ok(mut b) = WORKER_BRIDGE.lock() {
                b.status_text = msg.to_string();
            }
            unsafe {
                let _ = PostMessageW(
                    Some(target_hwnd),
                    WM_APP_PROGRESS,
                    WPARAM(pct as usize),
                    LPARAM(0),
                );
            }
        });

        match res {
            Ok(main_exe) => {
                if let Ok(mut b) = WORKER_BRIDGE.lock() {
                    b.result_path = Some(main_exe);
                    b.status_text = "Plume Office 已安装完成！".to_string();
                }
                unsafe {
                    let _ = PostMessageW(Some(target_hwnd), WM_APP_DONE, WPARAM(0), LPARAM(0));
                }
            }
            Err(err) => {
                if let Ok(mut b) = WORKER_BRIDGE.lock() {
                    b.error_text = Some(err);
                }
                unsafe {
                    let _ = PostMessageW(Some(target_hwnd), WM_APP_ERROR, WPARAM(0), LPARAM(0));
                }
            }
        }
    });
}

/// 启动后台异步卸载线程。
fn start_background_uninstall(hwnd: HWND) {
    WIZARD_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let st = borrow.as_mut().unwrap();
        st.phase = WizardPhase::Uninstalling;
        st.target_progress = 25.0;
        st.display_progress = 8.0;
        st.shimmer_phase = 0.0;
        st.status_text = "正在清理快捷方式、文件关联与安装目录...".to_string();
        st.hover_zone = None;
        st.pressed_zone = None;
    });

    unsafe {
        let _ = SetTimer(Some(hwnd), TIMER_ANIM_ID, 30, None);
        request_repaint(hwnd);
    }

    let hwnd_raw = hwnd.0 as usize;
    std::thread::spawn(move || {
        let target_hwnd = HWND(hwnd_raw as *mut _);
        match perform_uninstall() {
            Ok(dir) => {
                if let Ok(mut b) = WORKER_BRIDGE.lock() {
                    b.result_path = Some(dir);
                    b.status_text = "已彻底卸载 Plume Office。".to_string();
                }
                unsafe {
                    let _ = PostMessageW(Some(target_hwnd), WM_APP_DONE, WPARAM(0), LPARAM(0));
                }
            }
            Err(err) => {
                if let Ok(mut b) = WORKER_BRIDGE.lock() {
                    b.error_text = Some(err);
                }
                unsafe {
                    let _ = PostMessageW(Some(target_hwnd), WM_APP_ERROR, WPARAM(0), LPARAM(0));
                }
            }
        }
    });
}

/// 执行用户点击某热区对应的业务逻辑。
fn trigger_zone_action(hwnd: HWND, zone: HitZone) {
    match zone {
        HitZone::Minimize => unsafe {
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
        },
        HitZone::Close => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        HitZone::Browse => {
            let edit_hwnd = WIZARD_STATE.with(|cell| cell.borrow().as_ref().map(|st| st.edit_dir));
            let cur_dir = edit_hwnd
                .map(|h| unsafe { get_window_string(h) })
                .filter(|s| !s.trim().is_empty())
                .map(|s| PathBuf::from(s.trim()))
                .unwrap_or_else(default_install_dir);

            if let Some(chosen) = pick_install_folder_dialog(hwnd, &cur_dir) {
                let w_dir = to_wide(&chosen.display().to_string());
                let target_edit = WIZARD_STATE.with(|cell| {
                    cell.borrow_mut().as_mut().map(|st| {
                        st.install_dir = chosen;
                        st.refresh_disk_space();
                        st.edit_dir
                    })
                });
                // 必须在释放 `WIZARD_STATE.borrow_mut()` 之后再调用 `SetWindowTextW`，
                // 因为 `SetWindowTextW` 会同步向父窗口发送 `WM_COMMAND(EN_CHANGE)`，否则触发 `RefCell` 重入 panic 闪退。
                if let Some(edit) = target_edit {
                    unsafe {
                        let _ = SetWindowTextW(edit, PCWSTR(w_dir.as_ptr()));
                    }
                }
                unsafe { request_repaint(hwnd) };
            }
        }
        HitZone::CheckDesktop => {
            WIZARD_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.chk_desktop = !st.chk_desktop;
                }
            });
            unsafe { request_repaint(hwnd) };
        }
        HitZone::CheckStartMenu => {
            WIZARD_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.chk_startmenu = !st.chk_startmenu;
                }
            });
            unsafe { request_repaint(hwnd) };
        }
        HitZone::CheckAssoc => {
            WIZARD_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.chk_assoc = !st.chk_assoc;
                }
            });
            unsafe { request_repaint(hwnd) };
        }
        HitZone::SecondaryBtn => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        HitZone::PrimaryBtn => {
            let phase = WIZARD_STATE.with(|c| c.borrow().as_ref().map(|s| s.phase));
            match phase {
                Some(WizardPhase::Ready) => start_background_install(hwnd),
                Some(WizardPhase::Completed) => {
                    let exe = WIZARD_STATE.with(|c| {
                        c.borrow()
                            .as_ref()
                            .and_then(|s| s.installed_exe.clone())
                    });
                    if let Some(path) = exe {
                        let _ = Command::new(path).spawn();
                    }
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                }
                Some(WizardPhase::UninstallConfirm) => start_background_uninstall(hwnd),
                Some(WizardPhase::UninstallDone) => unsafe {
                    let _ = DestroyWindow(hwnd);
                },
                Some(WizardPhase::Error) => {
                    WIZARD_STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            st.phase = if st.uninstall_mode {
                                WizardPhase::UninstallConfirm
                            } else {
                                WizardPhase::Ready
                            };
                            st.error_message.clear();
                        }
                    });
                    unsafe { sync_edit_box_layout(hwnd) };
                }
                _ => {}
            }
        }
    }
}

/// 窗口消息过程：完整处理双缓冲绘制、DPI 缩放、无边框拖动、悬停动效与异步安装消息。
unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
                let dpi = GetDpiForWindow(hwnd).max(96);
                let scale = dpi as f32 / 96.0;
                let uninstall_mode = START_UNINSTALL_MODE.with(|m| *m.borrow());
                let init_dir = if uninstall_mode {
                    detect_installed_dir()
                } else {
                    default_install_dir()
                };

                let w_dir = to_wide(&init_dir.display().to_string());
                let edit_dir = CreateWindowExW(
                    Default::default(),
                    w!("EDIT"),
                    PCWSTR(w_dir.as_ptr()),
                    WS_CHILD | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                    0,
                    0,
                    100,
                    24,
                    Some(hwnd),
                    Some(HMENU(ID_EDIT_DIR as *mut _)),
                    Some(hinst),
                    None,
                )
                .expect("创建安装路径输入框失败");

                let fonts = UiFonts::create(scale);
                let edit_bg_brush = CreateSolidBrush(COLORREF(0x00FFFFFF));
                let required_bytes = estimate_required_bytes(PAYLOAD_ZIP);
                let free_bytes = query_disk_free_bytes(&init_dir);

                let state = WizardState {
                    uninstall_mode,
                    phase: if uninstall_mode {
                        WizardPhase::UninstallConfirm
                    } else {
                        WizardPhase::Ready
                    },
                    dpi,
                    edit_dir,
                    edit_focused: false,
                    edit_bg_brush,
                    fonts,
                    logo: LogoBitmap::from_png_bytes(LOGO_PNG),
                    install_dir: init_dir,
                    chk_desktop: true,
                    chk_startmenu: true,
                    chk_assoc: true,
                    required_bytes,
                    free_bytes,
                    target_progress: 0.0,
                    display_progress: 0.0,
                    shimmer_phase: 0.0,
                    status_text: "就绪".to_string(),
                    installed_exe: None,
                    uninstalled_dir: None,
                    error_message: String::new(),
                    hover_zone: None,
                    pressed_zone: None,
                    tracking_mouse: false,
                };

                WIZARD_STATE.with(|c| *c.borrow_mut() = Some(state));
                sync_edit_box_layout(hwnd);
                LRESULT(0)
            }

            WM_ERASEBKGND => LRESULT(1),

            WM_NCHITTEST => {
                // 顶部品牌渐变头图非按钮区域支持整块按住拖动窗口
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut pt = POINT { x, y };
                let _ = ScreenToClient(hwnd, &mut pt);

                let is_caption = WIZARD_STATE.with(|c| {
                    let borrow = c.borrow();
                    let Some(st) = borrow.as_ref() else {
                        return false;
                    };
                    let scale = st.scale();
                    let px_x = pt.x as f32;
                    let px_y = pt.y as f32;
                    px_y >= 0.0
                        && px_y <= HERO_HEIGHT * scale
                        && !RECT_BTN_MIN.contains(px_x, px_y, scale)
                        && !RECT_BTN_CLOSE.contains(px_x, px_y, scale)
                });

                if is_caption {
                    LRESULT(HTCAPTION as isize)
                } else {
                    LRESULT(HTCLIENT as isize)
                }
            }

            WM_SETCURSOR => {
                if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                    let hand = WIZARD_STATE.with(|c| {
                        c.borrow()
                            .as_ref()
                            .is_some_and(|st| st.hover_zone.is_some())
                    });
                    if hand {
                        if let Ok(cur) = LoadCursorW(None, IDC_HAND) {
                            SetCursor(Some(cur));
                            return LRESULT(1);
                        }
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            WM_MOUSEMOVE => {
                let px_x = (lparam.0 & 0xFFFF) as i16 as f32;
                let px_y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let mut need_repaint = false;
                let mut need_track = false;

                WIZARD_STATE.with(|c| {
                    if let Some(st) = c.borrow_mut().as_mut() {
                        if !st.tracking_mouse {
                            st.tracking_mouse = true;
                            need_track = true;
                        }
                        let hit = st.hit_test(px_x, px_y);
                        if hit != st.hover_zone {
                            st.hover_zone = hit;
                            need_repaint = true;
                        }
                    }
                });

                if need_track {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                }

                if need_repaint {
                    request_repaint(hwnd);
                }
                LRESULT(0)
            }

            WM_MOUSELEAVE => {
                WIZARD_STATE.with(|c| {
                    if let Some(st) = c.borrow_mut().as_mut() {
                        st.tracking_mouse = false;
                        st.hover_zone = None;
                        st.pressed_zone = None;
                    }
                });
                request_repaint(hwnd);
                LRESULT(0)
            }

            WM_LBUTTONDOWN => {
                let px_x = (lparam.0 & 0xFFFF) as i16 as f32;
                let px_y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let hit = WIZARD_STATE.with(|c| {
                    if let Some(st) = c.borrow_mut().as_mut() {
                        let h = st.hit_test(px_x, px_y);
                        st.pressed_zone = h;
                        h
                    } else {
                        None
                    }
                });
                if hit.is_some() {
                    SetCapture(hwnd);
                    request_repaint(hwnd);
                }
                LRESULT(0)
            }

            WM_LBUTTONUP => {
                let px_x = (lparam.0 & 0xFFFF) as i16 as f32;
                let px_y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let fire_zone = WIZARD_STATE.with(|c| {
                    if let Some(st) = c.borrow_mut().as_mut() {
                        let pressed = st.pressed_zone.take();
                        let current = st.hit_test(px_x, px_y);
                        st.hover_zone = current;
                        if pressed.is_some() && pressed == current {
                            pressed
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                });
                let _ = ReleaseCapture();
                request_repaint(hwnd);
                if let Some(zone) = fire_zone {
                    trigger_zone_action(hwnd, zone);
                }
                LRESULT(0)
            }

            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                if vk == VK_RETURN.0 {
                    trigger_zone_action(hwnd, HitZone::PrimaryBtn);
                } else if vk == VK_ESCAPE.0 {
                    let can_close = WIZARD_STATE.with(|c| {
                        c.borrow().as_ref().is_none_or(|st| {
                            !matches!(st.phase, WizardPhase::Installing | WizardPhase::Uninstalling)
                        })
                    });
                    if can_close {
                        let _ = DestroyWindow(hwnd);
                    }
                }
                LRESULT(0)
            }

            WM_COMMAND => {
                let ctrl_id = (wparam.0 & 0xFFFF) as isize;
                let notify_code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                if ctrl_id == ID_EDIT_DIR {
                    if notify_code == EN_SETFOCUS {
                        WIZARD_STATE.with(|c| {
                            if let Some(st) = c.borrow_mut().as_mut() {
                                st.edit_focused = true;
                            }
                        });
                        request_repaint(hwnd);
                    } else if notify_code == EN_KILLFOCUS {
                        WIZARD_STATE.with(|c| {
                            if let Some(st) = c.borrow_mut().as_mut() {
                                st.edit_focused = false;
                            }
                        });
                        request_repaint(hwnd);
                    } else if notify_code == EN_CHANGE {
                        let edit_hwnd =
                            WIZARD_STATE.with(|c| c.borrow().as_ref().map(|st| st.edit_dir));
                        if let Some(edit) = edit_hwnd {
                            let txt = get_window_string(edit);
                            WIZARD_STATE.with(|c| {
                                if let Some(st) = c.borrow_mut().as_mut()
                                    && !txt.trim().is_empty()
                                {
                                    st.install_dir = PathBuf::from(txt.trim());
                                    st.refresh_disk_space();
                                }
                            });
                        }
                        request_repaint(hwnd);
                    }
                }
                LRESULT(0)
            }

            WM_CTLCOLOREDIT => {
                let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
                SetTextColor(hdc, rgb_cref(0x0F172A));
                SetBkColor(hdc, rgb_cref(0xFFFFFF));
                let brush_ptr = WIZARD_STATE.with(|c| {
                    c.borrow()
                        .as_ref()
                        .map(|st| st.edit_bg_brush.0 as isize)
                        .unwrap_or(0)
                });
                LRESULT(brush_ptr)
            }

            WM_TIMER => {
                if wparam.0 == TIMER_ANIM_ID {
                    WIZARD_STATE.with(|c| {
                        if let Some(st) = c.borrow_mut().as_mut() {
                            st.shimmer_phase = (st.shimmer_phase + 0.035) % 1.0;
                            let diff = st.target_progress - st.display_progress;
                            if diff.abs() > 0.2 {
                                st.display_progress += diff * 0.22;
                            } else {
                                st.display_progress = st.target_progress;
                            }
                        }
                    });
                    request_repaint(hwnd);
                }
                LRESULT(0)
            }

            WM_APP_PROGRESS => {
                let pct = (wparam.0 as f32).clamp(0.0, 100.0);
                let msg_txt = WORKER_BRIDGE
                    .lock()
                    .ok()
                    .map(|b| b.status_text.clone())
                    .unwrap_or_default();
                WIZARD_STATE.with(|c| {
                    if let Some(st) = c.borrow_mut().as_mut() {
                        st.target_progress = pct;
                        if !msg_txt.is_empty() {
                            st.status_text = msg_txt;
                        }
                    }
                });
                request_repaint(hwnd);
                LRESULT(0)
            }

            WM_APP_DONE => {
                let _ = KillTimer(Some(hwnd), TIMER_ANIM_ID);
                let (result_path, status) = WORKER_BRIDGE
                    .lock()
                    .ok()
                    .map(|b| (b.result_path.clone(), b.status_text.clone()))
                    .unwrap_or((None, String::new()));
                WIZARD_STATE.with(|c| {
                    if let Some(st) = c.borrow_mut().as_mut() {
                        st.target_progress = 100.0;
                        st.display_progress = 100.0;
                        st.status_text = status;
                        if st.uninstall_mode {
                            st.uninstalled_dir = result_path;
                            st.phase = WizardPhase::UninstallDone;
                        } else {
                            st.installed_exe = result_path;
                            st.phase = WizardPhase::Completed;
                        }
                    }
                });
                request_repaint(hwnd);
                LRESULT(0)
            }

            WM_APP_ERROR => {
                let _ = KillTimer(Some(hwnd), TIMER_ANIM_ID);
                let err = WORKER_BRIDGE
                    .lock()
                    .ok()
                    .and_then(|b| b.error_text.clone())
                    .unwrap_or_else(|| "执行过程中发生未知错误".to_string());
                WIZARD_STATE.with(|c| {
                    if let Some(st) = c.borrow_mut().as_mut() {
                        st.error_message = err;
                        st.phase = WizardPhase::Error;
                    }
                });
                request_repaint(hwnd);
                LRESULT(0)
            }

            WM_DPICHANGED => {
                let new_dpi = ((wparam.0 & 0xFFFF) as u32).max(96);
                let suggested = *(lparam.0 as *const RECT);
                WIZARD_STATE.with(|c| {
                    if let Some(st) = c.borrow_mut().as_mut() {
                        st.dpi = new_dpi;
                        st.fonts.destroy();
                        st.fonts = UiFonts::create(st.scale());
                    }
                });
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                sync_edit_box_layout(hwnd);
                LRESULT(0)
            }

            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let w = (rc.right - rc.left).max(1);
                let h = (rc.bottom - rc.top).max(1);

                let bb = BackBuffer::new(hdc, w, h);
                WIZARD_STATE.with(|c| {
                    if let Some(st) = c.borrow().as_ref() {
                        paint_wizard_frame(st, &bb, w as f32, h as f32);
                    }
                });
                bb.present(hdc);

                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }

            WM_DESTROY => {
                let _ = KillTimer(Some(hwnd), TIMER_ANIM_ID);
                WIZARD_STATE.with(|c| {
                    if let Some(mut st) = c.borrow_mut().take() {
                        st.fonts.destroy();
                        if !st.edit_bg_brush.0.is_null() {
                            let _ = DeleteObject(st.edit_bg_brush.into());
                        }
                    }
                });
                PostQuitMessage(0);
                LRESULT(0)
            }

            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

// ==================== Win11 Fluent 全中文安装向导双缓冲画面绘制 ====================

/// 完整绘制单帧安装向导界面（头图、主体卡片、进度/完成态、底部操作栏与精微边线）。
unsafe fn paint_wizard_frame(st: &WizardState, bb: &BackBuffer, phys_w: f32, phys_h: f32) {
    let Some(cv) = VectorCanvas::from_hdc(bb.hdc()) else {
        return;
    };
    let s = st.scale();
    let hdc = bb.hdc();

    // 1. 画布柔灰底色（#F5F7FA）
    cv.fill_rect(0.0, 0.0, phys_w, phys_h, rgb_argb(0xF5F7FA));

    // 2. 顶部品牌渐变头图（呼应 Logo 翡翠绿 × 钴蓝交织羽毛，卸载模式切换沉稳黛红）
    let hero_h = HERO_HEIGHT * s;
    let (hero_c1, hero_c2) = if st.uninstall_mode {
        (rgb_argb(0x6B1D2A), rgb_argb(0x334155))
    } else {
        (rgb_argb(0x135032), rgb_argb(0x22588C))
    };
    cv.fill_rect_gradient(
        0.0,
        0.0,
        phys_w,
        hero_h,
        (0.0, 0.0),
        (phys_w, hero_h),
        hero_c1,
        hero_c2,
    );

    // 柔和半透明几何装饰光晕（增添 Win11 层次质感）
    cv.fill_ellipse(
        396.0 * s,
        -48.0 * s,
        210.0 * s,
        210.0 * s,
        argb(20, 255, 255, 255),
    );
    cv.fill_ellipse(
        472.0 * s,
        36.0 * s,
        142.0 * s,
        142.0 * s,
        argb(14, 255, 255, 255),
    );
    cv.fill_ellipse(
        -38.0 * s,
        74.0 * s,
        118.0 * s,
        118.0 * s,
        argb(12, 255, 255, 255),
    );

    // 3. 右上角无边框窗口控制按钮（最小化 ─ / 关闭 ×）
    paint_window_controls(st, &cv, s);

    // 4. 品牌白底圆角徽章 + 高清抗锯齿 Plume Logo
    let badge_x = 26.0 * s;
    let badge_y = 28.0 * s;
    let badge_sz = 68.0 * s;
    cv.fill_round_rect(
        badge_x - 2.0 * s,
        badge_y - 2.0 * s,
        badge_sz + 4.0 * s,
        badge_sz + 4.0 * s,
        18.0 * s,
        argb(38, 255, 255, 255),
    );
    cv.fill_round_rect(
        badge_x,
        badge_y,
        badge_sz,
        badge_sz,
        16.0 * s,
        rgb_argb(0xFFFFFF),
    );
    if let Some(ref logo) = st.logo {
        let pad = 6.0 * s;
        cv.draw_logo(
            logo,
            badge_x + pad,
            badge_y + pad,
            badge_sz - pad * 2.0,
            badge_sz - pad * 2.0,
        );
    }

    // 5. 头图主标题、版本胶囊、副标题与特性标签
    let hero_title = if st.uninstall_mode {
        format!("卸载 {APP_NAME}")
    } else {
        APP_NAME.to_string()
    };
    unsafe {
        draw_text(
            hdc,
            &hero_title,
            DipRect::new(112.0, 26.0, 250.0, 32.0).to_rect(s),
            st.fonts.hero_title,
            0xFFFFFF,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    // 版本胶囊（v0.1.0）：按真实字体宽度动态偏移，彻底杜绝与主标题重叠
    let title_w_dip = unsafe { measure_text_width(hdc, &hero_title, st.fonts.hero_title) as f32 / s };
    let ver_x = (112.0 + title_w_dip + 10.0).min(436.0);
    cv.fill_round_rect(
        ver_x * s,
        32.0 * s,
        54.0 * s,
        21.0 * s,
        10.5 * s,
        argb(46, 255, 255, 255),
    );
    cv.stroke_round_rect(
        ver_x * s,
        32.0 * s,
        54.0 * s,
        21.0 * s,
        10.5 * s,
        argb(72, 255, 255, 255),
        1.0 * s,
    );
    unsafe {
        draw_text(
            hdc,
            &format!("v{APP_VERSION}"),
            DipRect::new(ver_x, 32.0, 54.0, 21.0).to_rect(s),
            st.fonts.pill,
            0xFFFFFF,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    let hero_sub = if st.uninstall_mode {
        "安全移除程序文件与系统集成项 · 绝不删除您的个人办公文档"
    } else {
        "Windows 原生高性能 Word / Excel 办公套件 · 极速启动"
    };
    unsafe {
        draw_text(
            hdc,
            hero_sub,
            DipRect::new(112.0, 61.0, 444.0, 22.0).to_rect(s),
            st.fonts.hero_sub,
            0xE2F3EA,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    // 特性胶囊条
    let pills: &[(&str, f32)] = if st.uninstall_mode {
        &[("洁净卸载", 74.0), ("保留文档数据", 96.0)]
    } else {
        &[
            ("纯 Rust 原生", 90.0),
            ("零广告纯本地", 94.0),
            (".xlsx / .docx 双模", 122.0),
        ]
    };
    let mut px_cur = 112.0;
    for &(label, w) in pills {
        cv.fill_round_rect(
            px_cur * s,
            90.0 * s,
            w * s,
            22.0 * s,
            11.0 * s,
            argb(34, 255, 255, 255),
        );
        cv.stroke_round_rect(
            px_cur * s,
            90.0 * s,
            w * s,
            22.0 * s,
            11.0 * s,
            argb(56, 255, 255, 255),
            1.0 * s,
        );
        unsafe {
            draw_text(
                hdc,
                label,
                DipRect::new(px_cur, 90.0, w, 22.0).to_rect(s),
                st.fonts.pill,
                0xF1FAF5,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
        }
        px_cur += w + 8.0;
    }

    // 6. 中央主内容区（按当前阶段渲染不同卡片）
    match st.phase {
        WizardPhase::Ready => unsafe { paint_ready_cards(st, &cv, hdc, s) },
        WizardPhase::Installing => unsafe { paint_progress_card(st, &cv, hdc, s, false) },
        WizardPhase::Completed => unsafe { paint_completed_card(st, &cv, hdc, s) },
        WizardPhase::UninstallConfirm => unsafe { paint_uninstall_confirm_card(st, &cv, hdc, s) },
        WizardPhase::Uninstalling => unsafe { paint_progress_card(st, &cv, hdc, s, true) },
        WizardPhase::UninstallDone => unsafe { paint_uninstall_done_card(st, &cv, hdc, s) },
        WizardPhase::Error => unsafe { paint_error_card(st, &cv, hdc, s) },
    }

    // 7. 底部固定白底操作栏
    unsafe { paint_footer_bar(st, &cv, hdc, phys_w, phys_h, s) };

    // 8. 外圈 1px 精微描边（兼顾 Windows 10 无 DWM 圆角时的精致轮廓感）
    cv.stroke_round_rect(
        0.5,
        0.5,
        phys_w - 1.0,
        phys_h - 1.0,
        8.0 * s,
        argb(46, 15, 23, 42),
        1.0,
    );
}

/// 绘制右上角无边框标题栏按钮（最小化 / 关闭）。
fn paint_window_controls(st: &WizardState, cv: &VectorCanvas, s: f32) {
    // 最小化按钮
    let min_hover = st.hover_zone == Some(HitZone::Minimize);
    let min_press = st.pressed_zone == Some(HitZone::Minimize);
    if min_press {
        cv.fill_round_rect(
            RECT_BTN_MIN.x * s,
            RECT_BTN_MIN.y * s,
            RECT_BTN_MIN.w * s,
            RECT_BTN_MIN.h * s,
            6.0 * s,
            argb(72, 255, 255, 255),
        );
    } else if min_hover {
        cv.fill_round_rect(
            RECT_BTN_MIN.x * s,
            RECT_BTN_MIN.y * s,
            RECT_BTN_MIN.w * s,
            RECT_BTN_MIN.h * s,
            6.0 * s,
            argb(42, 255, 255, 255),
        );
    }
    let min_cx = (RECT_BTN_MIN.x + RECT_BTN_MIN.w * 0.5) * s;
    let min_cy = (RECT_BTN_MIN.y + RECT_BTN_MIN.h * 0.5) * s;
    cv.draw_line_round(
        min_cx - 5.0 * s,
        min_cy,
        min_cx + 5.0 * s,
        min_cy,
        argb(235, 255, 255, 255),
        1.5 * s,
    );

    // 关闭按钮
    let disabled = matches!(
        st.phase,
        WizardPhase::Installing | WizardPhase::Uninstalling
    );
    let close_hover = !disabled && st.hover_zone == Some(HitZone::Close);
    let close_press = !disabled && st.pressed_zone == Some(HitZone::Close);
    if close_press {
        cv.fill_round_rect(
            RECT_BTN_CLOSE.x * s,
            RECT_BTN_CLOSE.y * s,
            RECT_BTN_CLOSE.w * s,
            RECT_BTN_CLOSE.h * s,
            6.0 * s,
            rgb_argb(0xB91C1C),
        );
    } else if close_hover {
        cv.fill_round_rect(
            RECT_BTN_CLOSE.x * s,
            RECT_BTN_CLOSE.y * s,
            RECT_BTN_CLOSE.w * s,
            RECT_BTN_CLOSE.h * s,
            6.0 * s,
            rgb_argb(0xE81123),
        );
    }
    let cl_cx = (RECT_BTN_CLOSE.x + RECT_BTN_CLOSE.w * 0.5) * s;
    let cl_cy = (RECT_BTN_CLOSE.y + RECT_BTN_CLOSE.h * 0.5) * s;
    let d = 4.6 * s;
    let x_col = if disabled {
        argb(95, 255, 255, 255)
    } else {
        argb(240, 255, 255, 255)
    };
    cv.draw_line_round(cl_cx - d, cl_cy - d, cl_cx + d, cl_cy + d, x_col, 1.5 * s);
    cv.draw_line_round(cl_cx + d, cl_cy - d, cl_cx - d, cl_cy + d, x_col, 1.5 * s);
}

/// 绘制阶段 1：安装目录卡片 + 3 项 Fluent 自定义复选框卡片。
unsafe fn paint_ready_cards(
    st: &WizardState,
    cv: &VectorCanvas,
    hdc: windows::Win32::Graphics::Gdi::HDC,
    s: f32,
) {
    // ---- 卡片 1：安装位置 ----
    draw_card(cv, RECT_CARD_PATH, s);
    unsafe {
        draw_text(
            hdc,
            "安装位置",
            DipRect::new(40.0, 159.0, 120.0, 22.0).to_rect(s),
            st.fonts.section_title,
            0x0F172A,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    let req_str = format_size_human(st.required_bytes);
    let space_hint = match st.free_bytes {
        Some(free) => format!("约需 {req_str}  ·  磁盘可用 {}", format_size_human(free)),
        None => format!("约需 {req_str}"),
    };
    unsafe {
        draw_text(
            hdc,
            &space_hint,
            DipRect::new(220.0, 159.0, 320.0, 22.0).to_rect(s),
            st.fonts.caption,
            0x64748B,
            DT_RIGHT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    // 圆角聚焦态输入框容器（原生无边框 EDIT 嵌入其正中）
    cv.fill_round_rect(
        RECT_INPUT_BOX.x * s,
        RECT_INPUT_BOX.y * s,
        RECT_INPUT_BOX.w * s,
        RECT_INPUT_BOX.h * s,
        7.0 * s,
        rgb_argb(0xFFFFFF),
    );
    let (border_col, border_w) = if st.edit_focused {
        (rgb_argb(0x1D6F42), 1.6 * s)
    } else {
        (rgb_argb(0xCBD5E1), 1.0 * s)
    };
    cv.stroke_round_rect(
        RECT_INPUT_BOX.x * s,
        RECT_INPUT_BOX.y * s,
        RECT_INPUT_BOX.w * s,
        RECT_INPUT_BOX.h * s,
        7.0 * s,
        border_col,
        border_w,
    );

    // 「更改目录」次按钮
    unsafe {
        draw_secondary_button(
            cv,
            hdc,
            RECT_BTN_BROWSE,
            "更改目录",
            st.hover_zone == Some(HitZone::Browse),
            st.pressed_zone == Some(HitZone::Browse),
            st.fonts.body,
            s,
        );
    }

    // ---- 卡片 2：安装选项 ----
    draw_card(cv, RECT_CARD_OPTS, s);
    unsafe {
        draw_text(
            hdc,
            "安装选项",
            DipRect::new(40.0, 261.0, 120.0, 22.0).to_rect(s),
            st.fonts.section_title,
            0x0F172A,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    let rows = [
        (
            HitZone::CheckDesktop,
            RECT_CHK_DESKTOP,
            st.chk_desktop,
            "创建桌面快捷方式（推荐）",
        ),
        (
            HitZone::CheckStartMenu,
            RECT_CHK_STARTMENU,
            st.chk_startmenu,
            "创建「开始」菜单快捷方式与卸载入口",
        ),
        (
            HitZone::CheckAssoc,
            RECT_CHK_ASSOC,
            st.chk_assoc,
            "关联 .xlsx / .docx 文件类型（支持右键「使用 Plume Office 打开」）",
        ),
    ];

    for (zone, row_rect, checked, label) in rows {
        let hovered = st.hover_zone == Some(zone);
        if hovered {
            cv.fill_round_rect(
                row_rect.x * s,
                row_rect.y * s,
                row_rect.w * s,
                row_rect.h * s,
                6.0 * s,
                rgb_argb(0xF1F5F9),
            );
        }

        // 自定义 17×17 抗锯齿圆角复选框
        let cb_sz = 17.0;
        let cb_x = row_rect.x + 8.0;
        let cb_y = row_rect.y + (row_rect.h - cb_sz) * 0.5;
        if checked {
            cv.fill_round_rect(
                cb_x * s,
                cb_y * s,
                cb_sz * s,
                cb_sz * s,
                4.5 * s,
                rgb_argb(0x1D6F42),
            );
            // 精致圆头白色对勾
            cv.draw_polyline_round(
                &[
                    ((cb_x + 4.0) * s, (cb_y + 8.6) * s),
                    ((cb_x + 7.2) * s, (cb_y + 11.8) * s),
                    ((cb_x + 13.0) * s, (cb_y + 5.4) * s),
                ],
                rgb_argb(0xFFFFFF),
                2.0 * s,
            );
        } else {
            cv.fill_round_rect(
                cb_x * s,
                cb_y * s,
                cb_sz * s,
                cb_sz * s,
                4.5 * s,
                rgb_argb(0xFFFFFF),
            );
            cv.stroke_round_rect(
                cb_x * s,
                cb_y * s,
                cb_sz * s,
                cb_sz * s,
                4.5 * s,
                if hovered {
                    rgb_argb(0x1D6F42)
                } else {
                    rgb_argb(0x94A3B8)
                },
                1.3 * s,
            );
        }

        unsafe {
            draw_text(
                hdc,
                label,
                DipRect::new(cb_x + cb_sz + 10.0, row_rect.y, row_rect.w - 40.0, row_rect.h)
                    .to_rect(s),
                st.fonts.body,
                0x1E293B,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
        }
    }
}

/// 绘制阶段 2：安装 / 卸载流光进度条卡片与三阶段状态胶囊。
unsafe fn paint_progress_card(
    st: &WizardState,
    cv: &VectorCanvas,
    hdc: windows::Win32::Graphics::Gdi::HDC,
    s: f32,
    is_uninstall: bool,
) {
    let card = DipRect::new(24.0, 158.0, 532.0, 220.0);
    draw_card(cv, card, s);

    let title = if is_uninstall {
        "正在卸载 Plume Office..."
    } else {
        "正在安装 Plume Office..."
    };
    let pct_num = st.display_progress.round().clamp(0.0, 100.0) as u32;
    let accent_hex = if is_uninstall { 0xDC2626 } else { 0x1D6F42 };
    let (bar_c1, bar_c2) = if is_uninstall {
        (rgb_argb(0xDC2626), rgb_argb(0xEF4444))
    } else {
        (rgb_argb(0x1D6F42), rgb_argb(0x28965A))
    };

    unsafe {
        draw_text(
            hdc,
            title,
            DipRect::new(46.0, 180.0, 320.0, 28.0).to_rect(s),
            st.fonts.done_title,
            0x0F172A,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        draw_text(
            hdc,
            &format!("{pct_num}%"),
            DipRect::new(430.0, 178.0, 104.0, 30.0).to_rect(s),
            st.fonts.percent,
            accent_hex,
            DT_RIGHT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    // 圆角胶囊流光进度条
    cv.draw_fluent_progress(
        46.0 * s,
        222.0 * s,
        488.0 * s,
        12.0 * s,
        st.display_progress / 100.0,
        st.shimmer_phase,
        bar_c1,
        bar_c2,
    );

    // 当前实时步骤文字
    unsafe {
        draw_text(
            hdc,
            &st.status_text,
            DipRect::new(46.0, 248.0, 488.0, 22.0).to_rect(s),
            st.fonts.body,
            0x334155,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        draw_text(
            hdc,
            &format!("目标目录：{}", st.install_dir.display()),
            DipRect::new(46.0, 274.0, 488.0, 20.0).to_rect(s),
            st.fonts.caption,
            0x64748B,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_PATH_ELLIPSIS | DT_NOPREFIX,
        );
    }

    // 底部 3 步状态胶囊指示器
    let steps: &[(&str, f32)] = if is_uninstall {
        &[("移除快捷方式", 20.0), ("注销文件关联", 55.0), ("清理安装目录", 90.0)]
    } else {
        &[("释放核心程序", 72.0), ("创建快捷方式", 88.0), ("注册文件关联", 96.0)]
    };

    let pill_w = 152.0;
    let gap = 16.0;
    for (i, &(label, done_pct)) in steps.iter().enumerate() {
        let px_l = 46.0 + i as f32 * (pill_w + gap);
        let py_t = 316.0;
        let completed = st.display_progress >= done_pct;
        let active = !completed && (i == 0 || st.display_progress >= steps[i - 1].1);

        let bg = if completed {
            rgb_argb(0xECFDF5)
        } else if active {
            rgb_argb(0xF1F5F9)
        } else {
            rgb_argb(0xF8FAFC)
        };
        let bd = if completed {
            rgb_argb(0x86EFAC)
        } else if active {
            rgb_argb(0xCBD5E1)
        } else {
            rgb_argb(0xE2E8F0)
        };
        cv.fill_round_rect(px_l * s, py_t * s, pill_w * s, 36.0 * s, 8.0 * s, bg);
        cv.stroke_round_rect(px_l * s, py_t * s, pill_w * s, 36.0 * s, 8.0 * s, bd, 1.0 * s);

        let dot_x = (px_l + 12.0) * s;
        let dot_y = (py_t + 11.0) * s;
        let dot_sz = 14.0 * s;
        if completed {
            cv.fill_ellipse(dot_x, dot_y, dot_sz, dot_sz, rgb_argb(0x1D6F42));
            cv.draw_polyline_round(
                &[
                    (dot_x + 3.5 * s, dot_y + 7.2 * s),
                    (dot_x + 6.0 * s, dot_y + 9.8 * s),
                    (dot_x + 10.6 * s, dot_y + 4.8 * s),
                ],
                rgb_argb(0xFFFFFF),
                1.6 * s,
            );
        } else {
            cv.fill_ellipse(
                dot_x + 3.0 * s,
                dot_y + 3.0 * s,
                8.0 * s,
                8.0 * s,
                if active {
                    rgb_argb(accent_hex)
                } else {
                    rgb_argb(0xCBD5E1)
                },
            );
        }

        unsafe {
            draw_text(
                hdc,
                label,
                DipRect::new(px_l + 32.0, py_t, pill_w - 38.0, 36.0).to_rect(s),
                st.fonts.caption,
                if completed {
                    0x166534
                } else if active {
                    0x1E293B
                } else {
                    0x94A3B8
                },
                DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
        }
    }
}

/// 绘制阶段 3：安装成功完成页。
unsafe fn paint_completed_card(
    st: &WizardState,
    cv: &VectorCanvas,
    hdc: windows::Win32::Graphics::Gdi::HDC,
    s: f32,
) {
    let card = DipRect::new(24.0, 154.0, 532.0, 232.0);
    draw_card(cv, card, s);

    // 居中翡翠绿大圆徽章 + 柔和外光环 + 白色粗对勾
    let cx = 290.0 * s;
    let cy = 212.0 * s;
    cv.fill_ellipse(cx - 34.0 * s, cy - 34.0 * s, 68.0 * s, 68.0 * s, rgb_argb(0xE6F4EC));
    cv.fill_ellipse(cx - 25.0 * s, cy - 25.0 * s, 50.0 * s, 50.0 * s, rgb_argb(0x1D6F42));
    cv.draw_polyline_round(
        &[
            (cx - 10.5 * s, cy + 0.5 * s),
            (cx - 2.5 * s, cy + 8.5 * s),
            (cx + 11.5 * s, cy - 7.5 * s),
        ],
        rgb_argb(0xFFFFFF),
        3.2 * s,
    );

    unsafe {
        draw_text(
            hdc,
            "Plume Office 安装完成！",
            DipRect::new(44.0, 258.0, 492.0, 28.0).to_rect(s),
            st.fonts.done_title,
            0x0F172A,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        draw_text(
            hdc,
            "桌面快捷方式、开始菜单入口及 .xlsx / .docx 文件关联均已配置就绪。",
            DipRect::new(44.0, 290.0, 492.0, 22.0).to_rect(s),
            st.fonts.body,
            0x475569,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    // 安装路径提示胶囊
    cv.fill_round_rect(
        64.0 * s,
        326.0 * s,
        452.0 * s,
        32.0 * s,
        8.0 * s,
        rgb_argb(0xF1F5F9),
    );
    unsafe {
        draw_text(
            hdc,
            &format!("安装目录：{}", st.install_dir.display()),
            DipRect::new(78.0, 326.0, 424.0, 32.0).to_rect(s),
            st.fonts.caption,
            0x334155,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_PATH_ELLIPSIS | DT_NOPREFIX,
        );
    }
}

/// 绘制卸载确认页卡片。
unsafe fn paint_uninstall_confirm_card(
    st: &WizardState,
    cv: &VectorCanvas,
    hdc: windows::Win32::Graphics::Gdi::HDC,
    s: f32,
) {
    let card = DipRect::new(24.0, 152.0, 532.0, 236.0);
    draw_card(cv, card, s);

    unsafe {
        draw_text(
            hdc,
            "确定要从您的计算机卸载 Plume Office 吗？",
            DipRect::new(44.0, 168.0, 492.0, 26.0).to_rect(s),
            st.fonts.done_title,
            0x0F172A,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    cv.fill_round_rect(
        44.0 * s,
        202.0 * s,
        492.0 * s,
        30.0 * s,
        7.0 * s,
        rgb_argb(0xF8FAFC),
    );
    cv.stroke_round_rect(
        44.0 * s,
        202.0 * s,
        492.0 * s,
        30.0 * s,
        7.0 * s,
        rgb_argb(0xE2E8F0),
        1.0 * s,
    );
    unsafe {
        draw_text(
            hdc,
            &format!("检测到的安装目录：{}", st.install_dir.display()),
            DipRect::new(56.0, 202.0, 468.0, 30.0).to_rect(s),
            st.fonts.caption,
            0x475569,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_PATH_ELLIPSIS | DT_NOPREFIX,
        );
    }

    let items = [
        "• 移除 PlumeOffice.exe 主程序、图标与说明文件",
        "• 清理桌面快捷方式与「开始」菜单程序组",
        "• 注销 .xlsx / .docx 文件关联与系统卸载列表记录",
    ];
    for (idx, line) in items.iter().enumerate() {
        unsafe {
            draw_text(
                hdc,
                line,
                DipRect::new(46.0, 244.0 + idx as f32 * 24.0, 488.0, 22.0).to_rect(s),
                st.fonts.body,
                0x334155,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
        }
    }

    // 绿色安心提示条
    cv.fill_round_rect(
        44.0 * s,
        334.0 * s,
        492.0 * s,
        34.0 * s,
        8.0 * s,
        rgb_argb(0xF0FDF4),
    );
    cv.stroke_round_rect(
        44.0 * s,
        334.0 * s,
        492.0 * s,
        34.0 * s,
        8.0 * s,
        rgb_argb(0xBBF7D0),
        1.0 * s,
    );
    unsafe {
        draw_text(
            hdc,
            "安心提示：卸载过程仅清理程序组件，绝不会删除您保存的任何 Word / Excel 文档。",
            DipRect::new(56.0, 334.0, 468.0, 34.0).to_rect(s),
            st.fonts.caption,
            0x166534,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }
}

/// 绘制卸载完成页卡片。
unsafe fn paint_uninstall_done_card(
    st: &WizardState,
    cv: &VectorCanvas,
    hdc: windows::Win32::Graphics::Gdi::HDC,
    s: f32,
) {
    let card = DipRect::new(24.0, 154.0, 532.0, 232.0);
    draw_card(cv, card, s);

    let cx = 290.0 * s;
    let cy = 212.0 * s;
    cv.fill_ellipse(cx - 34.0 * s, cy - 34.0 * s, 68.0 * s, 68.0 * s, rgb_argb(0xE6F4EC));
    cv.fill_ellipse(cx - 25.0 * s, cy - 25.0 * s, 50.0 * s, 50.0 * s, rgb_argb(0x1D6F42));
    cv.draw_polyline_round(
        &[
            (cx - 10.5 * s, cy + 0.5 * s),
            (cx - 2.5 * s, cy + 8.5 * s),
            (cx + 11.5 * s, cy - 7.5 * s),
        ],
        rgb_argb(0xFFFFFF),
        3.2 * s,
    );

    let dir_str = st
        .uninstalled_dir
        .as_ref()
        .unwrap_or(&st.install_dir)
        .display()
        .to_string();

    unsafe {
        draw_text(
            hdc,
            "Plume Office 已卸载完成",
            DipRect::new(44.0, 258.0, 492.0, 28.0).to_rect(s),
            st.fonts.done_title,
            0x0F172A,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        draw_text(
            hdc,
            "感谢您曾经使用 Plume Office，随时欢迎再次回来。",
            DipRect::new(44.0, 290.0, 492.0, 22.0).to_rect(s),
            st.fonts.body,
            0x475569,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    cv.fill_round_rect(
        64.0 * s,
        326.0 * s,
        452.0 * s,
        32.0 * s,
        8.0 * s,
        rgb_argb(0xF1F5F9),
    );
    unsafe {
        draw_text(
            hdc,
            &format!("已清理目录：{dir_str}"),
            DipRect::new(78.0, 326.0, 424.0, 32.0).to_rect(s),
            st.fonts.caption,
            0x475569,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_PATH_ELLIPSIS | DT_NOPREFIX,
        );
    }
}

/// 绘制安装/卸载失败提示卡片（替代生硬系统弹窗）。
unsafe fn paint_error_card(
    st: &WizardState,
    cv: &VectorCanvas,
    hdc: windows::Win32::Graphics::Gdi::HDC,
    s: f32,
) {
    let card = DipRect::new(24.0, 154.0, 532.0, 232.0);
    draw_card(cv, card, s);

    let cx = 290.0 * s;
    let cy = 204.0 * s;
    cv.fill_ellipse(cx - 30.0 * s, cy - 30.0 * s, 60.0 * s, 60.0 * s, rgb_argb(0xFEE2E2));
    cv.fill_ellipse(cx - 22.0 * s, cy - 22.0 * s, 44.0 * s, 44.0 * s, rgb_argb(0xDC2626));
    cv.draw_line_round(cx, cy - 9.0 * s, cx, cy + 2.5 * s, rgb_argb(0xFFFFFF), 3.0 * s);
    cv.fill_ellipse(cx - 2.0 * s, cy + 7.5 * s, 4.0 * s, 4.0 * s, rgb_argb(0xFFFFFF));

    unsafe {
        draw_text(
            hdc,
            if st.uninstall_mode {
                "卸载过程中遇到问题"
            } else {
                "安装未能完成"
            },
            DipRect::new(44.0, 246.0, 492.0, 26.0).to_rect(s),
            st.fonts.done_title,
            0x991B1B,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    cv.fill_round_rect(
        46.0 * s,
        282.0 * s,
        488.0 * s,
        84.0 * s,
        8.0 * s,
        rgb_argb(0xFEF2F2),
    );
    cv.stroke_round_rect(
        46.0 * s,
        282.0 * s,
        488.0 * s,
        84.0 * s,
        8.0 * s,
        rgb_argb(0xFECACA),
        1.0 * s,
    );
    unsafe {
        draw_text(
            hdc,
            &st.error_message,
            DipRect::new(58.0, 290.0, 464.0, 68.0).to_rect(s),
            st.fonts.caption,
            0x7F1D1D,
            DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
        );
    }
}

/// 绘制底部白色操作栏及按钮。
unsafe fn paint_footer_bar(
    st: &WizardState,
    cv: &VectorCanvas,
    hdc: windows::Win32::Graphics::Gdi::HDC,
    phys_w: f32,
    phys_h: f32,
    s: f32,
) {
    let ft = FOOTER_TOP * s;
    cv.fill_rect(0.0, ft, phys_w, phys_h - ft, rgb_argb(0xFFFFFF));
    cv.fill_rect(0.0, ft, phys_w, 1.0, rgb_argb(0xE2E8F0));

    let left_hint = match st.phase {
        WizardPhase::Ready => "纯本地运行 · 零广告 · 随时可彻底卸载",
        WizardPhase::Installing => "正在安全写入文件，请勿关闭窗口...",
        WizardPhase::Completed => "欢迎使用 Plume Office 原生办公套件",
        WizardPhase::UninstallConfirm => "确认后将立即执行安全卸载",
        WizardPhase::Uninstalling => "正在清理程序与系统注册项...",
        WizardPhase::UninstallDone => "系统清理完成",
        WizardPhase::Error => "可关闭运行中的 Plume Office 后点击重试",
    };
    unsafe {
        draw_text(
            hdc,
            left_hint,
            DipRect::new(24.0, 421.0, 268.0, 36.0).to_rect(s),
            st.fonts.caption,
            0x64748B,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    match st.phase {
        WizardPhase::Ready => unsafe {
            draw_secondary_button(
                cv,
                hdc,
                RECT_BTN_SECONDARY,
                "取消",
                st.hover_zone == Some(HitZone::SecondaryBtn),
                st.pressed_zone == Some(HitZone::SecondaryBtn),
                st.fonts.body,
                s,
            );
            draw_primary_button(
                cv,
                hdc,
                RECT_BTN_PRIMARY,
                "立即安装",
                false,
                st.hover_zone == Some(HitZone::PrimaryBtn),
                st.pressed_zone == Some(HitZone::PrimaryBtn),
                st.fonts.body_semi,
                s,
            );
        },
        WizardPhase::Completed => unsafe {
            draw_secondary_button(
                cv,
                hdc,
                RECT_BTN_DONE_SECONDARY,
                "完成",
                st.hover_zone == Some(HitZone::SecondaryBtn),
                st.pressed_zone == Some(HitZone::SecondaryBtn),
                st.fonts.body,
                s,
            );
            draw_primary_button(
                cv,
                hdc,
                RECT_BTN_DONE_PRIMARY,
                "立即启动 Plume Office",
                false,
                st.hover_zone == Some(HitZone::PrimaryBtn),
                st.pressed_zone == Some(HitZone::PrimaryBtn),
                st.fonts.body_semi,
                s,
            );
        },
        WizardPhase::UninstallConfirm => unsafe {
            draw_secondary_button(
                cv,
                hdc,
                RECT_BTN_SECONDARY,
                "取消",
                st.hover_zone == Some(HitZone::SecondaryBtn),
                st.pressed_zone == Some(HitZone::SecondaryBtn),
                st.fonts.body,
                s,
            );
            draw_primary_button(
                cv,
                hdc,
                RECT_BTN_PRIMARY,
                "确认卸载",
                true,
                st.hover_zone == Some(HitZone::PrimaryBtn),
                st.pressed_zone == Some(HitZone::PrimaryBtn),
                st.fonts.body_semi,
                s,
            );
        },
        WizardPhase::UninstallDone => unsafe {
            draw_primary_button(
                cv,
                hdc,
                RECT_BTN_SINGLE_CLOSE,
                "完成",
                false,
                st.hover_zone == Some(HitZone::PrimaryBtn),
                st.pressed_zone == Some(HitZone::PrimaryBtn),
                st.fonts.body_semi,
                s,
            );
        },
        WizardPhase::Error => unsafe {
            draw_secondary_button(
                cv,
                hdc,
                RECT_BTN_SECONDARY,
                "关闭",
                st.hover_zone == Some(HitZone::SecondaryBtn),
                st.pressed_zone == Some(HitZone::SecondaryBtn),
                st.fonts.body,
                s,
            );
            draw_primary_button(
                cv,
                hdc,
                RECT_BTN_PRIMARY,
                "返回重试",
                st.uninstall_mode,
                st.hover_zone == Some(HitZone::PrimaryBtn),
                st.pressed_zone == Some(HitZone::PrimaryBtn),
                st.fonts.body_semi,
                s,
            );
        },
        WizardPhase::Installing | WizardPhase::Uninstalling => {}
    }
}

/// 绘制统一白底圆角 Fluent 卡片。
fn draw_card(cv: &VectorCanvas, rect: DipRect, s: f32) {
    cv.fill_round_rect(
        rect.x * s,
        rect.y * s,
        rect.w * s,
        rect.h * s,
        10.0 * s,
        rgb_argb(0xFFFFFF),
    );
    cv.stroke_round_rect(
        rect.x * s,
        rect.y * s,
        rect.w * s,
        rect.h * s,
        10.0 * s,
        rgb_argb(0xE2E8F0),
        1.0 * s,
    );
}

/// 绘制主操作按钮（支持翡翠绿安装主色与警示红卸载主色，含悬停与按下态）。
#[allow(clippy::too_many_arguments)]
unsafe fn draw_primary_button(
    cv: &VectorCanvas,
    hdc: windows::Win32::Graphics::Gdi::HDC,
    rect: DipRect,
    label: &str,
    danger: bool,
    hovered: bool,
    pressed: bool,
    font: HFONT,
    s: f32,
) {
    let fill = if danger {
        if pressed {
            rgb_argb(0x991B1B)
        } else if hovered {
            rgb_argb(0xB91C1C)
        } else {
            rgb_argb(0xDC2626)
        }
    } else if pressed {
        rgb_argb(0x114628)
    } else if hovered {
        rgb_argb(0x175B35)
    } else {
        rgb_argb(0x1D6F42)
    };
    cv.fill_round_rect(
        rect.x * s,
        rect.y * s,
        rect.w * s,
        rect.h * s,
        7.5 * s,
        fill,
    );
    unsafe {
        draw_text(
            hdc,
            label,
            rect.to_rect(s),
            font,
            0xFFFFFF,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }
}

/// 绘制次操作白底描边按钮（含悬停与按下态）。
#[allow(clippy::too_many_arguments)]
unsafe fn draw_secondary_button(
    cv: &VectorCanvas,
    hdc: windows::Win32::Graphics::Gdi::HDC,
    rect: DipRect,
    label: &str,
    hovered: bool,
    pressed: bool,
    font: HFONT,
    s: f32,
) {
    let (bg, bd) = if pressed {
        (rgb_argb(0xE2E8F0), rgb_argb(0x94A3B8))
    } else if hovered {
        (rgb_argb(0xF1F5F9), rgb_argb(0x94A3B8))
    } else {
        (rgb_argb(0xFFFFFF), rgb_argb(0xCBD5E1))
    };
    cv.fill_round_rect(
        rect.x * s,
        rect.y * s,
        rect.w * s,
        rect.h * s,
        7.5 * s,
        bg,
    );
    cv.stroke_round_rect(
        rect.x * s,
        rect.y * s,
        rect.w * s,
        rect.h * s,
        7.5 * s,
        bd,
        1.0 * s,
    );
    unsafe {
        draw_text(
            hdc,
            label,
            rect.to_rect(s),
            font,
            0x1E293B,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }
}
