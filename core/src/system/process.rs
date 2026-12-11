//! Chạy một chương trình với danh sách tham số RIÊNG TỪNG CÁI (không ghép chuỗi lệnh, không qua shell).
//! Viết lại từ PCTool.Core/AppInstaller/ProcessRunner.cs.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::framework::{CancelToken, Error};

/// Kết quả chạy một chương trình.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessOutput {
    pub exit_code: i32,
    pub output: String,
    pub error: String,
    /// Bị dừng vì quá thời gian chờ (khi đó `exit_code` là -1).
    pub timed_out: bool,
}

/// Mã thoát khi bị dừng vì quá giờ hoặc không có mã thoát (giống bản C#).
pub const NO_EXIT_CODE: i32 = -1;

/// Cách chạy chương trình ngoài. Bản thật là [`SystemProcessRunner`], kiểm thử dùng bản giả.
pub trait ProcessRunner: Send + Sync {
    /// - `Ok` cả khi chương trình thoát với mã khác 0.
    /// - Quá `timeout`: dừng cả cây tiến trình, trả `Ok` với `timed_out = true`, mã -1.
    /// - Người dùng bấm dừng: dừng cả cây tiến trình, trả `Err(Error::Cancelled)`.
    /// - Không khởi động được: `Err(Error::Other)`.
    fn run(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
        cancel: &CancelToken,
    ) -> Result<ProcessOutput, Error>;

    /// Giống [`ProcessRunner::run`] nhưng chạy với thư mục làm việc `dir`
    /// (ví dụ `icacls /save` cần đứng ở thư mục cha để ghi tên tương đối).
    fn run_in(
        &self,
        program: &str,
        args: &[&str],
        dir: &Path,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> Result<ProcessOutput, Error>;
}

/// Chạy chương trình thật, ẩn cửa sổ, đọc stdout/stderr dạng UTF-8.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemProcessRunner;

/// Bao lâu kiểm tra một lần xem chương trình đã thoát / người dùng đã bấm dừng chưa.
const POLL_INTERVAL: Duration = Duration::from_millis(20);
/// Sau khi chương trình thoát, chờ tối đa bấy nhiêu để đọc nốt đầu ra. Nếu chương trình
/// để lại tiến trình con còn giữ ống dẫn thì không bị treo mãi.
const DRAIN_WAIT: Duration = Duration::from_secs(5);

impl ProcessRunner for SystemProcessRunner {
    fn run(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
        cancel: &CancelToken,
    ) -> Result<ProcessOutput, Error> {
        run_command(program, args, None, timeout, cancel)
    }

    fn run_in(
        &self,
        program: &str,
        args: &[&str],
        dir: &Path,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> Result<ProcessOutput, Error> {
        run_command(program, args, Some(dir), timeout, cancel)
    }
}

fn run_command(
    program: &str,
    args: &[&str],
    dir: Option<&Path>,
    timeout: Duration,
    cancel: &CancelToken,
) -> Result<ProcessOutput, Error> {
    cancel.check()?;

    let mut command = Command::new(program);
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Chế độ máy yếu: chương trình phụ nặng chạy ưu tiên thấp để máy và giao diện vẫn mượt.
    let low = crate::perf::low_priority_children() && is_heavy_helper(program);
    if low && program_stem(program) == "tesseract" {
        // Tesseract 1 luồng (mặc định nó dùng mọi nhân CPU).
        command.env("OMP_THREAD_LIMIT", "1");
    }
    set_creation_flags(&mut command, low);

    let mut child = command
        .spawn()
        .map_err(|e| Error::other(format!("Không khởi động được {program}: {e}")))?;
    if low {
        crate::perf::win::set_eco_qos(&child);
    }

    let stdout = read_in_background(child.stdout.take());
    let stderr = read_in_background(child.stderr.take());
    let started = Instant::now();

    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Ok(ProcessOutput {
                    exit_code: status.code().unwrap_or(NO_EXIT_CODE),
                    output: collect(&stdout),
                    error: collect(&stderr),
                    timed_out: false,
                });
            }
            Ok(None) => {}
            Err(e) => {
                kill_tree(&mut child);
                return Err(Error::other(format!("Lỗi khi chờ {program}: {e}")));
            }
        }
        if cancel.is_cancelled() {
            kill_tree(&mut child);
            return Err(Error::Cancelled);
        }
        if started.elapsed() >= timeout {
            kill_tree(&mut child);
            return Ok(ProcessOutput {
                exit_code: NO_EXIT_CODE,
                output: String::new(),
                error: format!("Quá thời gian chờ ({} giây).", timeout.as_secs()),
                timed_out: true,
            });
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// Đường dẫn đầy đủ tới một chương trình trong thư mục Windows (ví dụ `System32\taskkill.exe`),
/// để không bị chương trình giả mạo cùng tên trong PATH hay thư mục hiện tại chạy thay.
pub fn windows_path(relative: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join(relative)
}

fn read_in_background<R: Read + Send + 'static>(pipe: Option<R>) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    if let Some(mut pipe) = pipe {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            let _ = tx.send(String::from_utf8_lossy(&bytes).into_owned());
        });
    }
    rx
}

fn collect(rx: &mpsc::Receiver<String>) -> String {
    rx.recv_timeout(DRAIN_WAIT).unwrap_or_default()
}

/// Tên chương trình không có thư mục và đuôi, chữ thường: `C:\x\FFmpeg.EXE` → `ffmpeg`.
fn program_stem(program: &str) -> String {
    let name = program.rsplit(['\\', '/']).next().unwrap_or(program);
    let name = name.to_ascii_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_string()
}

/// Chương trình phụ nặng (giống danh sách của bản C#): khi Chế độ máy yếu bật thì chạy ưu tiên
/// "dưới bình thường". DISM / robocopy / oscdimg do PowerShell gọi tự thừa hưởng ưu tiên này.
/// Không hạ các lệnh nhỏ (taskkill, icacls...) hay curl đo mạng.
pub fn is_heavy_helper(program: &str) -> bool {
    matches!(
        program_stem(program).as_str(),
        "ffmpeg"
            | "ffprobe"
            | "tesseract"
            | "powershell"
            | "pwsh"
            | "dism"
            | "robocopy"
            | "oscdimg"
    )
}

#[cfg(windows)]
fn set_creation_flags(command: &mut Command, low_priority: bool) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    command.creation_flags(if low_priority {
        CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS
    } else {
        CREATE_NO_WINDOW
    });
}

#[cfg(not(windows))]
fn set_creation_flags(_command: &mut Command, _low_priority: bool) {}

#[cfg(windows)]
fn hide_window(command: &mut Command) {
    set_creation_flags(command, false);
}

/// Dừng chương trình và các tiến trình con của nó (giống `Kill(entireProcessTree: true)`).
fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        let mut taskkill = Command::new(windows_path(r"System32\taskkill.exe"));
        taskkill
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        hide_window(&mut taskkill);
        let _ = taskkill.status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn already_cancelled_does_not_start_the_program() {
        let cancel = CancelToken::new();
        cancel.cancel();
        let r = SystemProcessRunner.run(
            "chuong-trinh-khong-ton-tai",
            &[],
            Duration::from_secs(5),
            &cancel,
        );
        assert_eq!(r, Err(Error::Cancelled));
    }

    #[test]
    fn missing_program_is_an_error_naming_it() {
        let r = SystemProcessRunner.run(
            "chuong-trinh-khong-ton-tai-123",
            &[],
            Duration::from_secs(5),
            &CancelToken::new(),
        );
        match r {
            Err(Error::Other(msg)) => assert!(msg.contains("chuong-trinh-khong-ton-tai-123")),
            other => panic!("kết quả lạ: {other:?}"),
        }
    }

    #[test]
    fn run_in_uses_the_given_working_directory() {
        // Thư mục mã nguồn: không có tên rút gọn kiểu RUNNER~1 như thư mục tạm.
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        #[cfg(windows)]
        let r = SystemProcessRunner.run_in(
            &windows_path(r"System32\cmd.exe").to_string_lossy(),
            &["/c", "cd"],
            &dir,
            Duration::from_secs(30),
            &CancelToken::new(),
        );
        #[cfg(not(windows))]
        let r = SystemProcessRunner.run_in(
            "pwd",
            &[],
            &dir,
            Duration::from_secs(30),
            &CancelToken::new(),
        );
        let out = r.unwrap();
        assert_eq!(out.exit_code, 0);
        let shown = out.output.trim().to_lowercase();
        assert_eq!(shown, dir.to_string_lossy().to_lowercase());
    }

    #[test]
    fn heavy_helpers_are_recognised_by_name_only() {
        assert!(is_heavy_helper(r"C:\ffmpeg\bin\FFmpeg.EXE"));
        assert!(is_heavy_helper(
            r"C:\Program Files\Tesseract-OCR\tesseract.exe"
        ));
        assert!(is_heavy_helper("powershell.exe"));
        assert!(is_heavy_helper("/usr/bin/ffprobe"));
        assert!(!is_heavy_helper(r"C:\Windows\System32\taskkill.exe"));
        assert!(!is_heavy_helper("curl.exe"));
        assert!(!is_heavy_helper(r"C:\ffmpeg-tools\x.exe"));
        assert_eq!(program_stem(r"C:\A\Tesseract.exe"), "tesseract");
    }

    #[test]
    fn windows_path_is_under_system_root() {
        let p = windows_path(r"System32\taskkill.exe");
        assert!(p.is_absolute() || cfg!(not(windows)), "{p:?}");
        assert!(p.to_string_lossy().ends_with(r"System32\taskkill.exe"));
    }

    // Chương trình mẫu cho mỗi hệ điều hành: (chương trình, tham số) để ngủ thật lâu.
    #[cfg(windows)]
    fn sleeper() -> (String, Vec<&'static str>) {
        (
            windows_path(r"System32\WindowsPowerShell\v1.0\powershell.exe")
                .to_string_lossy()
                .into_owned(),
            vec![
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 30",
            ],
        )
    }

    #[cfg(not(windows))]
    fn sleeper() -> (String, Vec<&'static str>) {
        ("sleep".into(), vec!["30"])
    }

    #[test]
    fn timeout_stops_the_program_and_reports_it() {
        let (program, args) = sleeper();
        let started = Instant::now();

        let r = SystemProcessRunner
            .run(&program, &args, Duration::from_secs(1), &CancelToken::new())
            .unwrap();

        assert!(r.timed_out);
        assert_eq!(r.exit_code, NO_EXIT_CODE);
        assert!(r.error.contains("Quá thời gian chờ"), "{}", r.error);
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn cancel_while_running_stops_the_program() {
        let (program, args) = sleeper();
        let cancel = CancelToken::new();
        let c2 = cancel.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            c2.cancel();
        });
        let started = Instant::now();

        let r = SystemProcessRunner.run(&program, &args, Duration::from_secs(60), &cancel);

        assert_eq!(r, Err(Error::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[cfg(windows)]
    #[test]
    fn runs_real_program_and_reads_output() {
        let r = SystemProcessRunner
            .run(
                &windows_path(r"System32\whoami.exe").to_string_lossy(),
                &[],
                Duration::from_secs(30),
                &CancelToken::new(),
            )
            .unwrap();
        assert_eq!(r.exit_code, 0, "{r:?}");
        assert!(!r.output.trim().is_empty());
        assert!(!r.timed_out);
    }

    /// Chế độ máy yếu: PowerShell chạy ưu tiên "dưới bình thường"; tắt thì về bình thường.
    #[cfg(windows)]
    #[test]
    fn low_end_mode_lowers_helper_priority() {
        use crate::perf::{WorkPlan, set_plan};
        let ps = windows_path(r"System32\WindowsPowerShell\v1.0\powershell.exe")
            .to_string_lossy()
            .into_owned();
        let ask = || {
            SystemProcessRunner
                .run(
                    &ps,
                    &[
                        "-NoProfile",
                        "-NonInteractive",
                        "-Command",
                        "(Get-Process -Id $PID).PriorityClass",
                    ],
                    Duration::from_secs(60),
                    &CancelToken::new(),
                )
                .unwrap()
                .output
                .trim()
                .to_string()
        };
        set_plan(WorkPlan {
            low_end: true,
            low_priority_children: true,
            ..WorkPlan::FALLBACK
        });
        let low = ask();
        set_plan(WorkPlan::FALLBACK);
        let normal = ask();
        // Tiến trình con thừa hưởng ưu tiên của tiến trình test: máy CI có thể đã chạy sẵn ở
        // mức "BelowNormal", khi đó lần chạy thường cũng ra BelowNormal. Chỉ cần lần chạy ở
        // Chế độ máy yếu không cao hơn "BelowNormal", và lần thường không thấp hơn nó.
        assert!(
            matches!(low.as_str(), "BelowNormal" | "Idle"),
            "máy yếu: {low}"
        );
        if normal == "Normal" {
            assert_eq!(low, "BelowNormal");
        } else {
            assert!(
                matches!(normal.as_str(), "BelowNormal" | "Idle"),
                "thường: {normal}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn exit_code_is_returned() {
        let r = SystemProcessRunner
            .run(
                &windows_path(r"System32\WindowsPowerShell\v1.0\powershell.exe").to_string_lossy(),
                &["-NoProfile", "-NonInteractive", "-Command", "exit 3"],
                Duration::from_secs(60),
                &CancelToken::new(),
            )
            .unwrap();
        assert_eq!(r.exit_code, 3);
    }

    #[cfg(not(windows))]
    #[test]
    fn arguments_are_passed_one_by_one_without_a_shell() {
        let tricky = "a; rm -rf /tmp/x && $(whoami) `id` | cat > f";
        let r = SystemProcessRunner
            .run(
                "printf",
                &["%s|%s", tricky, "hai từ"],
                Duration::from_secs(10),
                &CancelToken::new(),
            )
            .unwrap();
        assert_eq!(r.exit_code, 0);
        assert_eq!(r.output, format!("{tricky}|hai từ"));
    }

    #[cfg(not(windows))]
    #[test]
    fn exit_code_and_stderr_are_returned() {
        let r = SystemProcessRunner
            .run(
                "sh",
                &["-c", "echo lỗi >&2; exit 3"],
                Duration::from_secs(10),
                &CancelToken::new(),
            )
            .unwrap();
        assert_eq!(r.exit_code, 3);
        assert_eq!(r.error.trim(), "lỗi");
    }
}
