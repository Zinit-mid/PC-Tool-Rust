//! Giao diện PC Tool (Tauri 2). Gồm hai phần:
//! - [`bridge`]: "cầu nối" bằng Rust thuần giữa giao diện và lõi `pctool-core`. Không phụ thuộc
//!   Tauri nên test được trên mọi máy. Mọi thao tác thay đổi máy đi qua `FixExecutor` ở đây.
//! - `window` (chỉ Windows): cửa sổ Tauri và các lệnh `#[tauri::command]` mỏng gọi vào `bridge`.
//!
//! Giao diện (thư mục `ui/`) KHÔNG bao giờ gửi lệnh hay đoạn script: chỉ gửi lựa chọn của người
//! dùng; Rust tự dựng và kiểm tra lại mọi thứ.

pub mod bridge;

#[cfg(windows)]
pub mod window;

include!("command_list.rs");

#[cfg(test)]
mod config_tests;
