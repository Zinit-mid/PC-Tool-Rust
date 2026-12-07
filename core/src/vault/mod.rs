//! Khu vực Cá nhân & Đám mây: khóa bảo mật (tên đăng nhập + mật khẩu) và lưu bí mật DPAPI.

pub mod auth;
pub mod dpapi;

pub use auth::{DEFAULT_ROUNDS, VaultAuth};
pub use dpapi::{DpapiSecretStore, SecretStore};
