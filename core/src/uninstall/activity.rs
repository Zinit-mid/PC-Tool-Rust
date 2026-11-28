//! Tìm và dừng tiến trình/dịch vụ đang chạy từ thư mục cài đặt của chương trình (để trình gỡ
//! không bị "đang được sử dụng"). Viết lại từ PCTool.Core/Uninstall/Leftovers.cs (C#).
//!
//! Khác bản C#: đường dẫn thư mục KHÔNG được dán thẳng vào đoạn PowerShell mà được mã hóa Base64
//! rồi giải mã bên trong PowerShell, nên dù Registry ghi gì cũng không chèn được lệnh. Bộ lọc ký tự
//! [`InstallPathGuard`] của bản C# vẫn giữ (lớp bảo vệ thứ hai).

use std::sync::Arc;

use super::program::InstalledProgram;
use super::text::utf16_len;
use crate::framework::{CancelToken, Error, Fix, FixResult};
use crate::system::{PowerShellRunner, ScriptRunner};

/// Kiểm tra thư mục cài đặt trước khi dùng: chỉ ký tự an toàn, không phải thư mục gốc/hệ thống.
pub struct InstallPathGuard;

const BLOCKED_EXACT: &[&str] = &[
    "program files",
    "program files (x86)",
    "programdata",
    "users",
    "windows",
];

impl InstallPathGuard {
    pub fn check(path: &str) -> Result<(), String> {
        if path.trim().is_empty() {
            return Err("Không biết thư mục cài đặt của chương trình này.".into());
        }
        if utf16_len(path) > 200 || !is_safe(path) {
            return Err(
                "Thư mục cài đặt có ký tự lạ hoặc quá dài, không xử lý tự động được.".into(),
            );
        }
        let segs: Vec<&str> = path[3..].split('\\').filter(|s| !s.is_empty()).collect();
        if segs.is_empty() {
            return Err("Thư mục cài đặt là cả ổ đĩa, không xử lý.".into());
        }
        if segs
            .iter()
            .any(|s| *s == "." || *s == ".." || s.ends_with('.') || s.ends_with(' '))
        {
            return Err("Thư mục cài đặt không hợp lệ.".into());
        }
        if segs[0].eq_ignore_ascii_case("windows") {
            return Err("Không xử lý thư mục Windows.".into());
        }
        if segs.len() == 1 && BLOCKED_EXACT.contains(&segs[0].to_lowercase().as_str()) {
            return Err("Thư mục cài đặt là thư mục chung của hệ thống, không xử lý.".into());
        }
        Ok(())
    }
}

/// Giống regex C# `^[A-Za-z]:\\(?:[\p{L}\p{N} _.()\-&,]+(?:\\[\p{L}\p{N} _.()\-&,]+)*\\?)?$`.
fn is_safe(path: &str) -> bool {
    let b = path.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return false;
    }
    let rest = &path[3..];
    if rest.is_empty() {
        return true;
    }
    let body = rest.strip_suffix('\\').unwrap_or(rest);
    !body.is_empty()
        && body.split('\\').all(|seg| {
            !seg.is_empty()
                && seg
                    .chars()
                    .all(|c| c.is_alphanumeric() || " _.()-&,".contains(c))
        })
}

/// Tiến trình và dịch vụ đang chạy từ thư mục cài đặt.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppActivity {
    pub processes: Vec<String>,
    pub services: Vec<String>,
}

impl AppActivity {
    pub fn any(&self) -> bool {
        !self.processes.is_empty() || !self.services.is_empty()
    }
}

/// Tìm tiến trình và dịch vụ đang chạy từ thư mục cài đặt (CHỈ ĐỌC).
pub struct AppActivityScanner;

impl AppActivityScanner {
    /// Dòng đầu đặt `$loc` = thư mục (có `\` ở cuối), giải mã từ Base64 UTF-16LE.
    fn header(location: &str) -> String {
        let loc = format!("{}\\", location.trim_end_matches('\\'));
        format!(
            "$ErrorActionPreference = 'SilentlyContinue'\n$loc = [System.Text.Encoding]::Unicode.GetString([System.Convert]::FromBase64String('{}'))\n",
            PowerShellRunner::encode(&loc)
        )
    }

    pub fn scan_script(location: &str) -> String {
        Self::header(location)
            + r#"
Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith($loc, [System.StringComparison]::OrdinalIgnoreCase) } | ForEach-Object { "P|$($_.ProcessName)" }
Get-CimInstance Win32_Service | Where-Object { $_.State -eq 'Running' -and $_.PathName -and $_.PathName.Replace('"','').StartsWith($loc, [System.StringComparison]::OrdinalIgnoreCase) } | ForEach-Object { "S|$($_.Name)" }
"#
    }

    /// Dừng dịch vụ rồi tiến trình đang chạy từ đúng thư mục này. Không xóa file, không đổi kiểu khởi động.
    pub fn stop_script(location: &str) -> String {
        Self::header(location)
            + r#"
$svc = @(Get-CimInstance Win32_Service | Where-Object { $_.State -eq 'Running' -and $_.PathName -and $_.PathName.Replace('"','').StartsWith($loc, [System.StringComparison]::OrdinalIgnoreCase) })
foreach ($s in $svc) { Stop-Service -Name $s.Name -Force -ErrorAction SilentlyContinue }
$proc = @(Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith($loc, [System.StringComparison]::OrdinalIgnoreCase) })
foreach ($p in $proc) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
'OK'
"#
    }

    pub fn scan(
        location: &str,
        run: &dyn ScriptRunner,
        cancel: &CancelToken,
    ) -> Result<AppActivity, Error> {
        InstallPathGuard::check(location).map_err(Error::Other)?;
        let r = run.run(&Self::scan_script(location), cancel)?;
        if r.exit_code != 0 {
            return Err(Error::other(format!(
                "Không kiểm tra được tiến trình đang chạy: {}",
                r.error.trim()
            )));
        }
        Ok(Self::parse(&r.output))
    }

    /// Đọc các dòng `P|tên` (tiến trình) và `S|tên` (dịch vụ); bỏ dòng lạ và tên trùng.
    pub fn parse(output: &str) -> AppActivity {
        let mut a = AppActivity::default();
        for line in output.split('\n').map(str::trim).filter(|l| !l.is_empty()) {
            let mut chars = line.chars();
            let (Some(kind), Some('|')) = (chars.next(), chars.next()) else {
                continue;
            };
            let name = chars.as_str().trim();
            if name.is_empty() || utf16_len(name) > 100 || name.chars().any(char::is_control) {
                continue;
            }
            let list = match kind {
                'P' => &mut a.processes,
                'S' => &mut a.services,
                _ => continue,
            };
            if !list.iter().any(|x| x == name) {
                list.push(name.to_string());
            }
        }
        a
    }
}

/// Dừng các tiến trình/dịch vụ đang chạy từ thư mục cài đặt của chương trình.
pub struct StopAppFix {
    program: InstalledProgram,
    seen: AppActivity,
    run: Arc<dyn ScriptRunner>,
    title: String,
}

impl StopAppFix {
    pub fn for_this_pc(program: InstalledProgram, activity: AppActivity) -> Result<Self, String> {
        Self::new(program, activity, Arc::new(PowerShellRunner::default()))
    }

    pub fn new(
        program: InstalledProgram,
        activity: AppActivity,
        run: Arc<dyn ScriptRunner>,
    ) -> Result<Self, String> {
        InstallPathGuard::check(&program.install_location)?;
        if !activity.any() {
            return Err("Không có tiến trình hay dịch vụ nào đang chạy để dừng.".into());
        }
        Ok(Self {
            title: format!("Dừng {} đang chạy", program.name),
            program,
            seen: activity,
            run,
        })
    }
}

impl Fix for StopAppFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        let mut list = Vec::new();
        if !self.seen.services.is_empty() {
            list.push(format!("Dừng dịch vụ: {}", self.seen.services.join(", ")));
        }
        if !self.seen.processes.is_empty() {
            list.push(format!(
                "Kết thúc tiến trình: {}",
                self.seen.processes.join(", ")
            ));
        }
        list.push(format!(
            "Chỉ nhắm các chương trình chạy từ thư mục {}",
            self.program.install_location
        ));
        list.push(
            "Dữ liệu chưa lưu trong chương trình đó có thể bị mất; không xóa file, không đổi kiểu khởi động".into(),
        );
        list
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        false
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress("Đang dừng dịch vụ và tiến trình...");
        let r = self.run.run(
            &AppActivityScanner::stop_script(&self.program.install_location),
            cancel,
        )?;
        if r.exit_code != 0 {
            return Ok(FixResult::failed(format!(
                "Không dừng được: {}",
                r.error.trim()
            )));
        }
        Ok(FixResult::succeeded("Đã gửi lệnh dừng; đang kiểm tra lại."))
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        Ok(
            !AppActivityScanner::scan(&self.program.install_location, self.run.as_ref(), cancel)?
                .any(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::framework::test_doubles::FakeRestorePoints;
    use crate::framework::{FixExecutor, FixOptions, FixOutcome};
    use crate::system::PowerShellOutput;
    use crate::uninstall::program::tests::prog;

    fn out(output: &str) -> Result<PowerShellOutput, Error> {
        Ok(PowerShellOutput {
            exit_code: 0,
            output: output.into(),
            error: String::new(),
            timed_out: false,
        })
    }

    fn run(fix: &dyn Fix) -> FixOutcome {
        let options = FixOptions {
            dry_run: false,
            safe_mode: false,
            create_restore_point: false,
        };
        FixExecutor::new(Arc::new(FakeRestorePoints::default()))
            .run(fix, options, &mut |_| {}, &CancelToken::new())
            .outcome
    }

    fn activity(p: &[&str], s: &[&str]) -> AppActivity {
        AppActivity {
            processes: p.iter().map(|x| x.to_string()).collect(),
            services: s.iter().map(|x| x.to_string()).collect(),
        }
    }

    #[test]
    fn install_path_guard_cases() {
        for (p, ok) in [
            (r"C:\Program Files\Cool", true),
            (r"D:\Games\Cool Game (x86)\", true),
            (r"D:\Trò chơi\Bản 2", true),
            (r"C:\Program Files", false),
            (r"C:\", false),
            (r"C:\Windows\System32", false),
            (r"C:\Program Files\Cool'; calc; '", false),
            (r"C:\Program Files\Cool$(calc)", false),
            (r"C:\Program Files\Cool‘; calc; ‘", false),
            (r"\\srv\share\x", false),
            (r"C:\Program Files\..\Windows", false),
            (r"C:\Program Files\\Cool", false),
            (r"C:\Cool.", false),
            ("", false),
        ] {
            assert_eq!(InstallPathGuard::check(p).is_ok(), ok, "{p}");
        }
    }

    #[test]
    fn activity_parse_and_scripts() {
        let a = AppActivityScanner::parse("P|cool\nP|cool\nS|CoolSvc\nrác\nX|bad\nP|\n");
        assert_eq!(a.processes, ["cool"]);
        assert_eq!(a.services, ["CoolSvc"]);

        // Bản C# kiểm tra `$loc = 'C:\Program Files\Cool\'`; ở đây đường dẫn được mã hóa Base64.
        let encoded = PowerShellRunner::encode(r"C:\Program Files\Cool\");
        let scan = AppActivityScanner::scan_script(r"C:\Program Files\Cool");
        assert!(scan.contains(&format!("FromBase64String('{encoded}')")));
        assert!(!scan.contains(r"C:\Program Files"));
        assert!(!scan.contains("Stop-"));
        let stop = AppActivityScanner::stop_script(r"C:\Program Files\Cool\");
        assert!(stop.contains(&encoded));
        assert!(stop.contains("Stop-Process"));
        for bad in ["Remove-", "Set-Service", "sc.exe", "Disable", "reg "] {
            assert!(!stop.contains(bad), "{bad}");
        }
    }

    #[test]
    fn scan_refuses_bad_location_and_reports_failure() {
        let never = |_: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> {
            panic!("không được chạy PowerShell")
        };
        assert!(AppActivityScanner::scan(r"C:\Windows", &never, &CancelToken::new()).is_err());
        let fail = |_: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> {
            Ok(PowerShellOutput {
                exit_code: 1,
                output: String::new(),
                error: "lỗi".into(),
                timed_out: false,
            })
        };
        assert!(
            AppActivityScanner::scan(r"C:\Program Files\Cool", &fail, &CancelToken::new()).is_err()
        );
    }

    #[test]
    fn stop_app_runs_stop_script_and_verifies() {
        let stopped = Arc::new(AtomicBool::new(false));
        let scripts = Arc::new(Mutex::new(Vec::<String>::new()));
        let (st, sc) = (stopped.clone(), scripts.clone());
        let runner = move |s: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> {
            sc.lock().unwrap().push(s.to_string());
            if s.contains("Stop-Process") {
                st.store(true, Ordering::SeqCst);
                return out("OK");
            }
            out(if st.load(Ordering::SeqCst) {
                ""
            } else {
                "P|cool\nS|CoolSvc"
            })
        };
        let fix = StopAppFix::new(
            prog("Cool App"),
            activity(&["cool"], &["CoolSvc"]),
            Arc::new(runner),
        )
        .unwrap();

        assert_eq!(run(&fix), FixOutcome::Succeeded);
        assert!(stopped.load(Ordering::SeqCst));
        assert_eq!(scripts.lock().unwrap().len(), 2); // dừng + kiểm tra lại
        let actions = fix.actions();
        assert!(actions.iter().any(|a| a.contains("CoolSvc")));
        assert!(actions.iter().any(|a| a.contains("cool")));
    }

    #[test]
    fn stop_app_still_present_when_process_survives_and_ctor_rejects() {
        let runner = |s: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> {
            out(if s.contains("Stop-Process") {
                "OK"
            } else {
                "P|cool"
            })
        };
        let fix =
            StopAppFix::new(prog("Cool App"), activity(&["cool"], &[]), Arc::new(runner)).unwrap();
        assert_eq!(run(&fix), FixOutcome::StillPresent);

        let mut no_loc = prog("Cool App");
        no_loc.install_location.clear();
        assert!(StopAppFix::new(no_loc, activity(&["x"], &[]), Arc::new(runner)).is_err());
        assert!(StopAppFix::new(prog("Cool App"), activity(&[], &[]), Arc::new(runner)).is_err());
    }
}
