//! Xác thực Gmail bằng OAuth2 (loopback 127.0.0.1) và lưu refresh_token mã hóa DPAPI.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::http::{GmailHttp, url_encode};
use crate::framework::{CancelToken, Error, paths};
use crate::vault::dpapi::{DpapiSecretStore, SecretStore};

/// Scope đầy đủ để đọc, chuyển vào Thùng rác và dọn sạch Thùng rác Gmail.
pub const GMAIL_SCOPE: &str = "https://mail.google.com/";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const PROFILE_URL: &str = "https://gmail.googleapis.com/gmail/v1/users/me/profile";
const OAUTH_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GmailCredentials {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
    pub email: String,
}

pub fn default_store() -> DpapiSecretStore {
    DpapiSecretStore::at(paths::gmail_token_file())
}

pub fn save_credentials(store: &dyn SecretStore, creds: &GmailCredentials) -> Result<(), Error> {
    let json = serde_json::to_string(creds)
        .map_err(|e| Error::other(format!("Không mã hóa được thông tin Gmail: {e}")))?;
    store.save_secret(&json)
}

pub fn load_credentials(store: &dyn SecretStore) -> Result<Option<GmailCredentials>, Error> {
    let Some(raw) = store.load_secret()? else {
        return Ok(None);
    };
    let creds: GmailCredentials = serde_json::from_str(&raw)
        .map_err(|_| Error::other("Dữ liệu đăng nhập Gmail bị hỏng. Hãy đăng nhập lại."))?;
    Ok(Some(creds))
}

pub fn delete_credentials(store: &dyn SecretStore) -> Result<(), Error> {
    store.delete_secret()
}

/// Đổi `refresh_token` lấy `access_token` ngắn hạn.
pub fn fetch_access_token(
    http: &dyn GmailHttp,
    creds: &GmailCredentials,
    cancel: &CancelToken,
) -> Result<String, Error> {
    let form = format!(
        "client_id={}&client_secret={}&refresh_token={}&grant_type=refresh_token",
        url_encode(&creds.client_id),
        url_encode(&creds.client_secret),
        url_encode(&creds.refresh_token),
    );
    let resp = http.request(
        "POST",
        TOKEN_URL,
        None,
        Some(&form),
        Some("application/x-www-form-urlencoded"),
        cancel,
    )?;
    if resp.status != 200 {
        return Err(Error::other(format!(
            "Không làm mới được phiên Gmail (HTTP {}). Hãy thử đăng nhập lại.",
            resp.status
        )));
    }
    let v: Value = serde_json::from_str(&resp.body)
        .map_err(|_| Error::other("Phản hồi từ Google OAuth không hợp lệ."))?;
    v["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| Error::other("Google không trả về access_token."))
}

/// Mở URL bằng trình duyệt mặc định của Windows.
pub fn open_in_browser(url: &str) -> Result<(), Error> {
    if !url.starts_with("https://accounts.google.com/") {
        return Err(Error::other("URL đăng nhập không hợp lệ."));
    }
    #[cfg(windows)]
    {
        Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .map_err(|e| Error::other(format!("Không mở được trình duyệt: {e}")))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
        Ok(())
    }
}

/// Tách `code` (hoặc `error`) từ dòng HTTP đầu tiên `GET /callback?code=... HTTP/1.1`.
pub fn parse_callback_code(request_line: &str) -> Result<String, Error> {
    let target = request_line.split_whitespace().nth(1).unwrap_or("");
    let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
    let mut code = None;
    let mut err = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "code" {
                code = Some(url_decode(v));
            } else if k == "error" {
                err = Some(url_decode(v));
            }
        }
    }
    if let Some(e) = err {
        return Err(Error::other(format!(
            "Google từ chối đăng nhập ({e}). Hãy kiểm tra đã thêm Gmail vào Test users trên Google Cloud chưa."
        )));
    }
    code.filter(|c| !c.is_empty())
        .ok_or_else(|| Error::other("Không nhận được mã xác thực từ trình duyệt."))
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Quy trình đăng nhập OAuth2 desktop: mở trình duyệt → nhận code trên 127.0.0.1 → đổi lấy refresh_token + email.
pub fn run_oauth_login(
    http: &dyn GmailHttp,
    client_id: &str,
    client_secret: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<GmailCredentials, Error> {
    let cid = client_id.trim();
    let csec = client_secret.trim();
    if cid.is_empty() || csec.is_empty() {
        return Err(Error::other(
            "Vui lòng nhập đầy đủ Client ID và Client Secret.",
        ));
    }
    if cid.chars().any(char::is_whitespace) || csec.chars().any(char::is_whitespace) {
        return Err(Error::other(
            "Client ID / Client Secret không được chứa khoảng trắng.",
        ));
    }

    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| Error::other(format!("Không mở được cổng cục bộ để nhận đăng nhập: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| Error::other(format!("Không đọc được cổng cục bộ: {e}")))?
        .port();
    listener
        .set_nonblocking(true)
        .map_err(|e| Error::other(format!("Không cấu hình được cổng cục bộ: {e}")))?;

    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let auth_url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=consent",
        url_encode(cid),
        url_encode(&redirect_uri),
        url_encode(GMAIL_SCOPE),
    );

    progress("Đang mở trình duyệt để bạn đăng nhập Google và bấm Cho phép...");
    open_in_browser(&auth_url)?;

    let deadline = Instant::now() + OAUTH_TIMEOUT;
    let code = loop {
        cancel.check()?;
        if Instant::now() >= deadline {
            return Err(Error::other(
                "Quá thời gian chờ đăng nhập (5 phút). Hãy bấm Đăng nhập lại.",
            ));
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let parsed = parse_callback_code(first_line);
                let html = if parsed.is_ok() {
                    "<html><meta charset='utf-8'><body style='font-family:sans-serif;padding:24px'><h2>Đăng nhập Gmail thành công!</h2><p>Bạn có thể đóng tab này và quay lại Tool PC.</p></body></html>"
                } else {
                    "<html><meta charset='utf-8'><body style='font-family:sans-serif;padding:24px'><h2>Đăng nhập chưa thành công</h2><p>Hãy đóng tab này và xem thông báo trong Tool PC.</p></body></html>"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    html.len(),
                    html
                );
                let _ = stream.write_all(resp.as_bytes());
                break parsed?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(100));
            }
            Err(e) => {
                return Err(Error::other(format!("Lỗi chờ phản hồi đăng nhập: {e}")));
            }
        }
    };

    progress("Đã nhận xác nhận từ Google, đang hoàn tất kết nối...");
    let form = format!(
        "code={}&client_id={}&client_secret={}&redirect_uri={}&grant_type=authorization_code",
        url_encode(&code),
        url_encode(cid),
        url_encode(csec),
        url_encode(&redirect_uri),
    );
    let resp = http.request(
        "POST",
        TOKEN_URL,
        None,
        Some(&form),
        Some("application/x-www-form-urlencoded"),
        cancel,
    )?;
    if resp.status != 200 {
        return Err(Error::other(format!(
            "Google không cấp token (HTTP {}). Kiểm tra lại Client Secret và Gmail API đã bật chưa.",
            resp.status
        )));
    }
    let v: Value = serde_json::from_str(&resp.body)
        .map_err(|_| Error::other("Phản hồi token từ Google không hợp lệ."))?;
    let access_token = v["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::other("Google không trả về access_token."))?;
    let refresh_token = v["refresh_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::other("Google không trả về refresh_token. Hãy thử đăng nhập lại."))?;

    let prof = http.request("GET", PROFILE_URL, Some(access_token), None, None, cancel)?;
    if prof.status != 200 {
        return Err(Error::other(format!(
            "Không đọc được địa chỉ Gmail (HTTP {}). Hãy chắc chắn đã bật Gmail API trên Google Cloud.",
            prof.status
        )));
    }
    let pv: Value = serde_json::from_str(&prof.body)
        .map_err(|_| Error::other("Phản hồi hồ sơ Gmail không hợp lệ."))?;
    let email = pv["emailAddress"]
        .as_str()
        .unwrap_or("(không rõ email)")
        .to_string();

    Ok(GmailCredentials {
        client_id: cid.to_string(),
        client_secret: csec.to_string(),
        refresh_token: refresh_token.to_string(),
        email,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_callback_code_and_error() {
        assert_eq!(
            parse_callback_code("GET /callback?code=4%2F0abc&scope=x HTTP/1.1").unwrap(),
            "4/0abc"
        );
        assert!(parse_callback_code("GET /callback?error=access_denied HTTP/1.1").is_err());
        assert!(parse_callback_code("GET /callback HTTP/1.1").is_err());
    }
}
