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

/// File lưu thông tin đăng nhập (tên + muối + mã băm SHA-256) của khu vực Cá nhân & Đám mây.
pub fn vault_auth_file() -> PathBuf {
    data_dir().join("vault-auth.json")
}

/// File lưu GitHub Token đã mã hóa bằng Windows DPAPI (nếu người dùng chọn lưu).
pub fn github_token_file() -> PathBuf {
    data_dir().join("github-token.dpapi")
}

/// File lưu thông tin đăng nhập Gmail (OAuth2 refresh token) mã hóa bằng Windows DPAPI.
pub fn gmail_token_file() -> PathBuf {
    data_dir().join("gmail-token.dpapi")
}

/// File lưu danh sách địa chỉ / tên miền Gmail luôn giữ lại.
pub fn gmail_keep_file() -> PathBuf {
    data_dir().join("gmail-keep.json")
}

/// File lưu trạng thái ghép nối điện thoại CAMSCAN (thiết bị tin cậy, thư mục nhận, tự bật).
pub fn connect_state_file() -> PathBuf {
    data_dir().join("camscan-connect.json")
}

/// File lưu danh sách máy scan tìm thấy gần nhất để mở màn hình Scan nhận máy tức thì.
pub fn scanner_devices_file() -> PathBuf {
    data_dir().join("scan-devices.json")
}

#[cfg(windows)]
pub fn program_data() -> PathBuf {
    // Hỏi thẳng Windows (SHGetKnownFolderPath) giống C# Environment.GetFolderPath,
    // không tin biến môi trường vì người dùng có thể tự đặt.
    win::known_folder(&win::FOLDERID_PROGRAM_DATA)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
}

/// Desktop của tài khoản đang chạy app (app chạy quyền Admin nên là tài khoản đã nâng quyền).
/// `None` nếu Windows không trả lời.
#[cfg(windows)]
pub fn user_desktop() -> Option<PathBuf> {
    win::known_folder(&win::FOLDERID_DESKTOP)
}

/// Desktop chung của mọi tài khoản (thường `C:\Users\Public\Desktop`).
#[cfg(windows)]
pub fn public_desktop() -> Option<PathBuf> {
    win::known_folder(&win::FOLDERID_PUBLIC_DESKTOP)
}

#[cfg(not(windows))]
pub fn user_desktop() -> Option<PathBuf> {
    None
}

#[cfg(not(windows))]
pub fn public_desktop() -> Option<PathBuf> {
    None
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
    pub struct Guid {
        d1: u32,
        d2: u16,
        d3: u16,
        d4: [u8; 8],
    }

    // FOLDERID_ProgramData {62AB5D82-FDC1-4DC3-A9DD-070D1D495D97}
    pub const FOLDERID_PROGRAM_DATA: Guid = Guid {
        d1: 0x62AB5D82,
        d2: 0xFDC1,
        d3: 0x4DC3,
        d4: [0xA9, 0xDD, 0x07, 0x0D, 0x1D, 0x49, 0x5D, 0x97],
    };

    // FOLDERID_Desktop {B4BFCC3A-DB2C-424C-B029-7FE99A87C641}
    pub const FOLDERID_DESKTOP: Guid = Guid {
        d1: 0xB4BFCC3A,
        d2: 0xDB2C,
        d3: 0x424C,
        d4: [0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41],
    };

    // FOLDERID_PublicDesktop {C4AA340D-F20F-4863-AFEF-F87EF2E6BA25}
    pub const FOLDERID_PUBLIC_DESKTOP: Guid = Guid {
        d1: 0xC4AA340D,
        d2: 0xF20F,
        d3: 0x4863,
        d4: [0xAF, 0xEF, 0xF8, 0x7E, 0xF2, 0xE6, 0xBA, 0x25],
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

    pub fn known_folder(id: &Guid) -> Option<PathBuf> {
        let mut p: *mut u16 = std::ptr::null_mut();
        // SAFETY: gọi đúng chữ ký API; Windows cấp chuỗi kết thúc bằng 0, ta đọc rồi giải phóng bằng CoTaskMemFree.
        unsafe {
            let hr = SHGetKnownFolderPath(id, 0, 0, &mut p);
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

    #[cfg(windows)]
    #[test]
    fn desktops_are_found_on_windows() {
        let user = user_desktop().expect("Desktop riêng");
        let public = public_desktop().expect("Desktop chung");
        assert!(user.is_absolute(), "{}", user.display());
        assert!(public.is_absolute(), "{}", public.display());
        assert_ne!(user, public);
    }
}
