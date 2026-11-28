//! Các đường dẫn dữ liệu của app: %ProgramData%\PCTool, để dữ liệu nằm một chỗ
//! cho mọi tài khoản Windows trên máy.

use std::path::PathBuf;
use std::sync::OnceLock;

/// Thư mục dữ liệu: `C:\ProgramData\PCTool` (lấy đúng đường dẫn từ Windows).
/// Ngoài Windows (chỉ khi phát triển/kiểm thử): thư mục tạm của hệ thống.
pub fn data_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| program_data().join("PCTool")).clone()
}

pub fn log_dir() -> PathBuf {
    data_dir().join("logs")
}

pub fn report_dir() -> PathBuf {
    data_dir().join("reports")
}

pub fn settings_file() -> PathBuf {
    data_dir().join("settings.json")
}

#[cfg(windows)]
pub fn program_data() -> PathBuf {
    // Hỏi thẳng Windows (SHGetKnownFolderPath) giống C# Environment.GetFolderPath,
    // không tin biến môi trường vì người dùng có thể tự đặt.
    win::known_program_data().unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
}

#[cfg(not(windows))]
pub fn program_data() -> PathBuf {
    std::env::temp_dir()
}

#[cfg(windows)]
mod win {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    #[repr(C)]
    struct Guid {
        d1: u32,
        d2: u16,
        d3: u16,
        d4: [u8; 8],
    }

    // FOLDERID_ProgramData {62AB5D82-FDC1-4DC3-A9DD-070D1D495D97}
    const FOLDERID_PROGRAM_DATA: Guid = Guid {
        d1: 0x62AB5D82,
        d2: 0xFDC1,
        d3: 0x4DC3,
        d4: [0xA9, 0xDD, 0x07, 0x0D, 0x1D, 0x49, 0x5D, 0x97],
    };

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetKnownFolderPath(
            rfid: *const Guid,
            flags: u32,
            token: isize,
            path: *mut *mut u16,
        ) -> i32;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoTaskMemFree(pv: *mut core::ffi::c_void);
    }

    pub fn known_program_data() -> Option<PathBuf> {
        let mut p: *mut u16 = std::ptr::null_mut();
        // SAFETY: gọi đúng chữ ký API; Windows cấp chuỗi kết thúc bằng 0, ta đọc rồi giải phóng bằng CoTaskMemFree.
        unsafe {
            let hr = SHGetKnownFolderPath(&FOLDERID_PROGRAM_DATA, 0, 0, &mut p);
            let result = if hr >= 0 && !p.is_null() {
                let mut len = 0;
                while *p.add(len) != 0 {
                    len += 1;
                }
                Some(PathBuf::from(OsString::from_wide(
                    std::slice::from_raw_parts(p, len),
                )))
            } else {
                None
            };
            if !p.is_null() {
                CoTaskMemFree(p.cast());
            }
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_ends_with_pctool() {
        assert!(data_dir().ends_with("PCTool"));
        assert!(log_dir().starts_with(data_dir()));
        assert!(settings_file().ends_with("settings.json"));
    }

    #[cfg(windows)]
    #[test]
    fn data_dir_is_program_data_on_windows() {
        let s = data_dir().to_string_lossy().to_lowercase();
        assert!(s.ends_with(r"\programdata\pctool"), "{s}");
    }
}
