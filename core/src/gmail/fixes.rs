//! Hai thao tác thay đổi Gmail (đều đi qua FixExecutor: xem trước → xác nhận → nhật ký):
//! 1. [`TrashMessagesFix`]: chuyển các thư đã chọn vào Thùng rác Gmail (giữ 30 ngày, khôi phục được).
//! 2. [`EmptyGmailTrashFix`]: dọn sạch Thùng rác Gmail (XÓA VĨNH VIỄN, không thể khôi phục).

use std::sync::Arc;

use serde_json::{Value, json};

use super::auth::{GmailCredentials, fetch_access_token};
use super::http::{GmailHttp, url_encode};
use crate::framework::{CancelToken, Error, Fix, FixResult};

const API_BASE: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
const BATCH_SIZE: usize = 50;

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Chuyển các thư đã chọn vào Thùng rác Gmail (không xóa vĩnh viễn).
pub struct TrashMessagesFix {
    ids: Vec<String>,
    samples: Vec<String>,
    creds: GmailCredentials,
    http: Arc<dyn GmailHttp>,
    title: String,
}

impl TrashMessagesFix {
    pub fn new(
        ids: Vec<String>,
        samples: Vec<String>,
        creds: GmailCredentials,
        http: Arc<dyn GmailHttp>,
    ) -> Result<Self, String> {
        let mut clean = Vec::new();
        for id in ids {
            let t = id.trim();
            if !valid_id(t) {
                return Err("Mã thư Gmail không hợp lệ.".into());
            }
            if !clean.iter().any(|x| x == t) {
                clean.push(t.to_string());
            }
        }
        if clean.is_empty() {
            return Err("Chưa chọn thư nào để chuyển vào Thùng rác.".into());
        }
        if clean.len() > 1000 {
            return Err("Chọn tối đa 1.000 thư mỗi lần để tránh lỗi mạng.".into());
        }
        let title = format!("Chuyển {} thư Gmail vào Thùng rác", clean.len());
        Ok(Self {
            ids: clean,
            samples: samples.into_iter().take(8).collect(),
            creds,
            http,
            title,
        })
    }
}

impl Fix for TrashMessagesFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        let mut v = vec![
            format!(
                "Chuyển {} thư của tài khoản {} vào Thùng rác Gmail",
                self.ids.len(),
                self.creds.email
            ),
            "Thư nằm trong Thùng rác Gmail 30 ngày, có thể khôi phục lại nếu nhầm".into(),
        ];
        for s in &self.samples {
            v.push(format!("Mẫu: {s}"));
        }
        v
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
        progress("Đang kết nối Gmail...");
        let token = fetch_access_token(self.http.as_ref(), &self.creds, cancel)?;
        let url = format!("{API_BASE}/messages/batchModify");
        let total = self.ids.len();
        let mut done = 0usize;

        for chunk in self.ids.chunks(BATCH_SIZE) {
            cancel.check()?;
            progress(&format!("Đang chuyển vào Thùng rác ({done}/{total})..."));
            let body = json!({
                "ids": chunk,
                "addLabelIds": ["TRASH"],
                "removeLabelIds": ["INBOX", "SPAM"]
            })
            .to_string();
            let resp = self.http.request(
                "POST",
                &url,
                Some(&token),
                Some(&body),
                Some("application/json"),
                cancel,
            )?;
            if resp.status != 204 && resp.status != 200 {
                return Ok(FixResult::failed(format!(
                    "Gmail từ chối chuyển thư vào Thùng rác (HTTP {}). Đã xử lý {done}/{total}.",
                    resp.status
                )));
            }
            done += chunk.len();
        }
        Ok(FixResult::succeeded(format!(
            "Đã chuyển {done} thư vào Thùng rác Gmail."
        )))
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(true)
    }
}

/// Dọn sạch Thùng rác Gmail (XÓA VĨNH VIỄN, không thể khôi phục).
pub struct EmptyGmailTrashFix {
    creds: GmailCredentials,
    http: Arc<dyn GmailHttp>,
}

impl EmptyGmailTrashFix {
    pub fn new(creds: GmailCredentials, http: Arc<dyn GmailHttp>) -> Self {
        Self { creds, http }
    }
}

impl Fix for EmptyGmailTrashFix {
    fn title(&self) -> &str {
        "Dọn sạch Thùng rác Gmail (XÓA VĨNH VIỄN)"
    }

    fn actions(&self) -> Vec<String> {
        vec![
            format!(
                "CẢNH BÁO: XÓA VĨNH VIỄN toàn bộ thư đang có trong Thùng rác của {}",
                self.creds.email
            ),
            "KHÔNG THỂ KHÔI PHỤC sau khi xóa".into(),
            "Chỉ xóa thư trong Thùng rác (in:trash), không đụng Hộp thư đến".into(),
        ]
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
        progress("Đang kết nối Gmail để kiểm tra Thùng rác...");
        let token = fetch_access_token(self.http.as_ref(), &self.creds, cancel)?;
        let list_url = format!(
            "{API_BASE}/messages?q={}&maxResults=500",
            url_encode("in:trash")
        );
        let del_url = format!("{API_BASE}/messages/batchDelete");
        let mut deleted = 0usize;

        loop {
            cancel.check()?;
            let resp = self
                .http
                .request("GET", &list_url, Some(&token), None, None, cancel)?;
            if resp.status != 200 {
                return Ok(FixResult::failed(format!(
                    "Không đọc được Thùng rác Gmail (HTTP {}).",
                    resp.status
                )));
            }
            let v: Value = serde_json::from_str(&resp.body)
                .map_err(|_| Error::other("Phản hồi Thùng rác Gmail không hợp lệ."))?;
            let ids: Vec<String> = v["messages"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| m["id"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if ids.is_empty() {
                break;
            }
            progress(&format!(
                "Đang xóa vĩnh viễn {} thư trong Thùng rác (đã xóa {deleted})...",
                ids.len()
            ));
            let body = json!({ "ids": ids }).to_string();
            let d = self.http.request(
                "POST",
                &del_url,
                Some(&token),
                Some(&body),
                Some("application/json"),
                cancel,
            )?;
            if d.status != 204 && d.status != 200 {
                return Ok(FixResult::failed(format!(
                    "Gmail không cho xóa Thùng rác (HTTP {}). Đã xóa {deleted} thư.",
                    d.status
                )));
            }
            deleted += ids.len();
            if deleted >= 5000 {
                break;
            }
        }

        if deleted == 0 {
            Ok(FixResult::succeeded("Thùng rác Gmail đã trống sẵn."))
        } else {
            Ok(FixResult::succeeded(format!(
                "Đã xóa vĩnh viễn {deleted} thư trong Thùng rác Gmail."
            )))
        }
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::framework::test_doubles::FakeRestorePoints;
    use crate::framework::{FixExecutor, FixOptions, FixOutcome};
    use crate::gmail::http::HttpResp;

    struct FakeHttp {
        calls: Mutex<Vec<String>>,
    }

    impl GmailHttp for FakeHttp {
        fn request(
            &self,
            method: &str,
            url: &str,
            _bearer: Option<&str>,
            _body: Option<&str>,
            _content_type: Option<&str>,
            _cancel: &CancelToken,
        ) -> Result<HttpResp, Error> {
            self.calls.lock().unwrap().push(format!("{method} {url}"));
            if url.contains("oauth2.googleapis.com") {
                return Ok(HttpResp {
                    status: 200,
                    body: r#"{"access_token":"tok"}"#.into(),
                });
            }
            Ok(HttpResp {
                status: 204,
                body: String::new(),
            })
        }
    }

    fn creds() -> GmailCredentials {
        GmailCredentials {
            client_id: "cid".into(),
            client_secret: "csec".into(),
            refresh_token: "rtok".into(),
            email: "user@gmail.com".into(),
        }
    }

    #[test]
    fn trash_fix_validates_and_batches() {
        let http = Arc::new(FakeHttp {
            calls: Mutex::new(Vec::new()),
        });
        assert!(TrashMessagesFix::new(vec![], vec![], creds(), http.clone()).is_err());
        assert!(
            TrashMessagesFix::new(vec!["bad id!".into()], vec![], creds(), http.clone()).is_err()
        );
        let fix = TrashMessagesFix::new(
            vec!["abc1".into(), "abc2".into()],
            vec!["Khuyen mai".into()],
            creds(),
            http.clone(),
        )
        .unwrap();
        let out = FixExecutor::new(Arc::new(FakeRestorePoints::default()))
            .run(
                &fix,
                FixOptions {
                    dry_run: false,
                    safe_mode: false,
                    create_restore_point: false,
                },
                &mut |_| {},
                &CancelToken::new(),
            )
            .outcome;
        assert_eq!(out, FixOutcome::Succeeded);
        let calls = http.calls.lock().unwrap();
        assert!(calls.iter().any(|c| c.contains("batchModify")));
    }
}
