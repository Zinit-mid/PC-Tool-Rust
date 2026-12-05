pub(super) struct Response {
    headers: String,
    pub(super) body: String,
}

impl Response {
    pub(super) fn header(&self, name: &str) -> Option<&str> {
        self.headers.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
}

pub(super) fn parse_http(output: Vec<u8>) -> Result<Response, String> {
    let output = String::from_utf8(output).map_err(|_| "Phản hồi GitHub không hợp lệ.")?;
    let (headers, body) = output.split_once("\r\n\r\n").ok_or("Thiếu tiêu đề HTTP.")?;
    let status = headers
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok());
    match status {
        Some(200) => Ok(Response {
            headers: headers.into(),
            body: body.into(),
        }),
        Some(401) => Err("GitHub từ chối token. Kiểm tra token và ngày hết hạn.".into()),
        Some(429) => Err("Đã chạm giới hạn GitHub API. Thử lại sau.".into()),
        Some(403) => {
            let response = Response {
                headers: headers.into(),
                body: String::new(),
            };
            if response.header("retry-after").is_some()
                || response.header("x-ratelimit-remaining") == Some("0")
            {
                Err("Đã chạm giới hạn GitHub API. Thử lại sau.".into())
            } else {
                Err("GitHub từ chối quyền truy cập hoặc đang giới hạn yêu cầu.".into())
            }
        }
        Some(404) => Err("GitHub không tìm thấy dữ liệu hoặc token thiếu quyền đọc.".into()),
        Some(code) => Err(format!("GitHub trả về HTTP {code}.")),
        None => Err("Không xác định được trạng thái HTTP từ GitHub.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_headers_case_insensitively_and_preserves_missing_values() {
        let bytes = b"HTTP/2 200 OK\r\nX-RateLimit-Remaining: 4988\r\n\r\n[]";
        let response = parse_http(bytes.to_vec()).ok().unwrap();
        assert_eq!(response.header("x-ratelimit-remaining"), Some("4988"));
        assert_eq!(response.header("Link"), None);
        assert_eq!(response.body, "[]");
    }

    #[test]
    fn errors_do_not_include_response_body_or_redirect_url() {
        for (status, headers) in [
            (302, "Location: https://example.com/private\r\n"),
            (401, ""),
            (403, "Retry-After: 3\r\n"),
            (404, ""),
            (429, ""),
            (503, ""),
        ] {
            let output = format!("HTTP/2 {status}\r\n{headers}\r\nprivate-payload");
            let error = parse_http(output.into_bytes()).err().unwrap();
            assert!(!error.contains("private"));
        }
    }

    #[test]
    fn secondary_limit_reports_rate_limit() {
        let response = b"HTTP/2 403\r\nRetry-After: 20\r\n\r\n{}";
        let error = parse_http(response.to_vec()).err().unwrap();
        assert!(error.contains("giới hạn"));
    }
}
