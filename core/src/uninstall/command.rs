//! Đọc lệnh gỡ (UninstallString) thành chương trình + tham số, và cách sửa "Gỡ chương trình"
//! bằng CHÍNH trình gỡ của nó. Viết lại từ PCTool.Core/Uninstall/Uninstall.cs (C#).

use std::sync::Arc;
use std::time::Duration;

use super::program::{InstalledProgram, UninstallPolicy, scan_installed_programs};
use super::text::{
    ends_with_ci, find_ci, is_drive_path, starts_with_ci, strip_prefix_ci, utf16_len, win_file_name,
};
use crate::framework::{CancelToken, Error, Fix, FixResult, logger};
use crate::system::{
    PowerShellRunner, ProcessRunner, ScriptRunner, SystemProcessRunner, process::windows_path,
};

/// Chương trình gỡ và danh sách tham số RIÊNG TỪNG CÁI (không qua shell).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallCommand {
    pub exe: String,
    pub args: Vec<String>,
}

/// Các chương trình có thể chạy lệnh tùy ý: không bao giờ chạy từ lệnh gỡ.
const BLOCKED_EXE: &[&str] = &[
    "msiexec.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "wscript.exe",
    "cscript.exe",
    "mshta.exe",
    "rundll32.exe",
    "regsvr32.exe",
    "msbuild.exe",
    "bash.exe",
    "wmic.exe",
    "cmstp.exe",
    "forfiles.exe",
    "wsl.exe",
];

const MAX_LEN: usize = 600;
const MAX_ARGS: usize = 20;

impl UninstallCommand {
    /// Đọc UninstallString. Chỉ nhận file .exe có thật; msiexec chỉ nhận dạng `/I` hoặc `/X`
    /// kèm mã `{GUID}` (đổi thành `/x`, chạy có giao diện); cấm cmd/powershell/rundll32/...
    /// và mọi chương trình trong thư mục Windows.
    pub fn parse(
        uninstall_string: &str,
        windows_dir: &str,
        file_exists: &dyn Fn(&str) -> bool,
    ) -> Result<Self, String> {
        let s = uninstall_string.trim();
        if s.is_empty() {
            return Err("Không có lệnh gỡ.".into());
        }
        if utf16_len(s) > MAX_LEN {
            return Err("Lệnh gỡ quá dài, không dùng.".into());
        }
        if s.chars().any(|c| (c as u32) < 0x20) {
            return Err("Lệnh gỡ có ký tự lạ.".into());
        }

        if let Some(guid) = msi_product_code(s) {
            let exe = format!(
                r"{}\System32\msiexec.exe",
                windows_dir.trim_end_matches('\\')
            );
            return Ok(Self {
                exe,
                args: vec!["/x".into(), guid.to_string()],
            });
        }

        let (exe, rest) = if let Some(inner) = s.strip_prefix('"') {
            match inner.find('"') {
                Some(close) if close > 0 => (&inner[..close], &inner[close + 1..]),
                _ => return Err("Lệnh gỡ có dấu nháy sai.".into()),
            }
        } else {
            let i = find_ci(s, ".exe").ok_or("Lệnh gỡ không phải file .exe.")?;
            (&s[..i + 4], &s[i + 4..])
        };

        // Dùng `\` cho chắc, để `C:/Windows/...` không lọt qua bước kiểm tra thư mục Windows.
        let exe = super::text::expand_env(exe).replace('/', "\\");
        if exe.chars().any(char::is_control) || exe.contains('"') || utf16_len(&exe) > MAX_LEN {
            return Err("Đường dẫn trình gỡ không hợp lệ.".into());
        }
        if !is_drive_path(&exe) || exe.contains("..") {
            return Err("Đường dẫn trình gỡ không hợp lệ.".into());
        }
        if !ends_with_ci(&exe, ".exe") {
            return Err("Trình gỡ không phải file .exe.".into());
        }
        let file_name = win_file_name(&exe);
        if BLOCKED_EXE
            .iter()
            .any(|b| file_name.eq_ignore_ascii_case(b))
        {
            return Err(format!(
                "Không chạy {file_name} từ lệnh gỡ (có thể chạy lệnh tùy ý)."
            ));
        }
        let win_prefix = format!("{}\\", windows_dir.trim_end_matches(['\\', '/']));
        if starts_with_ci(&exe, &win_prefix) {
            return Err("Không chạy chương trình trong thư mục Windows từ lệnh gỡ.".into());
        }
        if !file_exists(&exe) {
            return Err(format!("Không thấy file trình gỡ: {exe}"));
        }

        Ok(Self {
            args: tokenize(rest)?,
            exe,
        })
    }

    /// Dòng lệnh để hiện cho người dùng xem (không dùng để chạy).
    pub fn display(&self) -> String {
        if self.args.is_empty() {
            self.exe.clone()
        } else {
            format!("{} {}", self.exe, self.args.join(" "))
        }
    }
}

/// Chỉ lấy mã sản phẩm. Không chuyển tham số Registry sang Windows Installer.
fn msi_product_code(s: &str) -> Option<&str> {
    let mut r = s.strip_prefix('"').unwrap_or(s);
    let b = r.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        r = strip_prefix_ci(&r[2..], r"\Windows\System32\")
            .or_else(|| strip_prefix_ci(&r[2..], r"\Windows\SysWOW64\"))?;
    }
    r = strip_prefix_ci(r, "msiexec")?;
    r = strip_prefix_ci(r, ".exe").unwrap_or(r);
    r = r.strip_prefix('"').unwrap_or(r);
    let trimmed = r.trim_start();
    if trimmed.len() == r.len() {
        return None; // cần ít nhất một khoảng trắng
    }
    r = trimmed.strip_prefix('/')?;
    r = r.strip_prefix(['I', 'i', 'X', 'x'])?;
    let r = r.trim_start();
    let quoted = r.starts_with('"');
    let r = r.strip_prefix('"').unwrap_or(r);
    let guid = r.get(..38)?;
    let tail = if quoted {
        r[38..].strip_prefix('"')?
    } else {
        &r[38..]
    };
    // Kaspersky đăng ký /I{GUID} REMOVE=ALL [REINSTALLMODE=omus].
    // /x đã yêu cầu gỡ toàn bộ. Bỏ cờ giao diện để người dùng xác nhận.
    if !is_braced_guid(guid)
        || (!tail.is_empty() && !tail.starts_with(' '))
        || !tail.split_whitespace().all(|arg| {
            [
                "REMOVE=ALL",
                "REINSTALLMODE=omus",
                "/qn",
                "/qb",
                "/quiet",
                "/passive",
            ]
            .iter()
            .any(|allowed| arg.eq_ignore_ascii_case(allowed))
        })
    {
        return None;
    }
    Some(guid)
}

/// `{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}` với x là chữ số hex.
fn is_braced_guid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 38
        && b[0] == b'{'
        && b[37] == b'}'
        && b[1..37].iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// Tách phần tham số: khoảng trắng ngăn cách, dấu nháy kép bao một tham số có khoảng trắng.
pub(crate) fn tokenize(s: &str) -> Result<Vec<String>, String> {
    let mut list = Vec::new();
    let mut cur = String::new();
    let (mut in_quote, mut has) = (false, false);
    for c in s.chars() {
        if c == '"' {
            in_quote = !in_quote;
            has = true;
        } else if c.is_whitespace() && !in_quote {
            if has {
                list.push(std::mem::take(&mut cur));
                has = false;
            }
        } else {
            cur.push(c);
            has = true;
        }
    }
    if in_quote {
        return Err("Tham số của lệnh gỡ có dấu nháy chưa đóng.".into());
    }
    if has {
        list.push(cur);
    }
    if list.len() > MAX_ARGS {
        return Err("Lệnh gỡ có quá nhiều tham số.".into());
    }
    Ok(list)
}

/// Thư mục Windows của máy này (ví dụ `C:\Windows`).
pub(crate) fn windows_dir() -> String {
    windows_path("")
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_string()
}

/// Gỡ chương trình bằng CHÍNH TRÌNH GỠ của nó (có giao diện, người dùng xác nhận trong cửa sổ
/// của trình gỡ). Không dùng chế độ gỡ im lặng. Sau đó đọc lại Registry xem mục gỡ đã biến mất chưa.
pub struct UninstallFix {
    program: InstalledProgram,
    command: UninstallCommand,
    title: String,
    process: Arc<dyn ProcessRunner>,
    scanner: Arc<dyn ScriptRunner>,
    poll_every: Duration,
    polls: u32,
    native_verify: bool,
}

impl UninstallFix {
    /// Trình gỡ được chạy tối đa 30 phút.
    pub const TIMEOUT: Duration = Duration::from_secs(1800);

    /// Bản thật: chạy trình gỡ trên máy này, kiểm tra trực tiếp khóa gỡ.
    pub fn for_this_pc(program: InstalledProgram) -> Result<Self, String> {
        let mut fix = Self::new(
            program,
            &windows_dir(),
            Arc::new(SystemProcessRunner),
            Arc::new(PowerShellRunner::default()),
            &|p| std::path::Path::new(p).is_file(),
        )?;
        fix.native_verify = true;
        Ok(fix)
    }

    /// Kiểm tra lại chính sách và lệnh gỡ ngay ở đây (dù bên gọi quên kiểm tra).
    /// Mặc định đọc lại tối đa 61 lần, cách nhau 2 giây (nhiều trình gỡ tự chạy tiếp ở nền).
    pub fn new(
        program: InstalledProgram,
        windows_dir: &str,
        process: Arc<dyn ProcessRunner>,
        scanner: Arc<dyn ScriptRunner>,
        file_exists: &dyn Fn(&str) -> bool,
    ) -> Result<Self, String> {
        let v = UninstallPolicy::evaluate(&program);
        if !v.allowed {
            return Err(v.reason);
        }
        let command = UninstallCommand::parse(&program.uninstall_string, windows_dir, file_exists)?;
        Ok(Self {
            title: format!("Gỡ {}", program.name),
            program,
            command,
            process,
            scanner,
            poll_every: Duration::from_secs(2),
            polls: 61,
            native_verify: false,
        })
    }

    /// Đổi số lần / khoảng cách đọc lại (kiểm thử dùng 0 giây).
    pub fn with_polling(mut self, every: Duration, polls: u32) -> Self {
        self.poll_every = every;
        self.polls = polls;
        self
    }

    pub fn command(&self) -> &UninstallCommand {
        &self.command
    }

    pub fn program(&self) -> &InstalledProgram {
        &self.program
    }
}

impl Fix for UninstallFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        let p = &self.program;
        let version = if p.version.is_empty() {
            String::new()
        } else {
            format!(" {}", p.version)
        };
        let mut list = vec![
            format!(
                "Mở trình gỡ riêng của \"{}\"{version}: {}",
                p.name,
                self.command.display()
            ),
            "Trình gỡ hiện cửa sổ riêng, bạn xác nhận ở đó; Tool PC không gỡ im lặng".into(),
            "Sau đó đọc lại danh sách chương trình để kiểm tra mục đã biến mất chưa".into(),
            "Thư mục dữ liệu còn sót (nếu có) chưa bị đụng tới; dùng bước \"Quét tàn dư\" sau khi gỡ xong".into(),
        ];
        if let Some(w) = UninstallPolicy::evaluate(p).warning {
            list.insert(0, format!("CẢNH BÁO: {w}"));
        }
        list
    }

    fn requires_restore_point(&self) -> bool {
        true
    }

    fn is_undoable(&self) -> bool {
        false
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress(&format!(
            "Đang chạy trình gỡ của {} (làm theo cửa sổ của trình gỡ)...",
            self.program.name
        ));
        let args: Vec<&str> = self.command.args.iter().map(String::as_str).collect();
        // Một số trình gỡ tìm DLL và dữ liệu theo thư mục làm việc.
        let exe = std::path::Path::new(&self.command.exe);
        let result = match exe.parent().filter(|p| !p.as_os_str().is_empty()) {
            Some(dir) => self
                .process
                .run_in(&self.command.exe, &args, dir, Self::TIMEOUT, cancel),
            None => self
                .process
                .run(&self.command.exe, &args, Self::TIMEOUT, cancel),
        };
        let r = match result {
            Ok(r) => r,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(Error::Other(m)) => {
                return Ok(FixResult::failed(format!("Không mở được trình gỡ: {m}")));
            }
        };
        if r.timed_out {
            return Ok(FixResult::failed(
                "Trình gỡ chạy quá lâu (30 phút) nên đã dừng.",
            ));
        }
        // Mã 0 và 3010 (cần khởi động lại) là ổn; mã khác vẫn để bước kiểm tra lại quyết định
        // (nhiều trình gỡ trả mã lạ dù đã gỡ).
        logger::info(&format!(
            "Trình gỡ {} kết thúc với mã {}.",
            self.program.name, r.exit_code
        ));
        if win_file_name(&self.command.exe).eq_ignore_ascii_case("msiexec.exe") {
            if matches!(r.exit_code, 3010 | 1641) {
                return Ok(FixResult::new(
                    crate::framework::FixOutcome::Unverified,
                    "Windows yêu cầu khởi động lại để hoàn tất. Hãy quét lại sau khi khởi động.",
                ));
            }
            let reason = match r.exit_code {
                1602 => Some("Bạn đã hủy thao tác gỡ"),
                1603 => Some("Windows Installer gặp lỗi. Hãy đóng ứng dụng rồi thử lại"),
                1612 => Some("Thiếu bộ cài gốc. Hãy sửa chữa bằng bộ cài của hãng rồi thử lại"),
                1618 => Some("Windows đang cài hoặc gỡ ứng dụng khác. Hãy đợi rồi thử lại"),
                _ => None,
            };
            if let Some(reason) = reason {
                return Ok(FixResult::failed(format!(
                    "{reason} (MSI {}).",
                    r.exit_code
                )));
            }
        }
        Ok(FixResult::succeeded(format!(
            "Trình gỡ đã chạy xong (mã {}); đang kiểm tra lại.",
            r.exit_code
        )))
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        for i in 0..self.polls {
            cancel.check()?;
            let present = if self.native_verify {
                self.program.still_registered()?
            } else {
                scan_installed_programs(self.scanner.as_ref(), cancel)?
                    .iter()
                    .any(|x| x.same_entry(&self.program))
            };
            if !present {
                return Ok(true);
            }
            if i + 1 < self.polls {
                sleep(self.poll_every, cancel)?;
            }
        }
        Ok(false)
    }
}

/// Chờ nhưng vẫn dừng ngay khi người dùng bấm dừng.
pub(crate) fn sleep(total: Duration, cancel: &CancelToken) -> Result<(), Error> {
    let step = Duration::from_millis(50);
    let mut left = total;
    while !left.is_zero() {
        cancel.check()?;
        let d = left.min(step);
        std::thread::sleep(d);
        left -= d;
    }
    cancel.check()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framework::test_doubles::FakeRestorePoints;
    use crate::framework::{FixExecutor, FixOptions, FixOutcome};
    use crate::system::test_doubles::FakeProcessRunner;
    use crate::system::{PowerShellOutput, ProcessOutput};
    use crate::uninstall::program::tests::prog;

    const WIN: &str = r"C:\Windows";

    fn exists(_: &str) -> bool {
        true
    }

    fn parse(s: &str) -> Result<UninstallCommand, String> {
        UninstallCommand::parse(s, WIN, &exists)
    }

    fn real() -> FixOptions {
        FixOptions {
            dry_run: false,
            safe_mode: false,
            create_restore_point: false,
        }
    }

    fn run(fix: &dyn Fix, options: FixOptions) -> crate::framework::FixResult {
        FixExecutor::new(Arc::new(FakeRestorePoints::default())).run(
            fix,
            options,
            &mut |_| {},
            &CancelToken::new(),
        )
    }

    fn proc_out(code: i32, timed_out: bool, error: &str) -> Arc<FakeProcessRunner> {
        Arc::new(FakeProcessRunner::returning(Ok(ProcessOutput {
            exit_code: code,
            output: String::new(),
            error: error.into(),
            timed_out,
        })))
    }

    /// Bộ chạy PowerShell giả trả danh sách chương trình chỉ gồm các khóa `keys`.
    fn list_runner(keys: &[&str]) -> Arc<dyn ScriptRunner> {
        let items: Vec<String> = keys
            .iter()
            .map(|k| format!(r#"{{"hive":"HKLM","wow":false,"key":"{k}","name":"{k}"}}"#))
            .collect();
        let json = format!("[{}]", items.join(","));
        Arc::new(
            move |_: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> {
                Ok(PowerShellOutput {
                    exit_code: 0,
                    output: json.clone(),
                    error: String::new(),
                    timed_out: false,
                })
            },
        )
    }

    fn fix_with(
        p: InstalledProgram,
        process: Arc<FakeProcessRunner>,
        scanner: Arc<dyn ScriptRunner>,
        polls: u32,
    ) -> UninstallFix {
        UninstallFix::new(p, WIN, process, scanner, &exists)
            .unwrap()
            .with_polling(Duration::ZERO, polls)
    }

    // ------------------------------------------------ Lệnh gỡ

    #[test]
    fn command_quoted_and_unquoted_paths() {
        let a = parse(r#""C:\Program Files\Cool\unins000.exe" /SILENT "arg two""#).unwrap();
        assert_eq!(a.exe, r"C:\Program Files\Cool\unins000.exe");
        assert_eq!(a.args, ["/SILENT", "arg two"]);
        let b = parse(r"C:\Program Files\Cool App\uninstall.exe /S").unwrap();
        assert_eq!(b.exe, r"C:\Program Files\Cool App\uninstall.exe");
        assert_eq!(b.args, ["/S"]);
    }

    #[test]
    fn wps_user_install_preserves_arguments() {
        #[cfg(windows)]
        {
            let c = parse(r#""%LOCALAPPDATA%\Kingsoft\WPS Office\12.1\office6\uninst.exe" /from=controlpanel"#).unwrap();
            assert_eq!(
                c.exe,
                format!(
                    r"{}\Kingsoft\WPS Office\12.1\office6\uninst.exe",
                    std::env::var("LOCALAPPDATA").unwrap()
                )
            );
            assert_eq!(c.args, ["/from=controlpanel"]);
        }
    }

    #[test]
    fn command_msi_becomes_interactive_uninstall() {
        for s in [
            r"C:\WINDOWS\SysWOW64\MsiExec.exe /I{12345678-1234-1234-1234-1234567890AB} REMOVE=ALL REINSTALLMODE=omus",
            r"MsiExec.exe /I{12345678-1234-1234-1234-1234567890AB} REMOVE=ALL",
            r#"msiexec /X "{12345678-1234-1234-1234-1234567890AB}" /qn"#,
            r"MsiExec.exe /I{12345678-1234-1234-1234-1234567890AB}",
            r"MsiExec.exe /X{12345678-1234-1234-1234-1234567890AB}",
            r#""C:\Windows\System32\msiexec.exe" /x {12345678-1234-1234-1234-1234567890AB}"#,
            r"msiexec /i  {12345678-1234-1234-1234-1234567890ab}  ",
        ] {
            let c = parse(s).unwrap_or_else(|e| panic!("{s}: {e}"));
            assert_eq!(c.exe, r"C:\Windows\System32\msiexec.exe", "{s}");
            assert_eq!(c.args[0], "/x", "{s}");
            assert!(
                c.args[1].eq_ignore_ascii_case("{12345678-1234-1234-1234-1234567890AB}"),
                "{s}"
            );
            assert_eq!(c.args.len(), 2);
        }
    }

    #[test]
    fn command_rejects_dangerous_or_odd() {
        for s in [
            "",
            r"C:\Other\msiexec.exe /I{12345678-1234-1234-1234-1234567890AB} REMOVE=ALL",
            r"msiexec /I{12345678-1234-1234-1234-1234567890AB} REMOVE=ALL TRANSFORMS=x",
            r"MsiExec.exe /X{NOT-A-GUID}",
            r"msiexec.exe /x {12345678-1234-1234-1234-1234567890AB} /quiet & calc",
            r"cmd.exe /c del C:\x",
            r#""C:\Windows\System32\cmd.exe" /c calc"#,
            r#""C:\Program Files\X\powershell.exe" -c calc"#,
            r#""C:\Windows\System32\rundll32.exe" x,y"#,
            r"unins000.exe /S",
            r"\\server\share\unins.exe",
            r#""C:\Program Files\X\..\..\Y\u.exe""#,
            r#""C:\Program Files\X\setup.bat""#,
            r#""C:\Windows\Installer\x.exe""#,
            r#""C:\Program Files\X\u.exe" "không đóng"#,
            // Thêm so với bản C#: dấu `/` không lách được bước chặn.
            r#""C:/Windows/Installer/x.exe""#,
            "//server/share/u.exe",
            r#""C:\Program Files\X\WScript.EXE" a.vbs"#,
        ] {
            assert!(parse(s).is_err(), "phải từ chối: {s}");
        }
    }

    #[test]
    fn command_rejects_missing_file_long_and_control_chars() {
        assert!(UninstallCommand::parse(r#""C:\Program Files\X\u.exe""#, WIN, &|_| false).is_err());
        let long = format!(r#""C:\Program Files\X\u.exe" {}"#, "a".repeat(700));
        assert!(parse(&long).is_err());
        assert!(parse("\"C:\\Program Files\\X\\u.exe\"\n/S").is_err());
        let many = format!(r#""C:\Program Files\X\u.exe"{}"#, " a".repeat(21));
        assert!(parse(&many).is_err());
    }

    // ------------------------------------------------ UninstallFix

    #[test]
    fn fix_refuses_blocked_program_and_bad_command() {
        let mut sys = prog("Cool App");
        sys.is_system_component = true;
        let mut bad = prog("Cool App");
        bad.uninstall_string = "cmd.exe /c calc".into();
        for p in [sys, bad] {
            assert!(
                UninstallFix::new(p, WIN, proc_out(0, false, ""), list_runner(&[]), &exists)
                    .is_err()
            );
        }
    }

    #[test]
    fn fix_runs_own_uninstaller_then_verifies_entry_is_gone() {
        let process = proc_out(5, false, ""); // mã lạ nhưng vẫn gỡ xong
        let fix = fix_with(
            prog("Cool App"),
            process.clone(),
            list_runner(&["Other"]),
            2,
        );

        let res = run(&fix, real());

        assert_eq!(res.outcome, FixOutcome::Succeeded, "{}", res.message);
        let calls = process.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].program, r"C:\Program Files\Cool\unins000.exe");
        assert!(calls[0].args.is_empty());
        assert_eq!(calls[0].timeout, UninstallFix::TIMEOUT);
        assert!(fix.requires_restore_point());
        assert!(!fix.is_undoable());
        assert!(!fix.actions().iter().any(|a| {
            let a = a.to_lowercase();
            a.contains("/quiet") || a.contains("/silent")
        }));
    }

    #[test]
    fn fix_reports_still_present_when_entry_remains() {
        let fix = fix_with(
            prog("Cool App"),
            proc_out(0, false, ""),
            list_runner(&["CoolApp"]),
            3,
        );
        assert_eq!(run(&fix, real()).outcome, FixOutcome::StillPresent);
    }

    #[test]
    fn fix_timeout_fails_and_dry_run_safe_mode_run_nothing() {
        let timeout = proc_out(-1, true, "Quá thời gian chờ (1800 giây).");
        let f1 = fix_with(prog("Cool App"), timeout, list_runner(&[]), 1);
        let r1 = run(&f1, real());
        assert_eq!(r1.outcome, FixOutcome::Failed);
        assert!(r1.message.contains("30 phút"));

        let process = proc_out(0, false, "");
        let f2 = fix_with(prog("Cool App"), process.clone(), list_runner(&[]), 1);
        assert_eq!(
            run(&f2, FixOptions::default()).outcome,
            FixOutcome::Simulated
        );
        let safe = FixOptions {
            safe_mode: true,
            ..real()
        };
        assert_eq!(run(&f2, safe).outcome, FixOutcome::Blocked);
        assert!(process.calls().is_empty());
    }

    #[test]
    fn fix_cannot_start_uninstaller_is_failed() {
        let process = Arc::new(FakeProcessRunner::returning(Err(Error::other(
            "không có file",
        ))));
        let fix = fix_with(prog("Cool App"), process, list_runner(&[]), 1);
        let r = run(&fix, real());
        assert_eq!(r.outcome, FixOutcome::Failed);
        assert!(r.message.contains("Không mở được trình gỡ"));
    }

    #[test]
    fn actions_show_warning_first_and_interactive_note() {
        let fix = fix_with(
            prog("Kaspersky Antivirus"),
            proc_out(0, false, ""),
            list_runner(&[]),
            1,
        );
        let a = fix.actions();
        assert!(a[0].starts_with("CẢNH BÁO"));
        assert!(a.iter().any(|x| x.contains("không gỡ im lặng")));
    }

    #[test]
    fn sleep_stops_when_cancelled() {
        let c = CancelToken::new();
        c.cancel();
        assert_eq!(sleep(Duration::from_secs(60), &c), Err(Error::Cancelled));
    }
}
