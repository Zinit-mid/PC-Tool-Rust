//! Quét Gmail (CHỈ ĐỌC): phân loại theo nhóm sẵn + gom theo người gửi nhiều nhất,
//! luôn bỏ qua thư gắn sao / quan trọng và đánh dấu bảo vệ các địa chỉ trong danh sách giữ lại.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::http::{GmailHttp, url_encode};
use crate::framework::atomic_file::write_atomic;
use crate::framework::{CancelToken, Error, paths};

const API_BASE: &str = "https://gmail.googleapis.com/gmail/v1/users/me";

#[derive(Debug, Clone, Copy)]
pub struct Preset {
    pub id: &'static str,
    pub title: &'static str,
    pub query: &'static str,
}

/// 5 nhóm quét sẵn: luôn loại trừ thư gắn sao, quan trọng và thùng rác.
pub const PRESETS: &[Preset] = &[
    Preset {
        id: "promotions",
        title: "Quảng cáo / khuyến mãi cũ (>30 ngày)",
        query: "category:promotions older_than:30d -is:starred -is:important -in:trash",
    },
    Preset {
        id: "social",
        title: "Thông báo mạng xã hội cũ (>30 ngày)",
        query: "category:social older_than:30d -is:starred -is:important -in:trash",
    },
    Preset {
        id: "newsletters",
        title: "Bản tin có nút Hủy đăng ký (>60 ngày)",
        query: "\"unsubscribe\" older_than:60d -is:starred -is:important -in:trash",
    },
    Preset {
        id: "old_unread",
        title: "Thư chưa đọc quá lâu (>180 ngày)",
        query: "is:unread older_than:180d -is:starred -is:important -in:trash",
    },
    Preset {
        id: "large",
        title: "Thư đính kèm nặng (>10 MB)",
        query: "larger:10M -is:starred -is:important -in:trash",
    },
];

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
    pub trash_estimate: u64,
    pub categories: Vec<CategorySummary>,
    pub top_senders: Vec<SenderGroup>,
    pub keep_list: Vec<String>,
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

fn list_message_ids(
    http: &dyn GmailHttp,
    token: &str,
    query: &str,
    max_results: usize,
    cancel: &CancelToken,
) -> Result<(u64, Vec<String>), Error> {
    let url = format!(
        "{API_BASE}/messages?q={}&maxResults={max_results}",
        url_encode(query)
    );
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
    Ok((estimate, ids))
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
    let resp = http.request("GET", &url, Some(token), None, None, cancel)?;
    if resp.status != 200 {
        return Err(Error::other(format!(
            "Không đọc được thông tin thư {id} (HTTP {}).",
            resp.status
        )));
    }
    let v: Value = serde_json::from_str(&resp.body)
        .map_err(|_| Error::other("Phản hồi chi tiết thư Gmail không hợp lệ."))?;
    let size_estimate = v["sizeEstimate"].as_u64().unwrap_or(0);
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
    })
}

/// Quét Gmail: 5 nhóm sẵn + gom theo người gửi nhiều nhất + ước lượng Thùng rác.
pub fn scan_gmail(
    http: &dyn GmailHttp,
    token: &str,
    email: &str,
    keep_list: &[String],
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<GmailScanReport, Error> {
    progress("Đang kiểm tra Thùng rác Gmail...");
    let (trash_estimate, _) = list_message_ids(http, token, "in:trash", 1, cancel)?;

    let mut categories = Vec::new();
    let mut all_msgs: BTreeMap<String, EmailSummary> = BTreeMap::new();

    for p in PRESETS {
        cancel.check()?;
        progress(&format!("Đang quét: {}...", p.title));
        let (estimate, ids) = list_message_ids(http, token, p.query, 50, cancel)?;
        let mut msgs = Vec::new();
        for id in ids.into_iter().take(25) {
            cancel.check()?;
            let summary = if let Some(cached) = all_msgs.get(&id) {
                cached.clone()
            } else {
                match fetch_metadata(http, token, &id, keep_list, cancel) {
                    Ok(m) => {
                        all_msgs.insert(id.clone(), m.clone());
                        m
                    }
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(_) => continue,
                }
            };
            msgs.push(summary);
        }
        categories.push(CategorySummary {
            id: p.id.to_string(),
            title: p.title.to_string(),
            total_estimate: estimate,
            messages: msgs,
        });
    }

    // Gom nhóm theo người gửi từ tất cả thư đã quét.
    let mut by_sender: BTreeMap<String, SenderGroup> = BTreeMap::new();
    for m in all_msgs.values() {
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

    Ok(GmailScanReport {
        email: email.to_string(),
        trash_estimate,
        categories,
        top_senders,
        keep_list: keep_list.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
