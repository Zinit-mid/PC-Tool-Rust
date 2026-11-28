//! Cài một mục trong danh sách cài nhanh, đi qua khung chung (FixExecutor: Chế độ an toàn → chạy thử →
//! thực hiện → kiểm tra lại → nhật ký). Kèm phép kiểm tra máy có winget không.
//! Viết lại từ PCTool.Core/AppInstaller/InstallFixes.cs (C#).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::entry::{AppEntry, AppKind, validate};
use crate::framework::{CancelToken, Check, Error, Finding, Fix, FixResult, Severity, paths};
use crate::system::{ProcessRunner, SystemProcessRunner};

/// Mã thoát của winget (APPINSTALLER_CLI_ERROR_*), ép sang số có dấu như mã thoát Windows.
pub const WINGET_ALREADY_INSTALLED: i32 = 0x8A15_0061_u32 as i32;
pub const WINGET_NO_APPLICABLE_UPGRADE: i32 = 0x8A15_002B_u32 as i32;

const WINGET: &str = "winget";
const INSTALL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const LIST_TIMEOUT: Duration = Duration::from_secs(120);
const VERSION_TIMEOUT: Duration = Duration::from_secs(30);

const NO_WINGET: &str =
    "Máy chưa có winget. Hãy cài \"App Installer\" từ Microsoft Store rồi thử lại.";

/// Cách mở link bằng trình duyệt (bản thật: [`super::browser::open_in_browser`]; test dùng bản giả).
pub type UrlOpener = Box<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

pub struct InstallAppFix {
    entry: AppEntry,
    title: String,
    runner: Arc<dyn ProcessRunner>,
    desktop_dir: PathBuf,
    extra_dirs: Vec<PathBuf>,
    open_url: UrlOpener,
}

impl InstallAppFix {
    /// `extra_dirs`: thư mục Desktop phụ (ví dụ Desktop chung của mọi tài khoản) để lối tắt vẫn
    /// thấy được khi Desktop riêng khác chỗ người dùng nhìn.
    ///
    /// Kiểm tra mục lần nữa trước khi chạy quyền Admin: mục sai thì `Err`, kể cả khi nơi gọi quên kiểm tra.
    pub fn new(
        entry: &AppEntry,
        runner: Arc<dyn ProcessRunner>,
        desktop_dir: impl Into<PathBuf>,
        open_url: UrlOpener,
        extra_dirs: Vec<PathBuf>,
    ) -> Result<Self, String> {
        if let Some(first) = validate(entry).into_iter().next() {
            return Err(format!("Mục cài đặt không hợp lệ: {first}"));
        }
        let title = match entry.kind {
            AppKind::Winget => format!("Cài {}", entry.name),
            AppKind::WebShortcut => format!("Tạo lối tắt {} ra Desktop", entry.name),
            AppKind::DownloadPage => format!("Mở trang tải {}", entry.name),
        };
        Ok(Self {
            entry: entry.clone(),
            title,
            runner,
            desktop_dir: desktop_dir.into(),
            extra_dirs,
            open_url,
        })
    }

    /// Bản dùng thật trên máy: winget thật, Desktop riêng + Desktop chung, trình duyệt mặc định.
    pub fn for_this_pc(entry: &AppEntry) -> Result<Self, String> {
        let desktop = paths::user_desktop()
            .ok_or_else(|| "Không tìm thấy thư mục Desktop của bạn.".to_string())?;
        let extra = paths::public_desktop().into_iter().collect();
        Self::new(
            entry,
            Arc::new(SystemProcessRunner),
            desktop,
            Box::new(super::browser::open_in_browser),
            extra,
        )
    }

    pub fn entry(&self) -> &AppEntry {
        &self.entry
    }

    fn winget_id(&self) -> &str {
        self.entry.winget_id.as_deref().unwrap_or_default()
    }

    fn url(&self) -> &str {
        self.entry.url.as_deref().unwrap_or_default()
    }

    /// Tham số tách riêng từng cái; mã đã qua kiểm tra định dạng nên không thể thành tham số khác.
    pub fn install_args(&self) -> Vec<&str> {
        vec![
            "install",
            "--id",
            self.winget_id(),
            "--exact",
            "--silent",
            "--accept-package-agreements",
            "--accept-source-agreements",
            "--disable-interactivity",
        ]
    }

    pub fn list_args(&self) -> Vec<&str> {
        vec![
            "list",
            "--id",
            self.winget_id(),
            "--exact",
            "--accept-source-agreements",
        ]
    }

    // ------------------------------------------------------------------ winget

    fn install_with_winget(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        let name = &self.entry.name;
        progress(&format!("Đang cài {name} (có thể mất vài phút)..."));

        let r = match self
            .runner
            .run(WINGET, &self.install_args(), INSTALL_TIMEOUT, cancel)
        {
            Ok(r) => r,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(Error::Other(detail)) => {
                return Ok(FixResult::failed(format!(
                    "{NO_WINGET} (Chi tiết: {detail})"
                )));
            }
        };

        if r.timed_out {
            return Ok(FixResult::failed(format!(
                "winget chạy quá {} phút nên đã bị dừng. Có thể mạng chậm hoặc trình cài đang chờ bạn bấm gì đó. Hãy thử lại.",
                INSTALL_TIMEOUT.as_secs() / 60
            )));
        }
        match r.exit_code {
            0 => Ok(FixResult::succeeded(format!("Đã cài {name}."))),
            WINGET_ALREADY_INSTALLED | WINGET_NO_APPLICABLE_UPGRADE => Ok(FixResult::succeeded(
                format!("{name} đã có sẵn trên máy, không cần cài lại."),
            )),
            code => Ok(FixResult::failed(format!(
                "winget báo lỗi (mã 0x{:08X}). {}",
                code as u32,
                tail(&r.output, &r.error)
            ))),
        }
    }

    // ------------------------------------------------------------------ lối tắt / trang tải

    fn shortcut_file_name(&self) -> String {
        shortcut_file_name(&self.entry.name)
    }

    fn shortcut_path(&self) -> PathBuf {
        self.desktop_dir.join(self.shortcut_file_name())
    }

    fn shortcut_content(&self) -> String {
        format!("[InternetShortcut]\r\nURL={}\r\n", self.url())
    }

    fn create_shortcut(&self) -> FixResult {
        let path = self.shortcut_path();
        let content = self.shortcut_content();

        let existed = match write_new_file(&self.desktop_dir, &path, &content) {
            Ok(created) => !created,
            Err(e) => return FixResult::failed(format!("Không tạo được lối tắt: {e}")),
        };
        let mut places = vec![path.clone()];

        // Desktop phụ: lỗi ở đây không làm hỏng cả việc (có thể không đủ quyền), chỉ bỏ qua.
        let mut seen = vec![same_key(&path)];
        for dir in &self.extra_dirs {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let extra = dir.join(self.shortcut_file_name());
            let key = same_key(&extra);
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            if write_new_file(dir, &extra, &content).is_ok() {
                places.push(extra);
            }
        }

        let list = places
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(" ; ");
        let lead = if existed && places.len() == 1 {
            format!("Lối tắt {} đã có tại: ", self.entry.name)
        } else {
            format!("Đã tạo lối tắt {} tại: ", self.entry.name)
        };
        FixResult::succeeded(format!(
            "{lead}{list}. Nếu không thấy trên màn hình nền, bấm \"Mở thư mục Desktop\" hoặc bấm F5 trên Desktop."
        ))
    }

    fn open_download_page(&self) -> FixResult {
        match (self.open_url)(self.url()) {
            Ok(()) => FixResult::succeeded(format!(
                "Đã mở trang tải {}. Hãy tải và cài thủ công.",
                self.entry.name
            )),
            Err(e) => FixResult::failed(format!("Không mở được trình duyệt: {e}")),
        }
    }
}

impl Fix for InstallAppFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        let e = &self.entry;
        vec![match e.kind {
            AppKind::Winget => format!(
                "Cài {} bằng winget (ID {}), chạy im lặng. Nếu đã có sẵn thì bỏ qua.",
                e.name,
                self.winget_id()
            ),
            AppKind::WebShortcut => format!(
                "Tạo lối tắt \"{}\" trên Desktop, mở {}",
                self.shortcut_file_name(),
                self.url()
            ),
            AppKind::DownloadPage => {
                format!(
                    "Mở trang {} bằng trình duyệt. Bạn tự tải và cài.",
                    self.url()
                )
            }
        }]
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
        match self.entry.kind {
            AppKind::Winget => self.install_with_winget(progress, cancel),
            AppKind::WebShortcut => Ok(self.create_shortcut()),
            AppKind::DownloadPage => Ok(self.open_download_page()),
        }
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        match self.entry.kind {
            AppKind::Winget => {
                let r = self
                    .runner
                    .run(WINGET, &self.list_args(), LIST_TIMEOUT, cancel)?;
                Ok(r.exit_code == 0 && !r.timed_out)
            }
            AppKind::WebShortcut => Ok(self.shortcut_path().is_file()),
            // Chỉ mở trang web, không có gì để kiểm tra lại.
            AppKind::DownloadPage => Ok(true),
        }
    }
}

/// Tên file .url từ tên mục: ký tự cấm trong tên file Windows (`\ / : * ? " < > |`, ký tự điều khiển)
/// đổi thành `_`, nên tên như `..\..\evil` không thể thoát ra ngoài thư mục Desktop.
pub fn shortcut_file_name(name: &str) -> String {
    let replaced: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let mut base = replaced.trim().trim_end_matches('.').trim_end().to_string();
    if base.is_empty() {
        base = "Lối tắt".to_string();
    }
    // Tên thiết bị dành riêng của Windows (CON, NUL, COM1...) không dùng làm tên file được.
    let upper = base.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4
            && upper.as_bytes()[3].is_ascii_digit());
    if reserved {
        base.insert(0, '_');
    }
    base + ".url"
}

/// Tạo file mới (không bao giờ ghi đè). `Ok(true)` = vừa tạo, `Ok(false)` = đã có sẵn.
fn write_new_file(dir: &Path, path: &Path, content: &str) -> std::io::Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    fs::create_dir_all(dir)?;
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut f) => {
            f.write_all(content.as_bytes())?;
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// Khóa so sánh đường dẫn: tuyệt đối, không phân biệt hoa thường (Windows).
fn same_key(p: &Path) -> String {
    std::path::absolute(p)
        .unwrap_or_else(|_| p.to_path_buf())
        .to_string_lossy()
        .to_lowercase()
}

/// 300 ký tự cuối của lỗi (hoặc đầu ra nếu không có lỗi).
fn tail(output: &str, error: &str) -> String {
    let text = if error.trim().is_empty() {
        output
    } else {
        error
    }
    .trim();
    let n = text.chars().count();
    text.chars().skip(n.saturating_sub(300)).collect()
}

/// Kiểm tra máy có winget không; không có thì hướng dẫn (app không tự cài winget).
pub struct WingetCheck {
    runner: Arc<dyn ProcessRunner>,
}

impl WingetCheck {
    pub fn new(runner: Arc<dyn ProcessRunner>) -> Self {
        Self { runner }
    }

    pub fn for_this_pc() -> Self {
        Self::new(Arc::new(SystemProcessRunner))
    }
}

impl Check for WingetCheck {
    fn id(&self) -> &str {
        "apps.winget"
    }

    fn name(&self) -> &str {
        "Kiểm tra winget (công cụ cài ứng dụng)"
    }

    fn run(&self, cancel: &CancelToken) -> Result<Vec<Finding>, Error> {
        match self
            .runner
            .run(WINGET, &["--version"], VERSION_TIMEOUT, cancel)
        {
            Ok(r) if r.exit_code == 0 && !r.timed_out => return Ok(Vec::new()),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            _ => {}
        }
        Ok(vec![Finding::new(
            "apps.winget-missing",
            "Máy chưa có winget",
            "Không cài nhanh được ứng dụng. Hãy mở Microsoft Store, tìm \"App Installer\" và cập nhật/cài, rồi quét lại.",
            Severity::Warning,
        )])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::framework::test_doubles::FakeRestorePoints;
    use crate::framework::{FixExecutor, FixOptions, FixOutcome};
    use crate::system::ProcessOutput;
    use std::sync::Mutex;

    type Respond = Box<dyn Fn(&[String]) -> Result<ProcessOutput, Error> + Send + Sync>;

    /// winget giả: ghi lại lời gọi, trả lời theo tham số.
    struct FakeRunner {
        calls: Mutex<Vec<(String, Vec<String>)>>,
        respond: Respond,
    }

    fn out(code: i32, output: &str) -> Result<ProcessOutput, Error> {
        Ok(ProcessOutput {
            exit_code: code,
            output: output.into(),
            error: String::new(),
            timed_out: false,
        })
    }

    impl FakeRunner {
        fn ok() -> Arc<Self> {
            Self::with(|_| out(0, ""))
        }
        fn with(
            f: impl Fn(&[String]) -> Result<ProcessOutput, Error> + Send + Sync + 'static,
        ) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                respond: Box::new(f),
            })
        }
        fn calls(&self) -> Vec<(String, Vec<String>)> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl ProcessRunner for FakeRunner {
        fn run(
            &self,
            program: &str,
            args: &[&str],
            _timeout: Duration,
            _cancel: &CancelToken,
        ) -> Result<ProcessOutput, Error> {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            self.calls
                .lock()
                .unwrap()
                .push((program.into(), args.clone()));
            (self.respond)(&args)
        }
        fn run_in(
            &self,
            program: &str,
            args: &[&str],
            _dir: &Path,
            timeout: Duration,
            cancel: &CancelToken,
        ) -> Result<ProcessOutput, Error> {
            self.run(program, args, timeout, cancel)
        }
    }

    fn zalo() -> AppEntry {
        AppEntry::winget("zalo", "Zalo", "VNGCorp.Zalo")
    }
    fn facebook() -> AppEntry {
        AppEntry::link(
            "facebook",
            "Facebook",
            AppKind::WebShortcut,
            "https://www.facebook.com",
        )
    }
    fn page() -> AppEntry {
        AppEntry::link(
            "pg",
            "Trang tải",
            AppKind::DownloadPage,
            "https://example.com/get",
        )
    }

    struct Ctx {
        dir: TestDir,
        opened: Arc<Mutex<Vec<String>>>,
    }

    impl Ctx {
        fn new(name: &str) -> Self {
            Self {
                dir: TestDir::new(name),
                opened: Arc::new(Mutex::new(Vec::new())),
            }
        }
        fn desktop(&self) -> PathBuf {
            self.dir.join("desktop")
        }
        fn make(&self, e: &AppEntry, r: Arc<FakeRunner>) -> InstallAppFix {
            self.make_with(e, r, Vec::new())
        }
        fn make_with(
            &self,
            e: &AppEntry,
            r: Arc<FakeRunner>,
            extra: Vec<PathBuf>,
        ) -> InstallAppFix {
            let opened = self.opened.clone();
            InstallAppFix::new(
                e,
                r,
                self.desktop(),
                Box::new(move |u| {
                    opened.lock().unwrap().push(u.to_string());
                    Ok(())
                }),
                extra,
            )
            .unwrap()
        }
        fn opened(&self) -> Vec<String> {
            self.opened.lock().unwrap().clone()
        }
    }

    const REAL: FixOptions = FixOptions {
        dry_run: false,
        safe_mode: false,
        create_restore_point: true,
    };

    fn run(fix: &InstallAppFix, options: FixOptions) -> FixResult {
        FixExecutor::new(Arc::new(FakeRestorePoints::default())).run(
            fix,
            options,
            &mut |_| {},
            &CancelToken::new(),
        )
    }

    #[test]
    fn winget_args_are_separate_arguments_with_exact_id() {
        let c = Ctx::new("inst-args");
        let fix = c.make(&zalo(), FakeRunner::ok());

        assert_eq!(
            fix.install_args(),
            [
                "install",
                "--id",
                "VNGCorp.Zalo",
                "--exact",
                "--silent",
                "--accept-package-agreements",
                "--accept-source-agreements",
                "--disable-interactivity"
            ]
        );
        assert_eq!(
            fix.list_args(),
            [
                "list",
                "--id",
                "VNGCorp.Zalo",
                "--exact",
                "--accept-source-agreements"
            ]
        );
    }

    #[test]
    fn constructor_rejects_invalid_entry_even_if_caller_forgot_to_validate() {
        let c = Ctx::new("inst-evil");
        for evil in [
            AppEntry::winget("x", "X", "--source"),
            AppEntry::winget("x", "X", "a b"),
            AppEntry::link(
                "x",
                "X",
                AppKind::WebShortcut,
                "https://a.com\r\nURL=file:///c:/x.exe",
            ),
            AppEntry::link(
                "x",
                "X",
                AppKind::DownloadPage,
                "file:///C:/Windows/System32/calc.exe",
            ),
        ] {
            let r = InstallAppFix::new(
                &evil,
                FakeRunner::ok(),
                c.desktop(),
                Box::new(|_| Ok(())),
                vec![],
            );
            assert!(r.is_err(), "{evil:?}");
        }
    }

    #[test]
    fn titles_and_actions_describe_the_work() {
        let c = Ctx::new("inst-titles");
        let z = c.make(&zalo(), FakeRunner::ok());
        assert_eq!(z.title(), "Cài Zalo");
        assert!(z.actions()[0].contains("VNGCorp.Zalo"));

        let f = c.make(&facebook(), FakeRunner::ok());
        assert_eq!(f.title(), "Tạo lối tắt Facebook ra Desktop");
        assert!(f.actions()[0].contains("Facebook.url"));
        assert!(f.actions()[0].contains("https://www.facebook.com"));

        let p = c.make(&page(), FakeRunner::ok());
        assert_eq!(p.title(), "Mở trang tải Trang tải");
        assert!(p.actions()[0].contains("https://example.com/get"));
    }

    #[test]
    fn dry_run_runs_nothing_for_all_kinds() {
        let c = Ctx::new("inst-dry");
        let r = FakeRunner::ok();

        for e in [zalo(), facebook(), page()] {
            let result = run(
                &c.make(&e, r.clone()),
                FixOptions {
                    dry_run: true,
                    ..REAL
                },
            );
            assert_eq!(result.outcome, FixOutcome::Simulated);
        }

        assert!(r.calls().is_empty());
        assert!(c.opened().is_empty());
        assert!(!c.desktop().exists());
    }

    #[test]
    fn safe_mode_blocks_install() {
        let c = Ctx::new("inst-safe");
        let r = FakeRunner::ok();

        for e in [zalo(), facebook(), page()] {
            let result = run(
                &c.make(&e, r.clone()),
                FixOptions {
                    safe_mode: true,
                    ..REAL
                },
            );
            assert_eq!(result.outcome, FixOutcome::Blocked);
        }
        assert!(r.calls().is_empty());
        assert!(c.opened().is_empty());
        assert!(!c.desktop().exists());
    }

    #[test]
    fn winget_success_installs_then_verifies() {
        let c = Ctx::new("inst-ok");
        let r = FakeRunner::ok();

        let result = run(&c.make(&zalo(), r.clone()), REAL);

        assert_eq!(result.outcome, FixOutcome::Succeeded);
        let calls = r.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].1[0], "install");
        assert_eq!(calls[1].1[0], "list");
        assert!(calls.iter().all(|(p, _)| p == "winget"));
    }

    #[test]
    fn winget_already_installed_is_success() {
        for code in [WINGET_ALREADY_INSTALLED, WINGET_NO_APPLICABLE_UPGRADE] {
            let c = Ctx::new("inst-have");
            let r = FakeRunner::with(move |a| out(if a[0] == "install" { code } else { 0 }, ""));

            let result = run(&c.make(&zalo(), r), REAL);

            assert_eq!(result.outcome, FixOutcome::Succeeded);
            assert!(result.message.contains("đã có sẵn"), "{}", result.message);
        }
    }

    #[test]
    fn winget_exit_code_constants_match_csharp() {
        assert_eq!(WINGET_ALREADY_INSTALLED, -1_978_335_135);
        assert_eq!(WINGET_NO_APPLICABLE_UPGRADE, -1_978_335_189);
    }

    #[test]
    fn winget_other_error_is_failed_with_hex_code_and_no_verify() {
        let c = Ctx::new("inst-err");
        let r = FakeRunner::with(|_| out(0x8A15_0014_u32 as i32, "No package found"));

        let result = run(&c.make(&zalo(), r.clone()), REAL);

        assert_eq!(result.outcome, FixOutcome::Failed);
        assert!(result.message.contains("0x8A150014"), "{}", result.message);
        assert!(result.message.contains("No package found"));
        assert_eq!(r.calls().len(), 1);
    }

    #[test]
    fn winget_error_message_keeps_only_last_300_chars() {
        let c = Ctx::new("inst-tail");
        let long = format!("đầu{}cuối", "x".repeat(400));
        let r = FakeRunner::with(move |_| {
            Ok(ProcessOutput {
                exit_code: 1,
                output: "bỏ qua".into(),
                error: long.clone(),
                timed_out: false,
            })
        });

        let result = run(&c.make(&zalo(), r), REAL);

        assert!(result.message.ends_with("cuối"));
        assert!(!result.message.contains("đầu"));
        assert!(!result.message.contains("bỏ qua"));
    }

    #[test]
    fn winget_missing_gives_guidance() {
        let c = Ctx::new("inst-missing");
        let r = FakeRunner::with(|_| Err(Error::other("Không khởi động được winget: not found")));

        let result = run(&c.make(&zalo(), r), REAL);

        assert_eq!(result.outcome, FixOutcome::Failed);
        assert!(
            result.message.contains("App Installer"),
            "{}",
            result.message
        );
    }

    #[test]
    fn winget_timeout_is_failed_with_clear_message() {
        let c = Ctx::new("inst-timeout");
        let r = FakeRunner::with(|_| {
            Ok(ProcessOutput {
                exit_code: -1,
                output: String::new(),
                error: "Quá thời gian chờ".into(),
                timed_out: true,
            })
        });

        let result = run(&c.make(&zalo(), r.clone()), REAL);

        assert_eq!(result.outcome, FixOutcome::Failed);
        assert!(result.message.contains("15 phút"), "{}", result.message);
        assert_eq!(r.calls().len(), 1);
    }

    #[test]
    fn winget_cancel_is_reported_as_cancelled() {
        let c = Ctx::new("inst-cancel");
        let r = FakeRunner::with(|_| Err(Error::Cancelled));

        let result = run(&c.make(&zalo(), r), REAL);

        assert_eq!(result.outcome, FixOutcome::Cancelled);
    }

    #[test]
    fn winget_installed_but_not_listed_is_still_present() {
        let c = Ctx::new("inst-notlisted");
        let r = FakeRunner::with(|a| {
            out(
                if a[0] == "list" {
                    0x8A15_0014_u32 as i32
                } else {
                    0
                },
                "",
            )
        });

        let result = run(&c.make(&zalo(), r), REAL);

        assert_eq!(result.outcome, FixOutcome::StillPresent);
    }

    #[test]
    fn web_shortcut_creates_url_file_on_desktop_with_exact_content() {
        let c = Ctx::new("inst-url");

        let result = run(&c.make(&facebook(), FakeRunner::ok()), REAL);

        assert_eq!(result.outcome, FixOutcome::Succeeded, "{}", result.message);
        assert_eq!(
            fs::read_to_string(c.desktop().join("Facebook.url")).unwrap(),
            "[InternetShortcut]\r\nURL=https://www.facebook.com\r\n"
        );
    }

    #[test]
    fn web_shortcut_twice_does_not_overwrite() {
        let c = Ctx::new("inst-url-twice");
        run(&c.make(&facebook(), FakeRunner::ok()), REAL);
        fs::write(c.desktop().join("Facebook.url"), "người dùng đã sửa").unwrap();

        let result = run(&c.make(&facebook(), FakeRunner::ok()), REAL);

        assert_eq!(result.outcome, FixOutcome::Succeeded);
        assert!(result.message.contains("đã có tại"), "{}", result.message);
        assert_eq!(
            fs::read_to_string(c.desktop().join("Facebook.url")).unwrap(),
            "người dùng đã sửa"
        );
    }

    #[test]
    fn web_shortcut_name_with_path_characters_stays_inside_desktop() {
        let c = Ctx::new("inst-sneaky");
        let e = AppEntry::link(
            "sneaky",
            r"..\..\evil/name",
            AppKind::WebShortcut,
            "https://example.com",
        );

        let result = run(&c.make(&e, FakeRunner::ok()), REAL);

        assert_eq!(result.outcome, FixOutcome::Succeeded, "{}", result.message);
        let files: Vec<_> = fs::read_dir(c.desktop())
            .unwrap()
            .map(|f| f.unwrap().path())
            .collect();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].parent().unwrap(), c.desktop());
        // Không có gì lọt ra ngoài thư mục thử.
        assert!(!c.dir.join("evil").exists());
    }

    #[test]
    fn shortcut_file_name_rules() {
        assert_eq!(shortcut_file_name("Facebook"), "Facebook.url");
        assert_eq!(
            shortcut_file_name(r"..\..\evil/name"),
            ".._.._evil_name.url"
        );
        assert_eq!(
            shortcut_file_name("a:b*c?d\"e<f>g|h"),
            "a_b_c_d_e_f_g_h.url"
        );
        assert_eq!(shortcut_file_name("Trang web..."), "Trang web.url");
        assert_eq!(shortcut_file_name("..."), "Lối tắt.url");
        assert_eq!(shortcut_file_name("  "), "Lối tắt.url");
        assert_eq!(shortcut_file_name("CON"), "_CON.url");
        assert_eq!(shortcut_file_name("com1"), "_com1.url");
        assert_eq!(shortcut_file_name("Cốc Cốc"), "Cốc Cốc.url");
    }

    #[test]
    fn download_page_opens_url_only() {
        let c = Ctx::new("inst-page");
        let r = FakeRunner::ok();

        let result = run(&c.make(&page(), r.clone()), REAL);

        assert_eq!(result.outcome, FixOutcome::Succeeded);
        assert_eq!(c.opened(), ["https://example.com/get"]);
        assert!(r.calls().is_empty());
        assert!(!c.desktop().exists());
    }

    #[test]
    fn download_page_browser_error_is_failed() {
        let c = Ctx::new("inst-page-err");
        let fix = InstallAppFix::new(
            &page(),
            FakeRunner::ok(),
            c.desktop(),
            Box::new(|_| Err("không có trình duyệt".into())),
            vec![],
        )
        .unwrap();

        let result = run(&fix, REAL);

        assert_eq!(result.outcome, FixOutcome::Failed);
        assert!(result.message.contains("không có trình duyệt"));
    }

    #[test]
    fn shortcut_is_created_on_public_desktop_too_and_message_shows_full_paths() {
        let c = Ctx::new("inst-public");
        let public = c.dir.join("public");
        let fix = c.make_with(
            &facebook(),
            FakeRunner::ok(),
            vec![public.clone(), public.clone(), PathBuf::new()],
        );

        let res = fix.execute(&mut |_| {}, &CancelToken::new()).unwrap();

        assert!(res.is_success());
        assert!(c.desktop().join("Facebook.url").exists());
        assert!(public.join("Facebook.url").exists());
        assert!(
            res.message.contains(&c.desktop().display().to_string()),
            "{}",
            res.message
        );
        assert!(
            res.message.contains(&public.display().to_string()),
            "{}",
            res.message
        );
        assert_eq!(
            res.message.matches(" ; ").count(),
            1,
            "trùng thư mục chỉ ghi 1 lần"
        );
    }

    #[test]
    fn shortcut_extra_dir_same_as_desktop_is_not_listed_twice() {
        let c = Ctx::new("inst-samedir");
        let fix = c.make_with(&facebook(), FakeRunner::ok(), vec![c.desktop()]);

        let res = fix.execute(&mut |_| {}, &CancelToken::new()).unwrap();

        assert!(res.is_success());
        assert!(!res.message.contains(" ; "), "{}", res.message);
    }

    #[test]
    fn shortcut_public_desktop_failure_does_not_fail_the_fix() {
        let c = Ctx::new("inst-public-fail");
        let blocker = c.dir.file("file.txt", 1, b'x');
        let fix = c.make_with(&facebook(), FakeRunner::ok(), vec![blocker.join("sub")]);

        let res = fix.execute(&mut |_| {}, &CancelToken::new()).unwrap();

        assert!(res.is_success(), "{}", res.message);
        assert!(c.desktop().join("Facebook.url").exists());
    }

    #[test]
    fn shortcut_main_desktop_failure_fails_the_fix() {
        let c = Ctx::new("inst-main-fail");
        let blocker = c.dir.file("file.txt", 1, b'x');
        let fix = InstallAppFix::new(
            &facebook(),
            FakeRunner::ok(),
            blocker.join("desk"),
            Box::new(|_| Ok(())),
            vec![],
        )
        .unwrap();

        let res = run(&fix, REAL);

        assert_eq!(res.outcome, FixOutcome::Failed);
        assert!(res.message.contains("Không tạo được lối tắt"));
    }

    #[test]
    fn winget_check_no_finding_when_winget_works() {
        let r = FakeRunner::with(|_| out(0, "v1.8"));
        let findings = WingetCheck::new(r.clone())
            .run(&CancelToken::new())
            .unwrap();

        assert!(findings.is_empty());
        assert_eq!(r.calls()[0].1, ["--version"]);
    }

    #[test]
    fn winget_check_reports_missing() {
        for r in [
            FakeRunner::with(|_| Err(Error::other("not found"))),
            FakeRunner::with(|_| out(1, "")),
        ] {
            let findings = WingetCheck::new(r).run(&CancelToken::new()).unwrap();

            assert_eq!(findings.len(), 1);
            assert_eq!(findings[0].severity, Severity::Warning);
            assert_eq!(findings[0].id, "apps.winget-missing");
            assert!(findings[0].fixes.is_empty());
        }
    }

    #[test]
    fn winget_check_cancel_propagates() {
        let r = FakeRunner::with(|_| Err(Error::Cancelled));
        assert_eq!(
            WingetCheck::new(r).run(&CancelToken::new()).unwrap_err(),
            Error::Cancelled
        );
    }
}
