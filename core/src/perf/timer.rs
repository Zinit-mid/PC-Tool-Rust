//! Đo thời gian một tác vụ và ghi một dòng `[ĐO] ...` vào nhật ký hiện có.
//! Chỉ ghi trên máy, KHÔNG gửi đi đâu. RAM là của chính PCTool (không tính FFmpeg/Tesseract).

use std::time::{Duration, Instant};

use crate::framework::logger;

pub const TAG: &str = "[ĐO]";

/// Một lần đo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerfSample {
    pub task: String,
    pub elapsed: Duration,
    pub working_set: u64,
    pub peak: u64,
    /// RAM đỉnh tăng lên trong lúc chạy tác vụ này.
    pub new_peak: bool,
    pub failed: bool,
    pub note: String,
}

type MemoryFn = Box<dyn Fn() -> (u64, u64) + Send>;
type LogFn = Box<dyn Fn(&str) + Send>;

/// Dùng: `let mut t = PerfTimer::start("Quét file trùng"); ...; t.note("120 file");`
/// Dòng đo được ghi khi gọi [`PerfTimer::stop`] hoặc khi biến hết phạm vi.
pub struct PerfTimer {
    task: String,
    started: Instant,
    peak_at_start: u64,
    memory: MemoryFn,
    log: LogFn,
    note: String,
    failed: bool,
    done: bool,
}

impl PerfTimer {
    pub fn start(task: &str) -> Self {
        Self::with(
            task,
            Box::new(super::win::process_memory),
            Box::new(logger::info),
        )
    }

    /// Dùng cho test: truyền hàm đọc RAM và hàm ghi nhật ký giả.
    pub fn with(task: &str, memory: MemoryFn, log: LogFn) -> Self {
        let task = task.trim();
        let peak_at_start = memory().1;
        Self {
            task: if task.is_empty() {
                "(không tên)".into()
            } else {
                task.into()
            },
            started: Instant::now(),
            peak_at_start,
            memory,
            log,
            note: String::new(),
            failed: false,
            done: false,
        }
    }

    /// Ghi chú ngắn thêm vào dòng đo (ví dụ số file đã quét).
    pub fn note(&mut self, note: impl Into<String>) {
        self.note = note.into().trim().to_string();
    }

    /// Đánh dấu lỗi / bị dừng để dòng đo không bị hiểu là chạy trọn vẹn.
    pub fn fail(&mut self) {
        self.failed = true;
    }

    pub fn stop(&mut self) -> Option<PerfSample> {
        if self.done {
            return None;
        }
        self.done = true;
        let (ws, peak) = (self.memory)();
        let s = PerfSample {
            task: self.task.clone(),
            elapsed: self.started.elapsed(),
            working_set: ws,
            peak,
            new_peak: self.peak_at_start > 0 && peak > self.peak_at_start,
            failed: self.failed,
            note: self.note.clone(),
        };
        (self.log)(&format_sample(&s));
        Some(s)
    }

    /// Ghi một mốc đã đo sẵn (ví dụ thời gian mở app).
    pub fn record(task: &str, elapsed: Duration) {
        let (ws, peak) = super::win::process_memory();
        logger::info(&format_sample(&PerfSample {
            task: task.into(),
            elapsed,
            working_set: ws,
            peak,
            new_peak: false,
            failed: false,
            note: String::new(),
        }));
    }

    /// Gọi thật sớm khi app mở; lần gọi sau trả thời gian từ lần đầu.
    pub fn since_process_start() -> Duration {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        START.get_or_init(Instant::now).elapsed()
    }
}

impl Drop for PerfTimer {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.failed = true;
        }
        let _ = self.stop();
    }
}

/// Dưới 1 giây ghi mili giây; từ 1 giây ghi giây có 1 chữ số thập phân, dấu phẩy kiểu Việt.
pub fn format_elapsed(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.1} giây", d.as_secs_f64()).replace('.', ",")
    }
}

fn mb(bytes: u64) -> u64 {
    if bytes == 0 {
        0
    } else {
        (bytes + 524_288) / 1_048_576
    }
}

pub fn format_sample(s: &PerfSample) -> String {
    let mut line = format!("{TAG} {}: {}", s.task, format_elapsed(s.elapsed));
    if s.working_set > 0 || s.peak > 0 {
        line.push_str(&format!(
            ", RAM app {} MB (đỉnh {} MB{})",
            mb(s.working_set),
            mb(s.peak),
            if s.new_peak { ", đỉnh mới" } else { "" }
        ));
    }
    if !s.note.is_empty() {
        line.push_str(", ");
        line.push_str(&s.note);
    }
    if s.failed {
        line.push_str(" [LỖI/DỪNG]");
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    // Tương đương PerfTimerTests (C#).
    #[test]
    fn elapsed_format_matches_old_app() {
        assert_eq!(format_elapsed(Duration::from_millis(0)), "0 ms");
        assert_eq!(format_elapsed(Duration::from_millis(999)), "999 ms");
        assert_eq!(format_elapsed(Duration::from_millis(1000)), "1,0 giây");
        assert_eq!(format_elapsed(Duration::from_millis(12_345)), "12,3 giây");
    }

    #[test]
    fn line_has_tag_ram_note_and_failure() {
        let s = PerfSample {
            task: "Quét rác".into(),
            elapsed: Duration::from_millis(250),
            working_set: 50 * 1_048_576,
            peak: 80 * 1_048_576,
            new_peak: true,
            failed: true,
            note: "120 file".into(),
        };
        assert_eq!(
            format_sample(&s),
            "[ĐO] Quét rác: 250 ms, RAM app 50 MB (đỉnh 80 MB, đỉnh mới), 120 file [LỖI/DỪNG]"
        );
        let s = PerfSample {
            working_set: 0,
            peak: 0,
            new_peak: false,
            failed: false,
            note: String::new(),
            ..s
        };
        assert_eq!(format_sample(&s), "[ĐO] Quét rác: 250 ms");
    }

    #[test]
    fn timer_logs_once_with_new_peak() {
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let l2 = Arc::clone(&lines);
        let calls = Arc::new(Mutex::new(0u64));
        let c2 = Arc::clone(&calls);
        {
            let mut t = PerfTimer::with(
                "  Tìm file trùng ",
                Box::new(move || {
                    let mut n = c2.lock().unwrap();
                    *n += 1;
                    (10 * 1_048_576, *n * 10 * 1_048_576)
                }),
                Box::new(move |s| l2.lock().unwrap().push(s.to_string())),
            );
            t.note("3 nhóm");
            let s = t.stop().unwrap();
            assert!(s.new_peak);
            assert_eq!(s.task, "Tìm file trùng");
            assert!(t.stop().is_none(), "chỉ ghi một lần");
        }
        let lines = lines.lock().unwrap();
        assert_eq!(lines.len(), 1, "drop sau stop không ghi thêm");
        assert!(
            lines[0].starts_with("[ĐO] Tìm file trùng: "),
            "{}",
            lines[0]
        );
        assert!(lines[0].ends_with("đỉnh mới), 3 nhóm"), "{}", lines[0]);
    }

    #[test]
    fn empty_name_and_drop_still_log() {
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let l2 = Arc::clone(&lines);
        drop(PerfTimer::with(
            " ",
            Box::new(|| (0, 0)),
            Box::new(move |s| l2.lock().unwrap().push(s.to_string())),
        ));
        let l = &lines.lock().unwrap()[0];
        assert!(
            l.starts_with("[ĐO] (không tên): ") && l.ends_with(" ms"),
            "{l}"
        );
    }
}
