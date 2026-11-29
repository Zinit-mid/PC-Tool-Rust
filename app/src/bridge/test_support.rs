//! Đồ dùng chung cho test của cầu nối.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use pctool_core::framework::restore_point::RestorePoints;
use pctool_core::framework::{
    CancelToken, Error, Fix, FixResult, RestorePointResult, RestorePointStatus,
};

use super::jobs::{EventSink, JobEvent};
use super::lock;

/// Ghi lại mọi sự kiện, cho phép chờ tới khi một việc xong.
pub struct RecordingSink {
    events: Mutex<Vec<JobEvent>>,
    changed: Condvar,
}

impl RecordingSink {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            events: Mutex::new(Vec::new()),
            changed: Condvar::new(),
        })
    }

    /// Chờ (tối đa 10 giây) sự kiện "xong" của việc `id`, trả mọi sự kiện của việc đó theo thứ tự.
    pub fn wait_done(&self, id: u64) -> Vec<JobEvent> {
        let is_done = |e: &JobEvent| matches!(e, JobEvent::Done { job_id, .. } if *job_id == id);
        let guard = lock(&self.events);
        let (guard, timeout) = self
            .changed
            .wait_timeout_while(guard, Duration::from_secs(10), |ev| !ev.iter().any(is_done))
            .unwrap_or_else(|e| e.into_inner());
        assert!(!timeout.timed_out(), "việc {id} không xong sau 10 giây");
        guard
            .iter()
            .filter(|e| match e {
                JobEvent::Progress { job_id, .. } | JobEvent::Done { job_id, .. } => *job_id == id,
            })
            .cloned()
            .collect()
    }
}

impl EventSink for RecordingSink {
    fn send(&self, event: JobEvent) {
        lock(&self.events).push(event);
        self.changed.notify_all();
    }
}

/// Cách sửa giả: đếm số lần chạy thật.
pub struct FakeFix {
    pub executed: Arc<AtomicUsize>,
    pub restore_point: bool,
}

impl FakeFix {
    pub fn new() -> (Self, Arc<AtomicUsize>) {
        let executed = Arc::new(AtomicUsize::new(0));
        (
            Self {
                executed: Arc::clone(&executed),
                restore_point: false,
            },
            executed,
        )
    }
}

impl Fix for FakeFix {
    fn title(&self) -> &str {
        "Dọn thử"
    }
    fn actions(&self) -> Vec<String> {
        vec!["Xóa file tạm A".into(), "Xóa file tạm B".into()]
    }
    fn requires_restore_point(&self) -> bool {
        self.restore_point
    }
    fn is_undoable(&self) -> bool {
        false
    }
    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        _cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        self.executed.fetch_add(1, Ordering::SeqCst);
        progress("Đang dọn: 50%");
        Ok(FixResult::succeeded("Đã dọn"))
    }
    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(true)
    }
}

/// Điểm khôi phục giả: luôn "đã tạo", đếm số lần gọi.
#[derive(Default)]
pub struct FakeRestorePoints {
    pub calls: AtomicUsize,
}

impl RestorePoints for FakeRestorePoints {
    fn create(&self, _d: &str, _c: &CancelToken) -> Result<RestorePointResult, Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(RestorePointResult::new(RestorePointStatus::Created, "ok"))
    }
}

/// Thư mục tạm riêng cho mỗi test (trong thư mục tạm hệ thống), tự xóa khi xong.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        // Trong target/test-tmp của repo: thư mục tạm của Windows nằm trong AppData, mà lõi
        // không cho dọn / chuyển file trong AppData.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("thư mục repo")
            .join("target")
            .join("test-tmp")
            .join(format!("app-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
