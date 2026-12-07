//! Lưu bí mật (ví dụ GitHub Token) được mã hóa bằng Windows DPAPI (`CryptProtectData`).
//!
//! - Chỉ tài khoản Windows hiện tại trên chính máy đó mới giải mã được.
//! - Không bao giờ lưu token dạng chữ thường (CLAUDE.md quy tắc 9).
//! - Ghi file bằng `write_atomic` (`.tmp` → đổi tên, xoay 3 bản `.bak`).

use std::fs;
use std::path::{Path, PathBuf};

use crate::framework::atomic_file::write_atomic;
use crate::framework::{Error, paths};

/// Dữ liệu phụ (entropy) gắn với PCTool khi mã hóa DPAPI.
const ENTROPY: &[u8] = b"PCTool-Rust-Vault-DPAPI-v1";

/// Kho lưu bí mật (cho phép thay bằng bản giả trong unit test).
pub trait SecretStore: Send + Sync {
    fn has_secret(&self) -> bool;
    fn save_secret(&self, plaintext: &str) -> Result<(), Error>;
    fn load_secret(&self) -> Result<Option<String>, Error>;
    fn delete_secret(&self) -> Result<(), Error>;
}

/// Lưu bí mật vào một file cục bộ, mã hóa bằng Windows DPAPI.
#[derive(Debug, Clone)]
pub struct DpapiSecretStore {
    path: PathBuf,
}

impl DpapiSecretStore {
    pub fn github_token() -> Self {
        Self {
            path: paths::github_token_file(),
        }
    }

    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl SecretStore for DpapiSecretStore {
    fn has_secret(&self) -> bool {
        self.path.exists()
    }

    fn save_secret(&self, plaintext: &str) -> Result<(), Error> {
        let trimmed = plaintext.trim();
        if trimmed.is_empty() {
            return Err(Error::Other("Token không được để trống.".to_string()));
        }
        let encrypted = protect_bytes(trimmed.as_bytes())?;
        write_atomic(&self.path, &encrypted)
            .map_err(|e| Error::Other(format!("Không lưu được file token mã hóa: {e}")))
    }

    fn load_secret(&self) -> Result<Option<String>, Error> {
        if !self.path.exists() {
            return Ok(None);
        }
        let encrypted = fs::read(&self.path)
            .map_err(|e| Error::Other(format!("Không đọc được file token mã hóa: {e}")))?;
        if encrypted.is_empty() {
            return Ok(None);
        }
        let decrypted = unprotect_bytes(&encrypted)?;
        let text = String::from_utf8(decrypted)
            .map_err(|_| Error::Other("Dữ liệu token giải mã không phải UTF-8 hợp lệ.".into()))?;
        Ok(Some(text))
    }

    fn delete_secret(&self) -> Result<(), Error> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Error::Other(format!(
                "Không xóa được file token mã hóa: {e}"
            ))),
        }
    }
}

#[cfg(windows)]
fn protect_bytes(plain: &[u8]) -> Result<Vec<u8>, Error> {
    win::protect(plain, ENTROPY)
}

#[cfg(windows)]
fn unprotect_bytes(cipher: &[u8]) -> Result<Vec<u8>, Error> {
    win::unprotect(cipher, ENTROPY)
}

#[cfg(not(windows))]
fn protect_bytes(_plain: &[u8]) -> Result<Vec<u8>, Error> {
    let _ = ENTROPY;
    Err(Error::Other(
        "Lưu token mã hóa (DPAPI) chỉ hỗ trợ trên Windows.".to_string(),
    ))
}

#[cfg(not(windows))]
fn unprotect_bytes(_cipher: &[u8]) -> Result<Vec<u8>, Error> {
    Err(Error::Other(
        "Giải mã token (DPAPI) chỉ hỗ trợ trên Windows.".to_string(),
    ))
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::ptr;

    use crate::framework::Error;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CryptProtectData(
            p_data_in: *const DataBlob,
            sz_data_descr: *const u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *const c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;

        fn CryptUnprotectData(
            p_data_in: *const DataBlob,
            ppsz_data_descr: *mut *mut u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *const c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
    }

    pub fn protect(plain: &[u8], entropy: &[u8]) -> Result<Vec<u8>, Error> {
        let mut in_buf = plain.to_vec();
        let mut ent_buf = entropy.to_vec();
        let data_in = DataBlob {
            cb_data: in_buf.len() as u32,
            pb_data: in_buf.as_mut_ptr(),
        };
        let opt_entropy = DataBlob {
            cb_data: ent_buf.len() as u32,
            pb_data: ent_buf.as_mut_ptr(),
        };
        let mut data_out = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };

        // SAFETY: các buffer và struct DataBlob đều hợp lệ trong suốt lời gọi.
        let ok = unsafe {
            CryptProtectData(
                &data_in,
                ptr::null(),
                &opt_entropy,
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut data_out,
            )
        };
        if ok == 0 {
            return Err(Error::Other(
                "Windows DPAPI không mã hóa được token.".to_string(),
            ));
        }

        // SAFETY: Windows cấp phát data_out.pb_data với độ dài data_out.cb_data; giải phóng bằng LocalFree.
        let result = unsafe {
            let slice = std::slice::from_raw_parts(data_out.pb_data, data_out.cb_data as usize);
            let out = slice.to_vec();
            LocalFree(data_out.pb_data.cast());
            out
        };
        Ok(result)
    }

    pub fn unprotect(cipher: &[u8], entropy: &[u8]) -> Result<Vec<u8>, Error> {
        let mut in_buf = cipher.to_vec();
        let mut ent_buf = entropy.to_vec();
        let data_in = DataBlob {
            cb_data: in_buf.len() as u32,
            pb_data: in_buf.as_mut_ptr(),
        };
        let opt_entropy = DataBlob {
            cb_data: ent_buf.len() as u32,
            pb_data: ent_buf.as_mut_ptr(),
        };
        let mut data_out = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };

        // SAFETY: các buffer và struct DataBlob đều hợp lệ trong suốt lời gọi.
        let ok = unsafe {
            CryptUnprotectData(
                &data_in,
                ptr::null_mut(),
                &opt_entropy,
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut data_out,
            )
        };
        if ok == 0 {
            return Err(Error::Other(
                "Không giải mã được token đã lưu (có thể do đổi tài khoản Windows hoặc file hỏng)."
                    .to_string(),
            ));
        }

        // SAFETY: Windows cấp phát data_out.pb_data với độ dài data_out.cb_data; giải phóng bằng LocalFree.
        let result = unsafe {
            let slice = std::slice::from_raw_parts(data_out.pb_data, data_out.cb_data as usize);
            let out = slice.to_vec();
            LocalFree(data_out.pb_data.cast());
            out
        };
        Ok(result)
    }
}
