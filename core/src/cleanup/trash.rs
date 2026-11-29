//! Chuyển file vào Thùng rác của Windows (lấy lại được), không xóa vĩnh viễn.
//! Chỉ cho ổ cứng gắn trong máy: ổ USB / ổ mạng không có Thùng rác, Windows sẽ xóa luôn.

use std::path::Path;

/// Cách đưa một file vào Thùng rác. Bản thật: [`WindowsTrash`]; test dùng bản giả.
pub trait Trasher: Send + Sync {
    fn to_recycle_bin(&self, path: &Path) -> Result<(), String>;
}

/// Thùng rác thật (SHFileOperationW với FOF_ALLOWUNDO).
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsTrash;

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    /// SHFILEOPSTRUCTW (Windows 64-bit, căn lề tự nhiên).
    #[repr(C)]
    pub struct ShFileOpStructW {
        pub hwnd: isize,
        pub w_func: u32,
        pub p_from: *const u16,
        pub p_to: *const u16,
        pub f_flags: u16,
        pub f_any_operations_aborted: i32,
        pub h_name_mappings: *mut c_void,
        pub lpsz_progress_title: *const u16,
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        pub fn SHFileOperationW(op: *mut ShFileOpStructW) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GetDriveTypeW(root: *const u16) -> u32;
    }

    pub const FO_DELETE: u32 = 3;
    pub const FOF_SILENT: u16 = 0x0004;
    pub const FOF_NOCONFIRMATION: u16 = 0x0010;
    pub const FOF_ALLOWUNDO: u16 = 0x0040;
    pub const FOF_NOERRORUI: u16 = 0x0400;
    /// File quá lớn so với Thùng rác: Windows HỎI trước khi xóa vĩnh viễn (không lặng lẽ xóa).
    pub const FOF_WANTNUKEWARNING: u16 = 0x4000;
    pub const DRIVE_FIXED: u32 = 3;
}

#[cfg(windows)]
fn wide(s: &std::ffi::OsStr, extra_nul: usize) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let mut v: Vec<u16> = s.encode_wide().collect();
    v.extend(std::iter::repeat_n(0, 1 + extra_nul));
    v
}

#[cfg(windows)]
fn drive_root(path: &Path) -> Option<std::path::PathBuf> {
    use std::path::{Component, Prefix};
    match path.components().next()? {
        Component::Prefix(p) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                Some(std::path::PathBuf::from(format!("{}:\\", d as char)))
            }
            _ => None,
        },
        _ => None,
    }
}

impl Trasher for WindowsTrash {
    #[cfg(windows)]
    fn to_recycle_bin(&self, path: &Path) -> Result<(), String> {
        if !path.is_absolute() || !path.is_file() {
            return Err("Không thấy file.".into());
        }
        let root = drive_root(path).ok_or("Chỉ dùng được Thùng rác cho ổ đĩa trong máy.")?;
        let root_w = wide(root.as_os_str(), 0);
        // SAFETY: chuỗi kết thúc bằng NUL.
        let kind = unsafe { win::GetDriveTypeW(root_w.as_ptr()) };
        if kind != win::DRIVE_FIXED {
            return Err(
                "Ổ này (USB / ổ mạng) không có Thùng rác. Hãy dùng nút \"Chuyển vào thư mục riêng\"."
                    .into(),
            );
        }
        // pFrom phải kết thúc bằng 2 ký tự NUL.
        let from = wide(path.as_os_str(), 1);
        let mut op = win::ShFileOpStructW {
            hwnd: 0,
            w_func: win::FO_DELETE,
            p_from: from.as_ptr(),
            p_to: std::ptr::null(),
            f_flags: win::FOF_ALLOWUNDO
                | win::FOF_NOCONFIRMATION
                | win::FOF_SILENT
                | win::FOF_NOERRORUI
                | win::FOF_WANTNUKEWARNING,
            f_any_operations_aborted: 0,
            h_name_mappings: std::ptr::null_mut(),
            lpsz_progress_title: std::ptr::null(),
        };
        // SAFETY: op đúng bố cục SHFILEOPSTRUCTW, chuỗi sống tới hết lời gọi.
        let rc = unsafe { win::SHFileOperationW(&mut op) };
        if rc != 0 {
            return Err(format!(
                "Windows không chuyển được vào Thùng rác (mã {rc:X})."
            ));
        }
        if op.f_any_operations_aborted != 0 {
            return Err("Đã hủy (bạn bấm Không ở hộp hỏi của Windows).".into());
        }
        if path.exists() {
            return Err("File vẫn còn sau khi chuyển.".into());
        }
        Ok(())
    }

    #[cfg(not(windows))]
    fn to_recycle_bin(&self, _path: &Path) -> Result<(), String> {
        Err("Chỉ dùng được Thùng rác trên Windows.".into())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;

    #[test]
    fn real_recycle_bin_moves_file() {
        let t = TestDir::new("trash-real");
        let f = t.file("a.bin", 2048, 3);
        WindowsTrash.to_recycle_bin(&f).unwrap();
        assert!(!f.exists());
        assert!(WindowsTrash.to_recycle_bin(&f).is_err(), "file không còn");
        assert!(
            WindowsTrash.to_recycle_bin(Path::new("a.bin")).is_err(),
            "đường dẫn tương đối"
        );
    }
}
