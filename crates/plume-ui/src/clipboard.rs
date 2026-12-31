//! Windows 系统剪贴板互通模块：同时支持标准 `CF_UNICODETEXT`（TSV）与 `CF_HTML` 富表格格式。

/// 构造符合微软规范的 `CF_HTML` 剪贴板载荷（精确计算 UTF-8 字节偏移量）。
pub fn build_cf_html_payload(fragment: &str) -> Vec<u8> {
    const HEADER_TEMPLATE: &str = "Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n";
    const PREFIX: &str = "<html>\r\n<body>\r\n<!--StartFragment-->";
    const SUFFIX: &str = "<!--EndFragment-->\r\n</body>\r\n</html>";

    let start_html = HEADER_TEMPLATE.len();
    let start_fragment = start_html + PREFIX.len();
    let end_fragment = start_fragment + fragment.len();
    let end_html = end_fragment + SUFFIX.len();

    let header = format!(
        "Version:0.9\r\nStartHTML:{start_html:010}\r\nEndHTML:{end_html:010}\r\nStartFragment:{start_fragment:010}\r\nEndFragment:{end_fragment:010}\r\n"
    );
    debug_assert_eq!(header.len(), HEADER_TEMPLATE.len());

    let mut payload = Vec::with_capacity(end_html + 1);
    payload.extend_from_slice(header.as_bytes());
    payload.extend_from_slice(PREFIX.as_bytes());
    payload.extend_from_slice(fragment.as_bytes());
    payload.extend_from_slice(SUFFIX.as_bytes());
    payload.push(0);
    payload
}

/// 从 `CF_HTML` 或 HTML 片段中提取 `<table>` 的二维单元格文本矩阵。
pub fn parse_html_table_rows(html: &str) -> Option<Vec<Vec<String>>> {
    let lower = html.to_ascii_lowercase();
    let table_start = lower.find("<table")?;
    let table_end = lower[table_start..]
        .find("</table>")
        .map(|i| table_start + i + 8)
        .unwrap_or(html.len());
    let slice = &html[table_start..table_end];
    let slice_lower = &lower[table_start..table_end];

    let mut rows = Vec::new();
    let mut pos = 0usize;
    while let Some(tr_rel) = slice_lower[pos..].find("<tr") {
        let tr_open_start = pos + tr_rel;
        let Some(tr_gt) = slice_lower[tr_open_start..].find('>') else {
            break;
        };
        let content_start = tr_open_start + tr_gt + 1;
        let tr_end = slice_lower[content_start..]
            .find("</tr>")
            .map(|i| content_start + i)
            .unwrap_or(slice.len());
        let row_html = &slice[content_start..tr_end];
        let row_lower = &slice_lower[content_start..tr_end];

        let mut cols = Vec::new();
        let mut cpos = 0usize;
        while cpos < row_lower.len() {
            let next_td = row_lower[cpos..].find("<td");
            let next_th = row_lower[cpos..].find("<th");
            let (cell_rel, close_tag) = match (next_td, next_th) {
                (Some(a), Some(b)) if a <= b => (a, "</td>"),
                (Some(_), Some(b)) => (b, "</th>"),
                (Some(a), None) => (a, "</td>"),
                (None, Some(b)) => (b, "</th>"),
                (None, None) => break,
            };
            let open_start = cpos + cell_rel;
            let Some(gt) = row_lower[open_start..].find('>') else {
                break;
            };
            let inner_start = open_start + gt + 1;
            let inner_end = row_lower[inner_start..]
                .find(close_tag)
                .map(|i| inner_start + i)
                .unwrap_or(row_html.len());
            let raw_cell = &row_html[inner_start..inner_end];
            cols.push(decode_html_entities(&strip_html_tags(raw_cell)).trim().to_string());
            cpos = (inner_end + close_tag.len()).min(row_lower.len());
        }

        if !cols.is_empty() {
            rows.push(cols);
        }
        pos = (tr_end + 5).min(slice_lower.len());
    }

    if rows.is_empty() { None } else { Some(rows) }
}

/// 剥离单元格 HTML 内部包裹标签（如 `<b>`、`<span>`、`<font>`）。
fn strip_html_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

/// 反转义常见 HTML 字符实体。
fn decode_html_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

/// 将表格选区的 TSV 文本与 HTML 表格同时写入 Windows 系统剪贴板（`CF_UNICODETEXT` + `CF_HTML`）。
#[cfg(windows)]
pub fn write_sheet_clipboard(tsv: &str, html_table: &str) -> bool {
    use windows::Win32::Foundation::{HANDLE, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::core::w;

    const CF_UNICODETEXT: u32 = 13;

    unsafe fn alloc_global_bytes(data: &[u8]) -> Option<HANDLE> {
        let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, data.len()).ok()? };
        let ptr = unsafe { GlobalLock(hmem) } as *mut u8;
        if ptr.is_null() {
            return None;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
            let _ = GlobalUnlock(hmem);
        }
        Some(HANDLE(hmem.0))
    }

    let utf16: Vec<u16> = tsv.encode_utf16().chain(std::iter::once(0)).collect();
    let utf16_bytes: &[u8] =
        unsafe { std::slice::from_raw_parts(utf16.as_ptr() as *const u8, utf16.len() * 2) };
    let html_bytes = build_cf_html_payload(html_table);

    unsafe {
        if OpenClipboard(Some(HWND::default())).is_err() {
            return false;
        }
        let _ = EmptyClipboard();

        let mut ok = false;
        if let Some(h_text) = alloc_global_bytes(utf16_bytes)
            && SetClipboardData(CF_UNICODETEXT, Some(h_text)).is_ok()
        {
            ok = true;
        }

        let cf_html = RegisterClipboardFormatW(w!("HTML Format"));
        if cf_html != 0
            && let Some(h_html) = alloc_global_bytes(&html_bytes)
            && SetClipboardData(cf_html, Some(h_html)).is_ok()
        {
            ok = true;
        }

        let _ = CloseClipboard();
        ok
    }
}

/// 从 Windows 系统剪贴板读取电子表格数据（优先解析 `CF_HTML` 表格，其次回退 `CF_UNICODETEXT` TSV）。
#[cfg(windows)]
pub fn read_sheet_clipboard() -> Option<Vec<Vec<String>>> {
    use windows::Win32::Foundation::{HGLOBAL, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::core::w;

    const CF_UNICODETEXT: u32 = 13;

    unsafe {
        if OpenClipboard(Some(HWND::default())).is_err() {
            return None;
        }

        // 优先尝试读取 CF_HTML（兼容 Excel / WPS / 浏览器表格复制）
        let cf_html = RegisterClipboardFormatW(w!("HTML Format"));
        let mut parsed: Option<Vec<Vec<String>>> = None;

        if cf_html != 0
            && let Ok(handle) = GetClipboardData(cf_html)
            && !handle.is_invalid()
        {
            let hglobal = HGLOBAL(handle.0);
            let sz = GlobalSize(hglobal);
            let ptr = GlobalLock(hglobal) as *const u8;
            if !ptr.is_null() && sz > 0 {
                let raw = std::slice::from_raw_parts(ptr, sz);
                let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                let html = String::from_utf8_lossy(&raw[..end]);
                parsed = parse_html_table_rows(&html);
                let _ = GlobalUnlock(hglobal);
            }
        }

        // 回退读取 CF_UNICODETEXT 并按 TSV 拆分
        if parsed.is_none()
            && let Ok(handle) = GetClipboardData(CF_UNICODETEXT)
            && !handle.is_invalid()
        {
            let hglobal = HGLOBAL(handle.0);
            let sz = GlobalSize(hglobal);
            let ptr = GlobalLock(hglobal) as *const u16;
            if !ptr.is_null() && sz >= 2 {
                let u16_slice = std::slice::from_raw_parts(ptr, sz / 2);
                let end = u16_slice.iter().position(|&w| w == 0).unwrap_or(u16_slice.len());
                let text = String::from_utf16_lossy(&u16_slice[..end]);
                if !text.is_empty() {
                    let rows: Vec<Vec<String>> = text
                        .lines()
                        .map(|line| line.split('\t').map(str::to_string).collect())
                        .collect();
                    if !rows.is_empty() {
                        parsed = Some(rows);
                    }
                }
                let _ = GlobalUnlock(hglobal);
            }
        }

        let _ = CloseClipboard();
        parsed
    }
}

#[cfg(not(windows))]
pub fn write_sheet_clipboard(_tsv: &str, _html_table: &str) -> bool {
    false
}

#[cfg(not(windows))]
pub fn read_sheet_clipboard() -> Option<Vec<Vec<String>>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cf_html_header_offsets_are_exact() {
        let frag = "<table><tr><td>华东</td><td>87040</td></tr></table>";
        let bytes = build_cf_html_payload(frag);
        let text = String::from_utf8_lossy(&bytes[..bytes.len() - 1]);
        assert!(text.starts_with("Version:0.9\r\nStartHTML:"));
        assert!(text.contains("<!--StartFragment--><table>"));
        assert!(text.contains("</table><!--EndFragment-->"));

        let rows = parse_html_table_rows(&text).unwrap();
        assert_eq!(rows, vec![vec!["华东".to_string(), "87040".to_string()]]);
    }

    #[test]
    fn html_table_parser_strips_formatting_and_entities() {
        let html = "<table><tr><th><b>产品 &amp; 方案</b></th><th>价格</th></tr><tr><td><span>企业版</span></td><td>¥680</td></tr></table>";
        let rows = parse_html_table_rows(html).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0], "产品 & 方案");
        assert_eq!(rows[1][0], "企业版");
        assert_eq!(rows[1][1], "¥680");
    }
}
