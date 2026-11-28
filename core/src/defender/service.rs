//! Bật/tắt bảo vệ thời gian thực của Windows Defender bằng PowerShell (EncodedCommand).
//!
//! Hẹn giờ bật lại do Task Scheduler của Windows làm (chạy bằng SYSTEM) nên vẫn bật dù app đã
//! đóng. Tác vụ có thêm mốc "khi máy khởi động" để khởi động lại máy cũng tự bật lại, và được
//! phép chạy khi laptop đang dùng pin (bản C# dùng mặc định của Windows nên KHÔNG chạy khi dùng pin).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::status::{DefenderStatus, DefenderTimerState, is_allowed_minutes};
use crate::framework::atomic_file::{with_suffix, write_atomic};
use crate::framework::{CancelToken, Error, logger, paths};
use crate::system::{PowerShellOutput, PowerShellRunner, ScriptRunner};

/// Tên tác vụ hẹn giờ cố định. Không bao giờ ghép chuỗi người dùng vào lệnh.
pub const TASK_NAME: &str = "PCTool-ReEnableDefender";

/// Kết quả một thao tác bật/tắt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefenderOpResult {
    pub ok: bool,
    pub message: String,
}

impl DefenderOpResult {
    pub fn ok(message: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: message.into(),
        }
    }
    pub fn failed(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: message.into(),
        }
    }
}

/// Điều khiển Defender. Bản thật là [`DefenderService`]; kiểm thử dùng bản giả.
pub trait DefenderControl: Send + Sync {
    /// `Err` khi không chạy được PowerShell hoặc người dùng dừng.
    fn status(&self, cancel: &CancelToken) -> Result<DefenderStatus, Error>;

    fn load_timer(&self) -> Option<DefenderTimerState>;

    /// Hẹn giờ bật lại TRƯỚC, rồi mới tắt. Hẹn giờ lỗi thì không tắt.
    /// `now` là giây Unix. Chỉ trả `Err(Error::Cancelled)`; lỗi khác nằm trong `DefenderOpResult`.
    fn disable_with_timer(
        &self,
        minutes: i32,
        now: i64,
        cancel: &CancelToken,
    ) -> Result<DefenderOpResult, Error>;

    /// Bật lại ngay và hủy hẹn giờ. Chỉ trả `Err(Error::Cancelled)`.
    fn enable(&self, cancel: &CancelToken) -> Result<DefenderOpResult, Error>;
}

pub const STATUS_SCRIPT: &str = "$ErrorActionPreference = 'Stop'
try { Get-MpComputerStatus | Select-Object RealTimeProtectionEnabled,IsTamperProtected,AMServiceEnabled | ConvertTo-Json -Compress } catch { Write-Output '{}' }
";

pub const DISABLE_SCRIPT: &str = "$ErrorActionPreference = 'Stop'
try { Set-MpPreference -DisableRealtimeMonitoring $true; Write-Output 'OK' } catch { Write-Output ('FAILED:' + $_.Exception.Message) }
";

pub const ENABLE_SCRIPT: &str = "$ErrorActionPreference = 'Stop'
try {
  Set-MpPreference -DisableRealtimeMonitoring $false
  Unregister-ScheduledTask -TaskName 'PCTool-ReEnableDefender' -Confirm:$false -ErrorAction SilentlyContinue
  Write-Output 'OK'
} catch { Write-Output ('FAILED:' + $_.Exception.Message) }
";

pub const REMOVE_TASK_SCRIPT: &str = "Unregister-ScheduledTask -TaskName 'PCTool-ReEnableDefender' -Confirm:$false -ErrorAction SilentlyContinue
Write-Output 'OK'
";

const SCHEDULE_TEMPLATE: &str = "$ErrorActionPreference = 'Stop'
try {
  $when = (Get-Date).AddMinutes(__MINUTES__)
  $ps = Join-Path $env:SystemRoot 'System32\\WindowsPowerShell\\v1.0\\powershell.exe'
  $cmd = 'Set-MpPreference -DisableRealtimeMonitoring $false; Unregister-ScheduledTask -TaskName ''PCTool-ReEnableDefender'' -Confirm:$false'
  $action = New-ScheduledTaskAction -Execute $ps -Argument ('-NoProfile -NonInteractive -ExecutionPolicy Bypass -Command \"' + $cmd + '\"')
  $t1 = New-ScheduledTaskTrigger -Once -At $when
  $t2 = New-ScheduledTaskTrigger -AtStartup
  $principal = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest
  $settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
  Register-ScheduledTask -TaskName 'PCTool-ReEnableDefender' -Action $action -Trigger @($t1,$t2) -Principal $principal -Settings $settings -Force | Out-Null
  Write-Output 'OK'
} catch { Write-Output ('FAILED:' + $_.Exception.Message) }
";

/// Đoạn lệnh tạo tác vụ hẹn giờ. Chỉ nhúng số phút (đã kiểm tra là 15/30/60) và tên tác vụ cố định.
/// Số phút không hợp lệ thì trả `None`.
pub fn build_schedule_script(minutes: i32) -> Option<String> {
    is_allowed_minutes(minutes)
        .then(|| SCHEDULE_TEMPLATE.replace("__MINUTES__", &minutes.to_string()))
}

/// Đọc kết quả `OK` / `FAILED:lý do` mà các đoạn lệnh in ra.
pub fn parse_result(r: &PowerShellOutput) -> DefenderOpResult {
    let text = r.output.trim();
    if text == "OK" {
        return DefenderOpResult::ok("");
    }
    if let Some(reason) = text.strip_prefix("FAILED:") {
        return DefenderOpResult::failed(reason.trim());
    }
    let err = r.error.trim();
    DefenderOpResult::failed(if err.is_empty() {
        "Không có phản hồi từ PowerShell."
    } else {
        err
    })
}

pub struct DefenderService {
    run: Box<dyn ScriptRunner>,
    timer_path: PathBuf,
}

impl Default for DefenderService {
    fn default() -> Self {
        Self::new()
    }
}

impl DefenderService {
    pub const TIMEOUT: Duration = Duration::from_secs(60);

    /// Bản thật: PowerShell thật, file hẹn giờ ở `%ProgramData%\PCTool\defender-timer.json`.
    pub fn new() -> Self {
        Self::with_runner(
            PowerShellRunner::new(Self::TIMEOUT),
            paths::data_dir().join("defender-timer.json"),
        )
    }

    /// Dùng cho kiểm thử: bộ chạy PowerShell giả và file hẹn giờ riêng.
    pub fn with_runner(run: impl ScriptRunner + 'static, timer_path: impl Into<PathBuf>) -> Self {
        Self {
            run: Box::new(run),
            timer_path: timer_path.into(),
        }
    }

    pub fn timer_path(&self) -> &Path {
        &self.timer_path
    }

    /// Chạy đoạn lệnh; lỗi (trừ dừng) được đổi thành kết quả `FAILED:` thay vì làm hỏng luồng.
    fn safe(&self, script: &str, cancel: &CancelToken) -> Result<DefenderOpResult, Error> {
        match self.run.run(script, cancel) {
            Ok(out) => Ok(parse_result(&out)),
            Err(Error::Cancelled) => Err(Error::Cancelled),
            Err(Error::Other(msg)) => Ok(DefenderOpResult::failed(msg)),
        }
    }

    fn save_timer(&self, state: &DefenderTimerState) -> std::io::Result<()> {
        write_atomic(&self.timer_path, state.to_json().as_bytes())
    }

    fn delete_timer(&self) {
        match fs::remove_file(&self.timer_path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                logger::warn(&format!("Không xóa được defender-timer.json: {e}"));
            }
            _ => {}
        }
    }

    /// Gỡ tác vụ hẹn giờ và file hẹn giờ. Luôn chạy hết (không theo nút Dừng),
    /// để không bỏ lại tác vụ thừa.
    fn cleanup_timer(&self) {
        let _ = self.run.run(REMOVE_TASK_SCRIPT, &CancelToken::new());
        self.delete_timer();
    }
}

impl DefenderControl for DefenderService {
    fn status(&self, cancel: &CancelToken) -> Result<DefenderStatus, Error> {
        let out = self.run.run(STATUS_SCRIPT, cancel)?;
        Ok(DefenderStatus::parse(Some(&out.output)))
    }

    fn load_timer(&self) -> Option<DefenderTimerState> {
        let text = match fs::read(&self.timer_path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => {
                logger::warn(&format!("Không đọc được defender-timer.json: {e}"));
                return None;
            }
        };
        let parsed = std::str::from_utf8(&text)
            .ok()
            .map(|s| s.trim_start_matches('\u{feff}'))
            .and_then(DefenderTimerState::from_json);
        if parsed.is_none() {
            // File hỏng: đổi tên, không xóa âm thầm.
            let corrupt = with_suffix(&self.timer_path, ".corrupt");
            if let Err(e) = fs::rename(&self.timer_path, &corrupt) {
                logger::warn(&format!("Không đổi tên được defender-timer.json hỏng: {e}"));
            } else {
                logger::warn("defender-timer.json bị hỏng, đã đổi tên thành .corrupt.");
            }
        }
        parsed
    }

    fn disable_with_timer(
        &self,
        minutes: i32,
        now: i64,
        cancel: &CancelToken,
    ) -> Result<DefenderOpResult, Error> {
        let Some(schedule_script) = build_schedule_script(minutes) else {
            return Ok(DefenderOpResult::failed(
                "Thời gian tắt không hợp lệ (chỉ 15, 30 hoặc 60 phút).",
            ));
        };

        // Bước 1: hẹn giờ bật lại. Lỗi thì dừng, chưa tắt gì.
        let schedule = match self.safe(&schedule_script, cancel) {
            Ok(r) => r,
            Err(e) => {
                // Bị dừng giữa lúc tạo tác vụ: gỡ cho chắc, chưa tắt gì.
                self.cleanup_timer();
                return Err(e);
            }
        };
        if !schedule.ok {
            return Ok(DefenderOpResult::failed(format!(
                "Không hẹn được giờ tự bật lại nên chưa tắt Defender. {}",
                schedule.message
            )));
        }
        if cancel.is_cancelled() {
            self.cleanup_timer();
            return Err(Error::Cancelled);
        }

        let state = DefenderTimerState::new(now, now + i64::from(minutes) * 60);
        if let Err(e) = self.save_timer(&state) {
            self.cleanup_timer();
            return Ok(DefenderOpResult::failed(format!(
                "Không lưu được thông tin hẹn giờ nên chưa tắt Defender. {e}"
            )));
        }

        // Bước 2: tắt. Nếu bị dừng giữa chừng thì GIỮ hẹn giờ, vì Defender có thể đã tắt.
        let disable = self.safe(DISABLE_SCRIPT, cancel)?;
        if !disable.ok {
            self.cleanup_timer();
            return Ok(DefenderOpResult::failed(format!(
                "Windows không cho tắt. {}",
                disable.message
            )));
        }

        // Bước 3: Tamper Protection có thể làm lệnh "thành công" nhưng không có hiệu lực.
        match self.status(cancel) {
            Ok(s) if s.real_time_enabled == Some(true) => {
                self.cleanup_timer();
                Ok(DefenderOpResult::failed(
                    "Defender vẫn đang bật. Có thể Tamper Protection đang chặn: hãy tắt tay một lần trong Windows Security > \
                     Virus & threat protection > Manage settings > Tamper Protection, rồi thử lại.",
                ))
            }
            Err(Error::Cancelled) => Err(Error::Cancelled),
            // Không đọc lại được: giữ hẹn giờ; bước kiểm tra lại của FixExecutor sẽ báo "chưa kiểm tra được".
            _ => Ok(DefenderOpResult::ok(format!(
                "Đã tắt Defender, sẽ tự bật lại sau {minutes} phút."
            ))),
        }
    }

    fn enable(&self, cancel: &CancelToken) -> Result<DefenderOpResult, Error> {
        let r = self.safe(ENABLE_SCRIPT, cancel)?;
        if r.ok {
            self.delete_timer();
            Ok(DefenderOpResult::ok("Đã bật lại Defender."))
        } else {
            Ok(r)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::hardware::parse_iso8601;

    fn out(text: &str) -> PowerShellOutput {
        PowerShellOutput {
            exit_code: 0,
            output: text.into(),
            error: String::new(),
            timed_out: false,
        }
    }

    type Respond = Box<dyn Fn(&str) -> Result<PowerShellOutput, Error> + Send + Sync>;

    /// PowerShell giả: ghi lại từng đoạn lệnh, trả lời theo hàm `respond`.
    #[derive(Clone)]
    struct Script {
        calls: Arc<Mutex<Vec<String>>>,
        respond: Arc<Respond>,
    }

    impl Script {
        fn new(
            respond: impl Fn(&str) -> Result<PowerShellOutput, Error> + Send + Sync + 'static,
        ) -> Self {
            Self {
                calls: Arc::default(),
                respond: Arc::new(Box::new(respond)),
            }
        }
        fn ok() -> Self {
            Self::new(|_| Ok(out("OK")))
        }
        /// Trạng thái trả về khi đọc Get-MpComputerStatus; các lệnh khác trả OK.
        fn with_status(json: &'static str) -> Self {
            Self::new(move |s| {
                Ok(out(if s.contains("Get-MpComputerStatus") {
                    json
                } else {
                    "OK"
                }))
            })
        }
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl ScriptRunner for Script {
        fn run(&self, script: &str, _cancel: &CancelToken) -> Result<PowerShellOutput, Error> {
            self.calls.lock().unwrap().push(script.to_string());
            (self.respond)(script)
        }
    }

    const OFF: &str =
        r#"{"RealTimeProtectionEnabled":false,"IsTamperProtected":false,"AMServiceEnabled":true}"#;
    const STILL_ON_TAMPER: &str =
        r#"{"RealTimeProtectionEnabled":true,"IsTamperProtected":true,"AMServiceEnabled":true}"#;

    fn now() -> i64 {
        parse_iso8601("2026-11-20T12:00:00Z").unwrap()
    }

    fn service(dir: &TestDir, s: &Script) -> DefenderService {
        DefenderService::with_runner(s.clone(), dir.join("defender-timer.json"))
    }

    // C#: Disable_SchedulesFirst_ThenDisables_AndSavesTimer
    #[test]
    fn disable_schedules_first_then_disables_and_saves_timer() {
        let dir = TestDir::new("defender");
        let s = Script::with_status(OFF);
        let svc = service(&dir, &s);

        let r = svc
            .disable_with_timer(30, now(), &CancelToken::new())
            .unwrap();

        assert!(r.ok, "{r:?}");
        let calls = s.calls();
        assert!(calls[0].contains("Register-ScheduledTask"));
        assert!(calls[0].contains("AddMinutes(30)"));
        assert!(calls[1].contains("DisableRealtimeMonitoring $true"));
        assert_eq!(
            svc.load_timer().map(|t| t.re_enable_at),
            Some(now() + 30 * 60)
        );
    }

    // C#: Disable_ScheduleFails_NeverDisables
    #[test]
    fn disable_schedule_fails_never_disables() {
        let dir = TestDir::new("defender");
        let s = Script::new(|_| Ok(out("FAILED:không có quyền")));
        let svc = service(&dir, &s);

        let r = svc
            .disable_with_timer(15, now(), &CancelToken::new())
            .unwrap();

        assert!(!r.ok);
        assert!(r.message.contains("không có quyền"));
        assert!(
            !s.calls()
                .iter()
                .any(|c| c.contains("DisableRealtimeMonitoring $true"))
        );
        assert_eq!(svc.load_timer(), None);
    }

    // C#: Disable_StillOnAfterCommand_TamperProtection_CleansUpAndExplains
    #[test]
    fn disable_still_on_after_command_cleans_up_and_explains_tamper() {
        let dir = TestDir::new("defender");
        let s = Script::with_status(STILL_ON_TAMPER);
        let svc = service(&dir, &s);

        let r = svc
            .disable_with_timer(15, now(), &CancelToken::new())
            .unwrap();

        assert!(!r.ok);
        assert!(r.message.contains("Tamper Protection"));
        assert!(
            s.calls()
                .iter()
                .any(|c| c.contains("Unregister-ScheduledTask") && !c.contains("Set-MpPreference"))
        );
        assert_eq!(svc.load_timer(), None);
        assert!(!svc.timer_path().exists());
    }

    // C#: Disable_InvalidMinutes_DoesNothing
    #[test]
    fn disable_invalid_minutes_does_nothing() {
        let dir = TestDir::new("defender");
        let s = Script::ok();
        let svc = service(&dir, &s);

        for m in [5, 0, -15, 61, 45] {
            let r = svc
                .disable_with_timer(m, now(), &CancelToken::new())
                .unwrap();
            assert!(!r.ok);
        }
        assert!(s.calls().is_empty());
    }

    // C#: Disable_RunnerThrows_ReturnsFailure_NotCrash
    #[test]
    fn disable_runner_error_returns_failure_not_crash() {
        let dir = TestDir::new("defender");
        let s = Script::new(|_| Err(Error::other("không có PowerShell")));
        let svc = service(&dir, &s);

        let r = svc
            .disable_with_timer(15, now(), &CancelToken::new())
            .unwrap();

        assert!(!r.ok);
        assert!(r.message.contains("không có PowerShell"));
        assert_eq!(svc.load_timer(), None);
    }

    #[test]
    fn disable_command_refused_removes_task_and_timer() {
        let dir = TestDir::new("defender");
        let s = Script::new(|s| {
            Ok(out(if s.contains("DisableRealtimeMonitoring $true") {
                "FAILED:Access denied"
            } else {
                "OK"
            }))
        });
        let svc = service(&dir, &s);

        let r = svc
            .disable_with_timer(15, now(), &CancelToken::new())
            .unwrap();

        assert!(!r.ok);
        assert!(r.message.contains("Windows không cho tắt"));
        assert!(
            s.calls()
                .last()
                .unwrap()
                .contains("Unregister-ScheduledTask")
        );
        assert!(!svc.timer_path().exists());
    }

    #[test]
    fn disable_cancelled_while_scheduling_never_disables_and_cleans_up() {
        let dir = TestDir::new("defender");
        let s = Script::new(|s| {
            if s.contains("Register-ScheduledTask") {
                Err(Error::Cancelled)
            } else {
                Ok(out("OK"))
            }
        });
        let svc = service(&dir, &s);

        let r = svc.disable_with_timer(15, now(), &CancelToken::new());

        assert_eq!(r, Err(Error::Cancelled));
        let calls = s.calls();
        assert!(
            !calls
                .iter()
                .any(|c| c.contains("DisableRealtimeMonitoring $true"))
        );
        assert_eq!(calls.last().unwrap(), REMOVE_TASK_SCRIPT);
    }

    #[test]
    fn disable_cancelled_after_scheduling_does_not_disable() {
        let dir = TestDir::new("defender");
        let cancel = CancelToken::new();
        let c2 = cancel.clone();
        let s = Script::new(move |s| {
            if s.contains("Register-ScheduledTask") {
                c2.cancel(); // người dùng bấm Dừng ngay sau khi hẹn giờ xong
            }
            Ok(out("OK"))
        });
        let svc = service(&dir, &s);

        let r = svc.disable_with_timer(15, now(), &cancel);

        assert_eq!(r, Err(Error::Cancelled));
        assert!(
            !s.calls()
                .iter()
                .any(|c| c.contains("DisableRealtimeMonitoring $true"))
        );
        assert!(!svc.timer_path().exists());
    }

    #[test]
    fn disable_cancelled_while_disabling_keeps_re_enable_task() {
        let dir = TestDir::new("defender");
        let s = Script::new(|s| {
            if s.contains("DisableRealtimeMonitoring $true") {
                Err(Error::Cancelled)
            } else {
                Ok(out("OK"))
            }
        });
        let svc = service(&dir, &s);

        let r = svc.disable_with_timer(15, now(), &CancelToken::new());

        // Defender có thể đã tắt, nên hẹn giờ bật lại phải còn nguyên.
        assert_eq!(r, Err(Error::Cancelled));
        assert!(!s.calls().iter().any(|c| c == REMOVE_TASK_SCRIPT));
        assert!(svc.load_timer().is_some());
    }

    #[test]
    fn disable_timer_file_unwritable_never_disables() {
        let dir = TestDir::new("defender");
        // Đường dẫn file hẹn giờ là một thư mục có sẵn nên không ghi được.
        let blocked = dir.dir("defender-timer.json");
        let s = Script::ok();
        let svc = DefenderService::with_runner(s.clone(), &blocked);

        let r = svc
            .disable_with_timer(15, now(), &CancelToken::new())
            .unwrap();

        assert!(!r.ok);
        assert!(r.message.contains("chưa tắt Defender"));
        let calls = s.calls();
        assert!(
            !calls
                .iter()
                .any(|c| c.contains("DisableRealtimeMonitoring $true"))
        );
        assert_eq!(calls.last().unwrap(), REMOVE_TASK_SCRIPT);
    }

    #[test]
    fn disable_status_unreadable_after_disable_keeps_timer() {
        let dir = TestDir::new("defender");
        let s = Script::with_status("{}");
        let svc = service(&dir, &s);

        let r = svc
            .disable_with_timer(60, now(), &CancelToken::new())
            .unwrap();

        assert!(r.ok);
        assert_eq!(svc.load_timer().map(|t| t.re_enable_at), Some(now() + 3600));
    }

    #[test]
    fn saving_timer_keeps_backups() {
        let dir = TestDir::new("defender");
        let s = Script::with_status(OFF);
        let svc = service(&dir, &s);
        for _ in 0..5 {
            svc.disable_with_timer(15, now(), &CancelToken::new())
                .unwrap();
        }
        for n in 1..=3 {
            assert!(with_suffix(svc.timer_path(), &format!(".bak{n}")).exists());
        }
        assert!(!with_suffix(svc.timer_path(), ".bak4").exists());
        assert!(!with_suffix(svc.timer_path(), ".tmp").exists());
    }

    // C#: Enable_RemovesTimerFile
    #[test]
    fn enable_removes_timer_file() {
        let dir = TestDir::new("defender");
        let path = dir.join("defender-timer.json");
        fs::write(&path, "{}").unwrap();
        let s = Script::ok();
        let svc = DefenderService::with_runner(s.clone(), &path);

        let r = svc.enable(&CancelToken::new()).unwrap();

        assert!(r.ok);
        assert!(!path.exists());
        assert!(s.calls()[0].contains("DisableRealtimeMonitoring $false"));
        assert!(s.calls()[0].contains("Unregister-ScheduledTask"));
    }

    #[test]
    fn enable_failed_keeps_timer_file() {
        let dir = TestDir::new("defender");
        let path = dir.join("defender-timer.json");
        fs::write(&path, "{}").unwrap();
        let svc = DefenderService::with_runner(Script::new(|_| Ok(out("FAILED:lỗi"))), &path);

        let r = svc.enable(&CancelToken::new()).unwrap();

        assert!(!r.ok);
        assert_eq!(r.message, "lỗi");
        assert!(path.exists());
    }

    // C#: LoadTimer_Corrupt_IsRenamed_NotDeleted
    #[test]
    fn load_timer_corrupt_is_renamed_not_deleted() {
        let dir = TestDir::new("defender");
        let path = dir.join("defender-timer.json");
        fs::write(&path, "{ hỏng").unwrap();
        let svc = DefenderService::with_runner(Script::ok(), &path);

        assert_eq!(svc.load_timer(), None);
        let corrupt = with_suffix(&path, ".corrupt");
        assert_eq!(fs::read_to_string(corrupt).unwrap(), "{ hỏng");
    }

    // C#: LoadTimer_NoFile_ReturnsNull
    #[test]
    fn load_timer_no_file_returns_none() {
        let dir = TestDir::new("defender");
        let svc = service(&dir, &Script::ok());
        assert_eq!(svc.load_timer(), None);
    }

    // C#: ScheduleScript_OnlyEmbedsNumberAndFixedTaskName
    #[test]
    fn schedule_script_only_embeds_number_and_fixed_task_name() {
        let script = build_schedule_script(60).unwrap();

        assert!(script.contains("AddMinutes(60)"));
        assert!(script.contains("-AtStartup")); // khởi động lại máy cũng tự bật lại
        assert!(script.contains("'SYSTEM'"));
        assert!(script.contains("PCTool-ReEnableDefender"));
        assert!(!script.contains("__MINUTES__"));
        assert_eq!(build_schedule_script(10), None);
        assert_eq!(build_schedule_script(-60), None);
    }

    #[test]
    fn schedule_task_runs_on_battery_and_when_missed() {
        let script = build_schedule_script(15).unwrap();
        assert!(script.contains("-AllowStartIfOnBatteries"));
        assert!(script.contains("-DontStopIfGoingOnBatteries"));
        assert!(script.contains("-StartWhenAvailable"));
        // Tác vụ tự gỡ sau khi bật lại, và gọi PowerShell bằng đường dẫn đầy đủ.
        assert!(script.contains("-DisableRealtimeMonitoring $false; Unregister-ScheduledTask"));
        assert!(script.contains("$env:SystemRoot"));
    }

    #[test]
    fn scripts_turn_off_only_real_time_monitoring() {
        // Không đụng tới thứ khác (không tắt hẳn Defender, không sửa Registry, không thêm loại trừ).
        for s in [
            DISABLE_SCRIPT,
            ENABLE_SCRIPT,
            STATUS_SCRIPT,
            REMOVE_TASK_SCRIPT,
        ] {
            for banned in [
                "DisableAntiSpyware",
                "Exclusion",
                "Registry",
                "reg ",
                "TamperProtection",
            ] {
                assert!(!s.contains(banned), "{banned}");
            }
        }
        assert!(!build_schedule_script(15).unwrap().contains("Exclusion"));
    }

    // C#: Parse_ResultText
    #[test]
    fn parse_result_text() {
        assert!(parse_result(&out("OK\r\n")).ok);
        assert_eq!(parse_result(&out("FAILED:lý do")).message, "lý do");
        let r = parse_result(&PowerShellOutput {
            exit_code: 1,
            output: String::new(),
            error: "lỗi lạ".into(),
            timed_out: false,
        });
        assert!(!r.ok);
        assert_eq!(r.message, "lỗi lạ");
        assert_eq!(
            parse_result(&out("")).message,
            "Không có phản hồi từ PowerShell."
        );
    }

    #[test]
    fn status_reads_powershell_json() {
        let dir = TestDir::new("defender");
        let svc = service(&dir, &Script::with_status(OFF));
        let st = svc.status(&CancelToken::new()).unwrap();
        assert_eq!(
            st,
            DefenderStatus::new(Some(false), Some(false), Some(true))
        );
    }
}
