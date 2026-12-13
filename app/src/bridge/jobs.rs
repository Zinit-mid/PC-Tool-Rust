//! Việc chạy nền: mỗi việc một luồng riêng để cửa sổ không bị đơ, có mã việc, tiến độ và nút Dừng.
//! Mỗi lúc chỉ chạy MỘT việc thay đổi máy; việc chỉ đọc (quét, xem) chạy song song được.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use pctool_core::framework::{CancelToken, FixOutcome, FixResult};
use serde::Serialize;

use super::lock;

/// Câu báo khi đã có một việc thay đổi máy đang chạy.
pub const BUSY_MESSAGE: &str =
    "Đang có một việc khác chạy. Hãy đợi việc đó xong (hoặc bấm Dừng) rồi làm tiếp.";

/// Sự kiện gửi về giao diện (tên sự kiện Tauri: "viec").
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "loai", rename_all_fields = "camelCase")]
pub enum JobEvent {
    /// Một dòng tiến độ, ví dụ "Đang ghép video: 42%". `percent` đọc từ số % trong câu (nếu có).
    #[serde(rename = "tienDo")]
    Progress {
        job_id: u64,
        text: String,
        percent: Option<u8>,
    },
    /// Việc đã xong (kể cả lỗi, bị dừng, bị khóa).
    #[serde(rename = "xong")]
    Done {
        job_id: u64,
        outcome: &'static str,
        success: bool,
        message: String,
        /// Dữ liệu kết quả cho việc chỉ đọc (ví dụ kết quả quét), dạng JSON.
        data: Option<serde_json::Value>,
    },
}

/// Nơi nhận sự kiện. Bản thật gửi lên cửa sổ Tauri; test dùng bản ghi lại.
pub trait EventSink: Send + Sync {
    fn send(&self, event: JobEvent);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    /// Có thể thay đổi máy: mỗi lúc chỉ một việc.
    ChangesPc,
    /// Chỉ đọc.
    ReadOnly,
}

/// Kết quả của một việc.
#[derive(Debug, Clone, PartialEq)]
pub struct JobOutput {
    pub result: FixResult,
    pub data: Option<serde_json::Value>,
}

impl JobOutput {
    pub fn failed(message: impl Into<String>) -> Self {
        FixResult::failed(message).into()
    }
}

impl From<FixResult> for JobOutput {
    fn from(result: FixResult) -> Self {
        Self { result, data: None }
    }
}

/// Mã ổn định của kết quả, giao diện dựa vào đây để tô màu.
pub fn outcome_code(o: FixOutcome) -> &'static str {
    match o {
        FixOutcome::Succeeded => "succeeded",
        FixOutcome::Simulated => "simulated",
        FixOutcome::Blocked => "blocked",
        FixOutcome::Failed => "failed",
        FixOutcome::Cancelled => "cancelled",
        FixOutcome::StillPresent => "stillPresent",
        FixOutcome::Unverified => "unverified",
    }
}

/// Đọc số % trong câu tiến độ: "Đang ghép video: 42%" → 42, "12.6%" → 13. Không có, hoặc lớn hơn
/// 100, thì `None` (giao diện để thanh chạy không xác định).
pub fn parse_percent(text: &str) -> Option<u8> {
    let pos = text.find('%')?;
    let before = &text[..pos];
    let start = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_ascii_digit() || *c == '.' || *c == ',')
        .last()
        .map(|(i, _)| i)?;
    let number = before[start..].replace(',', ".");
    let value: f64 = number.parse().ok()?;
    if !(0.0..=100.0).contains(&value) {
        return None;
    }
    Some(value.round() as u8)
}

struct Running {
    cancel: CancelToken,
    kind: JobKind,
}

/// Danh sách việc đang chạy.
pub struct Jobs {
    next_id: AtomicU64,
    running: Mutex<HashMap<u64, Running>>,
}

impl Default for Jobs {
    fn default() -> Self {
        Self::new()
    }
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "lỗi không rõ".to_string()
    }
}

impl Jobs {
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            running: Mutex::new(HashMap::new()),
        }
    }

    /// Có việc thay đổi máy nào đang chạy không.
    pub fn changes_pc_busy(&self) -> bool {
        lock(&self.running)
            .values()
            .any(|r| r.kind == JobKind::ChangesPc)
    }

    pub fn running_count(&self) -> usize {
        lock(&self.running).len()
    }

    /// Bắt đầu một việc trong luồng nền và trả về mã việc ngay. Kết thúc luôn có đúng một
    /// sự kiện `Done` (kể cả khi code bên trong panic).
    pub fn start<F>(
        self: &Arc<Self>,
        sink: Arc<dyn EventSink>,
        kind: JobKind,
        work: F,
    ) -> Result<u64, String>
    where
        F: FnOnce(&mut dyn FnMut(&str), &CancelToken) -> JobOutput + Send + 'static,
    {
        let id;
        let cancel = CancelToken::new();
        {
            let mut running = lock(&self.running);
            if kind == JobKind::ChangesPc && running.values().any(|r| r.kind == JobKind::ChangesPc)
            {
                return Err(BUSY_MESSAGE.to_string());
            }
            id = self.next_id.fetch_add(1, Ordering::SeqCst);
            running.insert(
                id,
                Running {
                    cancel: cancel.clone(),
                    kind,
                },
            );
        }

        let jobs = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name(format!("pctool-viec-{id}"))
            .spawn(move || {
                let progress_sink = Arc::clone(&sink);
                // Không gửi lại cùng một thông báo liên tục qua WebView.
                let mut previous = String::new();
                let mut sent_at = std::time::Instant::now();
                let mut progress = |text: &str| {
                    if text == previous && sent_at.elapsed() < std::time::Duration::from_millis(250)
                    {
                        return;
                    }
                    previous.clear();
                    previous.push_str(text);
                    sent_at = std::time::Instant::now();
                    progress_sink.send(JobEvent::Progress {
                        job_id: id,
                        text: text.to_string(),
                        percent: parse_percent(text),
                    })
                };
                let out = catch_unwind(AssertUnwindSafe(|| work(&mut progress, &cancel)))
                    .unwrap_or_else(|p| {
                        JobOutput::failed(format!("Lỗi bất ngờ: {}", panic_text(p.as_ref())))
                    });
                // Bỏ khỏi danh sách TRƯỚC khi báo xong, để giao diện nhận "xong" là bấm việc mới được ngay.
                lock(&jobs.running).remove(&id);
                sink.send(JobEvent::Done {
                    job_id: id,
                    outcome: outcome_code(out.result.outcome),
                    success: out.result.is_success(),
                    message: out.result.message,
                    data: out.data,
                });
            });

        if let Err(e) = spawned {
            lock(&self.running).remove(&id);
            return Err(format!("Không tạo được luồng chạy nền: {e}"));
        }
        Ok(id)
    }

    /// Như [`Jobs::start`] và ghi thêm một dòng đo `[ĐO] task: ...` vào nhật ký khi xong
    /// (để so số đo trên máy yếu). Lỗi / bị dừng thì dòng đo có `[LỖI/DỪNG]`.
    pub fn start_timed<F>(
        self: &Arc<Self>,
        sink: Arc<dyn EventSink>,
        kind: JobKind,
        task: &str,
        work: F,
    ) -> Result<u64, String>
    where
        F: FnOnce(&mut dyn FnMut(&str), &CancelToken) -> JobOutput + Send + 'static,
    {
        let task = task.to_string();
        self.start(sink, kind, move |progress, cancel| {
            let mut timer = pctool_core::perf::PerfTimer::start(&task);
            let out = work(progress, cancel);
            if !matches!(
                out.result.outcome,
                FixOutcome::Succeeded | FixOutcome::Simulated
            ) {
                timer.fail();
            }
            out
        })
    }

    /// Bấm Dừng. Trả `false` nếu việc đã xong hoặc không có.
    pub fn cancel(&self, id: u64) -> bool {
        match lock(&self.running).get(&id) {
            Some(r) => {
                r.cancel.cancel();
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::test_support::RecordingSink;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn percent_is_read_from_progress_text() {
        assert_eq!(parse_percent("Đang ghép video: 42%"), Some(42));
        assert_eq!(parse_percent("12.6%"), Some(13));
        assert_eq!(
            parse_percent("Tiến độ 0,4 %"),
            None,
            "có dấu cách trước % thì bỏ qua"
        );
        assert_eq!(parse_percent("Tiến độ 0,4%"), Some(0));
        assert_eq!(parse_percent("100%"), Some(100));
        assert_eq!(parse_percent("150%"), None);
        assert_eq!(parse_percent("Đang đọc trang 3/12..."), None);
        assert_eq!(parse_percent("%"), None);
        assert_eq!(parse_percent("Còn .5%"), Some(1));
        assert_eq!(parse_percent("bản 1.2.3%"), None);
        assert_eq!(parse_percent(""), None);
    }

    #[test]
    fn job_sends_progress_then_exactly_one_done() {
        let jobs = Arc::new(Jobs::new());
        let sink = RecordingSink::new();
        let id = jobs
            .start(sink.clone(), JobKind::ReadOnly, |progress, _| {
                progress("Bước 1: 50%");
                progress("Bước 2");
                FixResult::succeeded("Xong").into()
            })
            .unwrap();
        let events = sink.wait_done(id);
        assert_eq!(
            events,
            vec![
                JobEvent::Progress {
                    job_id: id,
                    text: "Bước 1: 50%".into(),
                    percent: Some(50)
                },
                JobEvent::Progress {
                    job_id: id,
                    text: "Bước 2".into(),
                    percent: None
                },
                JobEvent::Done {
                    job_id: id,
                    outcome: "succeeded",
                    success: true,
                    message: "Xong".into(),
                    data: None
                },
            ]
        );
        assert_eq!(jobs.running_count(), 0);
    }

    #[test]
    fn only_one_pc_changing_job_at_a_time() {
        let jobs = Arc::new(Jobs::new());
        let sink = RecordingSink::new();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let first = jobs
            .start(sink.clone(), JobKind::ChangesPc, move |_, _| {
                let _ = release_rx.recv_timeout(Duration::from_secs(10));
                FixResult::succeeded("1").into()
            })
            .unwrap();
        assert!(jobs.changes_pc_busy());

        let second = jobs.start(sink.clone(), JobKind::ChangesPc, |_, _| {
            FixResult::succeeded("2").into()
        });
        assert_eq!(second, Err(BUSY_MESSAGE.to_string()));

        // Việc chỉ đọc vẫn chạy được song song.
        let read = jobs
            .start(sink.clone(), JobKind::ReadOnly, |_, _| {
                FixResult::succeeded("đọc").into()
            })
            .unwrap();
        sink.wait_done(read);

        release_tx.send(()).unwrap();
        sink.wait_done(first);
        assert!(!jobs.changes_pc_busy());
        let third = jobs
            .start(sink.clone(), JobKind::ChangesPc, |_, _| {
                FixResult::succeeded("3").into()
            })
            .unwrap();
        sink.wait_done(third);
    }

    #[test]
    fn stop_button_reaches_the_job() {
        let jobs = Arc::new(Jobs::new());
        let sink = RecordingSink::new();
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let id = jobs
            .start(sink.clone(), JobKind::ChangesPc, move |_, cancel| {
                started_tx.send(()).unwrap();
                for _ in 0..1000 {
                    if cancel.is_cancelled() {
                        return FixResult::cancelled("Đã dừng").into();
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                FixResult::succeeded("không dừng được").into()
            })
            .unwrap();
        started_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(jobs.cancel(id));
        let events = sink.wait_done(id);
        assert!(matches!(
            events.last(),
            Some(JobEvent::Done {
                outcome: "cancelled",
                success: false,
                ..
            })
        ));
        assert!(!jobs.cancel(id), "việc đã xong thì Dừng không còn tác dụng");
        assert!(!jobs.cancel(9999));
    }

    #[test]
    fn panic_inside_job_becomes_failed_result() {
        let jobs = Arc::new(Jobs::new());
        let sink = RecordingSink::new();
        let id = jobs
            .start(sink.clone(), JobKind::ChangesPc, |_, _| panic!("hỏng rồi"))
            .unwrap();
        let events = sink.wait_done(id);
        match events.last() {
            Some(JobEvent::Done {
                outcome, message, ..
            }) => {
                assert_eq!(*outcome, "failed");
                assert!(message.contains("hỏng rồi"), "{message}");
            }
            other => panic!("{other:?}"),
        }
        assert!(!jobs.changes_pc_busy(), "việc lỗi không được giữ khóa mãi");
    }

    #[test]
    fn events_serialize_with_vietnamese_tags_and_camel_case() {
        let e = JobEvent::Progress {
            job_id: 7,
            text: "a".into(),
            percent: Some(5),
        };
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            serde_json::json!({"loai": "tienDo", "jobId": 7, "text": "a", "percent": 5})
        );
        let d = JobEvent::Done {
            job_id: 7,
            outcome: "simulated",
            success: true,
            message: "m".into(),
            data: None,
        };
        assert_eq!(
            serde_json::to_value(&d).unwrap(),
            serde_json::json!({"loai": "xong", "jobId": 7, "outcome": "simulated", "success": true, "message": "m", "data": null})
        );
    }

    #[test]
    fn every_outcome_has_a_code() {
        use FixOutcome::*;
        let all = [
            Succeeded,
            Simulated,
            Blocked,
            Failed,
            Cancelled,
            StillPresent,
            Unverified,
        ];
        let codes: std::collections::HashSet<_> = all.iter().map(|o| outcome_code(*o)).collect();
        assert_eq!(codes.len(), all.len());
    }
}
