//! Plume Office 全中文原生 Windows 安装向导与卸载程序入口。
//!
//! - 交互模式：弹出 Win11 风格全中文安装向导界面（路径选择、快捷方式、`.xlsx`/`.docx` 关联与一键启动）。
//! - 静默安装：支持 `PlumeOffice-Setup-0.1.0-x64.exe /S [/D=安装目录]`。
//! - 卸载模式：支持 `--uninstall`（交互中文确认）或 `--uninstall /S`（静默卸载）。

#![windows_subsystem = "windows"]

mod install_ops;

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::Command;

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DrawTextW, EndPaint, FillRect, HBRUSH, HFONT,
    PAINTSTRUCT, SetBkMode, SetTextColor, TRANSPARENT, DT_LEFT, DT_SINGLELINE, DT_VCENTER,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    INITCOMMONCONTROLSEX, ICC_PROGRESS_CLASS, InitCommonControlsEx, PBM_SETPOS, PBM_SETRANGE,
    PROGRESS_CLASSW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CW_USEDEFAULT,
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, GetMessageW,
    GetSystemMetrics, GetWindowTextLengthW, GetWindowTextW, HMENU, ICON_BIG, ICON_SMALL,
    IDI_APPLICATION, IDYES, IMAGE_ICON, LR_DEFAULTSIZE, LoadImageW, MB_ICONERROR,
    MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MSG, MessageBoxW, PostQuitMessage,
    RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SendMessageW, SetWindowTextW, ShowWindow,
    TranslateMessage, WM_COMMAND, WM_CREATE, WM_CTLCOLORSTATIC, WM_DESTROY, WM_PAINT,
    WM_SETFONT, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_SYSMENU,
    WS_TABSTOP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use crate::install_ops::{
    APP_NAME, APP_VERSION, InstallOptions, default_install_dir, perform_install, perform_uninstall,
    pick_install_folder_dialog, to_wide,
};

/// 嵌入编译期打包生成的压缩载荷（`PlumeOffice.exe` + `plume-office.ico` + `使用说明.txt`）。
const PAYLOAD_ZIP: &[u8] = include_bytes!(env!("PLUME_PAYLOAD_ZIP"));

const ID_EDIT_DIR: isize = 1001;
const ID_BTN_BROWSE: isize = 1002;
const ID_CHK_DESKTOP: isize = 1003;
const ID_CHK_STARTMENU: isize = 1004;
const ID_CHK_ASSOC: isize = 1005;
const ID_PROGRESS: isize = 1006;
const ID_LBL_STATUS: isize = 1007;
const ID_BTN_INSTALL: isize = 1008;
const ID_BTN_CANCEL: isize = 1009;

struct SetupUiState {
    edit_dir: HWND,
    chk_desktop: HWND,
    chk_startmenu: HWND,
    chk_assoc: HWND,
    progress: HWND,
    lbl_status: HWND,
    btn_install: HWND,
    btn_cancel: HWND,
    _font_ui: HFONT,
    font_title: HFONT,
    font_sub: HFONT,
    bg_white: HBRUSH,
    installed_exe: Option<PathBuf>,
}

thread_local! {
    static UI_STATE: RefCell<Option<SetupUiState>> = const { RefCell::new(None) };
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let silent = args.iter().any(|a| a.eq_ignore_ascii_case("/S") || a == "--silent");
    let uninstall_mode = args
        .iter()
        .any(|a| a.eq_ignore_ascii_case("--uninstall") || a.eq_ignore_ascii_case("/U"));

    // 卸载模式
    if uninstall_mode {
        run_uninstall(silent);
        return;
    }

    // 静默安装模式（支持 `/S /D=路径`）
    if silent {
        let mut opts = InstallOptions::default();
        if let Some(d_arg) = args.iter().find(|a| a.starts_with("/D=") || a.starts_with("/d=")) {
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

    // 交互式全中文 Win32 安装向导窗口
    run_gui_installer();
}

/// 执行卸载流程（支持交互中文确认框与静默模式）。
fn run_uninstall(silent: bool) {
    if !silent {
        let title = to_wide("卸载 Plume Office");
        let msg = to_wide("确定要从您的计算机中彻底卸载 Plume Office 及其快捷方式和文件关联吗？");
        let choice = unsafe {
            MessageBoxW(
                None,
                PCWSTR(msg.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_YESNO | MB_ICONQUESTION,
            )
        };
        if choice != IDYES {
            return;
        }
    }

    match perform_uninstall() {
        Ok(dir) => {
            if !silent {
                let title = to_wide("卸载完成");
                let msg = to_wide(&format!(
                    "已成功卸载 Plume Office。\n安装目录：{}",
                    dir.display()
                ));
                unsafe {
                    MessageBoxW(
                        None,
                        PCWSTR(msg.as_ptr()),
                        PCWSTR(title.as_ptr()),
                        MB_OK | MB_ICONINFORMATION,
                    );
                }
            }
        }
        Err(err) => {
            if !silent {
                let title = to_wide("卸载失败");
                let msg = to_wide(&format!("卸载过程中出现错误：\n{err}"));
                unsafe {
                    MessageBoxW(
                        None,
                        PCWSTR(msg.as_ptr()),
                        PCWSTR(title.as_ptr()),
                        MB_OK | MB_ICONERROR,
                    );
                }
            } else {
                std::process::exit(1);
            }
        }
    }
}

/// 启动原生中文图形安装向导主循环。
fn run_gui_installer() {
    unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_PROGRESS_CLASS,
        };
        let _ = InitCommonControlsEx(&icc);

        let hinstance: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let class_name = w!("PlumeOfficeChineseSetupWnd");

        let app_icon = LoadImageW(
            Some(hinstance),
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            32,
            32,
            LR_DEFAULTSIZE,
        )
        .ok()
        .map(|h| windows::Win32::UI::WindowsAndMessaging::HICON(h.0))
        .unwrap_or_else(|| {
            windows::Win32::UI::WindowsAndMessaging::LoadIconW(None, IDI_APPLICATION)
                .unwrap_or_default()
        });

        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            hIcon: app_icon,
            hbrBackground: CreateSolidBrush(COLORREF(0x00FFFFFF)),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let win_w = 540;
        let win_h = 415;
        let sx = (GetSystemMetrics(SM_CXSCREEN) - win_w) / 2;
        let sy = (GetSystemMetrics(SM_CYSCREEN) - win_h) / 2;

        let title = to_wide(&format!("{APP_NAME} {APP_VERSION} 中文安装向导"));
        let hwnd = CreateWindowExW(
            Default::default(),
            class_name,
            PCWSTR(title.as_ptr()),
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_VISIBLE,
            sx.max(CW_USEDEFAULT),
            sy.max(CW_USEDEFAULT),
            win_w,
            win_h,
            None,
            None,
            Some(hinstance),
            None,
        )
        .expect("创建安装向导窗口失败");

        let _ = SendMessageW(hwnd, WM_SETICON_MSG, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(app_icon.0 as isize)));
        let _ = SendMessageW(hwnd, WM_SETICON_MSG, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(app_icon.0 as isize)));
        let _ = ShowWindow(hwnd, SW_SHOW);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

const WM_SETICON_MSG: u32 = 0x0080;

unsafe fn make_font(height: i32, weight: i32) -> HFONT {
    use windows::Win32::Graphics::Gdi::{
        FONT_CHARSET, FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FONT_QUALITY,
    };
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            FONT_CHARSET(134), // GB2312_CHARSET 中文清晰字形
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            FONT_QUALITY(5), // CLEARTYPE_QUALITY
            0,
            w!("Microsoft YaHei UI"),
        )
    }
}

unsafe fn set_font(hwnd: HWND, font: HFONT) {
    unsafe {
        let _ = SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
    }
}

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
                let font_ui = make_font(-15, 400);
                let font_title = make_font(-24, 700);
                let font_sub = make_font(-14, 400);
                let bg_white = CreateSolidBrush(COLORREF(0x00FFFFFF));

                let create_ctrl = |class: PCWSTR,
                                   text: &str,
                                   style: u32,
                                   x: i32,
                                   y: i32,
                                   w: i32,
                                   h: i32,
                                   id: isize|
                 -> HWND {
                    let wt = to_wide(text);
                    let child = CreateWindowExW(
                        Default::default(),
                        class,
                        PCWSTR(wt.as_ptr()),
                        windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(style),
                        x,
                        y,
                        w,
                        h,
                        Some(hwnd),
                        Some(HMENU(id as *mut _)),
                        Some(hinst),
                        None,
                    )
                    .unwrap();
                    set_font(child, font_ui);
                    child
                };

                // 安装目录标签与输入框
                create_ctrl(
                    w!("STATIC"),
                    "安装目录：",
                    WS_CHILD.0 | WS_VISIBLE.0,
                    28,
                    108,
                    120,
                    22,
                    0,
                );
                let default_dir = default_install_dir().display().to_string();
                let edit_dir = create_ctrl(
                    w!("EDIT"),
                    &default_dir,
                    WS_CHILD.0 | WS_VISIBLE.0 | WS_BORDER.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32,
                    28,
                    134,
                    388,
                    28,
                    ID_EDIT_DIR,
                );
                create_ctrl(
                    w!("BUTTON"),
                    "浏览...",
                    WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
                    424,
                    134,
                    82,
                    28,
                    ID_BTN_BROWSE,
                );

                // 快捷选项复选框
                let chk_desktop = create_ctrl(
                    w!("BUTTON"),
                    "创建桌面快捷方式（推荐）",
                    WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
                    28,
                    178,
                    450,
                    24,
                    ID_CHK_DESKTOP,
                );
                let chk_startmenu = create_ctrl(
                    w!("BUTTON"),
                    "创建「开始」菜单快捷方式与卸载入口",
                    WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
                    28,
                    206,
                    450,
                    24,
                    ID_CHK_STARTMENU,
                );
                let chk_assoc = create_ctrl(
                    w!("BUTTON"),
                    "关联 .xlsx / .docx 文件类型（右键「使用 Plume Office 打开」）",
                    WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
                    28,
                    234,
                    470,
                    24,
                    ID_CHK_ASSOC,
                );
                let _ = SendMessageW(chk_desktop, BM_SETCHECK, Some(WPARAM(1)), None);
                let _ = SendMessageW(chk_startmenu, BM_SETCHECK, Some(WPARAM(1)), None);
                let _ = SendMessageW(chk_assoc, BM_SETCHECK, Some(WPARAM(1)), None);

                // 状态文案与原生进度条
                let lbl_status = create_ctrl(
                    w!("STATIC"),
                    "就绪：点击「立即安装」开始部署 Plume Office。",
                    WS_CHILD.0 | WS_VISIBLE.0,
                    28,
                    274,
                    478,
                    22,
                    ID_LBL_STATUS,
                );
                let progress = create_ctrl(
                    PROGRESS_CLASSW,
                    "",
                    WS_CHILD.0 | WS_VISIBLE.0,
                    28,
                    300,
                    478,
                    18,
                    ID_PROGRESS,
                );
                let _ = SendMessageW(progress, PBM_SETRANGE, None, Some(LPARAM(100 << 16)));

                // 底部按钮
                let btn_install = create_ctrl(
                    w!("BUTTON"),
                    "立即安装",
                    WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32,
                    294,
                    336,
                    112,
                    32,
                    ID_BTN_INSTALL,
                );
                let btn_cancel = create_ctrl(
                    w!("BUTTON"),
                    "取消",
                    WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
                    416,
                    336,
                    90,
                    32,
                    ID_BTN_CANCEL,
                );

                UI_STATE.with(|s| {
                    *s.borrow_mut() = Some(SetupUiState {
                        edit_dir,
                        chk_desktop,
                        chk_startmenu,
                        chk_assoc,
                        progress,
                        lbl_status,
                        btn_install,
                        btn_cancel,
                        _font_ui: font_ui,
                        font_title,
                        font_sub,
                        bg_white,
                        installed_exe: None,
                    });
                });
                LRESULT(0)
            }

            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);

                // 顶部 Plume 品牌翡翠绿横幅（#1D6F42 -> COLORREF 0x00426F1D）
                let banner_rect = RECT {
                    left: 0,
                    top: 0,
                    right: 600,
                    bottom: 88,
                };
                let banner_brush = CreateSolidBrush(COLORREF(0x00426F1D));
                let _ = FillRect(hdc, &banner_rect, banner_brush);

                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, COLORREF(0x00FFFFFF));

                UI_STATE.with(|s| {
                    if let Some(st) = s.borrow().as_ref() {
                        let _ = windows::Win32::Graphics::Gdi::SelectObject(hdc, st.font_title.into());
                        let mut title_r = RECT {
                            left: 28,
                            top: 16,
                            right: 500,
                            bottom: 48,
                        };
                        let mut title_w = to_wide(&format!("{APP_NAME} {APP_VERSION}"));
                        let _ = DrawTextW(
                            hdc,
                            &mut title_w,
                            &mut title_r,
                            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                        );

                        let _ = windows::Win32::Graphics::Gdi::SelectObject(hdc, st.font_sub.into());
                        SetTextColor(hdc, COLORREF(0x00E4F3EA));
                        let mut sub_r = RECT {
                            left: 28,
                            top: 50,
                            right: 520,
                            bottom: 76,
                        };
                        let mut sub_w = to_wide("Windows 原生高性能 Word / Excel 办公套件 · 极速启动 · 零广告");
                        let _ = DrawTextW(
                            hdc,
                            &mut sub_w,
                            &mut sub_r,
                            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                        );
                    }
                });

                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }

            WM_CTLCOLORSTATIC => {
                let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
                SetBkMode(hdc, TRANSPARENT);
                let mut brush_ptr: isize = 0;
                UI_STATE.with(|s| {
                    if let Some(st) = s.borrow().as_ref() {
                        brush_ptr = st.bg_white.0 as isize;
                    }
                });
                LRESULT(brush_ptr)
            }

            WM_COMMAND => {
                let ctrl_id = (wparam.0 & 0xFFFF) as isize;
                match ctrl_id {
                    ID_BTN_BROWSE => {
                        let cur = UI_STATE.with(|s| {
                            s.borrow()
                                .as_ref()
                                .map(|st| PathBuf::from(get_window_string(st.edit_dir)))
                                .unwrap_or_else(default_install_dir)
                        });
                        if let Some(chosen) = pick_install_folder_dialog(&cur) {
                            let w_dir = to_wide(&chosen.display().to_string());
                            UI_STATE.with(|s| {
                                if let Some(st) = s.borrow().as_ref() {
                                    let _ = SetWindowTextW(st.edit_dir, PCWSTR(w_dir.as_ptr()));
                                }
                            });
                        }
                    }
                    ID_BTN_INSTALL => {
                        // 若已安装完毕，点击主按钮直接启动 Plume Office 并退出向导
                        let already_exe = UI_STATE
                            .with(|s| s.borrow().as_ref().and_then(|st| st.installed_exe.clone()));
                        if let Some(exe) = already_exe {
                            let _ = Command::new(&exe).spawn();
                            let _ = DestroyWindow(hwnd);
                            return LRESULT(0);
                        }

                        let (opts, progress_hwnd, lbl_hwnd, btn_inst, btn_canc) = UI_STATE.with(|s| {
                            let st = s.borrow();
                            let st = st.as_ref().unwrap();
                            let dir = get_window_string(st.edit_dir);
                            let opts = InstallOptions {
                                install_dir: if dir.trim().is_empty() {
                                    default_install_dir()
                                } else {
                                    PathBuf::from(dir.trim())
                                },
                                create_desktop_shortcut: SendMessageW(st.chk_desktop, BM_GETCHECK, None, None).0 != 0,
                                create_start_menu: SendMessageW(st.chk_startmenu, BM_GETCHECK, None, None).0 != 0,
                                register_file_assoc: SendMessageW(st.chk_assoc, BM_GETCHECK, None, None).0 != 0,
                            };
                            (opts, st.progress, st.lbl_status, st.btn_install, st.btn_cancel)
                        });

                        let res = perform_install(PAYLOAD_ZIP, &opts, |pct, text| {
                            let _ = SendMessageW(progress_hwnd, PBM_SETPOS, Some(WPARAM(pct as usize)), None);
                            let wt = to_wide(text);
                            let _ = SetWindowTextW(lbl_hwnd, PCWSTR(wt.as_ptr()));
                        });

                        match res {
                            Ok(main_exe) => {
                                UI_STATE.with(|s| {
                                    if let Some(st) = s.borrow_mut().as_mut() {
                                        st.installed_exe = Some(main_exe);
                                    }
                                });
                                let launch_txt = to_wide("立即启动");
                                let done_txt = to_wide("完成");
                                let _ = SetWindowTextW(btn_inst, PCWSTR(launch_txt.as_ptr()));
                                let _ = SetWindowTextW(btn_canc, PCWSTR(done_txt.as_ptr()));
                            }
                            Err(err) => {
                                let title = to_wide("安装失败");
                                let body = to_wide(&format!("安装 Plume Office 时出错：\n{err}"));
                                MessageBoxW(
                                    Some(hwnd),
                                    PCWSTR(body.as_ptr()),
                                    PCWSTR(title.as_ptr()),
                                    MB_OK | MB_ICONERROR,
                                );
                            }
                        }
                    }
                    ID_BTN_CANCEL => {
                        let _ = DestroyWindow(hwnd);
                    }
                    _ => {}
                }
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

