//! Quét Gmail (CHỈ ĐỌC): quét trực tiếp Hộp thư đến (hoặc các mục lọc khác) theo từng trang 100 thư,
//! hỗ trợ phân trang, lọc từ khóa, gom theo người gửi nhiều nhất và đánh dấu bảo vệ danh sách giữ lại.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::http::{GmailHttp, url_encode};
use crate::framework::atomic_file::write_atomic;
use crate::framework::{CancelToken, Error, paths};

const API_BASE: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
/// Số lượng thư tải mỗi lần quét / mỗi trang.
pub const PAGE_SIZE: usize = 100;
/// Số luồng tải metadata song song (giữ dưới hạn mức 250 quota/giây của Gmail API).
const FETCH_CONCURRENCY: usize = 6;

#[derive(Debug, Clone, Copy)]
pub struct MailboxScope {
    pub id: &'static str,
    pub title: &'static str,
    pub query: &'static str,
}

/// Các phạm vi hộp thư hỗ trợ quét trực tiếp (mỗi lần 100 thư, có nút sang 100 thư tiếp theo).
pub const SCOPES: &[MailboxScope] = &[
    MailboxScope {
        id: "inbox",
        title: "Hộp thư đến (Inbox)",
        query: "in:inbox",
    },
    MailboxScope {
        id: "all",
        title: "Tất cả hộp thư (trừ Thùng rác & Spam)",
        query: "-in:trash -in:spam",
    },
    MailboxScope {
        id: "unread",
        title: "Thư chưa đọc",
        query: "is:unread -in:trash",
    },
    MailboxScope {
        id: "promotions",
        title: "Quảng cáo / Khuyến mãi",
        query: "category:promotions -in:trash",
    },
    MailboxScope {
        id: "social",
        title: "Thông báo mạng xã hội",
        query: "category:social -in:trash",
    },
    MailboxScope {
        id: "newsletters",
        title: "Bản tin có nút Hủy đăng ký",
        query: "\"unsubscribe\" -in:trash",
    },
    MailboxScope {
        id: "large",
        title: "Thư đính kèm nặng (>5 MB)",
        query: "larger:5M -in:trash",
    },
    MailboxScope {
        id: "spam",
        title: "Thư rác (Spam)",
        query: "in:spam",
    },
];

#[derive(Debug, Clone, Default)]
pub struct GmailScanOptions {
    pub scope: Option<String>,
    pub keyword: Option<String>,
    pub page_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailSummary {
    pub id: String,
    pub from: String,
    pub from_email: String,
    pub subject: String,
    pub date: String,
    pub size_estimate: u64,
    pub protected: bool,
    #[serde(default)]
    pub unread: bool,
    #[serde(default)]
    pub starred: bool,
    #[serde(default)]
    pub important: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CategorySummary {
    pub id: String,
    pub title: String,
    pub total_estimate: u64,
    pub messages: Vec<EmailSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SenderGroup {
    pub email: String,
    pub display: String,
    pub count: usize,
    pub protected: bool,
    pub message_ids: Vec<String>,
    pub sample_subjects: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GmailScanReport {
    pub email: String,
    pub scope: String,
    pub scope_title: String,
    pub query: String,
    pub total_estimate: u64,
    pub trash_estimate: u64,
    pub page_size: usize,
    pub next_page_token: Option<String>,
    pub messages: Vec<EmailSummary>,
    pub categories: Vec<CategorySummary>,
    pub top_senders: Vec<SenderGroup>,
    pub keep_list: Vec<String>,
}

/// Chọn phạm vi quét hợp lệ; mặc định là Hộp thư đến (`inbox`).
pub fn resolve_scope(raw: Option<&str>) -> MailboxScope {
    let key = raw.unwrap_or("inbox").trim().to_ascii_lowercase();
    SCOPES
        .iter()
        .copied()
        .find(|s| s.id == key)
        .unwrap_or(SCOPES[0])
}

/// Ghép truy vấn tìm kiếm an toàn từ phạm vi hộp thư và từ khóa tùy chọn của người dùng.
pub fn build_query(scope: MailboxScope, keyword: Option<&str>) -> String {
    let clean_kw: String = keyword
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    let trimmed = clean_kw.trim();
    if trimmed.is_empty() {
        scope.query.to_string()
    } else {
        format!("{} {}", scope.query, trimmed)
    }
}

fn clean_page_token(raw: Option<&str>) -> Result<Option<String>, Error> {
    let Some(t) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if t.len() > 512 || t.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(Error::other("Mã phân trang Gmail không hợp lệ."));
    }
    Ok(Some(t.to_string()))
}

/// Đọc danh sách địa chỉ / tên miền giữ lại (chuẩn hóa chữ thường).
pub fn load_keep_list(path: &Path) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(list) = serde_json::from_str::<Vec<String>>(&raw) else {
        return Vec::new();
    };
    normalize_keep_list(&list)
}

pub fn default_keep_list() -> Vec<String> {
    load_keep_list(&paths::gmail_keep_file())
}

pub fn save_keep_list(path: &Path, items: &[String]) -> Result<Vec<String>, Error> {
    let clean = normalize_keep_list(items);
    let json = serde_json::to_string_pretty(&clean)
        .map_err(|e| Error::other(format!("Không ghi được danh sách giữ lại: {e}")))?;
    write_atomic(path, json.as_bytes())
        .map_err(|e| Error::other(format!("Không lưu được danh sách giữ lại: {e}")))?;
    Ok(clean)
}

pub fn normalize_keep_list(items: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in items {
        for part in raw.split([',', ';', '\n', '\r']) {
            let s = part.trim().to_lowercase();
            if !s.is_empty() && s.len() <= 200 && seen.insert(s.clone()) {
                out.push(s);
            }
        }
    }
    out
}

/// Kiểm tra một địa chỉ người gửi có nằm trong danh sách giữ lại không (khớp nguyên địa chỉ hoặc tên miền `@domain`).
pub fn is_kept_sender(from_email: &str, keep_list: &[String]) -> bool {
    let email = from_email.trim().to_lowercase();
    if email.is_empty() {
        return false;
    }
    keep_list.iter().any(|k| {
        if let Some(dom) = k.strip_prefix('@') {
            email.ends_with(&format!("@{dom}"))
        } else if k.contains('@') {
            email == *k
        } else {
            email.ends_with(&format!("@{k}")) || email.contains(k.as_str())
        }
    })
}

/// Tách địa chỉ email từ header `From`, ví dụ `"Shopee <no-reply@shopee.vn>"` → `"no-reply@shopee.vn"`.
pub fn extract_email(from_header: &str) -> String {
    if let (Some(a), Some(b)) = (from_header.find('<'), from_header.rfind('>')) {
        if b > a + 1 {
            return from_header[a + 1..b].trim().to_lowercase();
        }
    }
    from_header
        .split_whitespace()
        .find(|w| w.contains('@'))
        .unwrap_or(from_header.trim())
        .trim_matches(|c: char| "<>\"',;()".contains(c))
        .to_lowercase()
}

struct MessageListPage {
    estimate: u64,
    ids: Vec<String>,
    next_page_token: Option<String>,
}

fn list_message_ids_page(
    http: &dyn GmailHttp,
    token: &str,
    query: &str,
    max_results: usize,
    page_token: Option<&str>,
    include_spam_trash: bool,
    cancel: &CancelToken,
) -> Result<MessageListPage, Error> {
    let mut url = format!(
        "{API_BASE}/messages?q={}&maxResults={max_results}",
        url_encode(query)
    );
    if include_spam_trash {
        url.push_str("&includeSpamTrash=true");
    }
    if let Some(pt) = page_token {
        url.push_str("&pageToken=");
        url.push_str(&url_encode(pt));
    }
    let resp = http.request("GET", &url, Some(token), None, None, cancel)?;
    if resp.status == 401 {
        return Err(Error::other(
            "Phiên đăng nhập Gmail đã hết hạn. Hãy đăng nhập lại.",
        ));
    }
    if resp.status != 200 {
        return Err(Error::other(format!(
            "Không đọc được danh sách thư Gmail (HTTP {}).",
            resp.status
        )));
    }
    let v: Value = serde_json::from_str(&resp.body)
        .map_err(|_| Error::other("Phản hồi danh sách thư Gmail không hợp lệ."))?;
    let estimate = v["resultSizeEstimate"].as_u64().unwrap_or(0);
    let ids = v["messages"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let next_page_token = v["nextPageToken"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Ok(MessageListPage {
        estimate,
        ids,
        next_page_token,
    })
}

fn fetch_metadata(
    http: &dyn GmailHttp,
    token: &str,
    id: &str,
    keep_list: &[String],
    cancel: &CancelToken,
) -> Result<EmailSummary, Error> {
    let url = format!(
        "{API_BASE}/messages/{}?format=metadata&metadataHeaders=From&metadataHeaders=Subject&metadataHeaders=Date",
        url_encode(id)
    );
    let mut resp = http.request("GET", &url, Some(token), None, None, cancel)?;
    if resp.status == 429 {
        thread::sleep(Duration::from_millis(400));
        cancel.check()?;
        resp = http.request("GET", &url, Some(token), None, None, cancel)?;
    }
    if resp.status == 401 {
        return Err(Error::other(
            "Phiên đăng nhập Gmail đã hết hạn. Hãy đăng nhập lại.",
        ));
    }
    if resp.status != 200 {
        return Err(Error::other(format!(
            "Không đọc được thông tin thư {id} (HTTP {}).",
            resp.status
        )));
    }
    let v: Value = serde_json::from_str(&resp.body)
        .map_err(|_| Error::other("Phản hồi chi tiết thư Gmail không hợp lệ."))?;
    let size_estimate = v["sizeEstimate"].as_u64().unwrap_or(0);
    let mut unread = false;
    let mut starred = false;
    let mut important = false;
    if let Some(labels) = v["labelIds"].as_array() {
        for lb in labels.iter().filter_map(|x| x.as_str()) {
            match lb {
                "UNREAD" => unread = true,
                "STARRED" => starred = true,
                "IMPORTANT" => important = true,
                _ => {}
            }
        }
    }
    let mut from = String::new();
    let mut subject = String::new();
    let mut date = String::new();
    if let Some(headers) = v["payload"]["headers"].as_array() {
        for h in headers {
            let name = h["name"].as_str().unwrap_or("");
            let val = h["value"].as_str().unwrap_or("");
            if name.eq_ignore_ascii_case("From") {
                from = val.to_string();
            } else if name.eq_ignore_ascii_case("Subject") {
                subject = val.to_string();
            } else if name.eq_ignore_ascii_case("Date") {
                date = val.chars().take(25).collect();
            }
        }
    }
    let from_email = extract_email(&from);
    let protected = is_kept_sender(&from_email, keep_list);
    if subject.trim().is_empty() {
        subject = "(không có tiêu đề)".to_string();
    }
    Ok(EmailSummary {
        id: id.to_string(),
        from,
        from_email,
        subject: subject.chars().take(160).collect(),
        date,
        size_estimate,
        protected,
        unread,
        starred,
        important,
    })
}

/// Quét hộp thư Gmail theo phạm vi & phân trang (mỗi lần tối đa 100 thư).
pub fn scan_gmail_with_options(
    http: &dyn GmailHttp,
    token: &str,
    email: &str,
    keep_list: &[String],
    options: &GmailScanOptions,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<GmailScanReport, Error> {
    let scope = resolve_scope(options.scope.as_deref());
    let query = build_query(scope, options.keyword.as_deref());
    let page_token = clean_page_token(options.page_token.as_deref())?;
    let include_spam_trash = scope.id == "spam";

    progress(&format!("Đang quét {} (tối đa {} thư)...", scope.title, PAGE_SIZE));
    let page = list_message_ids_page(
        http,
        token,
        &query,
        PAGE_SIZE,
        page_token.as_deref(),
        include_spam_trash,
        cancel,
    )?;

    let trash_estimate = list_message_ids_page(http, token, "in:trash", 1, None, true, cancel)
        .map(|p| p.estimate)
        .unwrap_or(0);

    let total_ids = page.ids.len();
    let mut messages = Vec::with_capacity(total_ids);

    for (chunk_idx, chunk) in page.ids.chunks(FETCH_CONCURRENCY).enumerate() {
        cancel.check()?;
        let loaded = (chunk_idx * FETCH_CONCURRENCY).min(total_ids);
        progress(&format!(
            "Đang tải chi tiết {} ({loaded}/{total_ids} thư)...",
            scope.title
        ));
        let batch_results: Vec<Result<EmailSummary, Error>> = thread::scope(|s| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|id| {
                    s.spawn(move || fetch_metadata(http, token, id, keep_list, cancel))
                })
                .collect();
            handles
                .into_iter()
                .map(|h| {
                    h.join()
                        .unwrap_or_else(|_| Err(Error::other("Luồng tải thư Gmail gặp sự cố.")))
                })
                .collect()
        });
        for res in batch_results {
            match res {
                Ok(m) => messages.push(m),
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(_) => continue,
            }
        }
    }

    // Gom nhóm theo người gửi ngay trong 100 thư vừa tải.
    let mut by_sender: BTreeMap<String, SenderGroup> = BTreeMap::new();
    for m in &messages {
        let key = if m.from_email.is_empty() {
            "(không rõ người gửi)".to_string()
        } else {
            m.from_email.clone()
        };
        let entry = by_sender.entry(key.clone()).or_insert_with(|| SenderGroup {
            email: key,
            display: m.from.clone(),
            count: 0,
            protected: m.protected,
            message_ids: Vec::new(),
            sample_subjects: Vec::new(),
        });
        entry.count += 1;
        entry.message_ids.push(m.id.clone());
        if entry.sample_subjects.len() < 3 {
            entry.sample_subjects.push(m.subject.clone());
        }
    }
    let mut top_senders: Vec<SenderGroup> = by_sender.into_values().collect();
    top_senders.sort_by(|a, b| b.count.cmp(&a.count).then(a.email.cmp(&b.email)));
    top_senders.truncate(50);

    let categories = vec![CategorySummary {
        id: scope.id.to_string(),
        title: scope.title.to_string(),
        total_estimate: page.estimate,
        messages: messages.clone(),
    }];

    Ok(GmailScanReport {
        email: email.to_string(),
        scope: scope.id.to_string(),
        scope_title: scope.title.to_string(),
        query,
        total_estimate: page.estimate,
        trash_estimate,
        page_size: PAGE_SIZE,
        next_page_token: page.next_page_token,
        messages,
        categories,
        top_senders,
        keep_list: keep_list.to_vec(),
    })
}

/// Hàm quét mặc định: quét 100 thư đầu tiên trong Hộp thư đến (`in:inbox`).
pub fn scan_gmail(
    http: &dyn GmailHttp,
    token: &str,
    email: &str,
    keep_list: &[String],
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<GmailScanReport, Error> {
    scan_gmail_with_options(
        http,
        token,
        email,
        keep_list,
        &GmailScanOptions::default(),
        progress,
        cancel,
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::gmail::http::HttpResp;

    struct FakeInboxHttp {
        requested_urls: Mutex<Vec<String>>,
    }

    impl GmailHttp for FakeInboxHttp {
        fn request(
            &self,
            _method: &str,
            url: &str,
            _bearer: Option<&str>,
            _body: Option<&str>,
            _content_type: Option<&str>,
            _cancel: &CancelToken,
        ) -> Result<HttpResp, Error> {
            self.requested_urls.lock().unwrap().push(url.to_string());
            if url.contains("q=in%3Atrash") {
                return Ok(HttpResp {
                    status: 200,
                    body: r#"{"resultSizeEstimate":4,"messages":[{"id":"t1"}]}"#.into(),
                });
            }
            if url.contains("/messages?") {
                let ids: Vec<serde_json::Value> = (1..=100)
                    .map(|i| serde_json::json!({ "id": format!("msg{i:03}") }))
                    .collect();
                let body = serde_json::json!({
                    "resultSizeEstimate": 245,
                    "nextPageToken": "NEXT_PAGE_2",
                    "messages": ids
                })
                .to_string();
                return Ok(HttpResp { status: 200, body });
            }
            let id = url
                .split("/messages/")
                .nth(1)
                .and_then(|s| s.split('?').next())
                .unwrap_or("msg001");
            let from = if id == "msg001" {
                "Vietcombank <no-reply@vietcombank.com.vn>"
            } else {
                "Shopee <promo@shopee.vn>"
            };
            let labels = if id == "msg002" {
                serde_json::json!(["INBOX", "UNREAD", "STARRED"])
            } else {
                serde_json::json!(["INBOX"])
            };
            let body = serde_json::json!({
                "id": id,
                "sizeEstimate": 12345,
                "labelIds": labels,
                "payload": {
                    "headers": [
                        { "name": "From", "value": from },
                        { "name": "Subject", "value": format!("Thư số {id}") },
                        { "name": "Date", "value": "Sun, 27 Dec 2026 10:00:00" }
                    ]
                }
            })
            .to_string();
            Ok(HttpResp { status: 200, body })
        }
    }

    #[test]
    fn extracts_email_and_checks_keep_list() {
        assert_eq!(
            extract_email("Vietcombank <no-reply@vietcombank.com.vn>"),
            "no-reply@vietcombank.com.vn"
        );
        assert_eq!(extract_email("user@example.com"), "user@example.com");

        let keep = normalize_keep_list(&["@vietcombank.com.vn, boss@company.vn".into()]);
        assert!(is_kept_sender("no-reply@vietcombank.com.vn", &keep));
        assert!(is_kept_sender("boss@company.vn", &keep));
        assert!(!is_kept_sender("promo@shopee.vn", &keep));
    }

    #[test]
    fn scans_inbox_100_messages_preserving_order_and_pagination() {
        let http = FakeInboxHttp {
            requested_urls: Mutex::new(Vec::new()),
        };
        let keep = vec!["@vietcombank.com.vn".to_string()];
        let opts = GmailScanOptions {
            scope: Some("inbox".into()),
            keyword: Some("shopee".into()),
            page_token: Some("PAGE_1_TOK".into()),
        };
        let report = scan_gmail_with_options(
            &http,
            "tok",
            "me@gmail.com",
            &keep,
            &opts,
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap();

        assert_eq!(report.scope, "inbox");
        assert_eq!(report.page_size, 100);
        assert_eq!(report.messages.len(), 100);
        assert_eq!(report.total_estimate, 245);
        assert_eq!(report.trash_estimate, 4);
        assert_eq!(report.next_page_token.as_deref(), Some("NEXT_PAGE_2"));
        // Giữ đúng thứ tự từ Gmail API dù tải song song
        assert_eq!(report.messages[0].id, "msg001");
        assert!(report.messages[0].protected);
        assert_eq!(report.messages[1].id, "msg002");
        assert!(report.messages[1].unread);
        assert!(report.messages[1].starred);
        assert_eq!(report.messages[99].id, "msg100");
        assert_eq!(report.top_senders[0].email, "promo@shopee.vn");
        assert_eq!(report.top_senders[0].count, 99);

        let urls = http.requested_urls.lock().unwrap();
        assert!(urls.iter().any(|u| u.contains("maxResults=100") && u.contains("pageToken=PAGE_1_TOK") && u.contains("in%3Ainbox%20shopee")));
    }
}
