//! Mở link bằng trình duyệt mặc định của Windows (ShellExecuteW, giống C# `Process.Start` với
//! `UseShellExecute = true`). Không qua cmd/PowerShell. Link được kiểm tra lại ngay tại đây.

use super::entry::validate_url;

/// Mở `url` (chỉ nhận link https hợp lệ). `Err` kèm lý do dễ hiểu nếu không mở được.
pub fn open_in_browser(url: &str) -> Result<(), String> {
    if let Some(err) = validate_url(Some(url)) {
        return Err(err.to_string());
    }
    shell_open(url)
}

#[cfg(windows)]
fn shell_open(url: &str) -> Result<(), String> {
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: isize,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show_cmd: i32,
        ) -> isize;
    }
    const SW_SHOWNORMAL: i32 = 1;

    let wide = |s: &str| {
        s.encode_utf16()
            .chain(std::iter::once(0))
            .collect::<Vec<u16>>()
    };
    let op = wide("open");
    let file = wide(url);
    // SAFETY: các chuỗi kết thúc bằng 0 và sống tới hết lời gọi; tham số null là hợp lệ theo tài liệu API.
    let code = unsafe {
        ShellExecuteW(
            0,
            op.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Theo tài liệu: giá trị > 32 là thành công.
    if code > 32 {
        Ok(())
    } else {
        Err(format!("Windows không mở được trình duyệt (mã {code})."))
    }
}

#[cfg(not(windows))]
fn shell_open(_url: &str) -> Result<(), String> {
    Err("Chỉ mở được trình duyệt trên Windows.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_bad_links_before_touching_windows() {
        for url in [
            "http://example.com",
            "file:///C:/Windows/System32/calc.exe",
            "javascript:alert(1)",
            "https://a.com\r\nx",
            "calc.exe",
        ] {
            assert!(open_in_browser(url).is_err(), "{url}");
        }
    }
}
