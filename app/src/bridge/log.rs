//! Giữ các dòng nhật ký mới nhất để khung "Nhật ký thao tác" hiện lại khi mở trang.

use std::collections::VecDeque;
use std::sync::Mutex;

use super::lock;

/// Giữ tối đa bấy nhiêu dòng trong bộ nhớ (file nhật ký vẫn giữ đầy đủ).
pub const MAX_LINES: usize = 500;

#[derive(Default)]
pub struct LogBuffer {
    lines: Mutex<VecDeque<String>>,
}

impl LogBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, line: &str) {
        let mut lines = lock(&self.lines);
        lines.push_back(line.to_string());
        while lines.len() > MAX_LINES {
            lines.pop_front();
        }
    }

    pub fn snapshot(&self) -> Vec<String> {
        lock(&self.lines).iter().cloned().collect()
    }
}

/// Mở thư mục nhật ký bằng Explorer (đường dẫn cố định của app, không nhận gì từ giao diện).
pub fn open_log_dir() -> Result<(), String> {
    let dir = pctool_core::framework::paths::log_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Không tạo được thư mục nhật ký: {e}"))?;
    open_in_explorer(&dir)
}

/// Mở Desktop của bạn bằng Explorer (nút "Mở thư mục Desktop" ở màn Cài nhanh).
pub fn open_desktop() -> Result<(), String> {
    let dir = pctool_core::framework::paths::user_desktop()
        .ok_or_else(|| "Không tìm thấy thư mục Desktop của bạn.".to_string())?;
    open_in_explorer(&dir)
}

/// Chỉ dùng cho thư mục app tự biết (cố định, hoặc file kết quả Rust đang nhớ),
/// không nhận đường dẫn từ giao diện.
pub(crate) fn open_in_explorer(dir: &std::path::Path) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("Chỉ mở được thư mục trên Windows.".to_string());
    }
    let explorer = pctool_core::system::process::windows_path("explorer.exe");
    std::process::Command::new(explorer)
        .arg(dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Không mở được Explorer: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_newest_lines_in_order() {
        let b = LogBuffer::new();
        for i in 0..(MAX_LINES + 5) {
            b.push(&format!("dòng {i}"));
        }
        let s = b.snapshot();
        assert_eq!(s.len(), MAX_LINES);
        assert_eq!(s.first().unwrap(), "dòng 5");
        assert_eq!(s.last().unwrap(), &format!("dòng {}", MAX_LINES + 4));
    }
}
