//! Chuyển đổi 300+ định dạng file offline qua công cụ dòng lệnh `filee` (KnifeLemon/Filee, MIT).
//!
//! - Gọi `filee` bằng danh sách tham số riêng lẻ (không qua shell, không ghép chuỗi lệnh), đặt `--`
//!   trước danh sách file đầu vào.
//! - Cài đặt (`InstallFileeFix`) và chuyển đổi (`FileeConvertFix`) đi qua [`crate::framework::FixExecutor`]
//!   để đảm bảo Chế độ an toàn, xem trước, xác nhận, nút Dừng và nhật ký.

#[cfg(windows)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::framework::{CancelToken, Error, Fix, FixResult, logger};
use crate::system::{ProcessRunner, SystemProcessRunner};

const QUICK_TIMEOUT: Duration = Duration::from_secs(15);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(300);
const CONVERT_TIMEOUT: Duration = Duration::from_secs(600);

pub const MAX_INPUT_FILES: usize = 500;
pub const MAX_PATH_BYTES: usize = 2048;
pub const MAX_FORMAT_LEN: usize = 32;

// ---------------------------------------------------------------- Kiểu dữ liệu

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileeStatus {
    pub installed: bool,
    pub executable: Option<String>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum FileeConflictPolicy {
    /// Bỏ qua nếu file đích đã tồn tại (mặc định an toàn).
    #[default]
    Skip,
    /// Ghi đè nếu file đích đã tồn tại.
    Overwrite,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileeConvertRequest {
    pub inputs: Vec<String>,
    pub target_format: String,
    pub output_dir: Option<String>,
    pub quality: Option<u8>,
    #[serde(default)]
    pub conflict: FileeConflictPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileeFileResult {
    pub source: String,
    pub state: String,
    #[serde(default)]
    pub outputs: Vec<String>,
    pub error: Option<String>,
    pub notice: Option<String>,
    #[serde(default)]
    pub needs_engines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileeConvertResult {
    #[serde(default)]
    pub preset: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub converted: usize,
    #[serde(default)]
    pub skipped: usize,
    #[serde(default)]
    pub failed: usize,
    #[serde(default)]
    pub files: Vec<FileeFileResult>,
}

// ---------------------------------------------------------------- Kiểm tra đầu vào

/// Kiểm tra tên định dạng đích (ví dụ: `pdf`, `jpg`, `webp`, `same-audio`).
pub fn validate_format(format: &str) -> Result<String, Error> {
    let clean = format.trim().trim_start_matches('.').to_ascii_lowercase();
    if clean.is_empty() || clean.len() > MAX_FORMAT_LEN {
        return Err(Error::Other(
            "Định dạng đích không hợp lệ (1–32 ký tự).".to_string(),
        ));
    }
    if clean.starts_with('-') {
        return Err(Error::Other(
            "Định dạng đích không được bắt đầu bằng dấu '-'.".to_string(),
        ));
    }
    if !clean
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(Error::Other(
            "Định dạng đích chỉ được chứa chữ, số, '-' hoặc '_'.".to_string(),
        ));
    }
    Ok(clean)
}

fn check_local_path_text(raw: &str, what: &str) -> Result<PathBuf, Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::Other(format!("{what} không được để trống.")));
    }
    if trimmed.len() > MAX_PATH_BYTES {
        return Err(Error::Other(format!(
            "{what} quá dài (tối đa {MAX_PATH_BYTES} byte)."
        )));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err(Error::Other(format!("{what} chứa ký tự điều khiển.")));
    }
    if trimmed.starts_with("\\\\") || trimmed.starts_with("//") {
        return Err(Error::Other(format!(
            "Không hỗ trợ đường dẫn mạng cho {what}."
        )));
    }
    Ok(PathBuf::from(trimmed))
}

/// Kiểm tra danh sách file/thư mục đầu vào (tối đa 500 mục, có thật trên máy).
pub fn validate_inputs(inputs: &[String]) -> Result<Vec<PathBuf>, Error> {
    if inputs.is_empty() {
        return Err(Error::Other("Chưa chọn file nào để chuyển đổi.".to_string()));
    }
    if inputs.len() > MAX_INPUT_FILES {
        return Err(Error::Other(format!(
            "Tối đa {MAX_INPUT_FILES} mục mỗi lần chuyển đổi."
        )));
    }
    let mut out = Vec::with_capacity(inputs.len());
    for raw in inputs {
        let p = check_local_path_text(raw, "Đường dẫn file")?;
        if !p.exists() {
            return Err(Error::Other(format!(
                "Không tìm thấy file hoặc thư mục: {}",
                p.display()
            )));
        }
        out.push(p);
    }
    Ok(out)
}

/// Kiểm tra thư mục lưu kết quả (tùy chọn).
pub fn validate_output_dir(dir: Option<&str>) -> Result<Option<PathBuf>, Error> {
    let Some(raw) = dir.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let p = check_local_path_text(raw, "Thư mục lưu kết quả")?;
    if !p.is_dir() {
        return Err(Error::Other(format!(
            "Thư mục lưu kết quả không tồn tại: {}",
            p.display()
        )));
    }
    Ok(Some(p))
}

/// Kiểm tra chất lượng nén (1..=100, tùy chọn).
pub fn validate_quality(quality: Option<u8>) -> Result<Option<u8>, Error> {
    if let Some(q) = quality {
        if !(1..=100).contains(&q) {
            return Err(Error::Other("Chất lượng phải từ 1 đến 100.".to_string()));
        }
    }
    Ok(quality)
}

// ---------------------------------------------------------------- Tìm & kiểm tra filee

/// Tên file thực thi CLI của Filee.
///
/// QUAN TRỌNG trên Windows: `Filee.exe` là ứng dụng giao diện (mở cửa sổ riêng), còn `filee-cli.exe`
/// mới là bản dòng lệnh chạy ngầm không mở cửa sổ. Tuyệt đối không gọi `filee.exe` / `Filee.exe`.
const CLI_EXE_NAME: &str = if cfg!(windows) {
    "filee-cli.exe"
} else {
    "filee"
};

/// Dò `filee-cli.exe` (hoặc `filee` trên Unix) từ danh sách thư mục cài đặt và các thư mục trong `PATH`.
///
/// Filee Setup đặt shim `cli\filee.cmd` vào `PATH`, còn `filee-cli.exe` nằm ngay thư mục cha của `cli`.
fn find_cli_in_dirs(
    install_dirs: &[PathBuf],
    path_dirs: &[PathBuf],
    cli_name: &str,
) -> Option<PathBuf> {
    for dir in install_dirs {
        let exe = dir.join(cli_name);
        if exe.is_file() {
            return Some(exe);
        }
    }
    for dir in path_dirs {
        let direct = dir.join(cli_name);
        if direct.is_file() {
            return Some(direct);
        }
        // Shim `cli\filee.cmd` -> `..\filee-cli.exe`
        if dir.join("filee.cmd").is_file() {
            if let Some(parent) = dir.parent() {
                let sibling = parent.join(cli_name);
                if sibling.is_file() {
                    return Some(sibling);
                }
            }
        }
    }
    None
}

/// Tìm đường dẫn CLI của Filee (`filee-cli.exe` trên Windows, không bao giờ gọi GUI `Filee.exe`).
pub fn find_filee_executable() -> String {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut install_dirs: Vec<PathBuf> = Vec::new();

    #[cfg(windows)]
    {
        if let Ok(pf) = std::env::var("ProgramFiles") {
            install_dirs.push(Path::new(&pf).join("Filee"));
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            install_dirs.push(Path::new(&local).join("Programs").join("Filee"));
            install_dirs.push(Path::new(&local).join("Filee").join("current"));
        }
        if let Ok(pf86) = std::env::var("ProgramFiles(x86)") {
            install_dirs.push(Path::new(&pf86).join("Filee"));
        }
    }

    let path_dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();

    if let Some(found) = find_cli_in_dirs(&install_dirs, &path_dirs, CLI_EXE_NAME) {
        return found.to_string_lossy().into_owned();
    }

    CLI_EXE_NAME.to_string()
}

/// Kiểm tra `filee-cli` đã cài chưa và lấy phiên bản.
pub fn check_status(runner: &dyn ProcessRunner, cancel: &CancelToken) -> FileeStatus {
    let exe = find_filee_executable();
    let out = match runner.run(&exe, &["version"], QUICK_TIMEOUT, cancel) {
        Ok(o) => o,
        Err(_) => {
            return FileeStatus {
                installed: false,
                executable: None,
                version: None,
            };
        }
    };
    if out.timed_out || out.exit_code != 0 {
        return FileeStatus {
            installed: false,
            executable: None,
            version: None,
        };
    }
    let first_line = out
        .output
        .lines()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    FileeStatus {
        installed: true,
        executable: Some(exe),
        version: first_line,
    }
}

/// Danh sách định dạng phổ biến để gợi ý nhanh trên giao diện (bên cạnh việc nhập tự do bất kỳ định dạng nào trong 300+ định dạng của Filee).
pub const POPULAR_FORMATS: &[&str] = &[
    "pdf", "png", "jpg", "webp", "avif", "svg", "ico", "docx", "xlsx", "pptx", "txt", "md",
    "html", "csv", "json", "mp4", "mp3", "wav", "gif", "zip", "7z",
];

// ---------------------------------------------------------------- Fix: Cài Filee qua winget

pub struct InstallFileeFix {
    runner: Arc<dyn ProcessRunner>,
}

impl InstallFileeFix {
    pub fn new(runner: Arc<dyn ProcessRunner>) -> Self {
        Self { runner }
    }

    pub fn system() -> Self {
        Self::new(Arc::new(SystemProcessRunner))
    }
}

impl Fix for InstallFileeFix {
    fn title(&self) -> &str {
        "Cài đặt Filee qua winget"
    }

    fn actions(&self) -> Vec<String> {
        vec![
            "Cài đặt công cụ Filee (mã gói winget: KnifeLemon.Filee, giấy phép MIT) ở chế độ im lặng, không tự mở cửa sổ riêng, để Tool PC gọi ngầm qua filee-cli.exe."
                .to_string(),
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
        progress("Đang cài đặt Filee qua winget...");
        let out = self.runner.run(
            "winget",
            &[
                "install",
                "--id",
                "KnifeLemon.Filee",
                "-e",
                "--accept-package-agreements",
                "--accept-source-agreements",
                "--override",
                "/VERYSILENT /SUPPRESSMSGBOXES /NOLAUNCH /MERGETASKS=!startup,!desktopicon",
            ],
            INSTALL_TIMEOUT,
            cancel,
        )?;
        if out.timed_out {
            return Ok(FixResult::failed("Quá thời gian chờ khi cài Filee."));
        }
        if out.exit_code == 0 {
            Ok(FixResult::succeeded(
                "Đã cài đặt Filee thành công. Bạn có thể chọn file để chuyển đổi ngay.",
            ))
        } else {
            let detail = out.error.trim();
            Ok(FixResult::failed(if detail.is_empty() {
                format!("Cài Filee thất bại (mã thoát {}).", out.exit_code)
            } else {
                format!("Cài Filee thất bại: {detail}")
            }))
        }
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        Ok(check_status(self.runner.as_ref(), cancel).installed)
    }
}

// ---------------------------------------------------------------- Fix: Chuyển đổi file bằng Filee

pub struct FileeConvertFix {
    exe: String,
    inputs: Vec<PathBuf>,
    target_format: String,
    output_dir: Option<PathBuf>,
    quality: Option<u8>,
    conflict: FileeConflictPolicy,
    runner: Arc<dyn ProcessRunner>,
}

impl FileeConvertFix {
    pub fn build(
        exe: String,
        req: &FileeConvertRequest,
        runner: Arc<dyn ProcessRunner>,
    ) -> Result<Self, Error> {
        let inputs = validate_inputs(&req.inputs)?;
        let target_format = validate_format(&req.target_format)?;
        let output_dir = validate_output_dir(req.output_dir.as_deref())?;
        let quality = validate_quality(req.quality)?;
        Ok(Self {
            exe,
            inputs,
            target_format,
            output_dir,
            quality,
            conflict: req.conflict,
            runner,
        })
    }

    fn build_args(&self) -> Vec<String> {
        let mut args = vec![
            "convert".to_string(),
            "--to".to_string(),
            self.target_format.clone(),
            "--json".to_string(),
        ];
        if let Some(dir) = &self.output_dir {
            args.push("-o".to_string());
            args.push(dir.to_string_lossy().into_owned());
        }
        if let Some(q) = self.quality {
            args.push("--quality".to_string());
            args.push(q.to_string());
        }
        match self.conflict {
            FileeConflictPolicy::Skip => args.push("--skip".to_string()),
            FileeConflictPolicy::Overwrite => args.push("--overwrite".to_string()),
        }
        args.push("--".to_string());
        for p in &self.inputs {
            args.push(p.to_string_lossy().into_owned());
        }
        args
    }
}

impl Fix for FileeConvertFix {
    fn title(&self) -> &str {
        "Chuyển đổi file bằng Filee"
    }

    fn actions(&self) -> Vec<String> {
        let mut list = vec![format!(
            "Chuyển đổi {} mục sang định dạng '{}' bằng Filee.",
            self.inputs.len(),
            self.target_format
        )];
        if let Some(dir) = &self.output_dir {
            list.push(format!("Lưu kết quả vào thư mục: {}", dir.display()));
        } else {
            list.push("Lưu kết quả ngay cạnh file gốc.".to_string());
        }
        list.push(match self.conflict {
            FileeConflictPolicy::Skip => "Nếu file đích đã tồn tại: bỏ qua.".to_string(),
            FileeConflictPolicy::Overwrite => "Nếu file đích đã tồn tại: ghi đè.".to_string(),
        });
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
        progress(&format!(
            "Đang chuyển đổi {} mục sang {}...",
            self.inputs.len(),
            self.target_format
        ));
        let args = self.build_args();
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        logger::info(&format!(
            "Filee convert: {} mục -> {}",
            self.inputs.len(),
            self.target_format
        ));

        let out = self
            .runner
            .run(&self.exe, &arg_refs, CONVERT_TIMEOUT, cancel)?;
        if out.timed_out {
            return Ok(FixResult::failed("Quá thời gian chờ khi chuyển đổi file."));
        }

        if let Ok(parsed) = serde_json::from_str::<FileeConvertResult>(&out.output) {
            let mut msg = format!(
                "Hoàn tất: {} thành công, {} bỏ qua, {} lỗi.",
                parsed.converted, parsed.skipped, parsed.failed
            );
            let mut missing_engines: Vec<String> = parsed
                .files
                .iter()
                .flat_map(|f| f.needs_engines.iter().cloned())
                .collect();
            missing_engines.sort();
            missing_engines.dedup();
            if !missing_engines.is_empty() {
                msg.push_str(&format!(
                    " Thiếu engine tùy chọn của Filee: {} (có thể cài bằng lệnh `filee engines install <tên>` hoặc trong app Filee).",
                    missing_engines.join(", ")
                ));
            }
            if parsed.failed == 0 && out.exit_code == 0 {
                return Ok(FixResult::succeeded(msg));
            }
            if let Some(first_err) = parsed
                .files
                .iter()
                .find_map(|f| f.error.as_deref())
            {
                msg.push_str(&format!(" Chi tiết: {first_err}"));
            }
            return Ok(FixResult::failed(msg));
        }

        // Trường hợp lỗi CLI (ví dụ sai định dạng, thiếu input...) trả JSON {"error": "..."}
        if let Ok(err_val) = serde_json::from_str::<serde_json::Value>(&out.output) {
            if let Some(msg) = err_val.get("error").and_then(|v| v.as_str()) {
                return Ok(FixResult::failed(format!("Filee báo lỗi: {msg}")));
            }
        }

        if out.exit_code == 0 {
            Ok(FixResult::succeeded("Đã chuyển đổi xong."))
        } else if out.exit_code == 3 {
            Ok(FixResult::failed("Không có file nào phù hợp để chuyển đổi."))
        } else {
            let detail = if out.error.trim().is_empty() {
                out.output.trim()
            } else {
                out.error.trim()
            };
            Ok(FixResult::failed(if detail.is_empty() {
                format!("Chuyển đổi thất bại (mã thoát {}).", out.exit_code)
            } else {
                format!("Chuyển đổi thất bại: {detail}")
            }))
        }
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(true)
    }
}

// ---------------------------------------------------------------- Kiểm thử

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::ProcessOutput;
    use crate::system::test_doubles::FakeProcessRunner;

    #[test]
    fn validate_format_accepts_and_normalizes() {
        assert_eq!(validate_format(" .JPG ").unwrap(), "jpg");
        assert_eq!(validate_format("same-audio").unwrap(), "same-audio");
        assert_eq!(validate_format("webp").unwrap(), "webp");
    }

    #[test]
    fn validate_format_rejects_bad_values() {
        assert!(validate_format("").is_err());
        assert!(validate_format("-bad").is_err());
        assert!(validate_format("jpg;rm").is_err());
        assert!(validate_format(&"a".repeat(33)).is_err());
    }

    #[test]
    fn validate_inputs_rejects_empty_unc_and_over_limit() {
        assert!(validate_inputs(&[]).is_err());
        assert!(validate_inputs(&[r"\\server\share\a.png".to_string()]).is_err());
        let too_many: Vec<String> = (0..=MAX_INPUT_FILES).map(|i| format!("f{i}.txt")).collect();
        assert!(validate_inputs(&too_many).is_err());
    }

    #[test]
    fn validate_quality_checks_bounds() {
        assert_eq!(validate_quality(None).unwrap(), None);
        assert_eq!(validate_quality(Some(80)).unwrap(), Some(80));
        assert!(validate_quality(Some(0)).is_err());
        assert!(validate_quality(Some(101)).is_err());
    }

    #[test]
    fn check_status_parses_version() {
        let runner = FakeProcessRunner::ok("filee 1.4.2\n");
        let st = check_status(&runner, &CancelToken::new());
        assert!(st.installed);
        assert_eq!(st.version.as_deref(), Some("filee 1.4.2"));
    }

    #[test]
    fn check_status_handles_missing_binary() {
        let runner = FakeProcessRunner::returning(Err(Error::Other("not found".into())));
        let st = check_status(&runner, &CancelToken::new());
        assert!(!st.installed);
        assert!(st.version.is_none());
    }

    #[test]
    fn find_cli_ignores_gui_exe_and_resolves_cli_shim() {
        let root = std::env::temp_dir().join(format!(
            "pctool_filee_find_{}",
            std::process::id()
        ));
        let cli_dir = root.join("cli");
        std::fs::create_dir_all(&cli_dir).unwrap();
        // Chỉ có Filee.exe (GUI) -> tuyệt đối không được chọn.
        std::fs::write(root.join("Filee.exe"), b"gui").unwrap();
        assert_eq!(
            find_cli_in_dirs(std::slice::from_ref(&root), &[], "filee-cli.exe"),
            None
        );

        // Có filee-cli.exe bên cạnh Filee.exe và shim cli\filee.cmd trong PATH.
        let cli_exe = root.join("filee-cli.exe");
        std::fs::write(&cli_exe, b"cli").unwrap();
        std::fs::write(cli_dir.join("filee.cmd"), b"@echo off").unwrap();

        assert_eq!(
            find_cli_in_dirs(std::slice::from_ref(&root), &[], "filee-cli.exe"),
            Some(cli_exe.clone())
        );
        assert_eq!(
            find_cli_in_dirs(&[], std::slice::from_ref(&cli_dir), "filee-cli.exe"),
            Some(cli_exe)
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn install_filee_fix_runs_winget_with_exact_id() {
        let runner = Arc::new(FakeProcessRunner::ok("Successfully installed"));
        let fix = InstallFileeFix::new(runner.clone());
        let res = fix.execute(&mut |_| {}, &CancelToken::new()).unwrap();
        assert_eq!(res.outcome, crate::framework::FixOutcome::Succeeded);
        let calls = runner.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].program, "winget");
        assert!(calls[0].args.contains(&"KnifeLemon.Filee".to_string()));
        assert!(calls[0].args.contains(&"--override".to_string()));
        assert!(calls[0].args.iter().any(|a| a.contains("/NOLAUNCH")));
    }

    #[test]
    fn convert_fix_builds_safe_args_and_parses_json() {
        let dir = std::env::temp_dir().join(format!(
            "pctool_filee_test_{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.png");
        std::fs::write(&file, b"png").unwrap();

        let json_out = r#"{
            "preset": "webp",
            "target": "webp",
            "converted": 1,
            "skipped": 0,
            "failed": 0,
            "files": [
                {"source": "sample.png", "state": "done", "outputs": ["sample.webp"]}
            ]
        }"#;
        let runner = Arc::new(FakeProcessRunner::returning(Ok(ProcessOutput {
            exit_code: 0,
            output: json_out.into(),
            error: String::new(),
            timed_out: false,
        })));

        let req = FileeConvertRequest {
            inputs: vec![file.to_string_lossy().into_owned()],
            target_format: "webp".into(),
            output_dir: Some(dir.to_string_lossy().into_owned()),
            quality: Some(85),
            conflict: FileeConflictPolicy::Overwrite,
        };
        let fix = FileeConvertFix::build("filee".into(), &req, runner.clone()).unwrap();
        let res = fix.execute(&mut |_| {}, &CancelToken::new()).unwrap();
        assert_eq!(res.outcome, crate::framework::FixOutcome::Succeeded);
        assert!(res.message.contains("1 thành công"));

        let calls = runner.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].program, "filee");
        assert!(calls[0].args.contains(&"--overwrite".to_string()));
        assert!(calls[0].args.contains(&"--".to_string()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn convert_fix_reports_missing_engine() {
        let dir = std::env::temp_dir().join(format!(
            "pctool_filee_eng_test_{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("doc.docx");
        std::fs::write(&file, b"docx").unwrap();

        let json_out = r#"{
            "preset": "pdf",
            "target": "pdf",
            "converted": 0,
            "skipped": 0,
            "failed": 1,
            "files": [
                {
                    "source": "doc.docx",
                    "state": "failed",
                    "outputs": [],
                    "error": "No converter",
                    "needsEngines": ["libreoffice"]
                }
            ]
        }"#;
        let runner = Arc::new(FakeProcessRunner::returning(Ok(ProcessOutput {
            exit_code: 1,
            output: json_out.into(),
            error: String::new(),
            timed_out: false,
        })));

        let req = FileeConvertRequest {
            inputs: vec![file.to_string_lossy().into_owned()],
            target_format: "pdf".into(),
            output_dir: None,
            quality: None,
            conflict: FileeConflictPolicy::Skip,
        };
        let fix = FileeConvertFix::build("filee".into(), &req, runner).unwrap();
        let res = fix.execute(&mut |_| {}, &CancelToken::new()).unwrap();
        assert_eq!(res.outcome, crate::framework::FixOutcome::Failed);
        assert!(res.message.contains("libreoffice"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
