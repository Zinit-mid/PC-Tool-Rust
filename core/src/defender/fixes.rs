//! Cách sửa (tắt tạm / bật lại) và phần phân tích CHỈ ĐỌC trạng thái Defender.

use std::sync::Arc;

use super::service::DefenderControl;
use super::status::{DefenderStatus, DefenderTimerState, is_allowed_minutes};
use crate::framework::local_time::{self, from_unix_utc};
use crate::framework::{CancelToken, Check, Error, Finding, Fix, FixResult, Severity};
use crate::hardware::{parse_iso8601, unix_now};

type Clock = Box<dyn Fn() -> i64 + Send + Sync>;

/// Tắt Defender tạm thời, có hẹn giờ tự bật lại. Chỉ cho 15/30/60 phút.
pub struct DisableDefenderFix {
    service: Arc<dyn DefenderControl>,
    minutes: i32,
    title: String,
    now: Clock,
}

impl DisableDefenderFix {
    /// `Err` khi số phút không phải 15, 30 hoặc 60.
    pub fn new(service: Arc<dyn DefenderControl>, minutes: i32) -> Result<Self, Error> {
        Self::with_clock(service, minutes, unix_now)
    }

    /// Dùng cho kiểm thử: đồng hồ giả (giây Unix).
    pub fn with_clock(
        service: Arc<dyn DefenderControl>,
        minutes: i32,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        if !is_allowed_minutes(minutes) {
            return Err(Error::other("Chỉ cho phép 15, 30 hoặc 60 phút."));
        }
        Ok(Self {
            service,
            minutes,
            title: format!("Tắt Windows Defender {minutes} phút"),
            now: Box::new(now),
        })
    }

    pub fn minutes(&self) -> i32 {
        self.minutes
    }
}

impl Fix for DisableDefenderFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        vec![
            format!(
                "Hẹn giờ để Windows tự bật lại Defender sau {} phút (kể cả khi tắt app hoặc khởi động lại máy)",
                self.minutes
            ),
            "Tắt bảo vệ thời gian thực của Windows Defender".into(),
            "Máy sẽ KHÔNG được bảo vệ khỏi virus trong thời gian này. Chỉ tắt khi bạn tin tưởng file định cài."
                .into(),
        ]
    }

    /// Tắt Defender không đổi file nên không cần điểm khôi phục.
    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        true
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress("Đang hẹn giờ bật lại và tắt Defender...");
        let r = self
            .service
            .disable_with_timer(self.minutes, (self.now)(), cancel)?;
        Ok(if r.ok {
            FixResult::succeeded(r.message)
        } else {
            FixResult::failed(r.message)
        })
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        match self.service.status(cancel)?.real_time_enabled {
            Some(on) => Ok(!on),
            None => Err(Error::other("không đọc được trạng thái Defender")),
        }
    }
}

/// Bật lại Defender ngay và hủy hẹn giờ.
pub struct EnableDefenderFix {
    service: Arc<dyn DefenderControl>,
}

impl EnableDefenderFix {
    pub fn new(service: Arc<dyn DefenderControl>) -> Self {
        Self { service }
    }
}

impl Fix for EnableDefenderFix {
    fn title(&self) -> &str {
        "Bật lại Windows Defender"
    }

    fn actions(&self) -> Vec<String> {
        vec![
            "Bật bảo vệ thời gian thực của Windows Defender".into(),
            "Hủy hẹn giờ tự bật lại (không còn cần nữa)".into(),
        ]
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        true
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress("Đang bật lại Defender...");
        let r = self.service.enable(cancel)?;
        Ok(if r.ok {
            FixResult::succeeded(r.message)
        } else {
            FixResult::failed(r.message)
        })
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        match self.service.status(cancel)?.real_time_enabled {
            Some(on) => Ok(on),
            None => Err(Error::other("không đọc được trạng thái Defender")),
        }
    }
}

/// Độ lệch giờ địa phương so với UTC (giây), làm tròn 15 phút. Ngoài Windows là 0.
pub fn local_utc_offset_secs() -> i64 {
    let t = local_time::now();
    let local = format!("{:04}-{:02}-{:02}T{}Z", t.year, t.month, t.day, t.clock());
    let Some(local) = parse_iso8601(&local) else {
        return 0;
    };
    let diff = local - unix_now();
    (diff + diff.signum() * 450) / 900 * 900
}

/// `HH:mm` theo giờ địa phương.
fn clock_hm(unix: i64, utc_offset_secs: i64) -> String {
    let t = from_unix_utc((unix + utc_offset_secs).max(0) as u64);
    format!("{:02}:{:02}", t.hour, t.minute)
}

/// Chỉ ĐỌC: nhìn trạng thái Defender và hẹn giờ rồi đưa ra vấn đề.
/// `now` là giây Unix; `service` có thì vấn đề "Defender đang tắt" kèm cách sửa bật lại.
pub fn analyze(
    status: DefenderStatus,
    timer: Option<&DefenderTimerState>,
    now: i64,
    utc_offset_secs: i64,
    service: Option<Arc<dyn DefenderControl>>,
) -> Vec<Finding> {
    let mut list = Vec::new();

    if status.service_enabled == Some(false) {
        list.push(Finding::new(
            "defender.inactive",
            "Windows Defender không hoạt động",
            "Có thể máy đang dùng phần mềm diệt virus khác. Tool PC không can thiệp vào phần mềm đó.",
            Severity::Info,
        ));
        return list;
    }

    match status.real_time_enabled {
        Some(false) => {
            let overdue = timer.is_some_and(|t| now >= t.re_enable_at);
            let waiting = timer.filter(|_| !overdue);
            let (id, title, severity) = match (waiting, overdue) {
                (Some(_), _) => ("defender.off-temp", "Defender đang tắt tạm", Severity::Info),
                (None, true) => (
                    "defender.off-overdue",
                    "Defender vẫn tắt dù đã quá giờ hẹn",
                    Severity::Warning,
                ),
                (None, false) => ("defender.off", "Defender đang tắt", Severity::Warning),
            };
            let cause = match waiting {
                Some(t) => format!(
                    "Sẽ tự bật lại lúc {}. Bạn có thể bật lại ngay.",
                    clock_hm(t.re_enable_at, utc_offset_secs)
                ),
                None => "Máy đang không được bảo vệ khỏi virus. Nên bật lại.".to_string(),
            };
            let mut f = Finding::new(id, title, cause, severity);
            if let Some(svc) = service {
                f.fixes.push(Box::new(EnableDefenderFix::new(svc)));
            }
            list.push(f);
        }
        Some(true) if status.tamper_protected == Some(true) => {
            list.push(Finding::new(
                "defender.tamper",
                "Tamper Protection đang bật",
                "Windows chặn mọi app tắt Defender. Nếu thật sự cần tắt, hãy tự vào Windows Security > \
                 Virus & threat protection > Manage settings > Tamper Protection và tắt một lần. \
                 Tool PC không tìm cách vượt qua.",
                Severity::Info,
            ));
        }
        _ => {}
    }

    list
}

/// Phép kiểm tra cho màn hình quét: đọc trạng thái + hẹn giờ rồi gọi [`analyze`].
pub struct DefenderCheck {
    service: Arc<dyn DefenderControl>,
}

impl DefenderCheck {
    pub fn new(service: Arc<dyn DefenderControl>) -> Self {
        Self { service }
    }
}

impl Check for DefenderCheck {
    fn id(&self) -> &str {
        "defender"
    }

    fn name(&self) -> &str {
        "Kiểm tra Windows Defender"
    }

    fn run(&self, cancel: &CancelToken) -> Result<Vec<Finding>, Error> {
        let status = self.service.status(cancel)?;
        let timer = self.service.load_timer();
        Ok(analyze(
            status,
            timer.as_ref(),
            unix_now(),
            local_utc_offset_secs(),
            Some(self.service.clone()),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::defender::DefenderOpResult;
    use crate::framework::test_doubles::FakeRestorePoints;
    use crate::framework::{FixExecutor, FixOptions, FixOutcome};

    /// Defender giả (giống FakeDefender bên C#).
    struct FakeDefender {
        status: Mutex<DefenderStatus>,
        disable_result: DefenderOpResult,
        timer: Option<DefenderTimerState>,
        disable_calls: AtomicUsize,
        enable_calls: AtomicUsize,
        last_minutes: Mutex<Option<i32>>,
        last_now: Mutex<Option<i64>>,
    }

    impl Default for FakeDefender {
        fn default() -> Self {
            Self {
                status: Mutex::new(ON),
                disable_result: DefenderOpResult::ok("ok"),
                timer: None,
                disable_calls: AtomicUsize::new(0),
                enable_calls: AtomicUsize::new(0),
                last_minutes: Mutex::new(None),
                last_now: Mutex::new(None),
            }
        }
    }

    impl FakeDefender {
        fn with_status(status: DefenderStatus) -> Self {
            Self {
                status: Mutex::new(status),
                ..Self::default()
            }
        }
        fn status_now(&self) -> DefenderStatus {
            *self.status.lock().unwrap()
        }
    }

    impl DefenderControl for FakeDefender {
        fn status(&self, _cancel: &CancelToken) -> Result<DefenderStatus, Error> {
            Ok(self.status_now())
        }
        fn load_timer(&self) -> Option<DefenderTimerState> {
            self.timer.clone()
        }
        fn disable_with_timer(
            &self,
            minutes: i32,
            now: i64,
            _cancel: &CancelToken,
        ) -> Result<DefenderOpResult, Error> {
            self.disable_calls.fetch_add(1, Ordering::SeqCst);
            *self.last_minutes.lock().unwrap() = Some(minutes);
            *self.last_now.lock().unwrap() = Some(now);
            if self.disable_result.ok {
                *self.status.lock().unwrap() = OFF;
            }
            Ok(self.disable_result.clone())
        }
        fn enable(&self, _cancel: &CancelToken) -> Result<DefenderOpResult, Error> {
            self.enable_calls.fetch_add(1, Ordering::SeqCst);
            *self.status.lock().unwrap() = ON;
            Ok(DefenderOpResult::ok("ok"))
        }
    }

    const ON: DefenderStatus = DefenderStatus::new(Some(true), Some(false), Some(true));
    const OFF: DefenderStatus = DefenderStatus::new(Some(false), Some(false), Some(true));
    const NOW: i64 = 1_795_176_000; // 2026-11-20 12:00:00 UTC

    fn enable_svc() -> Option<Arc<dyn DefenderControl>> {
        Some(Arc::new(FakeDefender::default()))
    }

    fn timer(minutes: i64) -> DefenderTimerState {
        DefenderTimerState::new(NOW, NOW + minutes * 60)
    }

    fn executor() -> (FixExecutor, Arc<FakeRestorePoints>) {
        let rp = Arc::new(FakeRestorePoints::default());
        (FixExecutor::new(rp.clone()), rp)
    }

    const REAL: FixOptions = FixOptions {
        dry_run: false,
        safe_mode: false,
        create_restore_point: true,
    };

    fn run(fix: &dyn Fix, options: FixOptions) -> FixResult {
        executor()
            .0
            .run(fix, options, &mut |_| {}, &CancelToken::new())
    }

    #[test]
    fn now_constant_is_right() {
        assert_eq!(parse_iso8601("2026-11-20T12:00:00Z"), Some(NOW));
    }

    // ---- DefenderAnalyzerTests ----

    #[test]
    fn protection_on_no_tamper_no_findings() {
        assert!(analyze(ON, None, NOW, 0, enable_svc()).is_empty());
    }

    #[test]
    fn tamper_on_gives_guidance_only_no_fix() {
        let list = analyze(
            DefenderStatus::new(Some(true), Some(true), Some(true)),
            None,
            NOW,
            0,
            enable_svc(),
        );
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "defender.tamper");
        assert!(list[0].fixes.is_empty());
        assert!(list[0].cause.contains("không tìm cách vượt qua"));
    }

    #[test]
    fn off_without_timer_is_warning_with_enable_fix() {
        let list = analyze(OFF, None, NOW, 0, enable_svc());
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "defender.off");
        assert_eq!(list[0].severity, Severity::Warning);
        assert_eq!(list[0].fixes.len(), 1);
        assert_eq!(list[0].fixes[0].title(), "Bật lại Windows Defender");
    }

    #[test]
    fn off_within_timer_is_info() {
        let t = timer(15);
        let list = analyze(OFF, Some(&t), NOW + 60, 0, enable_svc());
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "defender.off-temp");
        assert_eq!(list[0].severity, Severity::Info);
        assert_eq!(list[0].fixes.len(), 1);
    }

    #[test]
    fn off_within_timer_shows_local_re_enable_time() {
        let t = timer(15);
        // Giờ Việt Nam (UTC+7): 12:15 UTC = 19:15.
        let list = analyze(OFF, Some(&t), NOW, 7 * 3600, enable_svc());
        assert!(list[0].cause.contains("19:15"), "{}", list[0].cause);
    }

    #[test]
    fn off_past_timer_is_warning_overdue() {
        let t = timer(15);
        let list = analyze(OFF, Some(&t), NOW + 20 * 60, 0, enable_svc());
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "defender.off-overdue");
        assert_eq!(list[0].severity, Severity::Warning);
        // Đúng mốc hẹn giờ cũng coi là quá giờ (giống C# now >= ReEnableAt).
        let at = analyze(OFF, Some(&t), NOW + 15 * 60, 0, None);
        assert_eq!(at[0].id, "defender.off-overdue");
    }

    #[test]
    fn service_inactive_other_antivirus_reports_info_only() {
        let list = analyze(
            DefenderStatus::new(Some(false), None, Some(false)),
            None,
            NOW,
            0,
            enable_svc(),
        );
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "defender.inactive");
        assert_eq!(list[0].severity, Severity::Info);
        assert!(list[0].fixes.is_empty());
    }

    #[test]
    fn unknown_status_gives_no_findings() {
        assert!(analyze(DefenderStatus::UNKNOWN, None, NOW, 0, enable_svc()).is_empty());
    }

    #[test]
    fn check_reads_status_and_timer() {
        let svc = Arc::new(FakeDefender {
            timer: Some(DefenderTimerState::new(unix_now(), unix_now() + 900)),
            ..FakeDefender::with_status(OFF)
        });
        let list = DefenderCheck::new(svc).run(&CancelToken::new()).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "defender.off-temp");
    }

    #[test]
    fn local_offset_is_whole_quarter_hours() {
        let o = local_utc_offset_secs();
        assert_eq!(o % 900, 0);
        assert!((-12 * 3600..=14 * 3600).contains(&o));
    }

    // ---- DefenderFixTests ----

    // C#: DisableFix_RejectsOtherDurations (0, 10, 61, -5)
    #[test]
    fn disable_fix_rejects_other_durations() {
        for m in [0, 10, 61, -5] {
            assert!(
                DisableDefenderFix::new(Arc::new(FakeDefender::default()), m).is_err(),
                "{m}"
            );
        }
    }

    // C#: DisableFix_AcceptsAllowedDurations (15, 30, 60)
    #[test]
    fn disable_fix_accepts_allowed_durations() {
        for m in [15, 30, 60] {
            let f = DisableDefenderFix::new(Arc::new(FakeDefender::default()), m).unwrap();
            assert_eq!(f.minutes(), m);
            assert_eq!(f.title(), format!("Tắt Windows Defender {m} phút"));
        }
    }

    // C#: DryRun_NeverTouchesDefender
    #[test]
    fn dry_run_never_touches_defender() {
        let svc = Arc::new(FakeDefender::default());
        let fix = DisableDefenderFix::new(svc.clone(), 15).unwrap();

        let r = run(&fix, FixOptions::default());

        assert_eq!(r.outcome, FixOutcome::Simulated);
        assert_eq!(svc.disable_calls.load(Ordering::SeqCst), 0);
        assert_eq!(svc.status_now().real_time_enabled, Some(true));
    }

    // C#: SafeMode_BlocksDisable
    #[test]
    fn safe_mode_blocks_disable() {
        let svc = Arc::new(FakeDefender::default());
        let fix = DisableDefenderFix::new(svc.clone(), 15).unwrap();

        let r = run(
            &fix,
            FixOptions {
                safe_mode: true,
                ..REAL
            },
        );

        assert_eq!(r.outcome, FixOutcome::Blocked);
        assert_eq!(svc.disable_calls.load(Ordering::SeqCst), 0);
    }

    // C#: RealRun_DisablesAndVerifies
    #[test]
    fn real_run_disables_and_verifies() {
        let svc = Arc::new(FakeDefender::default());
        let fix = DisableDefenderFix::with_clock(svc.clone(), 30, || NOW).unwrap();
        let (ex, rp) = executor();

        let r = ex.run(&fix, REAL, &mut |_| {}, &CancelToken::new());

        assert_eq!(r.outcome, FixOutcome::Succeeded);
        assert_eq!(*svc.last_minutes.lock().unwrap(), Some(30));
        assert_eq!(*svc.last_now.lock().unwrap(), Some(NOW));
        assert_eq!(rp.calls(), 0); // tắt Defender không đổi file nên không cần điểm khôi phục
    }

    // C#: DisableFailed_IsReportedAsFailed
    #[test]
    fn disable_failed_is_reported_as_failed() {
        let svc = Arc::new(FakeDefender {
            disable_result: DefenderOpResult::failed("Tamper"),
            ..FakeDefender::default()
        });
        let fix = DisableDefenderFix::new(svc, 15).unwrap();

        let r = run(&fix, REAL);

        assert_eq!(r.outcome, FixOutcome::Failed);
        assert_eq!(r.message, "Tamper");
    }

    #[test]
    fn disable_still_on_after_success_is_still_present() {
        // Lệnh báo thành công nhưng đọc lại vẫn bật → không được báo "đã sửa".
        struct Stubborn(FakeDefender);
        impl DefenderControl for Stubborn {
            fn status(&self, c: &CancelToken) -> Result<DefenderStatus, Error> {
                let _ = c;
                Ok(ON)
            }
            fn load_timer(&self) -> Option<DefenderTimerState> {
                None
            }
            fn disable_with_timer(
                &self,
                m: i32,
                n: i64,
                c: &CancelToken,
            ) -> Result<DefenderOpResult, Error> {
                self.0.disable_with_timer(m, n, c)
            }
            fn enable(&self, c: &CancelToken) -> Result<DefenderOpResult, Error> {
                self.0.enable(c)
            }
        }
        let fix = DisableDefenderFix::new(Arc::new(Stubborn(FakeDefender::default())), 15).unwrap();
        assert_eq!(run(&fix, REAL).outcome, FixOutcome::StillPresent);
    }

    #[test]
    fn disable_unknown_status_after_is_unverified() {
        struct Blind;
        impl DefenderControl for Blind {
            fn status(&self, _: &CancelToken) -> Result<DefenderStatus, Error> {
                Ok(DefenderStatus::UNKNOWN)
            }
            fn load_timer(&self) -> Option<DefenderTimerState> {
                None
            }
            fn disable_with_timer(
                &self,
                _: i32,
                _: i64,
                _: &CancelToken,
            ) -> Result<DefenderOpResult, Error> {
                Ok(DefenderOpResult::ok("ok"))
            }
            fn enable(&self, _: &CancelToken) -> Result<DefenderOpResult, Error> {
                Ok(DefenderOpResult::ok("ok"))
            }
        }
        let fix = DisableDefenderFix::new(Arc::new(Blind), 15).unwrap();
        assert_eq!(run(&fix, REAL).outcome, FixOutcome::Unverified);
        assert_eq!(
            run(&EnableDefenderFix::new(Arc::new(Blind)), REAL).outcome,
            FixOutcome::Unverified
        );
    }

    // C#: EnableFix_EnablesAndVerifies
    #[test]
    fn enable_fix_enables_and_verifies() {
        let svc = Arc::new(FakeDefender::with_status(OFF));
        let fix = EnableDefenderFix::new(svc.clone());

        let r = run(&fix, REAL);

        assert_eq!(r.outcome, FixOutcome::Succeeded);
        assert_eq!(svc.enable_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn enable_fix_dry_run_and_safe_mode_never_touch_defender() {
        let svc = Arc::new(FakeDefender::with_status(OFF));
        let fix = EnableDefenderFix::new(svc.clone());
        assert_eq!(
            run(&fix, FixOptions::default()).outcome,
            FixOutcome::Simulated
        );
        assert_eq!(
            run(
                &fix,
                FixOptions {
                    safe_mode: true,
                    ..REAL
                }
            )
            .outcome,
            FixOutcome::Blocked
        );
        assert_eq!(svc.enable_calls.load(Ordering::SeqCst), 0);
    }

    // C#: DisableFix_ActionsWarnAboutRisk
    #[test]
    fn disable_fix_actions_warn_about_risk() {
        let fix = DisableDefenderFix::new(Arc::new(FakeDefender::default()), 15).unwrap();
        let actions = fix.actions();
        assert!(actions.iter().any(|a| a.contains("KHÔNG được bảo vệ")));
        assert!(actions[0].contains("Hẹn giờ")); // hẹn giờ được nói trước khi tắt
        assert!(actions[0].contains("15 phút"));
    }
}
