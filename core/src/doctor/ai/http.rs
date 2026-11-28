//! Bộ gọi HTTP rất nhỏ, CHỈ nói chuyện với máy này (127.0.0.1). Tự viết bằng thư viện chuẩn để
//! không thêm crate; vì địa chỉ IP bị cố định nên về kỹ thuật không thể gửi dữ liệu ra mạng.

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use crate::framework::CancelToken;

/// Phản hồi tối đa 8 MB (Ollama trả chữ, không lớn tới vậy).
pub const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// Mỗi lần đọc chờ tối đa bấy lâu rồi kiểm tra nút Dừng.
const POLL: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    /// Không kết nối được (Ollama chưa chạy).
    Connect(String),
    Timeout,
    Cancelled,
    /// Phản hồi không đọc được.
    Protocol(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Gửi một yêu cầu tới `127.0.0.1:port`. `body` là JSON (hoặc rỗng với GET).
pub fn request(
    method: &str,
    port: u16,
    path: &str,
    body: &[u8],
    timeout: Duration,
    cancel: &CancelToken,
) -> Result<HttpResponse, HttpError> {
    debug_assert!(path.starts_with('/') && !path.contains(['\r', '\n', ' ']));
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let started = Instant::now();
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3).min(timeout))
        .map_err(|e| HttpError::Connect(e.to_string()))?;
    stream.set_read_timeout(Some(POLL)).ok();
    stream.set_write_timeout(Some(timeout)).ok();

    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream
        .write_all(head.as_bytes())
        .and_then(|_| stream.write_all(body))
        .map_err(|e| HttpError::Connect(e.to_string()))?;

    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        if cancel.is_cancelled() {
            return Err(HttpError::Cancelled);
        }
        if started.elapsed() > timeout {
            return Err(HttpError::Timeout);
        }
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.len() > MAX_RESPONSE_BYTES {
                    return Err(HttpError::Protocol("phản hồi quá lớn".into()));
                }
                if let Some(done) = complete_response(&raw)? {
                    return Ok(done);
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(HttpError::Protocol(e.to_string())),
        }
    }
    parse_response(&raw, true)
}

/// Đã nhận đủ phản hồi chưa (theo Content-Length hoặc chunked). Chưa đủ thì `None`.
fn complete_response(raw: &[u8]) -> Result<Option<HttpResponse>, HttpError> {
    match parse_response(raw, false) {
        Ok(r) => Ok(Some(r)),
        Err(HttpError::Protocol(m)) if m == INCOMPLETE => Ok(None),
        Err(e) => Err(e),
    }
}

const INCOMPLETE: &str = "chưa nhận đủ";

/// Đọc phản hồi HTTP/1.1. `at_eof`: máy chủ đã đóng kết nối (khi không có Content-Length thì
/// thân là toàn bộ phần còn lại).
pub fn parse_response(raw: &[u8], at_eof: bool) -> Result<HttpResponse, HttpError> {
    let incomplete = || HttpError::Protocol(INCOMPLETE.into());
    let Some(split) = find(raw, b"\r\n\r\n") else {
        return Err(if at_eof {
            HttpError::Protocol("thiếu phần đầu phản hồi".into())
        } else {
            incomplete()
        });
    };
    let head = std::str::from_utf8(&raw[..split])
        .map_err(|_| HttpError::Protocol("phần đầu không phải UTF-8".into()))?;
    let rest = &raw[split + 4..];
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.splitn(3, ' ');
    let (proto, code) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    if !proto.starts_with("HTTP/1.") {
        return Err(HttpError::Protocol(format!(
            "không phải HTTP: {}",
            truncate(status_line)
        )));
    }
    let status: u16 = code
        .parse()
        .map_err(|_| HttpError::Protocol("mã trạng thái sai".into()))?;

    let mut length: Option<usize> = None;
    let mut chunked = false;
    for l in lines {
        let Some((k, v)) = l.split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        if k == "content-length" {
            length = Some(
                v.parse()
                    .map_err(|_| HttpError::Protocol("Content-Length sai".into()))?,
            );
        } else if k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        }
    }

    let body = if chunked {
        match decode_chunked(rest)? {
            Some(b) => b,
            None if at_eof => return Err(HttpError::Protocol("phản hồi chunked bị cắt".into())),
            None => return Err(incomplete()),
        }
    } else if let Some(n) = length {
        if n > MAX_RESPONSE_BYTES {
            return Err(HttpError::Protocol("phản hồi quá lớn".into()));
        }
        if rest.len() < n {
            return Err(if at_eof {
                HttpError::Protocol("phản hồi bị cắt".into())
            } else {
                incomplete()
            });
        }
        rest[..n].to_vec()
    } else if at_eof {
        rest.to_vec()
    } else {
        return Err(incomplete());
    };
    Ok(HttpResponse { status, body })
}

/// Giải mã thân dạng chunked. `None` nếu chưa nhận đủ.
fn decode_chunked(mut data: &[u8]) -> Result<Option<Vec<u8>>, HttpError> {
    let mut out = Vec::new();
    loop {
        let Some(eol) = find(data, b"\r\n") else {
            return Ok(None);
        };
        let size_text = std::str::from_utf8(&data[..eol])
            .map_err(|_| HttpError::Protocol("chunk sai".into()))?;
        let size_text = size_text.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| HttpError::Protocol("độ dài chunk sai".into()))?;
        data = &data[eol + 2..];
        if size == 0 {
            return Ok(Some(out));
        }
        if size > MAX_RESPONSE_BYTES || out.len() + size > MAX_RESPONSE_BYTES {
            return Err(HttpError::Protocol("phản hồi quá lớn".into()));
        }
        if data.len() < size + 2 {
            return Ok(None);
        }
        out.extend_from_slice(&data[..size]);
        if &data[size..size + 2] != b"\r\n" {
            return Err(HttpError::Protocol("chunk thiếu xuống dòng".into()));
        }
        data = &data[size + 2..];
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn truncate(s: &str) -> String {
    s.chars().take(60).collect()
}

#[cfg(test)]
pub(crate) mod test_server {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;

    /// Máy chủ HTTP giả chạy trong test: mỗi kết nối trả lần lượt một phản hồi định sẵn,
    /// và ghi lại yêu cầu đã nhận.
    pub struct FakeServer {
        pub port: u16,
        pub requests: Arc<Mutex<Vec<String>>>,
        _handle: JoinHandle<()>,
    }

    impl FakeServer {
        pub fn start(responses: Vec<Vec<u8>>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let requests = Arc::new(Mutex::new(Vec::new()));
            let log = requests.clone();
            let handle = std::thread::spawn(move || {
                for resp in responses {
                    let Ok((mut s, _)) = listener.accept() else {
                        return;
                    };
                    let mut req = Vec::new();
                    let mut buf = [0u8; 8192];
                    // Đọc tới hết phần đầu + thân theo Content-Length.
                    loop {
                        let n = s.read(&mut buf).unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        req.extend_from_slice(&buf[..n]);
                        let text = String::from_utf8_lossy(&req).to_string();
                        if let Some(i) = text.find("\r\n\r\n") {
                            let len = text
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                                })
                                .unwrap_or(0);
                            if req.len() >= i + 4 + len {
                                break;
                            }
                        }
                    }
                    log.lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&req).to_string());
                    let _ = s.write_all(&resp);
                }
            });
            Self {
                port,
                requests,
                _handle: handle,
            }
        }

        pub fn json(status: u16, body: &str) -> Vec<u8> {
            format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
        }
    }

    /// Cổng chắc chắn không có ai nghe (mở rồi đóng ngay).
    pub fn closed_port() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    }
}

#[cfg(test)]
mod tests {
    use super::test_server::*;
    use super::*;

    #[test]
    fn parses_content_length_and_chunked() {
        let r = parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok", false).unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, &b"ok"[..]));
        let r = parse_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2;x\r\nde\r\n0\r\n\r\n", false).unwrap();
        assert_eq!(r.body, b"abcde");
    }

    #[test]
    fn incomplete_and_broken_responses() {
        assert!(
            matches!(parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nab", false), Err(HttpError::Protocol(m)) if m == INCOMPLETE)
        );
        assert!(parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nab", true).is_err());
        assert!(parse_response(b"SSH-2.0 xin chao\r\n\r\n", true).is_err());
        assert!(
            parse_response(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n",
                false
            )
            .is_err()
        );
        let r = parse_response(b"HTTP/1.1 200 OK\r\n\r\nall", true).unwrap();
        assert_eq!(r.body, b"all");
    }

    #[test]
    fn talks_to_local_fake_server() {
        let srv = FakeServer::start(vec![FakeServer::json(200, r#"{"version":"0.9"}"#)]);
        let r = request(
            "POST",
            srv.port,
            "/api/x",
            br#"{"a":1}"#,
            Duration::from_secs(5),
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.body, br#"{"version":"0.9"}"#);
        let req = srv.requests.lock().unwrap()[0].clone();
        assert!(req.starts_with("POST /api/x HTTP/1.1\r\nHost: 127.0.0.1:"));
        assert!(req.ends_with(r#"{"a":1}"#));
    }

    #[test]
    fn connection_refused_is_connect_error() {
        let r = request(
            "GET",
            closed_port(),
            "/",
            b"",
            Duration::from_secs(2),
            &CancelToken::new(),
        );
        assert!(matches!(r, Err(HttpError::Connect(_))));
    }

    #[test]
    fn slow_server_times_out_and_cancel_stops() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let _keep = std::thread::spawn(move || {
            let conns: Vec<_> = listener.incoming().take(2).collect();
            std::thread::sleep(Duration::from_secs(3));
            drop(conns);
        });
        let r = request(
            "GET",
            port,
            "/",
            b"",
            Duration::from_millis(700),
            &CancelToken::new(),
        );
        assert_eq!(r, Err(HttpError::Timeout));
        let c = CancelToken::new();
        c.cancel();
        let r = request("GET", port, "/", b"", Duration::from_secs(5), &c);
        assert_eq!(r, Err(HttpError::Cancelled));
    }
}
