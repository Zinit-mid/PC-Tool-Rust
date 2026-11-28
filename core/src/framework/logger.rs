//! Nhật ký thao tác: hiển thị trong app (qua `subscribe`) và ghi ra file
//! `%ProgramData%\PCTool\logs\pctool-yyyyMMdd.log` để xem lại.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::{local_time, paths};

type Listener = Arc<dyn Fn(&str) + Send + Sync>;

static LISTENERS: Mutex<Vec<Listener>> = Mutex::new(Vec::new());
static FILE_GATE: Mutex<()> = Mutex::new(());

pub fn info(message: &str) {
    write("INFO", message);
}

pub fn warn(message: &str) {
    write("WARN", message);
}

pub fn error(message: &str) {
    write("ERROR", message);
}

/// Giao diện đăng ký để nhận dòng nhật ký mới.
pub fn subscribe(listener: impl Fn(&str) + Send + Sync + 'static) {
    lock(&LISTENERS).push(Arc::new(listener));
}

/// File nhật ký của hôm nay.
pub fn log_file() -> PathBuf {
    file_in(&paths::log_dir(), &local_time::now().date_stamp())
}

fn file_in(dir: &Path, date_stamp: &str) -> PathBuf {
    dir.join(format!("pctool-{date_stamp}.log"))
}

fn format_line(clock: &str, level: &str, message: &str) -> String {
    format!("{clock} [{level}] {message}")
}

/// Khóa không bị "nhiễm độc": nếu một luồng khác panic khi đang giữ khóa, vẫn dùng tiếp được.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn write(level: &str, message: &str) {
    let now = local_time::now();
    let line = format_line(&now.clock(), level, message);
    // Không để lỗi ghi nhật ký làm hỏng app.
    let _ = append(&paths::log_dir(), &now.date_stamp(), &line);

    // Sao danh sách ra trước khi gọi, để người nghe có ghi nhật ký cũng không bị kẹt khóa.
    let listeners: Vec<Listener> = lock(&LISTENERS).clone();
    for l in listeners {
        l(&line);
    }
}

fn append(dir: &Path, date_stamp: &str, line: &str) -> std::io::Result<()> {
    let _gate = lock(&FILE_GATE);
    fs::create_dir_all(dir)?;
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(file_in(dir, date_stamp))?;
    writeln!(f, "{line}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn line_format_matches_old_app() {
        assert_eq!(
            format_line("08:05:09", "WARN", "xin chào"),
            "08:05:09 [WARN] xin chào"
        );
    }

    #[test]
    fn file_name_uses_date() {
        assert_eq!(
            file_in(Path::new("x"), "20261128"),
            Path::new("x").join("pctool-20261128.log")
        );
    }

    #[test]
    fn append_creates_dir_and_adds_lines() {
        let dir = std::env::temp_dir().join(format!("pctool-log-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        append(&dir, "20260101", "dòng 1").unwrap();
        append(&dir, "20260101", "dòng 2").unwrap();

        let text = fs::read_to_string(file_in(&dir, "20260101")).unwrap();
        assert_eq!(text.lines().collect::<Vec<_>>(), ["dòng 1", "dòng 2"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn listeners_receive_lines() {
        let seen = Arc::new(AtomicBool::new(false));
        let s = seen.clone();
        subscribe(move |line| {
            if line.contains("[ERROR] thử-nghe-nhật-ký") {
                s.store(true, Ordering::SeqCst);
            }
        });

        error("thử-nghe-nhật-ký");

        assert!(seen.load(Ordering::SeqCst));
    }
}
