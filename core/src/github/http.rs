//! Gọi GitHub REST API qua `curl.exe` có sẵn trên Windows.
//!
//! - Không ghép chuỗi shell: truyền tham số riêng lẻ.
//! - Không đưa token vào dòng lệnh (tránh lộ qua Task Manager): truyền header `Authorization`
//!   qua chuẩn đầu vào (`-K -`).
//! - Chỉ cho phép gọi `https://api.github.com/...`.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::framework::{CancelToken, Error};
use crate::system::process::windows_path;

pub const API_BASE: &str = "https://api.github.com";
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const DRAIN_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// Giao diện gọi GitHub API (bản thật dùng `curl.exe`, kiểm thử dùng bản giả).
pub trait GitHubHttp: Send + Sync {
    fn request(
        &self,
        method: &str,
        url: &str,
        token: &str,
        cancel: &CancelToken,
    ) -> Result<HttpResponse, Error>;
}

/// Kiểm tra URL hợp lệ: bắt buộc `https://api.github.com/...`, không chứa khoảng trắng hay ký tự điều khiển.
pub fn validate_api_url(url: &str) -> Result<(), Error> {
    if url.len() > 2048 || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(Error::Other("URL GitHub API không hợp lệ.".to_string()));
    }
    if !url.starts_with("https://api.github.com/") {
        return Err(Error::Other(
            "Chỉ cho phép gọi địa chỉ https://api.github.com/.".to_string(),
        ));
    }
    Ok(())
}

/// Kiểm tra token không rỗng và không chứa ký tự xuống dòng/điều khiển (tránh tiêm cấu hình curl `-K -`).
pub fn validate_token(token: &str) -> Result<&str, Error> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Err(Error::Other("Vui lòng nhập GitHub Token.".to_string()));
    }
    if trimmed.len() > 512
        || trimmed
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '\\')
    {
        return Err(Error::Other(
            "GitHub Token chứa ký tự không hợp lệ.".to_string(),
        ));
    }
    Ok(trimmed)
}

#[derive(Debug, Default, Clone, Copy)]
pub struct CurlGitHubHttp;

impl GitHubHttp for CurlGitHubHttp {
    fn request(
        &self,
        method: &str,
        url: &str,
        token: &str,
        cancel: &CancelToken,
    ) -> Result<HttpResponse, Error> {
        cancel.check()?;
        validate_api_url(url)?;
        let token = validate_token(token)?;
        let method = match method {
            "GET" | "DELETE" => method,
            _ => {
                return Err(Error::Other(format!(
                    "Phương thức HTTP không được hỗ trợ: {method}"
                )));
            }
        };

        let curl_bin = if cfg!(windows) {
            windows_path(r"System32\curl.exe")
                .to_string_lossy()
                .into_owned()
        } else {
            "curl".to_string()
        };

        let mut cmd = Command::new(&curl_bin);
        cmd.args([
            "--silent",
            "--show-error",
            "--max-time",
            "25",
            "--connect-timeout",
            "10",
            "-X",
            method,
            "-K",
            "-",
            "-w",
            "\n%{http_code}",
            url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| Error::Other(format!("Không chạy được curl.exe: {e}")))?;

        // Ghi header qua stdin (-K -) rồi đóng stdin ngay để curl bắt đầu chạy.
        if let Some(mut stdin) = child.stdin.take() {
            let cfg = format!(
                "header = \"Authorization: Bearer {token}\"\n\
                 header = \"Accept: application/vnd.github+json\"\n\
                 header = \"X-GitHub-Api-Version: 2022-11-28\"\n\
                 header = \"User-Agent: PCTool-Rust\"\n"
            );
            let _ = stdin.write_all(cfg.as_bytes());
        }

        let stdout_rx = spawn_reader(child.stdout.take());
        let stderr_rx = spawn_reader(child.stderr.take());

        let started = Instant::now();
        let exit_status = loop {
            if cancel.is_cancelled() {
                kill_child(&mut child);
                return Err(Error::Cancelled);
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if started.elapsed() >= HTTP_TIMEOUT {
                        kill_child(&mut child);
                        return Err(Error::Other(
                            "Quá thời gian chờ phản hồi từ GitHub API.".to_string(),
                        ));
                    }
                    thread::sleep(POLL_INTERVAL);
                }
                Err(e) => {
                    kill_child(&mut child);
                    return Err(Error::Other(format!("Lỗi khi chờ curl.exe: {e}")));
                }
            }
        };

        let raw_out = stdout_rx
            .recv_timeout(DRAIN_WAIT)
            .unwrap_or_default();
        let raw_err = stderr_rx
            .recv_timeout(DRAIN_WAIT)
            .unwrap_or_default();

        if !exit_status.success() && raw_out.trim().is_empty() {
            let err_msg = raw_err.trim();
            return Err(Error::Other(if err_msg.is_empty() {
                format!("curl.exe thoát với mã lỗi {:?}.", exit_status.code())
            } else {
                format!("Lỗi kết nối GitHub: {err_msg}")
            }));
        }

        parse_curl_output(&raw_out)
    }
}

fn parse_curl_output(raw: &str) -> Result<HttpResponse, Error> {
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    let (body, code_str) = match trimmed.rfind('\n') {
        Some(pos) => (&trimmed[..pos], trimmed[pos + 1..].trim()),
        None => ("", trimmed.trim()),
    };
    let status: u16 = code_str.parse().map_err(|_| {
        Error::Other("Không đọc được mã trạng thái HTTP từ phản hồi GitHub.".to_string())
    })?;
    Ok(HttpResponse {
        status,
        body: body.to_string(),
    })
}

fn spawn_reader(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = pipe {
            let _ = r.read_to_end(&mut buf);
        }
        let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
    });
    rx
}

fn kill_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_validation_only_allows_api_github_com() {
        assert!(validate_api_url("https://api.github.com/user/repos").is_ok());
        assert!(validate_api_url("http://api.github.com/user/repos").is_err());
        assert!(validate_api_url("https://evil.com/user/repos").is_err());
        assert!(validate_api_url("https://api.github.com/user/repos\nfoo").is_err());
    }

    #[test]
    fn token_validation_rejects_control_chars_and_quotes() {
        assert!(validate_token("github_pat_12345_ABC").is_ok());
        assert!(validate_token("   ").is_err());
        assert!(validate_token("abc\ndef").is_err());
        assert!(validate_token("abc\"def").is_err());
    }

    #[test]
    fn parse_curl_output_splits_body_and_status() {
        let resp = parse_curl_output("{\"ok\":true}\n200\n").unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, "{\"ok\":true}");

        let empty = parse_curl_output("\n204").unwrap();
        assert_eq!(empty.status, 204);
        assert_eq!(empty.body, "");
    }
}
