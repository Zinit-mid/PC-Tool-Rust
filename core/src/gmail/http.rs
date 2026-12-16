//! Gọi Gmail REST API và Google OAuth2 qua `curl.exe` có sẵn của Windows (không thêm crate mạng).
//! Header Authorization đi qua `-K -` (stdin) nên không lộ token trong danh sách tiến trình.

use std::io::Write;
use std::process::{Command, Stdio};

use crate::framework::{CancelToken, Error};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const ALLOWED_PREFIXES: &[&str] = &[
    "https://gmail.googleapis.com/",
    "https://oauth2.googleapis.com/",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResp {
    pub status: u16,
    pub body: String,
}

pub trait GmailHttp: Send + Sync {
    fn request(
        &self,
        method: &str,
        url: &str,
        bearer: Option<&str>,
        body: Option<&str>,
        content_type: Option<&str>,
        cancel: &CancelToken,
    ) -> Result<HttpResp, Error>;
}

pub fn validate_url(url: &str) -> Result<(), Error> {
    if !ALLOWED_PREFIXES.iter().any(|p| url.starts_with(p)) {
        return Err(Error::other(
            "URL không thuộc máy chủ Google/Gmail cho phép.",
        ));
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(Error::other("URL chứa ký tự không hợp lệ."));
    }
    Ok(())
}

/// Mã hóa chuỗi cho query/form UTF-8 (RFC 3986).
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push('%');
                out.push(hex_nibble(b >> 4));
                out.push(hex_nibble(b & 0x0f));
            }
        }
    }
    out
}

fn hex_nibble(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'A' + (n - 10)) as char,
        _ => '0',
    }
}

/// Gọi Google API qua `curl.exe` (có sẵn trên Windows 10/11).
#[derive(Debug, Default, Clone)]
pub struct CurlGmailHttp;

impl GmailHttp for CurlGmailHttp {
    fn request(
        &self,
        method: &str,
        url: &str,
        bearer: Option<&str>,
        body: Option<&str>,
        content_type: Option<&str>,
        cancel: &CancelToken,
    ) -> Result<HttpResp, Error> {
        cancel.check()?;
        validate_url(url)?;

        let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
        let mut cmd = Command::new(curl);
        cmd.args([
            "-sS",
            "--ipv4",
            "--max-time",
            "30",
            "-X",
            method,
            "-w",
            "\n%{http_code}",
            "-K",
            "-",
        ]);
        if let Some(ct) = content_type {
            cmd.args(["-H", &format!("Content-Type: {ct}")]);
        }
        if let Some(b) = body {
            cmd.args(["--data-raw", b]);
        }
        cmd.arg(url);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let mut child = cmd
            .spawn()
            .map_err(|e| Error::other(format!("Không chạy được curl để gọi Gmail API: {e}")))?;

        if let Some(mut stdin) = child.stdin.take() {
            if let Some(tok) = bearer {
                let clean = tok.trim();
                if clean.chars().any(char::is_control) {
                    return Err(Error::other("Access token chứa ký tự không hợp lệ."));
                }
                let _ = writeln!(stdin, "header = \"Authorization: Bearer {clean}\"");
            }
        }

        let output = child
            .wait_with_output()
            .map_err(|e| Error::other(format!("Lỗi khi chờ phản hồi Gmail API: {e}")))?;
        cancel.check()?;

        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(Error::other(format!(
                "Không kết nối được Gmail API: {}",
                err.trim()
            )));
        }
        let raw = String::from_utf8_lossy(&output.stdout);
        let (resp_body, code_str) = raw.rsplit_once('\n').unwrap_or(("", raw.trim()));
        let status: u16 = code_str.trim().parse().unwrap_or(0);
        Ok(HttpResp {
            status,
            body: resp_body.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_validation_allows_only_google() {
        assert!(validate_url("https://gmail.googleapis.com/gmail/v1/users/me/profile").is_ok());
        assert!(validate_url("https://oauth2.googleapis.com/token").is_ok());
        assert!(validate_url("https://evil.example.com/token").is_err());
        assert!(validate_url("https://gmail.googleapis.com/a b").is_err());
    }

    #[test]
    fn url_encode_handles_spaces_and_symbols() {
        assert_eq!(url_encode("a b+c@d.com"), "a%20b%2Bc%40d.com");
    }
}
