//! Chạy một thao tác thay đổi máy theo 2 bước: XEM TRƯỚC (hộp xác nhận) rồi XÁC NHẬN.
//!
//! 1. Màn hình dựng `Fix` bằng Rust từ lựa chọn của người dùng (đã kiểm tra đầu vào) và gọi
//!    [`PendingFixes::add`]. Giao diện nhận về [`FixPreview`]: tên việc, danh sách việc cụ thể, mã.
//! 2. Người dùng bấm Đồng ý → [`confirm`] lấy ĐÚNG cái `Fix` đã xem trước (giao diện không sửa được
//!    nội dung) và chạy qua `FixExecutor` trong luồng nền: Chế độ an toàn → chạy thử → điểm khôi
//!    phục → thực hiện → kiểm tra lại → nhật ký. Không có đường nào khác để thay đổi máy.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use pctool_core::framework::Fix;
use serde::Serialize;

use super::jobs::{BUSY_MESSAGE, EventSink, JobKind, JobOutput};
use super::{AppState, lock};

/// Giữ tối đa bấy nhiêu yêu cầu đang chờ xác nhận; quá thì bỏ cái cũ nhất.
pub const MAX_PENDING: usize = 20;

pub const EXPIRED_MESSAGE: &str =
    "Yêu cầu này đã hết hạn hoặc đã chạy rồi. Hãy bấm lại nút để xem trước lần nữa.";

/// Nội dung hộp xác nhận.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FixPreview {
    /// Mã dùng một lần để xác nhận.
    pub token: u64,
    pub title: String,
    pub actions: Vec<String>,
    pub restore_point: bool,
    pub undoable: bool,
    /// Chế độ an toàn đang bật: giao diện báo trước, và FixExecutor sẽ khóa dù có bấm Đồng ý.
    pub safe_mode: bool,
}

/// Các yêu cầu đã xem trước, đang chờ người dùng bấm Đồng ý / Thôi.
pub struct PendingFixes {
    next: AtomicU64,
    map: Mutex<BTreeMap<u64, Box<dyn Fix>>>,
}

impl Default for PendingFixes {
    fn default() -> Self {
        Self::new()
    }
}

impl PendingFixes {
    pub fn new() -> Self {
        Self {
            next: AtomicU64::new(1),
            map: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn add(&self, fix: Box<dyn Fix>, safe_mode: bool) -> FixPreview {
        let token = self.next.fetch_add(1, Ordering::SeqCst);
        let preview = FixPreview {
            token,
            title: fix.title().to_string(),
            actions: fix.actions(),
            restore_point: fix.requires_restore_point(),
            undoable: fix.is_undoable(),
            safe_mode,
        };
        let mut map = lock(&self.map);
        map.insert(token, fix);
        while map.len() > MAX_PENDING {
            map.pop_first();
        }
        preview
    }

    /// Lấy ra (chỉ dùng được một lần).
    pub fn take(&self, token: u64) -> Option<Box<dyn Fix>> {
        lock(&self.map).remove(&token)
    }

    /// Bấm Thôi.
    pub fn discard(&self, token: u64) {
        lock(&self.map).remove(&token);
    }

    pub fn len(&self) -> usize {
        lock(&self.map).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Màn hình gọi hàm này sau khi đã dựng `Fix` từ dữ liệu đã kiểm tra.
pub fn preview(state: &AppState, fix: Box<dyn Fix>) -> FixPreview {
    state.pending.add(fix, state.settings.safe_mode())
}

/// Người dùng bấm Đồng ý. Trả về mã việc chạy nền.
pub fn confirm(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    token: u64,
    dry_run: bool,
) -> Result<u64, String> {
    // Kiểm tra bận TRƯỚC khi lấy ra, để yêu cầu không bị mất khi đang có việc khác chạy.
    if state.jobs.changes_pc_busy() {
        return Err(BUSY_MESSAGE.to_string());
    }
    let fix = state
        .pending
        .take(token)
        .ok_or_else(|| EXPIRED_MESSAGE.to_string())?;
    // Chế độ an toàn đọc lại ngay lúc chạy (không tin giá trị lúc xem trước).
    let options = state.settings.build_options(dry_run, true);
    let executor = Arc::clone(&state.executor);
    let pending = Arc::clone(&state.pending);
    let settings = Arc::clone(&state.settings);
    let task = fix.title().to_string();
    state
        .jobs
        .start_timed(sink, JobKind::ChangesPc, &task, move |progress, cancel| {
            let mut blocked = false;
            let result = executor.run_with_restore_notice(fix.as_ref(), options, progress, cancel, || blocked = true);
            let mut output = JobOutput::from(result);
            if blocked && !cancel.is_cancelled() && !settings.safe_mode() {
                if let Some(retry) = fix.retry_after_restore_failure() {
                    // Giữ nguyên danh sách đã kiểm tra, cấp mã xác nhận mới dùng một lần.
                    let preview = pending.add(retry, false);
                    output.result.message = "Chưa gỡ ứng dụng nào vì Windows không tạo được điểm khôi phục. Xem chi tiết trong nhật ký.".into();
                    output.data = Some(serde_json::json!({ "uninstallRetry": preview }));
                }
            }
            output
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::test_support::{FakeFix, FakeRestorePoints, RecordingSink, TempDir};
    use pctool_core::framework::SettingsService;
    use std::sync::atomic::Ordering;

    fn state(dir: &TempDir) -> (AppState, Arc<FakeRestorePoints>) {
        let rp = Arc::new(FakeRestorePoints::default());
        let settings = Arc::new(SettingsService::open(dir.0.join("settings.json")));
        (AppState::new(settings, rp.clone()), rp)
    }

    fn done(events: &[JobEvent]) -> (&'static str, String) {
        match events.last() {
            Some(JobEvent::Done {
                outcome, message, ..
            }) => (*outcome, message.clone()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn preview_shows_exactly_what_the_fix_will_do() {
        let dir = TempDir::new("preview");
        let (st, _) = state(&dir);
        let (fix, _) = FakeFix::new();
        let p = preview(&st, Box::new(fix));
        assert_eq!(p.title, "Dọn thử");
        assert_eq!(p.actions, vec!["Xóa file tạm A", "Xóa file tạm B"]);
        assert!(!p.undoable);
        assert!(!p.safe_mode);
        assert_eq!(st.pending.len(), 1);
        let json = serde_json::to_value(&p).unwrap();
        assert!(json.get("restorePoint").is_some(), "{json}");
    }

    #[test]
    fn dry_run_never_executes() {
        let dir = TempDir::new("dry-run");
        let (st, rp) = state(&dir);
        let (fix, executed) = FakeFix::new();
        let token = preview(
            &st,
            Box::new(FakeFix {
                restore_point: true,
                ..fix
            }),
        )
        .token;
        let sink = RecordingSink::new();
        let id = confirm(&st, sink.clone(), token, true).unwrap();
        let events = sink.wait_done(id);
        assert_eq!(done(&events).0, "simulated");
        assert_eq!(executed.load(Ordering::SeqCst), 0);
        assert_eq!(
            rp.calls.load(Ordering::SeqCst),
            0,
            "chạy thử không tạo điểm khôi phục"
        );
        assert!(
            events.iter().any(
                |e| matches!(e, JobEvent::Progress { text, .. } if text.contains("Xóa file tạm A"))
            ),
            "chạy thử liệt kê việc sẽ làm: {events:?}"
        );
    }

    #[test]
    fn real_run_goes_through_executor_with_restore_point() {
        let dir = TempDir::new("real-run");
        let (st, rp) = state(&dir);
        let (fix, executed) = FakeFix::new();
        let token = preview(
            &st,
            Box::new(FakeFix {
                restore_point: true,
                ..fix
            }),
        )
        .token;
        let sink = RecordingSink::new();
        let id = confirm(&st, sink.clone(), token, false).unwrap();
        let events = sink.wait_done(id);
        assert_eq!(done(&events).0, "succeeded");
        assert_eq!(executed.load(Ordering::SeqCst), 1);
        assert_eq!(rp.calls.load(Ordering::SeqCst), 1);
        assert!(events.iter().any(|e| matches!(
            e,
            JobEvent::Progress {
                percent: Some(50),
                ..
            }
        )));
    }

    #[test]
    fn safe_mode_blocks_even_after_preview() {
        let dir = TempDir::new("safe-mode");
        let (st, _) = state(&dir);
        let (fix, executed) = FakeFix::new();
        let token = preview(&st, Box::new(fix)).token;
        // Bật Chế độ an toàn SAU khi đã xem trước: vẫn phải bị khóa.
        st.settings.set_safe_mode(true);
        let sink = RecordingSink::new();
        let id = confirm(&st, sink.clone(), token, false).unwrap();
        assert_eq!(done(&sink.wait_done(id)).0, "blocked");
        assert_eq!(executed.load(Ordering::SeqCst), 0);

        let (fix2, _) = FakeFix::new();
        assert!(
            preview(&st, Box::new(fix2)).safe_mode,
            "xem trước báo đang bật"
        );
    }

    #[test]
    fn token_works_only_once_and_discard_removes_it() {
        let dir = TempDir::new("token-once");
        let (st, _) = state(&dir);
        let (fix, executed) = FakeFix::new();
        let token = preview(&st, Box::new(fix)).token;
        let sink = RecordingSink::new();
        let id = confirm(&st, sink.clone(), token, false).unwrap();
        sink.wait_done(id);
        assert_eq!(
            confirm(&st, sink.clone(), token, false),
            Err(EXPIRED_MESSAGE.to_string())
        );
        assert_eq!(executed.load(Ordering::SeqCst), 1);
        assert_eq!(
            confirm(&st, sink.clone(), 424242, false),
            Err(EXPIRED_MESSAGE.to_string()),
            "mã bịa ra bị từ chối"
        );

        let (fix2, _) = FakeFix::new();
        let t2 = preview(&st, Box::new(fix2)).token;
        st.pending.discard(t2);
        assert!(st.pending.is_empty());
        assert_eq!(
            confirm(&st, sink, t2, false),
            Err(EXPIRED_MESSAGE.to_string())
        );
    }

    #[test]
    fn busy_does_not_lose_the_pending_request() {
        let dir = TempDir::new("busy");
        let (st, _) = state(&dir);
        let sink = RecordingSink::new();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let blocker = st
            .jobs
            .start(sink.clone(), JobKind::ChangesPc, move |_, _| {
                let _ = release_rx.recv_timeout(std::time::Duration::from_secs(10));
                pctool_core::framework::FixResult::succeeded("x").into()
            })
            .unwrap();
        let (fix, _) = FakeFix::new();
        let token = preview(&st, Box::new(fix)).token;
        assert_eq!(
            confirm(&st, sink.clone(), token, true),
            Err(BUSY_MESSAGE.to_string())
        );
        assert_eq!(st.pending.len(), 1, "yêu cầu vẫn còn để bấm lại");
        release_tx.send(()).unwrap();
        sink.wait_done(blocker);
        let id = confirm(&st, sink.clone(), token, true).unwrap();
        sink.wait_done(id);
    }

    #[test]
    fn old_requests_are_dropped_past_the_limit() {
        let pending = PendingFixes::new();
        let first = pending.add(Box::new(FakeFix::new().0), false).token;
        for _ in 0..MAX_PENDING {
            pending.add(Box::new(FakeFix::new().0), false);
        }
        assert_eq!(pending.len(), MAX_PENDING);
        assert!(pending.take(first).is_none());
    }
}
