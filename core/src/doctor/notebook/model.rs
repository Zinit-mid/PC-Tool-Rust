//! Cấu trúc Sổ tay lỗi. Tên trường JSON là tiếng Việt không dấu để người dùng tự đọc/sửa được.
//! Nội dung sổ chỉ là CHỮ để đọc; app không bao giờ chạy lệnh trong sổ.

use serde::{Deserialize, Serialize};

use crate::doctor::actions;

pub const CURRENT_SCHEMA: u32 = 1;

/// Trạng thái một mục. App tự gắn nhãn này khi hiển thị, AI không được tự đặt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Status {
    #[serde(rename = "nhap")]
    #[default]
    Draft,
    #[serde(rename = "co_nguon")]
    Sourced,
    #[serde(rename = "da_hieu_qua")]
    WorkedHere,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Draft => "Nháp",
            Status::Sourced => "Có nguồn tham khảo",
            Status::WorkedHere => "Đã hiệu quả trên máy này",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Entry {
    /// Mã ổn định, ví dụ "kernel-power-41".
    #[serde(rename = "ma")]
    pub id: String,
    #[serde(rename = "ten")]
    pub title: String,
    /// Nguồn lỗi (provider), ví dụ "Microsoft-Windows-Kernel-Power". Rỗng = chỉ tìm theo từ khóa.
    #[serde(rename = "nguon", default)]
    pub source: String,
    /// Mã sự kiện / mã lỗi, ví dụ ["41"]. Chỉ khớp khi CÙNG nguồn.
    #[serde(rename = "ma_loi", default)]
    pub codes: Vec<String>,
    #[serde(rename = "tu_khoa", default)]
    pub keywords: Vec<String>,
    /// Phiên bản Windows hoặc phần cứng liên quan.
    #[serde(rename = "ap_dung", default)]
    pub applies_to: String,
    #[serde(rename = "trieu_chung", default)]
    pub symptoms: String,
    #[serde(rename = "nguyen_nhan", default)]
    pub causes: Vec<String>,
    #[serde(rename = "cach_kiem_tra", default)]
    pub checks: Vec<String>,
    #[serde(rename = "cac_buoc_sua", default)]
    pub fix_steps: Vec<String>,
    #[serde(rename = "rui_ro", default)]
    pub risks: String,
    #[serde(rename = "hoan_tac", default)]
    pub undo: String,
    /// Link tham khảo (chỉ https).
    #[serde(rename = "tham_khao", default)]
    pub references: Vec<String>,
    /// Ngày cập nhật YYYY-MM-DD.
    #[serde(rename = "cap_nhat", default)]
    pub updated: String,
    #[serde(rename = "trang_thai", default)]
    pub status: Status,
    /// Mã hành động gợi ý, chỉ lấy trong danh sách cho phép (`actions::ACTIONS`).
    #[serde(rename = "hanh_dong", default)]
    pub actions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct NotebookFile {
    #[serde(rename = "phien_ban")]
    pub schema_version: u32,
    #[serde(rename = "an_muc_goc", default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_base: Vec<String>,
    #[serde(rename = "muc")]
    pub entries: Vec<Entry>,
}

const MAX_TEXT: usize = 4000;
const MAX_LIST: usize = 30;

pub fn is_valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')
        })
}

/// Link tham khảo hợp lệ: https, không có tài khoản/mật khẩu, dài tối đa 2048 (CLAUDE.md quy tắc 3).
pub fn is_valid_reference(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    url.len() <= 2048
        && !host.is_empty()
        && !host.contains('@')
        && host.contains('.')
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn is_valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
        && (1..=12).contains(&s[5..7].parse::<u32>().unwrap_or(0))
        && (1..=31).contains(&s[8..10].parse::<u32>().unwrap_or(0))
}

/// Kiểm tra một mục. Trả danh sách lỗi tiếng Việt (rỗng = hợp lệ).
pub fn validate(e: &Entry) -> Vec<String> {
    let mut errors = Vec::new();
    if !is_valid_id(&e.id) {
        errors.push(
            "Mã mục chỉ gồm chữ thường không dấu, số, '.', '_', '-' (tối đa 64 ký tự).".into(),
        );
    }
    if e.title.trim().is_empty() || e.title.chars().count() > 200 {
        errors.push("Tên lỗi không được trống và tối đa 200 ký tự.".into());
    }
    let texts = [&e.source, &e.applies_to, &e.symptoms, &e.risks, &e.undo];
    if texts.iter().any(|t| t.chars().count() > MAX_TEXT) {
        errors.push(format!("Một ô chữ dài quá {MAX_TEXT} ký tự."));
    }
    let lists = [
        &e.codes,
        &e.keywords,
        &e.causes,
        &e.checks,
        &e.fix_steps,
        &e.references,
        &e.actions,
    ];
    if lists.iter().any(|l| l.len() > MAX_LIST) {
        errors.push(format!("Một danh sách có quá {MAX_LIST} dòng."));
    }
    if lists
        .iter()
        .any(|l| l.iter().any(|t| t.chars().count() > MAX_TEXT))
    {
        errors.push(format!("Một dòng dài quá {MAX_TEXT} ký tự."));
    }
    if e.source.trim().is_empty() && !e.codes.is_empty() {
        errors.push("Có mã lỗi thì phải ghi nguồn lỗi (cùng mã ở nguồn khác là lỗi khác).".into());
    }
    if e.codes.is_empty() && e.keywords.iter().all(|k| k.trim().is_empty()) {
        errors.push("Cần ít nhất một mã lỗi hoặc một từ khóa để tìm được mục này.".into());
    }
    if let Some(bad) = e.references.iter().find(|r| !is_valid_reference(r)) {
        errors.push(format!(
            "Link tham khảo không hợp lệ (chỉ nhận https): {bad}"
        ));
    }
    if !e.updated.is_empty() && !is_valid_date(&e.updated) {
        errors.push("Ngày cập nhật phải dạng YYYY-MM-DD.".into());
    }
    if let Some(bad) = e.actions.iter().find(|a| !actions::is_allowed(a)) {
        errors.push(format!(
            "Mã hành động không có trong danh sách cho phép: {bad}"
        ));
    }
    if e.status != Status::Draft && e.references.is_empty() {
        errors.push("Mục không phải Nháp phải có ít nhất một link tham khảo.".into());
    }
    errors
}

#[cfg(test)]
pub(crate) fn sample(id: &str) -> Entry {
    Entry {
        id: id.into(),
        title: "Lỗi mẫu".into(),
        source: "disk".into(),
        codes: vec!["153".into()],
        keywords: vec!["retried".into()],
        references: vec!["https://learn.microsoft.com/x".into()],
        updated: "2026-11-28".into(),
        status: Status::Sourced,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_is_valid() {
        assert!(validate(&sample("a")).is_empty());
    }

    #[test]
    fn rejects_bad_fields() {
        let mut e = sample("A B");
        e.references = vec!["http://x.com".into()];
        e.actions = vec!["rm -rf".into()];
        e.updated = "28/11/2026".into();
        let errs = validate(&e);
        assert!(errs.iter().any(|m| m.contains("Mã mục")));
        assert!(errs.iter().any(|m| m.contains("https")));
        assert!(errs.iter().any(|m| m.contains("hành động")));
        assert!(errs.iter().any(|m| m.contains("YYYY-MM-DD")));
    }

    #[test]
    fn codes_need_source_and_sourced_needs_reference() {
        let mut e = sample("a");
        e.source.clear();
        e.references.clear();
        let errs = validate(&e);
        assert!(errs.iter().any(|m| m.contains("nguồn lỗi")));
        assert!(errs.iter().any(|m| m.contains("link tham khảo")));
    }

    #[test]
    fn references_reject_userinfo_and_spaces() {
        assert!(is_valid_reference(
            "https://support.microsoft.com/en-us/windows/a"
        ));
        assert!(!is_valid_reference("https://user:pw@evil.com/"));
        assert!(!is_valid_reference("https://a b.com"));
        assert!(!is_valid_reference(&format!(
            "https://a.com/{}",
            "x".repeat(2050)
        )));
    }

    #[test]
    fn json_field_names_are_vietnamese() {
        let s = serde_json::to_string(&sample("a")).unwrap();
        assert!(s.contains("\"ma\":\"a\"") && s.contains("\"trang_thai\":\"co_nguon\""));
    }
}
