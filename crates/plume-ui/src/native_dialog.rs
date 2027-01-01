//! Windows 原生 COM 文件打开/保存对话框封装（零额外第三方对话框依赖）。

use std::path::PathBuf;

/// 弹出 Win32 原生打开文件对话框，支持 `.xlsx` / `.xls` / `.ods` / `.docx`。
#[cfg(windows)]
pub fn open_office_file_dialog() -> Option<PathBuf> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    use windows::core::w;

    unsafe {
        let hr_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = hr_init.is_ok();

        let result = (|| -> Option<PathBuf> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let _ = dialog.SetTitle(w!("打开 Plume Office 文档"));
            let filters = [
                COMDLG_FILTERSPEC {
                    pszName: w!("全部支持文档 (*.xlsx;*.xls;*.ods;*.docx)"),
                    pszSpec: w!("*.xlsx;*.xls;*.ods;*.docx"),
                },
                COMDLG_FILTERSPEC {
                    pszName: w!("电子表格 (*.xlsx;*.xls;*.ods)"),
                    pszSpec: w!("*.xlsx;*.xls;*.ods"),
                },
                COMDLG_FILTERSPEC {
                    pszName: w!("Word 文档 (*.docx)"),
                    pszSpec: w!("*.docx"),
                },
            ];
            let _ = dialog.SetFileTypes(&filters);
            if let Ok(opts) = dialog.GetOptions() {
                let _ = dialog.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST);
            }
            dialog.Show(None).ok()?;
            let item = dialog.GetResult().ok()?;
            let path_pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path_str = path_pwstr.to_string().ok();
            CoTaskMemFree(Some(path_pwstr.0 as *const _));
            path_str.map(PathBuf::from)
        })();

        if should_uninit {
            CoUninitialize();
        }
        result
    }
}

/// 弹出 Win32 原生图片文件选择对话框，用于 Word 插入图片与替换图片（支持 PNG / JPEG / GIF / WebP / BMP）。
#[cfg(windows)]
pub fn open_image_file_dialog() -> Option<PathBuf> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    use windows::core::w;

    unsafe {
        let hr_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = hr_init.is_ok();

        let result = (|| -> Option<PathBuf> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let _ = dialog.SetTitle(w!("选择要插入的图片"));
            let filters = [
                COMDLG_FILTERSPEC {
                    pszName: w!("图片文件 (*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp)"),
                    pszSpec: w!("*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp"),
                },
                COMDLG_FILTERSPEC {
                    pszName: w!("PNG 图片 (*.png)"),
                    pszSpec: w!("*.png"),
                },
                COMDLG_FILTERSPEC {
                    pszName: w!("JPEG 图片 (*.jpg;*.jpeg)"),
                    pszSpec: w!("*.jpg;*.jpeg"),
                },
            ];
            let _ = dialog.SetFileTypes(&filters);
            if let Ok(opts) = dialog.GetOptions() {
                let _ = dialog.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST);
            }
            dialog.Show(None).ok()?;
            let item = dialog.GetResult().ok()?;
            let path_pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path_str = path_pwstr.to_string().ok();
            CoTaskMemFree(Some(path_pwstr.0 as *const _));
            path_str.map(PathBuf::from)
        })();

        if should_uninit {
            CoUninitialize();
        }
        result
    }
}

/// 弹出 Win32 原生另存为对话框，根据当前模式默认筛选 `.xlsx` 或 `.docx`。
#[cfg(windows)]
pub fn save_office_file_dialog(default_name: &str, is_sheet: bool) -> Option<PathBuf> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FileSaveDialog, IFileSaveDialog,
        SIGDN_FILESYSPATH,
    };
    use windows::core::{PCWSTR, w};

    let wide_name: Vec<u16> = default_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let hr_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = hr_init.is_ok();

        let result = (|| -> Option<PathBuf> {
            let dialog: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let _ = dialog.SetTitle(w!("另存为 Plume Office 文档"));
            let _ = dialog.SetFileName(PCWSTR(wide_name.as_ptr()));

            if is_sheet {
                let filters = [COMDLG_FILTERSPEC {
                    pszName: w!("Excel 工作簿 (*.xlsx)"),
                    pszSpec: w!("*.xlsx"),
                }];
                let _ = dialog.SetFileTypes(&filters);
                let _ = dialog.SetDefaultExtension(w!("xlsx"));
            } else {
                let filters = [COMDLG_FILTERSPEC {
                    pszName: w!("Word 文档 (*.docx)"),
                    pszSpec: w!("*.docx"),
                }];
                let _ = dialog.SetFileTypes(&filters);
                let _ = dialog.SetDefaultExtension(w!("docx"));
            }

            if let Ok(opts) = dialog.GetOptions() {
                let _ = dialog.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT);
            }
            dialog.Show(None).ok()?;
            let item = dialog.GetResult().ok()?;
            let path_pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path_str = path_pwstr.to_string().ok();
            CoTaskMemFree(Some(path_pwstr.0 as *const _));
            path_str.map(PathBuf::from)
        })();

        if should_uninit {
            CoUninitialize();
        }
        result
    }
}

#[cfg(not(windows))]
pub fn open_office_file_dialog() -> Option<PathBuf> {
    None
}

#[cfg(not(windows))]
pub fn open_image_file_dialog() -> Option<PathBuf> {
    None
}

#[cfg(not(windows))]
pub fn save_office_file_dialog(_default_name: &str, _is_sheet: bool) -> Option<PathBuf> {
    None
}

/// 获取当前 Plume Office 进程常驻工作集内存（单位：MB），用于属性窗格实时监控。
#[cfg(windows)]
pub fn current_process_memory_mb() -> Option<f64> {
    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::GetCurrentProcess;

    unsafe {
        let handle = GetCurrentProcess();
        let mut pmc = PROCESS_MEMORY_COUNTERS::default();
        let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        if K32GetProcessMemoryInfo(handle, &mut pmc, cb).as_bool() {
            Some(pmc.WorkingSetSize as f64 / (1024.0 * 1024.0))
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
pub fn current_process_memory_mb() -> Option<f64> {
    None
}

/// 返回本地持久化 WAL 自动备份日志路径（优先 `%LOCALAPPDATA%\PlumeOffice\autosave.wal.jsonl`）。
pub fn default_wal_journal_path() -> PathBuf {
    plume_appdata_dir().join("autosave.wal.jsonl")
}

/// 返回 Plume Office 本地应用数据目录（优先 `%LOCALAPPDATA%\PlumeOffice`）。
pub fn plume_appdata_dir() -> PathBuf {
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA")
        && !local_app_data.trim().is_empty()
    {
        return PathBuf::from(local_app_data).join("PlumeOffice");
    }
    std::env::temp_dir().join("plume-office")
}

/// 最近打开/保存的本地文档记录（供 WPS 风格「首页」标签快速访问）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentFileEntry {
    /// 完整本地磁盘路径。
    pub path: PathBuf,
    /// 显示文件名。
    pub title: String,
    /// 是否为电子表格（`true` = `.xlsx`/`.xls`/`.ods`，`false` = `.docx`）。
    pub is_sheet: bool,
    /// 最近访问 UNIX 时间戳（秒）。
    pub opened_at_secs: u64,
}

/// 本地最近文档索引路径：`%LOCALAPPDATA%\PlumeOffice\recent_files.json`。
pub fn default_recent_files_path() -> PathBuf {
    plume_appdata_dir().join("recent_files.json")
}

/// 从本地加载最近打开文档列表（最多 20 条，按最近访问倒序）。
pub fn load_recent_files() -> Vec<RecentFileEntry> {
    let path = default_recent_files_path();
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Vec::new();
    };
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(p_str) = item.get("path").and_then(|v| v.as_str()) else {
            continue;
        };
        if p_str.trim().is_empty() {
            continue;
        }
        let pb = PathBuf::from(p_str);
        let title = item
            .get("title")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| {
                pb.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(p_str)
                    .to_string()
            });
        let is_sheet = item
            .get("is_sheet")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| !p_str.to_ascii_lowercase().ends_with(".docx"));
        let opened_at_secs = item
            .get("opened_at_secs")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        out.push(RecentFileEntry {
            path: pb,
            title,
            is_sheet,
            opened_at_secs,
        });
    }
    out.truncate(20);
    out
}

/// 将最近打开文档列表持久化到本地 JSON 文件。
pub fn save_recent_files(entries: &[RecentFileEntry]) {
    let path = default_recent_files_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let arr: Vec<serde_json::Value> = entries
        .iter()
        .take(20)
        .map(|e| {
            serde_json::json!({
                "path": e.path.display().to_string(),
                "title": e.title,
                "is_sheet": e.is_sheet,
                "opened_at_secs": e.opened_at_secs,
            })
        })
        .collect();
    if let Ok(text) = serde_json::to_string_pretty(&arr) {
        let _ = std::fs::write(&path, text);
    }
}

/// 将某路径置顶插入最近文档列表（去重、限长 20 条）并落盘。
pub fn record_recent_file(
    entries: &mut Vec<RecentFileEntry>,
    file_path: &std::path::Path,
    is_sheet: bool,
) {
    let norm = file_path.display().to_string();
    entries.retain(|e| !e.path.display().to_string().eq_ignore_ascii_case(&norm));
    let title = file_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&norm)
        .to_string();
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    entries.insert(
        0,
        RecentFileEntry {
            path: file_path.to_path_buf(),
            title,
            is_sheet,
            opened_at_secs: now_secs,
        },
    );
    entries.truncate(20);
    save_recent_files(entries);
}

/// 格式化最近访问时间的友好中文相对描述（如「刚刚」「12 分钟前」「3 小时前」「2 天前」）。
pub fn format_relative_time_cn(opened_at_secs: u64) -> String {
    if opened_at_secs == 0 {
        return "最近打开".to_string();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(opened_at_secs);
    let diff = now.saturating_sub(opened_at_secs);
    if diff < 60 {
        "刚刚".to_string()
    } else if diff < 3600 {
        format!("{} 分钟前", diff / 60)
    } else if diff < 86_400 {
        format!("{} 小时前", diff / 3600)
    } else {
        let days = diff / 86_400;
        if days < 30 {
            format!("{days} 天前")
        } else {
            format!("{} 个月前", (days / 30).max(1))
        }
    }
}
