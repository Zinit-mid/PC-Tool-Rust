//! Màn hình Tốc độ mạng: CHỈ ĐỌC (không thay đổi máy, dùng được cả khi bật Chế độ an toàn).
//! Mỗi lúc chỉ một lần đo. Đo xong lưu vào lịch sử 10 lần gần nhất và ghi một dòng nhật ký.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use pctool_core::framework::{Error, logger};
use pctool_core::netspeed::{
    HistoryEntry, HistoryStore, SpeedConfig, SpeedProbe, SpeedResult, UploadFiles, log_line,
    run_test,
};
use serde::Serialize;

use super::AppState;
use super::findings::read_output;
use super::jobs::{EventSink, JobKind};

/// Câu báo khi bấm đo lúc đang đo.
pub const BUSY: &str = "Đang đo tốc độ mạng. Hãy đợi lần đo này xong (hoặc bấm Dừng).";

pub struct NetSpeedDeps {
    pub probe: Arc<dyn SpeedProbe>,
    /// Thư mục chứa file tạm để tải lên (xóa ngay sau khi đo).
    pub upload_dir: PathBuf,
    pub history: Arc<HistoryStore>,
    pub config: SpeedConfig,
    /// Tạo file tải lên: bản thật dùng [`UploadFiles::create`], test dùng cỡ nhỏ.
    pub make_uploads: fn(&std::path::Path) -> std::io::Result<UploadFiles>,
    busy: AtomicBool,
}

impl NetSpeedDeps {
    pub fn new(probe: Arc<dyn SpeedProbe>, upload_dir: PathBuf, history: HistoryStore) -> Self {
        Self {
            probe,
            upload_dir,
            history: Arc::new(history),
            config: SpeedConfig::default(),
            make_uploads: UploadFiles::create,
            busy: AtomicBool::new(false),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetSpeedView {
    pub result: SpeedResult,
    pub history: Vec<HistoryEntry>,
    /// Không lưu được lịch sử (kết quả đo vẫn đúng).
    pub history_error: Option<String>,
}

/// Bỏ cờ "đang đo" khi xong, kể cả khi lỗi / panic.
struct BusyGuard(Arc<NetSpeedDeps>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::SeqCst);
    }
}

/// Ngày giờ hiện tại dạng "30/11/2026 21:40".
pub fn now_text() -> String {
    let t = pctool_core::framework::local_time::now();
    format!(
        "{:02}/{:02}/{:04} {:02}:{:02}",
        t.day, t.month, t.year, t.hour, t.minute
    )
}

fn measure(
    deps: &NetSpeedDeps,
    when: String,
    progress: &mut dyn FnMut(&str),
    cancel: &pctool_core::framework::CancelToken,
) -> Result<NetSpeedView, Error> {
    progress("Đang chuẩn bị...");
    let uploads = (deps.make_uploads)(&deps.upload_dir)
        .map_err(|e| Error::other(format!("Không tạo được file tạm để đo tải lên: {e}")))?;
    let result = run_test(
        deps.probe.as_ref(),
        &deps.config,
        &uploads.files,
        progress,
        cancel,
    );
    // Xóa file tạm ngay (cả khi lỗi / bấm Dừng).
    drop(uploads);
    let result = result?;
    logger::info(&log_line(&result));
    let (history, history_error) = match deps.history.add(HistoryEntry::from_result(when, &result))
    {
        Ok(list) => (list, None),
        Err(e) => (
            deps.history.load(),
            Some(format!("Không lưu được lịch sử đo: {e}")),
        ),
    };
    Ok(NetSpeedView {
        result,
        history,
        history_error,
    })
}

/// Nút "Bắt đầu đo": chạy nền, kết quả nằm trong `data` của sự kiện "xong".
pub fn start_test(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    deps: Arc<NetSpeedDeps>,
    now: fn() -> String,
) -> Result<u64, String> {
    if deps
        .busy
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err(BUSY.to_string());
    }
    let guard = BusyGuard(Arc::clone(&deps));
    state
        .jobs
        .start(sink, JobKind::ReadOnly, move |progress, cancel| {
            let _guard = guard;
            read_output(measure(&deps, now(), progress, cancel), "Đo xong.")
        })
    // Không tạo được luồng: closure (và guard) bị bỏ nên cờ tự được trả lại.
}

/// Lịch sử 10 lần đo gần nhất (mới nhất trước).
pub fn history(deps: &NetSpeedDeps) -> Vec<HistoryEntry> {
    deps.history.load()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::test_support::{FakeRestorePoints, RecordingSink, TempDir};
    use pctool_core::framework::{CancelToken, SettingsService};
    use pctool_core::netspeed::{PingSample, Transfer};
    use std::path::Path;
    use std::sync::Mutex;

    /// Mạng giả: mỗi luồng mỗi lần gọi 1 MB trong 0,1 giây (80 Mbps); 4 luồng song song = 320 Mbps. Có thể bắt chờ để thử "đang đo".
    struct FakeNet {
        fail: bool,
        gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    }

    impl FakeNet {
        fn new(fail: bool) -> Self {
            Self {
                fail,
                gate: Mutex::new(None),
            }
        }
    }

    impl SpeedProbe for FakeNet {
        fn ping(&self, cancel: &CancelToken) -> Result<PingSample, Error> {
            if let Some(rx) = self.gate.lock().unwrap().take() {
                let _ = rx.recv();
            }
            cancel.check()?;
            if self.fail {
                return Err(Error::other("Không tìm thấy máy chủ đo."));
            }
            Ok(PingSample {
                rtt_ms: 20.0,
                colo: Some("SGN".into()),
            })
        }
        fn download(&self, _: u64, _: u64, cancel: &CancelToken) -> Result<Transfer, Error> {
            cancel.check()?;
            Ok(Transfer {
                bytes: 1_000_000,
                secs: 0.1,
                completed: true,
            })
        }
        fn upload(&self, file: &Path, _: u64, cancel: &CancelToken) -> Result<Transfer, Error> {
            cancel.check()?;
            assert!(file.exists(), "file tạm phải còn khi đang tải lên");
            Ok(Transfer {
                bytes: 1_000_000,
                secs: 0.2,
                completed: true,
            })
        }
    }

    fn small_uploads(dir: &Path) -> std::io::Result<UploadFiles> {
        UploadFiles::create_sizes(dir, &[1000, 2000])
    }

    fn setup(name: &str, net: FakeNet) -> (TempDir, AppState, Arc<NetSpeedDeps>) {
        let dir = TempDir::new(name);
        let st = AppState::new(
            Arc::new(SettingsService::open(dir.0.join("s.json"))),
            Arc::new(FakeRestorePoints::default()),
        );
        let mut deps = NetSpeedDeps::new(
            Arc::new(net),
            dir.0.join("tmp"),
            HistoryStore::new(dir.0.join("netspeed-history.json")),
        );
        deps.make_uploads = small_uploads;
        deps.config.phase_secs = 1.0;
        (dir, st, Arc::new(deps))
    }

    fn when() -> String {
        "30/11/2026 21:40".into()
    }

    #[test]
    fn test_runs_saves_history_and_removes_temp_files() {
        let (dir, st, deps) = setup("ns-ok", FakeNet::new(false));
        // Chế độ an toàn không chặn việc chỉ đọc.
        st.settings.set_safe_mode(true);
        let sink = RecordingSink::new();
        let id = start_test(&st, sink.clone(), Arc::clone(&deps), when).unwrap();
        let events = sink.wait_done(id);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, JobEvent::Progress { text, .. } if text.contains("ping")))
        );
        match events.last() {
            Some(JobEvent::Done {
                outcome,
                data: Some(d),
                ..
            }) => {
                assert_eq!(*outcome, "succeeded");
                assert_eq!(d["result"]["pingMs"], 20.0);
                assert!((d["result"]["downloadMbps"].as_f64().unwrap() - 320.0).abs() < 1.0);
                assert!((d["result"]["uploadMbps"].as_f64().unwrap() - 160.0).abs() < 1.0);
                assert_eq!(d["result"]["server"], "Cloudflare, TP. Hồ Chí Minh (SGN)");
                assert_eq!(d["history"][0]["when"], "30/11/2026 21:40");
                assert!(d["historyError"].is_null());
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(history(&deps).len(), 1);
        let left: Vec<_> = std::fs::read_dir(dir.0.join("tmp")).unwrap().collect();
        assert!(left.is_empty(), "file tạm đã xóa: {left:?}");

        // Đo lần nữa được ngay (cờ đang đo đã trả).
        let id = start_test(&st, sink.clone(), Arc::clone(&deps), when).unwrap();
        sink.wait_done(id);
        assert_eq!(history(&deps).len(), 2);
    }

    #[test]
    fn no_internet_fails_without_history() {
        let (dir, st, deps) = setup("ns-fail", FakeNet::new(true));
        let sink = RecordingSink::new();
        let id = start_test(&st, sink.clone(), Arc::clone(&deps), when).unwrap();
        match sink.wait_done(id).last() {
            Some(JobEvent::Done {
                outcome,
                message,
                data,
                ..
            }) => {
                assert_eq!(*outcome, "failed");
                assert!(
                    message.contains("Không kết nối được máy chủ đo"),
                    "{message}"
                );
                assert!(data.is_none());
            }
            other => panic!("{other:?}"),
        }
        assert!(history(&deps).is_empty());
        let left: Vec<_> = std::fs::read_dir(dir.0.join("tmp")).unwrap().collect();
        assert!(left.is_empty(), "lỗi vẫn xóa file tạm");
    }

    #[test]
    fn only_one_test_at_a_time_and_cancel_works() {
        let net = FakeNet::new(false);
        let (tx, rx) = std::sync::mpsc::channel();
        *net.gate.lock().unwrap() = Some(rx);
        let (_dir, st, deps) = setup("ns-busy", net);
        let sink = RecordingSink::new();
        let id = start_test(&st, sink.clone(), Arc::clone(&deps), when).unwrap();
        assert_eq!(
            start_test(&st, sink.clone(), Arc::clone(&deps), when),
            Err(BUSY.to_string())
        );
        assert!(st.jobs.cancel(id));
        tx.send(()).unwrap();
        match sink.wait_done(id).last() {
            Some(JobEvent::Done { outcome, .. }) => assert_eq!(*outcome, "cancelled"),
            other => panic!("{other:?}"),
        }
        assert!(history(&deps).is_empty(), "bấm Dừng thì không lưu số");
        // Xong rồi thì đo lại được.
        let id = start_test(&st, sink.clone(), Arc::clone(&deps), when).unwrap();
        sink.wait_done(id);
    }

    #[test]
    fn now_text_shape() {
        let t = now_text();
        assert_eq!(t.len(), 16, "{t}");
        assert_eq!(&t[2..3], "/");
        assert_eq!(&t[10..11], " ");
    }
}
