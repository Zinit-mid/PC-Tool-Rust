//! Trang "Quét bảo mật & Chạy ngầm": quét virus bằng Defender, xem / dừng tiến trình đáng ngờ,
//! tắt / bật lại theo dõi - quảng cáo. Mọi thay đổi đi qua FixExecutor (xem trước → xác nhận).

use std::sync::Arc;
use std::time::Duration;

use pctool_core::framework::Fix;
use pctool_core::security::defender_scan::{self, ScanKind};
use pctool_core::security::processes::{self, ProcRef, StopProcessesFix};
use pctool_core::security::telemetry::{self, TelemetryFix};
use pctool_core::system::{PowerShellRunner, ScriptRunner};

use super::AppState;
use super::findings::read_output;
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind};

/// Quét đầy đủ có thể mất hàng giờ.
const SCAN_TIMEOUT: Duration = Duration::from_secs(6 * 3600);

fn runner() -> Arc<dyn ScriptRunner> {
    Arc::new(PowerShellRunner::default())
}

/// Quét virus bằng Defender ("quick" / "full"), xong trả danh sách mối đe dọa.
pub fn start_virus_scan(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    kind: &str,
) -> Result<u64, String> {
    let kind = ScanKind::parse(kind).ok_or_else(|| "Kiểu quét không hợp lệ.".to_string())?;
    let label = match kind {
        ScanKind::Quick => "Quét nhanh bằng Windows Defender",
        ScanKind::Full => "Quét toàn bộ bằng Windows Defender",
    };
    state
        .jobs
        .start_timed(sink, JobKind::ReadOnly, label, move |progress, cancel| {
            progress("Windows Defender đang quét, vui lòng chờ (quét nhanh khoảng 1-3 phút)...");
            let scan_run = PowerShellRunner::new(SCAN_TIMEOUT);
            let read_run = PowerShellRunner::default();
            read_output(
                defender_scan::scan(kind, &scan_run, &read_run, cancel),
                "Quét xong.",
            )
        })
}

/// Chỉ đọc trạng thái Defender + các mối đe dọa gần đây.
pub fn start_defender_status(state: &AppState, sink: Arc<dyn EventSink>) -> Result<u64, String> {
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Đọc trạng thái Windows Defender",
        move |progress, cancel| {
            progress("Đang đọc trạng thái Windows Defender...");
            read_output(
                defender_scan::read_report(runner().as_ref(), cancel),
                "Đã đọc xong.",
            )
        },
    )
}

pub fn start_process_scan(state: &AppState, sink: Arc<dyn EventSink>) -> Result<u64, String> {
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Đọc danh sách tiến trình đang chạy",
        move |progress, cancel| {
            progress("Đang đọc các chương trình đang chạy...");
            read_output(processes::scan(runner().as_ref(), cancel), "Đã đọc xong.")
        },
    )
}

pub fn preview_stop(state: &AppState, items: Vec<ProcRef>) -> Result<FixPreview, String> {
    let fix: Box<dyn Fix> = Box::new(StopProcessesFix::new(items, runner())?);
    Ok(fixes::preview(state, fix))
}

pub fn start_telemetry_scan(state: &AppState, sink: Arc<dyn EventSink>) -> Result<u64, String> {
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Đọc trạng thái theo dõi / quảng cáo",
        move |progress, cancel| {
            progress("Đang đọc trạng thái các mục theo dõi / quảng cáo...");
            read_output(telemetry::scan(runner().as_ref(), cancel), "Đã đọc xong.")
        },
    )
}

pub fn preview_telemetry(
    state: &AppState,
    ids: Vec<String>,
    enable: bool,
) -> Result<FixPreview, String> {
    let fix: Box<dyn Fix> = Box::new(TelemetryFix::new(&ids, enable, runner())?);
    Ok(fixes::preview(state, fix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::test_support::{FakeRestorePoints, TempDir};
    use pctool_core::framework::SettingsService;

    fn state(dir: &TempDir) -> AppState {
        AppState::new(
            Arc::new(SettingsService::open(dir.0.join("settings.json"))),
            Arc::new(FakeRestorePoints::default()),
        )
    }

    #[test]
    fn previews_reject_protected_and_unknown() {
        let dir = TempDir::new("security-bridge");
        let st = state(&dir);
        assert!(
            preview_stop(
                &st,
                vec![ProcRef {
                    pid: 800,
                    name: "lsass".into()
                }]
            )
            .is_err()
        );
        assert!(preview_telemetry(&st, vec!["WinDefend".into()], false).is_err());
        let p = preview_telemetry(&st, vec!["svc-diagtrack".into()], false).unwrap();
        assert!(p.title.contains("Tắt"));
        let p = preview_stop(
            &st,
            vec![ProcRef {
                pid: 800,
                name: "foo".into(),
            }],
        )
        .unwrap();
        assert!(p.title.contains("Dừng"));
    }
}
