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

pub(super) fn delete_reply(bytes: &[u8], target: &str, permission: &str) -> Result<(), String> {
    let output = String::from_utf8_lossy(bytes);
    let headers = output.split_once("\r\n\r\n").map(|(headers, _)| headers);
    let status = headers
        .and_then(|value| value.lines().next())
        .and_then(|line| line.strip_prefix("HTTP/"))
        .and_then(|line| line.split_ascii_whitespace().nth(1))
        .and_then(|status| status.parse::<u16>().ok());
    let response = Response {
        headers: headers.unwrap_or_default().into(),
        body: String::new(),
    };
    match status {
        Some(204) => Ok(()),
        Some(429) => Err("GitHub giới hạn yêu cầu xóa (HTTP 429). Hãy đợi rồi quét lại.".into()),
        Some(403)
            if response.header("retry-after").is_some()
                || response.header("x-ratelimit-remaining") == Some("0") =>
        {
            Err("GitHub giới hạn yêu cầu xóa (HTTP 403). Hãy đợi rồi quét lại.".into())
        }
        Some(401) => {
            Err("GitHub từ chối token (HTTP 401). Hãy kết nối lại bằng token còn hạn.".into())
        }
        Some(status @ (403 | 404)) => Err(format!(
            "GitHub từ chối xóa {target} (HTTP {status}). Kiểm tra PAT được cấp cho đúng kho và có quyền {permission}: Read and write."
        )),
        Some(status @ (409 | 422)) => Err(format!(
            "GitHub từ chối xóa {target} do trạng thái mục hoặc quy tắc của kho (HTTP {status})."
        )),
        Some(status) => Err(format!(
            "GitHub chưa xác nhận xóa {target} (HTTP {status}). Hãy quét lại."
        )),
        None => Err("Không đọc được mã HTTP của lệnh xóa. Hãy quét lại trước khi thử lại.".into()),
    }
}

pub(super) fn check_release_classic_scopes(
    token: &str,
    scopes: Option<&str>,
    private: bool,
) -> Result<(), String> {
    if token.starts_with("ghp_")
        && let Some(scopes) = scopes
        && !scopes
            .split(',')
            .map(str::trim)
            .any(|scope| scope == "repo" || (!private && scope == "public_repo"))
    {
        let required = if private {
            "repo"
        } else {
            "public_repo hoặc repo"
        };
        return Err(format!(
            "PAT classic thiếu quyền {required} để xóa bản phát hành. Chưa tải bản sao hoặc gửi lệnh xóa."
        ));
    }
    Ok(())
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
    fn release_delete_reports_http_and_keeps_response_payload_private() {
        let release_delete_reply = |bytes: &[u8]| delete_reply(bytes, "bản phát hành", "Contents");
        assert!(release_delete_reply(b"HTTP/2 204\r\n\r\n").is_ok());
        let denied = release_delete_reply(b"HTTP/2 403\r\n\r\nprivate-payload").unwrap_err();
        assert!(denied.contains("HTTP 403") && denied.contains("Contents: Read and write"));
        assert!(!denied.contains("private-payload"));
        let limited = release_delete_reply(b"HTTP/2 403\r\nRetry-After: 1\r\n\r\n").unwrap_err();
        assert!(limited.contains("giới hạn"));
        assert!(
            release_delete_reply(b"HTTP/2 404\r\n\r\n")
                .unwrap_err()
                .contains("HTTP 404")
        );
    }

    #[test]
    fn release_classic_scope_matches_repository_visibility() {
        assert!(check_release_classic_scopes("ghp_sensitive", Some("read:org"), false).is_err());
        assert!(check_release_classic_scopes("ghp_sensitive", Some("public_repo"), false).is_ok());
        assert!(check_release_classic_scopes("ghp_sensitive", Some("public_repo"), true).is_err());
        assert!(check_release_classic_scopes("ghp_sensitive", Some("repo"), true).is_ok());
        assert!(check_release_classic_scopes("github_pat_sensitive", Some(""), true).is_ok());
    }

    #[test]
    fn secondary_limit_reports_rate_limit() {
        let response = b"HTTP/2 403\r\nRetry-After: 20\r\n\r\n{}";
        let error = parse_http(response.to_vec()).err().unwrap();
        assert!(error.contains("giới hạn"));
    }
}
