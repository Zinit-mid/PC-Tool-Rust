//! Chạy một đoạn PowerShell (Windows PowerShell 5.1 có sẵn trên mọi máy Win 10/11), ẩn cửa sổ.
//! Viết lại từ PCTool.Core/Windows/PowerShellRunner.cs và ScriptRunner.cs.
//!
//! Đoạn lệnh được gửi bằng `-EncodedCommand` (Base64 của UTF-16LE) nên không phải lo dấu nháy hay
//! tiếng Việt. Quy tắc: KHÔNG ghép chuỗi người dùng nhập vào đoạn lệnh. Nếu buộc phải đưa một giá trị
//! vào (như mô tả điểm khôi phục), phải lọc ký tự trước như `RestorePointService::sanitize`.

use std::sync::Arc;
use std::time::Duration;

use super::process::{ProcessOutput, ProcessRunner, SystemProcessRunner, windows_path};
use crate::framework::{CancelToken, Error};

/// Kết quả chạy một đoạn PowerShell.
pub type PowerShellOutput = ProcessOutput;

/// Cách chạy một đoạn PowerShell. Bản thật là [`PowerShellRunner`]; kiểm thử dùng một hàm giả
/// `|script, cancel| -> Result<PowerShellOutput, Error>`.
pub trait ScriptRunner: Send + Sync {
    /// `Err(Error::Cancelled)` khi người dùng dừng; `Err(Error::Other)` khi không chạy được hoặc quá giờ.
    fn run(&self, script: &str, cancel: &CancelToken) -> Result<PowerShellOutput, Error>;
}

impl<F> ScriptRunner for F
where
    F: Fn(&str, &CancelToken) -> Result<PowerShellOutput, Error> + Send + Sync,
{
    fn run(&self, script: &str, cancel: &CancelToken) -> Result<PowerShellOutput, Error> {
        self(script, cancel)
    }
}

/// Giới hạn độ dài dòng lệnh của Windows là 32.767 ký tự; chừa chỗ cho đường dẫn và các cờ.
pub const MAX_ENCODED_LEN: usize = 32_000;

/// Dòng đầu thêm vào mọi đoạn lệnh: buộc PowerShell in ra dạng UTF-8 (mặc định là bảng mã cũ
/// của console, làm vỡ dấu tiếng Việt khi đọc). Bọc try để máy lạ không lỗi thì vẫn chạy tiếp.
pub const UTF8_PRELUDE: &str =
    "try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false } catch { }\n";

pub struct PowerShellRunner {
    process: Arc<dyn ProcessRunner>,
    timeout: Duration,
}

impl Default for PowerShellRunner {
    fn default() -> Self {
        Self::new(Self::DEFAULT_TIMEOUT)
    }
}

impl PowerShellRunner {
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(90);

    /// Bộ chạy thật, dừng đoạn lệnh nếu chạy quá `timeout`.
    pub fn new(timeout: Duration) -> Self {
        Self::with_process_runner(Arc::new(SystemProcessRunner), timeout)
    }

    /// Dùng cho kiểm thử: truyền bộ chạy tiến trình giả.
    pub fn with_process_runner(process: Arc<dyn ProcessRunner>, timeout: Duration) -> Self {
        Self { process, timeout }
    }

    /// Đường dẫn đầy đủ tới Windows PowerShell 5.1 (không dựa vào PATH).
    pub fn executable() -> String {
        windows_path(r"System32\WindowsPowerShell\v1.0\powershell.exe")
            .to_string_lossy()
            .into_owned()
    }

    /// Base64 của chuỗi mã hóa UTF-16LE, đúng dạng `-EncodedCommand` cần.
    pub fn encode(script: &str) -> String {
        let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        base64(&bytes)
    }

    /// Danh sách tham số cho powershell.exe (từng tham số riêng, không qua shell).
    pub fn build_args(script: &str) -> Result<Vec<String>, Error> {
        let encoded = Self::encode(&format!("{UTF8_PRELUDE}{script}"));
        if encoded.len() > MAX_ENCODED_LEN {
            return Err(Error::other(format!(
                "Đoạn lệnh PowerShell quá dài ({} ký tự sau khi mã hóa, tối đa {MAX_ENCODED_LEN}).",
                encoded.len()
            )));
        }
        Ok([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
        ]
        .into_iter()
        .map(String::from)
        .chain([encoded])
        .collect())
    }
}

impl ScriptRunner for PowerShellRunner {
    fn run(&self, script: &str, cancel: &CancelToken) -> Result<PowerShellOutput, Error> {
        let args = Self::build_args(script)?;
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let result = self
            .process
            .run(&Self::executable(), &arg_refs, self.timeout, cancel)?;
        if result.timed_out {
            return Err(Error::other(format!(
                "PowerShell chạy quá {} giây nên đã bị dừng.",
                self.timeout.as_secs()
            )));
        }
        Ok(result)
    }
}

/// Mã hóa Base64 chuẩn (có dấu `=` đệm). Tự viết để không phải thêm thư viện.
pub(crate) fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::test_doubles::FakeProcessRunner;

    fn runner_with(fake: Arc<FakeProcessRunner>) -> PowerShellRunner {
        PowerShellRunner::with_process_runner(fake, Duration::from_secs(42))
    }

    #[test]
    fn base64_matches_standard_vectors() {
        for (input, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), expected, "{input:?}");
        }
    }

    #[test]
    fn encode_is_base64_of_utf16le() {
        assert_eq!(
            PowerShellRunner::encode("Get-Date"),
            "RwBlAHQALQBEAGEAdABlAA=="
        );
        assert_eq!(
            PowerShellRunner::encode("Xin chào 'a\"b'"),
            "WABpAG4AIABjAGgA4ABvACAAJwBhACIAYgAnAA=="
        );
    }

    #[test]
    fn build_args_uses_fixed_flags_and_encoded_command_last() {
        let args = PowerShellRunner::build_args("Get-Date").unwrap();
        assert_eq!(
            &args[..6],
            [
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-EncodedCommand"
            ]
        );
        assert_eq!(args.len(), 7);
        assert_eq!(
            args[6],
            PowerShellRunner::encode(&format!("{UTF8_PRELUDE}Get-Date"))
        );
    }

    #[test]
    fn script_text_never_appears_raw_on_the_command_line() {
        let script = "Write-Output 'x'; Remove-Item C:\\ -Recurse; & calc.exe";
        let args = PowerShellRunner::build_args(script).unwrap();
        for a in &args {
            for bad in ["Remove-Item", ";", "&", "'", " "] {
                assert!(!a.contains(bad), "tham số {a:?} chứa {bad:?}");
            }
        }
    }

    #[test]
    fn too_long_script_is_rejected_without_starting_powershell() {
        let fake = Arc::new(FakeProcessRunner::ok(""));
        let runner = runner_with(fake.clone());

        let r = runner.run(&"a".repeat(20_000), &CancelToken::new());

        assert!(matches!(r, Err(Error::Other(m)) if m.contains("quá dài")));
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn executable_is_full_path_to_windows_powershell() {
        let exe = PowerShellRunner::executable();
        assert!(
            exe.ends_with(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
            "{exe}"
        );
        assert_ne!(exe, "powershell.exe");
    }

    #[test]
    fn run_passes_executable_args_and_timeout_to_process_runner() {
        let fake = Arc::new(FakeProcessRunner::ok("kết quả"));
        let runner = runner_with(fake.clone());

        let r = runner.run("Get-Date", &CancelToken::new()).unwrap();

        assert_eq!(r.output, "kết quả");
        let calls = fake.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].program, PowerShellRunner::executable());
        assert_eq!(
            calls[0].args,
            PowerShellRunner::build_args("Get-Date").unwrap()
        );
        assert_eq!(calls[0].timeout, Duration::from_secs(42));
    }

    #[test]
    fn non_zero_exit_code_is_returned_not_an_error() {
        let fake = Arc::new(FakeProcessRunner::returning(Ok(ProcessOutput {
            exit_code: 1,
            output: String::new(),
            error: "lỗi".into(),
            timed_out: false,
        })));

        let r = runner_with(fake).run("x", &CancelToken::new()).unwrap();

        assert_eq!(r.exit_code, 1);
        assert_eq!(r.error, "lỗi");
    }

    #[test]
    fn timeout_becomes_an_error_with_seconds() {
        let fake = Arc::new(FakeProcessRunner::returning(Ok(ProcessOutput {
            exit_code: -1,
            output: String::new(),
            error: String::new(),
            timed_out: true,
        })));

        let r = runner_with(fake).run("x", &CancelToken::new());

        assert!(matches!(r, Err(Error::Other(m)) if m.contains("42 giây")));
    }

    #[test]
    fn cancellation_propagates() {
        let fake = Arc::new(FakeProcessRunner::returning(Err(Error::Cancelled)));
        assert_eq!(
            runner_with(fake).run("x", &CancelToken::new()),
            Err(Error::Cancelled)
        );
    }

    #[test]
    fn closure_can_be_used_as_script_runner() {
        fn takes(r: &dyn ScriptRunner) -> String {
            r.run("abc", &CancelToken::new()).unwrap().output
        }
        let fake = |script: &str, _: &CancelToken| {
            Ok(PowerShellOutput {
                exit_code: 0,
                output: script.to_uppercase(),
                error: String::new(),
                timed_out: false,
            })
        };
        assert_eq!(takes(&fake), "ABC");
    }

    // ---- Chạy PowerShell thật: chỉ trên Windows (CI windows-latest). ----

    #[cfg(windows)]
    fn real() -> PowerShellRunner {
        PowerShellRunner::new(Duration::from_secs(60))
    }

    #[cfg(windows)]
    #[test]
    fn real_powershell_keeps_vietnamese_and_quotes() {
        let r = real()
            .run(
                "Write-Output 'Xin chào thế giới: \"a\" $b `c ; & |'",
                &CancelToken::new(),
            )
            .unwrap();
        assert_eq!(r.exit_code, 0, "{r:?}");
        assert_eq!(r.output.trim(), "Xin chào thế giới: \"a\" $b `c ; & |");
    }

    #[cfg(windows)]
    #[test]
    fn real_powershell_returns_exit_code_and_stderr() {
        let r = real()
            .run(
                "[Console]::Error.WriteLine('lỗi tiếng Việt'); exit 5",
                &CancelToken::new(),
            )
            .unwrap();
        assert_eq!(r.exit_code, 5, "{r:?}");
        assert!(r.error.contains("lỗi tiếng Việt"), "{r:?}");
    }

    #[cfg(windows)]
    #[test]
    fn real_powershell_timeout_is_an_error() {
        let started = std::time::Instant::now();
        let r = PowerShellRunner::new(Duration::from_secs(2))
            .run("Start-Sleep -Seconds 60", &CancelToken::new());
        assert!(matches!(r, Err(Error::Other(m)) if m.contains("2 giây")));
        assert!(started.elapsed() < Duration::from_secs(30));
    }
}
