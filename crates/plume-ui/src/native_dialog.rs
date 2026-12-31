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
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA")
        && !local_app_data.trim().is_empty()
    {
        return PathBuf::from(local_app_data)
            .join("PlumeOffice")
            .join("autosave.wal.jsonl");
    }
    std::env::temp_dir()
        .join("plume-office")
        .join("autosave.wal.jsonl")
}
