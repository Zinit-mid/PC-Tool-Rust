//! Đọc Registry (CHỈ ĐỌC) bằng API Windows advapi32, khai báo tay, không thêm crate.
//! Nhanh hơn nhiều so với gọi PowerShell (không phải khởi động powershell.exe).
//! Trên máy khác (Linux, chỉ để build/test) mọi khóa đều "không có".

/// Nhánh gốc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hive {
    LocalMachine,
    CurrentUser,
}

impl Hive {
    pub fn short(self) -> &'static str {
        match self {
            Hive::LocalMachine => "HKLM",
            Hive::CurrentUser => "HKCU",
        }
    }
}

/// Một giá trị đã đọc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegValue {
    /// REG_SZ. REG_EXPAND_SZ đã được thay biến môi trường (giống PowerShell).
    Str(String),
    Dword(u32),
    Qword(u64),
    Binary(Vec<u8>),
    /// Kiểu khác (REG_MULTI_SZ...): không dùng tới.
    Other,
}

impl RegValue {
    /// Chuỗi như PowerShell `[string]$v.X` (số thì đổi ra chữ số).
    pub fn text(&self) -> String {
        match self {
            RegValue::Str(s) => s.clone(),
            RegValue::Dword(n) => n.to_string(),
            RegValue::Qword(n) => n.to_string(),
            _ => String::new(),
        }
    }

    pub fn number(&self) -> Option<i64> {
        match self {
            RegValue::Dword(n) => Some(*n as i64),
            RegValue::Qword(n) => i64::try_from(*n).ok(),
            RegValue::Str(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
}

/// Khóa đang mở (tự đóng khi hết phạm vi).
pub struct RegKey {
    #[cfg(windows)]
    handle: imp::Hkey,
}

/// Giới hạn để khóa lạ / hỏng không làm app treo hoặc tốn RAM.
#[cfg(windows)]
const MAX_ITEMS: u32 = 20_000;
#[cfg(windows)]
const MAX_DATA_BYTES: u32 = 1_000_000;

impl RegKey {
    /// Mở `path` (ví dụ `SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall`) chỉ để đọc.
    pub fn open(hive: Hive, path: &str) -> Option<RegKey> {
        imp::open(hive, path)
    }

    /// Phân biệt khóa đã mất với lỗi quyền truy cập khi xác minh gỡ.
    pub(crate) fn exists_checked(hive: Hive, path: &str) -> std::io::Result<bool> {
        imp::exists_checked(hive, path)
    }

    pub fn open_sub(&self, name: &str) -> Option<RegKey> {
        imp::open_sub(self, name)
    }

    /// Tên các khóa con.
    pub fn subkeys(&self) -> Vec<String> {
        imp::subkeys(self)
    }

    /// Một giá trị theo tên; `None` nếu không có.
    pub fn value(&self, name: &str) -> Option<RegValue> {
        imp::value(self, name)
    }

    /// Chuỗi (rỗng nếu không có).
    pub fn text(&self, name: &str) -> String {
        self.value(name).map(|v| v.text()).unwrap_or_default()
    }
}

#[cfg(windows)]
mod imp {
    use super::{Hive, MAX_DATA_BYTES, MAX_ITEMS, RegKey, RegValue};
    use std::ffi::c_void;

    pub(super) type Hkey = *mut c_void;

    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
    const HKEY_LOCAL_MACHINE: isize = 0x8000_0002u32 as i32 as isize;
    const KEY_READ: u32 = 0x2_0019;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_MORE_DATA: i32 = 234;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const REG_BINARY: u32 = 3;
    const REG_DWORD: u32 = 4;
    const REG_QWORD: u32 = 11;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyExW(
            key: Hkey,
            sub_key: *const u16,
            options: u32,
            sam: u32,
            result: *mut Hkey,
        ) -> i32;
        fn RegEnumKeyExW(
            key: Hkey,
            index: u32,
            name: *mut u16,
            name_len: *mut u32,
            reserved: *mut u32,
            class: *mut u16,
            class_len: *mut u32,
            last_write: *mut c_void,
        ) -> i32;
        fn RegQueryValueExW(
            key: Hkey,
            name: *const u16,
            reserved: *mut u32,
            kind: *mut u32,
            data: *mut u8,
            data_len: *mut u32,
        ) -> i32;
        fn RegCloseKey(key: Hkey) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn open_raw(parent: Hkey, path: &str) -> Option<RegKey> {
        if path.contains('\0') {
            return None;
        }
        let p = wide(path);
        let mut out: Hkey = std::ptr::null_mut();
        // SAFETY: p kết thúc bằng 0; out là biến cục bộ. Thành công thì RegKey giữ và tự đóng.
        let r = unsafe { RegOpenKeyExW(parent, p.as_ptr(), 0, KEY_READ, &mut out) };
        (r == ERROR_SUCCESS && !out.is_null()).then_some(RegKey { handle: out })
    }

    pub(super) fn exists_checked(hive: Hive, path: &str) -> std::io::Result<bool> {
        let root = match hive {
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
            Hive::CurrentUser => HKEY_CURRENT_USER,
        } as Hkey;
        let p = wide(path);
        let mut out: Hkey = std::ptr::null_mut();
        // SAFETY: p kết thúc bằng NUL, out sống hết lời gọi. RegKey đóng handle khi thành công.
        match unsafe { RegOpenKeyExW(root, p.as_ptr(), 0, KEY_READ, &mut out) } {
            ERROR_SUCCESS if !out.is_null() => {
                drop(RegKey { handle: out });
                Ok(true)
            }
            2 | 3 => Ok(false),
            code => Err(std::io::Error::from_raw_os_error(code)),
        }
    }

    pub(super) fn open(hive: Hive, path: &str) -> Option<RegKey> {
        let root = match hive {
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
            Hive::CurrentUser => HKEY_CURRENT_USER,
        } as Hkey;
        open_raw(root, path)
    }

    pub(super) fn open_sub(key: &RegKey, name: &str) -> Option<RegKey> {
        open_raw(key.handle, name)
    }

    pub(super) fn subkeys(key: &RegKey) -> Vec<String> {
        let mut out = Vec::new();
        // Tên khóa tối đa 255 ký tự.
        let mut buf = [0u16; 256];
        for i in 0..MAX_ITEMS {
            let mut len = buf.len() as u32;
            // SAFETY: buf và len hợp lệ; các con trỏ không dùng được phép null.
            let r = unsafe {
                RegEnumKeyExW(
                    key.handle,
                    i,
                    buf.as_mut_ptr(),
                    &mut len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if r != ERROR_SUCCESS {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
        out
    }

    pub(super) fn value(key: &RegKey, name: &str) -> Option<RegValue> {
        if name.contains('\0') {
            return None;
        }
        let n = wide(name);
        let mut kind = 0u32;
        let mut size = 0u32;
        // SAFETY: hỏi kích thước trước (data = null).
        let r = unsafe {
            RegQueryValueExW(
                key.handle,
                n.as_ptr(),
                std::ptr::null_mut(),
                &mut kind,
                std::ptr::null_mut(),
                &mut size,
            )
        };
        if (r != ERROR_SUCCESS && r != ERROR_MORE_DATA) || size > MAX_DATA_BYTES {
            return None;
        }
        // Thêm chỗ cho ký tự 0 cuối nếu chuỗi thiếu, và phòng giá trị vừa đổi.
        let mut data = vec![0u8; size as usize + 4];
        let mut len = data.len() as u32;
        // SAFETY: data đủ len byte.
        let r = unsafe {
            RegQueryValueExW(
                key.handle,
                n.as_ptr(),
                std::ptr::null_mut(),
                &mut kind,
                data.as_mut_ptr(),
                &mut len,
            )
        };
        if r != ERROR_SUCCESS {
            return None;
        }
        data.truncate(len as usize);
        Some(match kind {
            REG_SZ | REG_EXPAND_SZ => {
                let units: Vec<u16> = data
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .take_while(|&u| u != 0)
                    .collect();
                let s = String::from_utf16_lossy(&units);
                RegValue::Str(if kind == REG_EXPAND_SZ {
                    crate::uninstall::expand_env_vars(&s)
                } else {
                    s
                })
            }
            REG_DWORD if data.len() >= 4 => {
                RegValue::Dword(u32::from_le_bytes([data[0], data[1], data[2], data[3]]))
            }
            REG_QWORD if data.len() >= 8 => {
                let mut b = [0u8; 8];
                b.copy_from_slice(&data[..8]);
                RegValue::Qword(u64::from_le_bytes(b))
            }
            REG_BINARY => RegValue::Binary(data),
            _ => RegValue::Other,
        })
    }

    impl Drop for RegKey {
        fn drop(&mut self) {
            // SAFETY: handle do RegOpenKeyExW trả về, chỉ đóng một lần.
            unsafe {
                RegCloseKey(self.handle);
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{Hive, RegKey, RegValue};

    pub(super) fn exists_checked(_: Hive, _: &str) -> std::io::Result<bool> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    pub(super) fn open(_hive: Hive, _path: &str) -> Option<RegKey> {
        None
    }
    pub(super) fn open_sub(_key: &RegKey, _name: &str) -> Option<RegKey> {
        None
    }
    pub(super) fn subkeys(_key: &RegKey) -> Vec<String> {
        Vec::new()
    }
    pub(super) fn value(_key: &RegKey, _name: &str) -> Option<RegValue> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_text_and_number() {
        assert_eq!(RegValue::Str("a".into()).text(), "a");
        assert_eq!(RegValue::Dword(5).text(), "5");
        assert_eq!(RegValue::Dword(5).number(), Some(5));
        assert_eq!(RegValue::Str(" 7 ".into()).number(), Some(7));
        assert_eq!(RegValue::Binary(vec![1]).text(), "");
        assert_eq!(RegValue::Other.number(), None);
    }

    #[test]
    fn missing_key_is_none() {
        assert!(
            RegKey::open(Hive::LocalMachine, r"SOFTWARE\PCTool-khong-co-khoa-nay-123").is_none()
        );
        assert!(RegKey::open(Hive::LocalMachine, "a\0b").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn reads_real_windows_keys() {
        let k = RegKey::open(
            Hive::LocalMachine,
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
        )
        .expect("khóa CurrentVersion phải có");
        let build: i64 = k
            .value("CurrentBuildNumber")
            .and_then(|v| v.number())
            .unwrap();
        assert!(build >= 10_000, "{build}");
        let u = RegKey::open(
            Hive::LocalMachine,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        )
        .expect("khóa Uninstall phải có");
        assert!(!u.subkeys().is_empty());
        // REG_EXPAND_SZ đã thay %SystemRoot%.
        let p = RegKey::open(
            Hive::LocalMachine,
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList",
        )
        .unwrap()
        .text("ProfilesDirectory");
        assert!(!p.contains('%') && p.len() > 3, "{p}");
    }
}
