//! Plume Office Windows 安装、卸载、快捷方式创建与注册表文件关联核心模块。

use std::fs::{self, File};
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::process::Command;

use windows::Win32::Foundation::HWND;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IPersistFile,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_DWORD, REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, IShellLinkW,
    SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
    ShellLink,
};
use windows::core::{Interface, PCWSTR, w};
use zip::ZipArchive;

/// 应用程序名称与版本常量。
pub const APP_NAME: &str = "Plume Office";
pub const APP_VERSION: &str = "0.1.0";
pub const UNINSTALL_REG_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\PlumeOffice";

/// 安装配置选项。
#[derive(Debug, Clone)]
pub struct InstallOptions {
    /// 目标安装目录。
    pub install_dir: PathBuf,
    /// 是否创建桌面快捷方式。
    pub create_desktop_shortcut: bool,
    /// 是否创建开始菜单快捷方式组。
    pub create_start_menu: bool,
    /// 是否注册 `.xlsx` 与 `.docx` 文件关联。
    pub register_file_assoc: bool,
}

impl Default for InstallOptions {
    fn default() -> Self {
        Self {
            install_dir: default_install_dir(),
            create_desktop_shortcut: true,
            create_start_menu: true,
            register_file_assoc: true,
        }
    }
}

/// 默认安装目录：`C:\Program Files\Plume Office`（读取系统 `%ProgramFiles%` 环境变量）。
pub fn default_install_dir() -> PathBuf {
    if let Ok(pf) = std::env::var("ProgramFiles")
        && !pf.trim().is_empty()
    {
        return PathBuf::from(pf).join(APP_NAME);
    }
    PathBuf::from(r"C:\Program Files").join(APP_NAME)
}

/// 获取桌面快捷方式目录（安装至系统级目录时优先公共桌面，不可用时回退当前用户桌面）。
fn desktop_dir() -> Option<PathBuf> {
    if let Ok(public) = std::env::var("PUBLIC")
        && !public.trim().is_empty()
    {
        let pub_desk = PathBuf::from(public).join("Desktop");
        if pub_desk.exists() {
            return Some(pub_desk);
        }
    }
    user_desktop_dir()
}

/// 获取当前用户桌面目录（用于回退与彻底清理旧版快捷方式）。
fn user_desktop_dir() -> Option<PathBuf> {
    std::env::var("USERPROFILE")
        .ok()
        .map(|u| PathBuf::from(u).join("Desktop"))
}

/// 获取公共开始菜单「程序」目录（所有用户可见，不可用时回退当前用户开始菜单）。
fn start_menu_programs_dir() -> Option<PathBuf> {
    if let Ok(pd) = std::env::var("ProgramData")
        && !pd.trim().is_empty()
    {
        let common = PathBuf::from(pd)
            .join(r"Microsoft\Windows\Start Menu\Programs")
            .join(APP_NAME);
        return Some(common);
    }
    user_start_menu_programs_dir()
}

/// 获取当前用户开始菜单「程序」目录（用于回退与彻底清理旧版菜单项）。
fn user_start_menu_programs_dir() -> Option<PathBuf> {
    std::env::var("APPDATA")
        .ok()
        .map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs").join(APP_NAME))
}

/// 将 Rust `&str` 编码为以 `\0` 结尾的 UTF-16 宽字符向量。
pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 查询目标安装目录所在磁盘分区的可用字节数（自动向上回溯至已存在的祖先目录或盘符根目录）。
pub fn query_disk_free_bytes(path: &Path) -> Option<u64> {
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    let check_path = if probe.as_os_str().is_empty() {
        path.components()
            .next()
            .map(|c| PathBuf::from(c.as_os_str()).join(r"\"))?
    } else {
        probe
    };
    let w_dir = to_wide(&check_path.display().to_string());
    let mut free_avail = 0u64;
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(w_dir.as_ptr()),
            Some(&mut free_avail),
            None,
            None,
        )
        .ok()?;
    }
    Some(free_avail)
}

/// 估算压缩载荷解压后的所需磁盘空间字节数（用于安装向导实时显示）。
pub fn estimate_required_bytes(payload_zip: &[u8]) -> u64 {
    let cursor = Cursor::new(payload_zip);
    if let Ok(mut archive) = ZipArchive::new(cursor) {
        let mut total = 0u64;
        for i in 0..archive.len() {
            if let Ok(entry) = archive.by_index(i) {
                total = total.saturating_add(entry.size());
            }
        }
        if total > 0 {
            return total;
        }
    }
    // 兜底估值：纯 Rust 主程序 + 图标资源约 18 MB
    18 * 1024 * 1024
}

/// 将字节数格式化为简洁中文可读容量字符串（如 `18.5 MB` / `30.2 GB`）。
pub fn format_size_human(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// 检测当前系统已注册的 Plume Office 安装目录（优先查 HKLM，兼容旧版 HKCU）。
pub fn detect_installed_dir() -> PathBuf {
    query_registry_sz(HKEY_LOCAL_MACHINE, UNINSTALL_REG_SUBKEY, "InstallLocation")
        .or_else(|| query_registry_sz(HKEY_CURRENT_USER, UNINSTALL_REG_SUBKEY, "InstallLocation"))
        .map(PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf))
        })
        .unwrap_or_else(default_install_dir)
}

/// 弹出 Win32 原生文件夹选择对话框（绑定向导父窗口模态并自动定位至当前路径最近的已存在祖先目录）。
pub fn pick_install_folder_dialog(owner: HWND, initial: &Path) -> Option<PathBuf> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = hr.is_ok();
        let res = (|| -> Option<PathBuf> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let _ = dialog.SetTitle(w!("选择 Plume Office 安装目录"));
            if let Ok(opts) = dialog.GetOptions() {
                let _ = dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
            }
            // 自动向上回溯找到当前已存在的目录作为对话框初始目录（如 C:\Program Files）
            let mut probe = initial.to_path_buf();
            while !probe.exists() {
                if !probe.pop() {
                    break;
                }
            }
            if probe.exists() {
                let w_init = to_wide(&probe.display().to_string());
                if let Ok(folder_item) =
                    SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(w_init.as_ptr()), None)
                {
                    let _ = dialog.SetFolder(&folder_item);
                }
            }
            let owner_opt = (!owner.0.is_null()).then_some(owner);
            dialog.Show(owner_opt).ok()?;
            let item = dialog.GetResult().ok()?;
            let path_pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path_str = path_pwstr.to_string().ok();
            CoTaskMemFree(Some(path_pwstr.0 as *const _));
            path_str.map(|p| {
                let pb = PathBuf::from(p);
                if pb
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(APP_NAME))
                {
                    pb
                } else {
                    pb.join(APP_NAME)
                }
            })
        })();
        if should_uninit {
            CoUninitialize();
        }
        res
    }
}

/// 执行完整安装流程（解压载荷、写入卸载程序、创建快捷方式、注册文件关联与系统卸载项）。
pub fn perform_install(
    payload_zip: &[u8],
    opts: &InstallOptions,
    mut on_progress: impl FnMut(u32, &str),
) -> Result<PathBuf, String> {
    on_progress(5, "正在准备安装目录...");
    fs::create_dir_all(&opts.install_dir)
        .map_err(|e| format!("无法创建安装目录 {}: {e}", opts.install_dir.display()))?;

    // 1. 解压内嵌 ZIP 载荷到目标目录
    on_progress(15, "正在释放 Plume Office 核心程序与图标资源...");
    let cursor = Cursor::new(payload_zip);
    let mut archive =
        ZipArchive::new(cursor).map_err(|e| format!("安装载荷解析失败: {e}"))?;
    let total_entries = archive.len().max(1);
    let mut total_bytes: u64 = 0;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取压缩条目 #{i} 失败: {e}"))?;
        let Some(rel_path) = entry.enclosed_name() else {
            continue;
        };
        let out_path = opts.install_dir.join(rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)
                .map_err(|e| format!("创建目录 {} 失败: {e}", out_path.display()))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("创建父目录失败: {e}"))?;
            }
            let mut out_file = File::create(&out_path)
                .map_err(|e| format!("写入文件 {} 失败（请确认程序未在运行）: {e}", out_path.display()))?;
            let copied = io::copy(&mut entry, &mut out_file)
                .map_err(|e| format!("解压文件 {} 失败: {e}", out_path.display()))?;
            total_bytes += copied;
        }
        let pct = 15 + (((i + 1) * 55) / total_entries) as u32;
        on_progress(pct, &format!("正在释放: {}", out_path.file_name().and_then(|s| s.to_str()).unwrap_or("")));
    }

    let main_exe = opts.install_dir.join("PlumeOffice.exe");
    let icon_path = opts.install_dir.join("plume-office.ico");
    let sheet_icon_path = opts.install_dir.join("plume-sheet-doc.ico");
    let word_icon_path = opts.install_dir.join("plume-word-doc.ico");
    let uninstall_exe = opts.install_dir.join("uninstall.exe");

    // 2. 将安装程序自身复制为卸载程序 `uninstall.exe`
    on_progress(75, "正在写入卸载程序...");
    if let Ok(self_exe) = std::env::current_exe()
        && self_exe != uninstall_exe
    {
        let _ = fs::copy(&self_exe, &uninstall_exe);
    }

    // 3. 创建桌面与开始菜单快捷方式
    if opts.create_desktop_shortcut
        && let Some(desk) = desktop_dir()
    {
        on_progress(82, "正在创建桌面快捷方式...");
        let _ = fs::create_dir_all(&desk);
        let lnk = desk.join("Plume Office.lnk");
        create_windows_shortcut(
            &lnk,
            &main_exe,
            "",
            &opts.install_dir,
            &icon_path,
            "Plume Office 原生高性能办公套件 (Word / Excel)",
        )?;
    }

    if opts.create_start_menu
        && let Some(sm_dir) = start_menu_programs_dir()
    {
        on_progress(88, "正在创建「开始」菜单快捷方式...");
        let _ = fs::create_dir_all(&sm_dir);
        create_windows_shortcut(
            &sm_dir.join("Plume Office.lnk"),
            &main_exe,
            "",
            &opts.install_dir,
            &icon_path,
            "启动 Plume Office",
        )?;
        create_windows_shortcut(
            &sm_dir.join("卸载 Plume Office.lnk"),
            &uninstall_exe,
            "--uninstall",
            &opts.install_dir,
            &icon_path,
            "卸载 Plume Office",
        )?;
    }

    // 4. 注册 .xlsx / .xls / .ods 与 .docx 独立文件类型图标及打开方式
    if opts.register_file_assoc {
        on_progress(92, "正在注册 .xlsx / .docx 独立图标与文件关联...");
        let eff_sheet_icon = if sheet_icon_path.exists() {
            sheet_icon_path.as_path()
        } else {
            icon_path.as_path()
        };
        let eff_word_icon = if word_icon_path.exists() {
            word_icon_path.as_path()
        } else {
            icon_path.as_path()
        };
        register_file_associations(&main_exe, eff_sheet_icon, eff_word_icon)?;
    }

    // 5. 注册 Windows「设置 -> 应用 -> 已安装的应用」卸载条目
    on_progress(96, "正在向系统注册卸载信息...");
    let estimated_kb = ((total_bytes / 1024) as u32).max(1024);
    register_uninstall_entry(&opts.install_dir, &uninstall_exe, &icon_path, estimated_kb)?;

    notify_shell_assoc_changed();
    on_progress(100, "安装完成！欢迎使用 Plume Office。");
    Ok(main_exe)
}

/// 执行完整卸载流程（同时清理公共/当前用户快捷方式、HKLM/HKCU 注册项与安装目录）。
pub fn perform_uninstall() -> Result<PathBuf, String> {
    let install_dir = detect_installed_dir();

    // 1. 删除桌面快捷方式与开始菜单目录（兼容系统级与用户级安装）
    if let Some(desk) = desktop_dir() {
        let _ = fs::remove_file(desk.join("Plume Office.lnk"));
    }
    if let Some(u_desk) = user_desktop_dir() {
        let _ = fs::remove_file(u_desk.join("Plume Office.lnk"));
    }
    if let Some(sm_dir) = start_menu_programs_dir() {
        let _ = fs::remove_dir_all(sm_dir);
    }
    if let Some(u_sm_dir) = user_start_menu_programs_dir() {
        let _ = fs::remove_dir_all(u_sm_dir);
    }

    // 2. 删除注册表卸载项与文件关联（同时清理 HKLM 与旧版 HKCU）
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        delete_registry_tree(root, UNINSTALL_REG_SUBKEY);
        delete_registry_tree(root, r"Software\Classes\PlumeOffice.Sheet");
        delete_registry_tree(root, r"Software\Classes\PlumeOffice.Doc");
    }
    notify_shell_assoc_changed();

    // 3. 删除主程序及附属文件，若自身位于安装目录内则通过延迟命令完成自清理
    let _ = fs::remove_file(install_dir.join("PlumeOffice.exe"));
    let _ = fs::remove_file(install_dir.join("plume-office.ico"));
    let _ = fs::remove_file(install_dir.join("plume-sheet-doc.ico"));
    let _ = fs::remove_file(install_dir.join("plume-word-doc.ico"));
    let _ = fs::remove_file(install_dir.join("使用说明.txt"));

    let self_exe = std::env::current_exe().ok();
    let self_inside = self_exe
        .as_ref()
        .is_some_and(|exe| exe.starts_with(&install_dir));

    if self_inside {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let dir_str = install_dir.display().to_string();
        let _ = Command::new("cmd.exe")
            .current_dir(std::env::temp_dir())
            .creation_flags(CREATE_NO_WINDOW)
            .raw_arg(format!(
                "/C \"ping 127.0.0.1 -n 2 >nul & rmdir /s /q \"{dir_str}\" \""
            ))
            .spawn();
    } else {
        let _ = fs::remove_dir_all(&install_dir);
    }

    Ok(install_dir)
}

/// 使用 Win32 COM `IShellLinkW` 创建标准 Windows `.lnk` 快捷方式。
fn create_windows_shortcut(
    lnk_path: &Path,
    target_exe: &Path,
    args: &str,
    work_dir: &Path,
    icon_path: &Path,
    desc: &str,
) -> Result<(), String> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = hr.is_ok();

        let res = (|| -> Result<(), String> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("创建 ShellLink 失败: {e}"))?;

            let w_target = to_wide(&target_exe.display().to_string());
            let w_args = to_wide(args);
            let w_dir = to_wide(&work_dir.display().to_string());
            let w_icon = to_wide(&icon_path.display().to_string());
            let w_desc = to_wide(desc);
            let w_lnk = to_wide(&lnk_path.display().to_string());

            link.SetPath(PCWSTR(w_target.as_ptr()))
                .map_err(|e| format!("设置快捷方式路径失败: {e}"))?;
            if !args.is_empty() {
                let _ = link.SetArguments(PCWSTR(w_args.as_ptr()));
            }
            let _ = link.SetWorkingDirectory(PCWSTR(w_dir.as_ptr()));
            let _ = link.SetIconLocation(PCWSTR(w_icon.as_ptr()), 0);
            let _ = link.SetDescription(PCWSTR(w_desc.as_ptr()));

            let persist: IPersistFile = link
                .cast()
                .map_err(|e| format!("获取 IPersistFile 失败: {e}"))?;
            persist
                .Save(PCWSTR(w_lnk.as_ptr()), true)
                .map_err(|e| format!("保存快捷方式 {} 失败: {e}", lnk_path.display()))?;
            Ok(())
        })();

        if should_uninit {
            CoUninitialize();
        }
        res
    }
}

/// 注册 `.xlsx` / `.xls` / `.ods` 与 `.docx` 独立文件类型图标及右键打开命令（管理员下优先写入 `HKEY_LOCAL_MACHINE` 并清理旧版 `HKCU` 残留覆盖项，无权限时自动兜底 `HKEY_CURRENT_USER`）。
fn register_file_associations(
    main_exe: &Path,
    sheet_icon_path: &Path,
    word_icon_path: &Path,
) -> Result<(), String> {
    if register_file_associations_in(
        HKEY_LOCAL_MACHINE,
        main_exe,
        sheet_icon_path,
        word_icon_path,
    )
    .is_ok()
    {
        // 清理早期用户级安装遗留在 HKCU 的同名 ProgID，避免在 HKCR 合并视图中覆盖新图标
        delete_registry_tree(HKEY_CURRENT_USER, r"Software\Classes\PlumeOffice.Sheet");
        delete_registry_tree(HKEY_CURRENT_USER, r"Software\Classes\PlumeOffice.Doc");
        return Ok(());
    }
    register_file_associations_in(
        HKEY_CURRENT_USER,
        main_exe,
        sheet_icon_path,
        word_icon_path,
    )
}

fn register_file_associations_in(
    root: HKEY,
    main_exe: &Path,
    sheet_icon_path: &Path,
    word_icon_path: &Path,
) -> Result<(), String> {
    let cmd = format!("\"{}\" \"%1\"", main_exe.display());
    let sheet_icon = format!("\"{}\",0", sheet_icon_path.display());
    let word_icon = format!("\"{}\",0", word_icon_path.display());

    // 表格 ProgID（独立翡翠绿 X 电子表格文档图标）
    set_registry_sz(
        root,
        r"Software\Classes\PlumeOffice.Sheet",
        "",
        "Plume Office 电子表格",
    )?;
    set_registry_sz(
        root,
        r"Software\Classes\PlumeOffice.Sheet\DefaultIcon",
        "",
        &sheet_icon,
    )?;
    set_registry_sz(
        root,
        r"Software\Classes\PlumeOffice.Sheet\shell\open",
        "",
        "使用 Plume Office 打开",
    )?;
    set_registry_sz(
        root,
        r"Software\Classes\PlumeOffice.Sheet\shell\open\command",
        "",
        &cmd,
    )?;
    for ext in [".xlsx", ".xls", ".ods"] {
        set_registry_sz(
            root,
            &format!(r"Software\Classes\{ext}\OpenWithProgids"),
            "PlumeOffice.Sheet",
            "",
        )?;
    }

    // 文字文档 ProgID（独立钴蓝 W 文字文档图标）
    set_registry_sz(
        root,
        r"Software\Classes\PlumeOffice.Doc",
        "",
        "Plume Office 文字文档",
    )?;
    set_registry_sz(
        root,
        r"Software\Classes\PlumeOffice.Doc\DefaultIcon",
        "",
        &word_icon,
    )?;
    set_registry_sz(
        root,
        r"Software\Classes\PlumeOffice.Doc\shell\open",
        "",
        "使用 Plume Office 打开",
    )?;
    set_registry_sz(
        root,
        r"Software\Classes\PlumeOffice.Doc\shell\open\command",
        "",
        &cmd,
    )?;
    set_registry_sz(
        root,
        r"Software\Classes\.docx\OpenWithProgids",
        "PlumeOffice.Doc",
        "",
    )?;
    Ok(())
}

/// 写入 Windows 标准「已安装的应用」卸载注册表条目（优先写入 `HKEY_LOCAL_MACHINE`，无权限时自动回退 `HKEY_CURRENT_USER`）。
fn register_uninstall_entry(
    install_dir: &Path,
    uninstall_exe: &Path,
    icon_path: &Path,
    estimated_kb: u32,
) -> Result<(), String> {
    if register_uninstall_entry_in(
        HKEY_LOCAL_MACHINE,
        install_dir,
        uninstall_exe,
        icon_path,
        estimated_kb,
    )
    .is_ok()
    {
        // 清理早期用户级安装遗留在 HKCU 的重复卸载条目
        delete_registry_tree(HKEY_CURRENT_USER, UNINSTALL_REG_SUBKEY);
        return Ok(());
    }
    register_uninstall_entry_in(
        HKEY_CURRENT_USER,
        install_dir,
        uninstall_exe,
        icon_path,
        estimated_kb,
    )
}

fn register_uninstall_entry_in(
    root: HKEY,
    install_dir: &Path,
    uninstall_exe: &Path,
    icon_path: &Path,
    estimated_kb: u32,
) -> Result<(), String> {
    let sub = UNINSTALL_REG_SUBKEY;
    set_registry_sz(root, sub, "DisplayName", APP_NAME)?;
    set_registry_sz(root, sub, "DisplayVersion", APP_VERSION)?;
    set_registry_sz(root, sub, "Publisher", APP_NAME)?;
    set_registry_sz(
        root,
        sub,
        "DisplayIcon",
        &icon_path.display().to_string(),
    )?;
    set_registry_sz(
        root,
        sub,
        "InstallLocation",
        &install_dir.display().to_string(),
    )?;
    set_registry_sz(
        root,
        sub,
        "UninstallString",
        &format!("\"{}\" --uninstall", uninstall_exe.display()),
    )?;
    set_registry_sz(
        root,
        sub,
        "QuietUninstallString",
        &format!("\"{}\" --uninstall /S", uninstall_exe.display()),
    )?;
    set_registry_dword(root, sub, "EstimatedSize", estimated_kb)?;
    set_registry_dword(root, sub, "NoModify", 1)?;
    set_registry_dword(root, sub, "NoRepair", 1)?;
    Ok(())
}

fn set_registry_sz(root: HKEY, subkey: &str, name: &str, value: &str) -> Result<(), String> {
    unsafe {
        let mut hkey = HKEY::default();
        let w_sub = to_wide(subkey);
        let st = RegCreateKeyExW(
            root,
            PCWSTR(w_sub.as_ptr()),
            None,
            None,
            Default::default(),
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        );
        if st.is_err() {
            return Err(format!("创建注册表项 {subkey} 失败: {st:?}"));
        }
        let w_name = to_wide(name);
        let w_val = to_wide(value);
        let bytes =
            std::slice::from_raw_parts(w_val.as_ptr() as *const u8, w_val.len() * 2);
        let res = RegSetValueExW(
            hkey,
            if name.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(w_name.as_ptr())
            },
            None,
            REG_SZ,
            Some(bytes),
        );
        let _ = RegCloseKey(hkey);
        if res.is_err() {
            return Err(format!("写入注册表值 {subkey}\\{name} 失败: {res:?}"));
        }
        Ok(())
    }
}

fn set_registry_dword(root: HKEY, subkey: &str, name: &str, value: u32) -> Result<(), String> {
    unsafe {
        let mut hkey = HKEY::default();
        let w_sub = to_wide(subkey);
        let st = RegCreateKeyExW(
            root,
            PCWSTR(w_sub.as_ptr()),
            None,
            None,
            Default::default(),
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        );
        if st.is_err() {
            return Err(format!("创建注册表项 {subkey} 失败: {st:?}"));
        }
        let w_name = to_wide(name);
        let bytes = value.to_le_bytes();
        let res = RegSetValueExW(
            hkey,
            PCWSTR(w_name.as_ptr()),
            None,
            REG_DWORD,
            Some(&bytes),
        );
        let _ = RegCloseKey(hkey);
        if res.is_err() {
            return Err(format!("写入注册表 DWORD {subkey}\\{name} 失败: {res:?}"));
        }
        Ok(())
    }
}

fn query_registry_sz(root: HKEY, subkey: &str, name: &str) -> Option<String> {
    unsafe {
        let mut hkey = HKEY::default();
        let w_sub = to_wide(subkey);
        if RegOpenKeyExW(root, PCWSTR(w_sub.as_ptr()), None, KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let w_name = to_wide(name);
        let mut len = 0u32;
        if RegQueryValueExW(
            hkey,
            PCWSTR(w_name.as_ptr()),
            None,
            None,
            None,
            Some(&mut len),
        )
        .is_err()
            || len < 2
        {
            let _ = RegCloseKey(hkey);
            return None;
        }
        let mut buf = vec![0u16; (len as usize) / 2];
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(w_name.as_ptr()),
            None,
            None,
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut len),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if !ok {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

fn delete_registry_tree(root: HKEY, subkey: &str) {
    unsafe {
        let w_sub = to_wide(subkey);
        let _ = RegDeleteTreeW(root, PCWSTR(w_sub.as_ptr()));
    }
}

fn notify_shell_assoc_changed() {
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

