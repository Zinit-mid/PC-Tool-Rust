//! Khóa bảo mật (tên đăng nhập + mật khẩu) cho khu vực Cá nhân & Đám mây.
//!
//! - Không bao giờ lưu mật khẩu thô.
//! - Tạo chuỗi muối ngẫu nhiên (16 byte) + băm nhiều vòng bằng SHA-256 (`crate::sha256`).
//! - Lưu vào `%ProgramData%\PCTool\vault-auth.json` bằng `write_atomic` (ghi `.tmp` rồi đổi tên,
//!   giữ 3 bản `.bak1`..`.bak3`).

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::framework::atomic_file::write_atomic;
use crate::framework::{Error, paths};
use crate::sha256::Sha256;

/// Số vòng băm SHA-256 mặc định (~20-50ms trên PC thường, đủ chặn dò mật khẩu cục bộ).
pub const DEFAULT_ROUNDS: u32 = 100_000;
const MIN_ROUNDS: u32 = 1_000;
const MAX_ROUNDS: u32 = 1_000_000;
const SALT_BYTES: usize = 16;
const MAX_USERNAME_CHARS: usize = 64;
const MIN_PASSWORD_CHARS: usize = 4;
const MAX_PASSWORD_CHARS: usize = 128;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VaultAuthRecord {
    version: u32,
    username: String,
    salt_hex: String,
    rounds: u32,
    hash_hex: String,
}

/// Quản lý tài khoản khóa bảo mật cục bộ.
#[derive(Debug, Clone)]
pub struct VaultAuth {
    path: PathBuf,
    rounds: u32,
}

impl VaultAuth {
    /// Dùng file mặc định `%ProgramData%\PCTool\vault-auth.json`.
    pub fn default_store() -> Self {
        Self {
            path: paths::vault_auth_file(),
            rounds: DEFAULT_ROUNDS,
        }
    }

    /// Dùng đường dẫn tùy chỉnh (chủ yếu cho kiểm thử).
    pub fn at(path: PathBuf) -> Self {
        Self {
            path,
            rounds: DEFAULT_ROUNDS,
        }
    }

    #[cfg(test)]
    pub fn with_rounds(path: PathBuf, rounds: u32) -> Self {
        Self { path, rounds }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Đã từng thiết lập tài khoản khóa bảo mật chưa.
    pub fn is_configured(&self) -> bool {
        self.load_record().is_ok_and(|r| r.is_some())
    }

    /// Trả về tên đăng nhập đã cấu hình (nếu có).
    pub fn configured_username(&self) -> Result<Option<String>, Error> {
        Ok(self.load_record()?.map(|r| r.username))
    }

    /// Thiết lập tài khoản lần đầu. Chỉ chạy khi chưa có file cấu hình.
    pub fn setup(&self, username: &str, password: &str, confirm: &str) -> Result<String, Error> {
        if self.path.exists() && self.is_configured() {
            return Err(Error::Other(
                "Khóa bảo mật đã được thiết lập trước đó. Hãy đăng nhập hoặc đổi mật khẩu."
                    .to_string(),
            ));
        }

        let clean_user = validate_username(username)?;
        validate_new_password(password, confirm)?;

        let salt = generate_salt()?;
        let hash = hash_password(password.as_bytes(), &salt, self.rounds);
        let record = VaultAuthRecord {
            version: 1,
            username: clean_user.clone(),
            salt_hex: to_hex(&salt),
            rounds: self.rounds,
            hash_hex: to_hex(&hash),
        };
        self.save_record(&record)?;
        Ok(clean_user)
    }

    /// Kiểm tra tên đăng nhập và mật khẩu.
    pub fn verify(&self, username: &str, password: &str) -> Result<bool, Error> {
        let Some(record) = self.load_record()? else {
            return Err(Error::Other(
                "Chưa thiết lập tài khoản khóa bảo mật.".to_string(),
            ));
        };
        if record.rounds < MIN_ROUNDS || record.rounds > MAX_ROUNDS {
            return Err(Error::Other(
                "File khóa bảo mật có số vòng băm không hợp lệ.".to_string(),
            ));
        }
        let salt = from_hex(&record.salt_hex)
            .ok_or_else(|| Error::Other("File khóa bảo mật bị hỏng (salt không hợp lệ).".into()))?;
        let expected = from_hex(&record.hash_hex)
            .ok_or_else(|| Error::Other("File khóa bảo mật bị hỏng (hash không hợp lệ).".into()))?;

        let user_ok = username.trim().eq_ignore_ascii_case(&record.username);
        let actual = hash_password(password.as_bytes(), &salt, record.rounds);
        let pass_ok = ct_eq(&actual, &expected);
        Ok(user_ok && pass_ok)
    }

    /// Đổi mật khẩu (cần nhập đúng mật khẩu hiện tại, tạo muối mới).
    pub fn change_password(
        &self,
        current_password: &str,
        new_password: &str,
        confirm: &str,
    ) -> Result<(), Error> {
        let Some(mut record) = self.load_record()? else {
            return Err(Error::Other(
                "Chưa thiết lập tài khoản khóa bảo mật.".to_string(),
            ));
        };
        if !self.verify(&record.username, current_password)? {
            return Err(Error::Other("Mật khẩu hiện tại không đúng.".to_string()));
        }
        validate_new_password(new_password, confirm)?;

        let salt = generate_salt()?;
        let hash = hash_password(new_password.as_bytes(), &salt, self.rounds);
        record.salt_hex = to_hex(&salt);
        record.rounds = self.rounds;
        record.hash_hex = to_hex(&hash);
        self.save_record(&record)
    }

    fn load_record(&self) -> Result<Option<VaultAuthRecord>, Error> {
        if !self.path.exists() {
            return Ok(None);
        }
        let text = fs::read_to_string(&self.path)
            .map_err(|e| Error::Other(format!("Không đọc được file khóa bảo mật: {e}")))?;
        let record: VaultAuthRecord = serde_json::from_str(&text).map_err(|e| {
            Error::Other(format!(
                "File khóa bảo mật bị hỏng định dạng JSON ({e}). Nếu quên mật khẩu hoặc file hỏng, hãy xóa file khóa cục bộ để thiết lập lại."
            ))
        })?;
        if record.version != 1 || record.username.trim().is_empty() {
            return Err(Error::Other("File khóa bảo mật không hợp lệ.".to_string()));
        }
        Ok(Some(record))
    }

    fn save_record(&self, record: &VaultAuthRecord) -> Result<(), Error> {
        let json = serde_json::to_vec_pretty(record)
            .map_err(|e| Error::Other(format!("Không tạo được JSON khóa bảo mật: {e}")))?;
        write_atomic(&self.path, &json)
            .map_err(|e| Error::Other(format!("Không lưu được file khóa bảo mật: {e}")))
    }
}

fn validate_username(username: &str) -> Result<String, Error> {
    let trimmed = username.trim();
    if trimmed.is_empty() {
        return Err(Error::Other(
            "Tên đăng nhập không được để trống.".to_string(),
        ));
    }
    if trimmed.chars().count() > MAX_USERNAME_CHARS {
        return Err(Error::Other(format!(
            "Tên đăng nhập quá dài (tối đa {MAX_USERNAME_CHARS} ký tự)."
        )));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err(Error::Other(
            "Tên đăng nhập không được chứa ký tự điều khiển.".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_new_password(password: &str, confirm: &str) -> Result<(), Error> {
    let len = password.chars().count();
    if len < MIN_PASSWORD_CHARS {
        return Err(Error::Other(format!(
            "Mật khẩu phải có ít nhất {MIN_PASSWORD_CHARS} ký tự."
        )));
    }
    if len > MAX_PASSWORD_CHARS {
        return Err(Error::Other(format!(
            "Mật khẩu quá dài (tối đa {MAX_PASSWORD_CHARS} ký tự)."
        )));
    }
    if password != confirm {
        return Err(Error::Other("Mật khẩu nhập lại không khớp.".to_string()));
    }
    Ok(())
}

/// Băm mật khẩu nhiều vòng bằng SHA-256:
/// - Vòng 0: `SHA256("pctool-vault-v1" || salt || password)`
/// - Vòng i (1..rounds): `SHA256(prev || salt || i_be_bytes)`
fn hash_password(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"pctool-vault-v1:");
    h.update(salt);
    h.update(b":");
    h.update(password);
    let mut digest = h.finish();

    for i in 1..rounds {
        let mut round = Sha256::new();
        round.update(&digest);
        round.update(salt);
        round.update(&i.to_be_bytes());
        digest = round.finish();
    }
    digest
}

/// So sánh hằng thời gian để tránh lộ thông tin qua thời gian so khớp.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[allow(clippy::manual_is_multiple_of)]
fn from_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let bytes = s.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let hi = hex_val(pair[0])?;
        let lo = hex_val(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(windows)]
fn generate_salt() -> Result<[u8; SALT_BYTES], Error> {
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(
            h_algorithm: *mut std::ffi::c_void,
            pb_buffer: *mut u8,
            cb_buffer: u32,
            dw_flags: u32,
        ) -> i32;
    }
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;

    let mut buf = [0u8; SALT_BYTES];
    // SAFETY: buf hợp lệ và có kích thước đúng SALT_BYTES.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(Error::Other(format!(
            "Không tạo được chuỗi muối ngẫu nhiên (BCryptGenRandom lỗi {status:#x})."
        )));
    }
    Ok(buf)
}

#[cfg(not(windows))]
fn generate_salt() -> Result<[u8; SALT_BYTES], Error> {
    use std::io::Read;
    let mut buf = [0u8; SALT_BYTES];
    let mut f = fs::File::open("/dev/urandom")
        .map_err(|e| Error::Other(format!("Không đọc được /dev/urandom: {e}")))?;
    f.read_exact(&mut buf)
        .map_err(|e| Error::Other(format!("Không tạo được chuỗi muối ngẫu nhiên: {e}")))?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_auth_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("pctool-vault-test-{name}-{nanos}"))
            .join("vault-auth.json")
    }

    #[test]
    fn setup_and_verify_works_and_never_stores_plaintext() {
        let path = temp_auth_path("setup");
        let auth = VaultAuth::with_rounds(path.clone(), 2_000);

        assert!(!auth.is_configured());
        let user = auth
            .setup("  admin  ", "MatKhau@123", "MatKhau@123")
            .unwrap();
        assert_eq!(user, "admin");
        assert!(auth.is_configured());
        assert_eq!(
            auth.configured_username().unwrap().as_deref(),
            Some("admin")
        );

        // Đúng mật khẩu (username không phân biệt hoa thường)
        assert!(auth.verify("ADMIN", "MatKhau@123").unwrap());
        // Sai mật khẩu
        assert!(!auth.verify("admin", "MatKhau@124").unwrap());
        // Sai tên đăng nhập
        assert!(!auth.verify("other", "MatKhau@123").unwrap());

        // Không bao giờ lưu mật khẩu thô trong file
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("MatKhau@123"));

        // Không cho thiết lập lại lần 2
        assert!(auth.setup("admin2", "1234", "1234").is_err());

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn setup_validates_inputs() {
        let path = temp_auth_path("validate");
        let auth = VaultAuth::with_rounds(path.clone(), 2_000);

        assert!(auth.setup("   ", "1234", "1234").is_err());
        assert!(auth.setup("admin", "123", "123").is_err());
        assert!(auth.setup("admin", "1234", "1235").is_err());
        assert!(!auth.is_configured());
    }

    #[test]
    fn change_password_rotates_salt_and_creates_bak() {
        let path = temp_auth_path("change");
        let auth = VaultAuth::with_rounds(path.clone(), 2_000);

        auth.setup("zen", "oldpass", "oldpass").unwrap();
        let before = fs::read_to_string(&path).unwrap();

        // Sai mật khẩu cũ -> lỗi
        assert!(auth.change_password("wrong", "newpass", "newpass").is_err());

        // Đúng mật khẩu cũ -> đổi thành công
        auth.change_password("oldpass", "newpass", "newpass")
            .unwrap();
        assert!(!auth.verify("zen", "oldpass").unwrap());
        assert!(auth.verify("zen", "newpass").unwrap());

        let after = fs::read_to_string(&path).unwrap();
        assert_ne!(before, after);
        assert!(!after.contains("newpass"));

        // Phải có bản sao lưu .bak1 do write_atomic tạo
        let bak1 = crate::framework::atomic_file::with_suffix(&path, ".bak1");
        assert!(bak1.exists());

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
