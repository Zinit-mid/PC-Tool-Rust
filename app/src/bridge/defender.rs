//! Màn hình Windows Defender: xem trạng thái (chỉ đọc), tắt tạm 15/30/60 phút có hẹn giờ bật lại,
//! bật lại ngay. Tắt / bật là `Fix` của lõi, chỉ chạy qua hộp xác nhận + FixExecutor.

use std::sync::Arc;

use pctool_core::defender::{
    DefenderControl, DisableDefenderFix, EnableDefenderFix, analyze, is_allowed_minutes,
};
use pctool_core::framework::{CancelToken, Error};
use serde::Serialize;

use super::AppState;
use super::findings::{FindingView, read_output, views};
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind};

pub const MINUTES_MESSAGE: &str = "Chỉ chọn được 15, 30 hoặc 60 phút.";

/// Trang cài đặt "Virus & threat protection" của Windows Security, nơi có công tắc Tamper Protection.
/// Windows KHÔNG cho app nào bật/tắt Tamper Protection; Tool PC chỉ mở trang này để người dùng tự gạt.
/// Giá trị cố định, không nhận từ giao diện.
pub const TAMPER_SETTINGS_URI: &str = "windowsdefender://threatsettings";

/// Nút "Mở cài đặt Tamper Protection": mở Windows Security bằng Explorer (danh sách tham số, không qua shell).
pub fn open_tamper_settings() -> Result<(), String> {
    if !cfg!(windows) {
        return Err("Chỉ mở được Windows Security trên Windows.".to_string());
    }
    let explorer = pctool_core::system::process::windows_path("explorer.exe");
    std::process::Command::new(explorer)
        .arg(TAMPER_SETTINGS_URI)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Không mở được Windows Security: {e}"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DefenderView {
    /// Bảo vệ thời gian thực. `None`: không đọc được.
    pub real_time: Option<bool>,
    pub tamper_protected: Option<bool>,
    /// `false`: Defender không hoạt động (thường do có phần mềm diệt virus khác).
    pub service_enabled: Option<bool>,
    /// Đang có hẹn giờ tự bật lại do PC Tool đặt.
    pub timer_active: bool,
    pub findings: Vec<FindingView>,
}

pub fn check(
    svc: &dyn DefenderControl,
    now: i64,
    utc_offset_secs: i64,
    cancel: &CancelToken,
) -> Result<DefenderView, Error> {
    let status = svc.status(cancel)?;
    let timer = svc.load_timer();
    Ok(DefenderView {
        real_time: status.real_time_enabled,
        tamper_protected: status.tamper_protected,
        service_enabled: status.service_enabled,
        timer_active: timer.as_ref().is_some_and(|t| now < t.re_enable_at),
        findings: views(&analyze(status, timer.as_ref(), now, utc_offset_secs, None)),
    })
}

/// Nút "Kiểm tra trạng thái" (và tự kiểm tra khi mở trang).
pub fn start_check(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn DefenderControl>,
    now: fn() -> i64,
    utc_offset_secs: fn() -> i64,
) -> Result<u64, String> {
    state
        .jobs
        .start(sink, JobKind::ReadOnly, move |progress, cancel| {
            progress("Đang đọc trạng thái Windows Defender...");
            read_output(
                check(svc.as_ref(), now(), utc_offset_secs(), cancel),
                "Đã đọc trạng thái Defender.",
            )
        })
}

/// Nút "Tắt tạm Defender": dựng cách sửa (đã kiểm tra số phút) để hiện hộp xác nhận.
pub fn preview_disable(
    state: &AppState,
    svc: Arc<dyn DefenderControl>,
    minutes: i32,
) -> Result<FixPreview, String> {
    if !is_allowed_minutes(minutes) {
        return Err(MINUTES_MESSAGE.to_string());
    }
    let fix = DisableDefenderFix::new(svc, minutes).map_err(|e| e.to_string())?;
    Ok(fixes::preview(state, Box::new(fix)))
}

/// Nút "Bật lại ngay".
pub fn preview_enable(state: &AppState, svc: Arc<dyn DefenderControl>) -> FixPreview {
    fixes::preview(state, Box::new(EnableDefenderFix::new(svc)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn tamper_settings_page_is_fixed_and_safe() {
        assert!(TAMPER_SETTINGS_URI.starts_with("windowsdefender://"));
        assert!(!TAMPER_SETTINGS_URI.contains(char::is_whitespace));
        #[cfg(not(windows))]
        assert!(open_tamper_settings().is_err());
    }

    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::test_support::{FakeRestorePoints, RecordingSink, TempDir};
    use pctool_core::defender::{DefenderOpResult, DefenderStatus, DefenderTimerState};
    use pctool_core::framework::SettingsService;
    use std::sync::Mutex;

    const NOW: i64 = 1_700_000_000;

    #[derive(Default)]
    struct FakeDefender {
        status: Mutex<DefenderStatus>,
        timer: Mutex<Option<DefenderTimerState>>,
        disabled: Mutex<Vec<i32>>,
        enabled: Mutex<usize>,
    }

    impl DefenderControl for FakeDefender {
        fn status(&self, cancel: &CancelToken) -> Result<DefenderStatus, Error> {
            cancel.check()?;
            Ok(*self.status.lock().unwrap())
        }
        fn load_timer(&self) -> Option<DefenderTimerState> {
            self.timer.lock().unwrap().clone()
        }
        fn disable_with_timer(
            &self,
            minutes: i32,
            now: i64,
            _c: &CancelToken,
        ) -> Result<DefenderOpResult, Error> {
            self.disabled.lock().unwrap().push(minutes);
            *self.timer.lock().unwrap() =
                Some(DefenderTimerState::new(now, now + i64::from(minutes) * 60));
            *self.status.lock().unwrap() =
                DefenderStatus::new(Some(false), Some(false), Some(true));
            Ok(DefenderOpResult::ok("Đã tắt tạm"))
        }
        fn enable(&self, _c: &CancelToken) -> Result<DefenderOpResult, Error> {
            *self.enabled.lock().unwrap() += 1;
            *self.status.lock().unwrap() = DefenderStatus::new(Some(true), Some(false), Some(true));
            Ok(DefenderOpResult::ok("Đã bật lại"))
        }
    }

    fn setup(name: &str) -> (TempDir, AppState, Arc<FakeDefender>) {
        let dir = TempDir::new(name);
        let st = AppState::new(
            Arc::new(SettingsService::open(dir.0.join("s.json"))),
            Arc::new(FakeRestorePoints::default()),
        );
        let fake = Arc::new(FakeDefender::default());
        *fake.status.lock().unwrap() = DefenderStatus::new(Some(true), Some(false), Some(true));
        (dir, st, fake)
    }

    fn outcome(sink: &RecordingSink, id: u64) -> &'static str {
        match sink.wait_done(id).last() {
            Some(JobEvent::Done { outcome, .. }) => outcome,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn only_15_30_60_minutes() {
        let (_d, st, fake) = setup("def-minutes");
        for bad in [0, 1, 14, 45, 61, 120, -15] {
            assert_eq!(
                preview_disable(&st, fake.clone(), bad),
                Err(MINUTES_MESSAGE.to_string()),
                "{bad}"
            );
        }
        assert!(st.pending.is_empty(), "số phút sai thì không dựng cách sửa");
        for ok in [15, 30, 60] {
            assert!(preview_disable(&st, fake.clone(), ok).is_ok());
        }
    }

    #[test]
    fn preview_lists_timer_before_turning_off() {
        let (_d, st, fake) = setup("def-preview");
        let p = preview_disable(&st, fake, 30).unwrap();
        assert!(p.actions[0].contains("Hẹn giờ"), "{:?}", p.actions);
        assert!(p.actions[0].contains("30 phút"));
        assert!(p.actions[1].contains("Tắt"));
        assert!(p.actions.iter().any(|a| a.contains("KHÔNG được bảo vệ")));
        assert!(p.undoable);
    }

    #[test]
    fn dry_run_and_safe_mode_never_touch_defender() {
        let (_d, st, fake) = setup("def-dry");
        let sink = RecordingSink::new();
        let t = preview_disable(&st, fake.clone(), 15).unwrap().token;
        let id = fixes::confirm(&st, sink.clone(), t, true).unwrap();
        assert_eq!(outcome(&sink, id), "simulated");

        st.settings.set_safe_mode(true);
        let t = preview_disable(&st, fake.clone(), 15).unwrap().token;
        let id = fixes::confirm(&st, sink.clone(), t, false).unwrap();
        assert_eq!(outcome(&sink, id), "blocked");
        let t = preview_enable(&st, fake.clone()).token;
        let id = fixes::confirm(&st, sink.clone(), t, false).unwrap();
        assert_eq!(outcome(&sink, id), "blocked");

        assert!(fake.disabled.lock().unwrap().is_empty());
        assert_eq!(*fake.enabled.lock().unwrap(), 0);
    }

    #[test]
    fn real_disable_then_enable_and_status_follows() {
        let (_d, st, fake) = setup("def-real");
        let sink = RecordingSink::new();
        let t = preview_disable(&st, fake.clone(), 60).unwrap().token;
        let id = fixes::confirm(&st, sink.clone(), t, false).unwrap();
        assert_eq!(outcome(&sink, id), "succeeded");
        assert_eq!(*fake.disabled.lock().unwrap(), vec![60]);

        let v = check(fake.as_ref(), NOW, 0, &CancelToken::new()).unwrap();
        assert_eq!(v.real_time, Some(false));
        assert!(v.timer_active || fake.timer.lock().unwrap().is_some());

        let t = preview_enable(&st, fake.clone()).token;
        let id = fixes::confirm(&st, sink.clone(), t, false).unwrap();
        assert_eq!(outcome(&sink, id), "succeeded");
        assert_eq!(*fake.enabled.lock().unwrap(), 1);
    }

    #[test]
    fn check_reports_temporary_off_with_timer() {
        let (_d, _st, fake) = setup("def-check");
        *fake.status.lock().unwrap() = DefenderStatus::new(Some(false), Some(false), Some(true));
        *fake.timer.lock().unwrap() = Some(DefenderTimerState::new(NOW - 60, NOW + 600));
        let v = check(fake.as_ref(), NOW, 0, &CancelToken::new()).unwrap();
        assert!(v.timer_active);
        assert_eq!(v.findings.len(), 1);
        assert_eq!(v.findings[0].id, "defender.off-temp");
        assert!(v.findings[0].cause.contains("Sẽ tự bật lại lúc"));

        // Quá giờ hẹn mà vẫn tắt: cảnh báo.
        let v = check(fake.as_ref(), NOW + 3600, 0, &CancelToken::new()).unwrap();
        assert!(!v.timer_active);
        assert_eq!(v.findings[0].id, "defender.off-overdue");
        assert_eq!(v.findings[0].severity, "warning");
    }

    #[test]
    fn tamper_protection_is_explained() {
        let (_d, _st, fake) = setup("def-tamper");
        *fake.status.lock().unwrap() = DefenderStatus::new(Some(true), Some(true), Some(true));
        let v = check(fake.as_ref(), NOW, 0, &CancelToken::new()).unwrap();
        assert_eq!(v.tamper_protected, Some(true));
        assert_eq!(v.findings[0].id, "defender.tamper");
        let json = serde_json::to_value(&v).unwrap();
        assert!(
            json.get("realTime").is_some() && json.get("timerActive").is_some(),
            "{json}"
        );
    }

    #[test]
    fn background_check_returns_view_as_data() {
        let (_d, st, fake) = setup("def-bg");
        let sink = RecordingSink::new();
        let id = start_check(&st, sink.clone(), fake, || NOW, || 0).unwrap();
        match sink.wait_done(id).last() {
            Some(JobEvent::Done { data: Some(d), .. }) => assert_eq!(d["realTime"], true),
            other => panic!("{other:?}"),
        }
    }
}
