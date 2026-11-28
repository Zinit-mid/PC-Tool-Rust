//! Mẫu JSON cho câu trả lời của AI và bước APP KIỂM TRA LẠI. App không tin AI:
//! - sai mẫu → bỏ cả câu trả lời (kết quả quét vẫn hiện);
//! - mức độ/độ chắc chắn lạ → bỏ vấn đề đó;
//! - dẫn bằng chứng không có thật → gỡ; không còn bằng chứng → "chưa chắc";
//! - dẫn mục sổ tay không được gửi → gỡ; không dùng mục nào → "Gợi ý chưa kiểm chứng";
//! - nhãn nguồn và trạng thái sổ tay do app gắn; mã hành động lạ → gỡ.

use serde_json::{Value, json};

use super::prompt::Batch;
use crate::doctor::actions::{self, ActionInfo};
use crate::doctor::evidence::truncate_chars;
use crate::doctor::mask::Masker;
use crate::doctor::notebook::{MatchKind, Status};
use crate::framework::Severity;

pub const MAX_ISSUES: usize = 20;
const MAX_TITLE: usize = 150;
const MAX_TEXT: usize = 1200;
/// Nhãn khi không có mục sổ tay nào khớp.
pub const UNVERIFIED_LABEL: &str = "Gợi ý chưa kiểm chứng";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confidence {
    Unsure,
    Medium,
    High,
}

impl Confidence {
    pub fn label(self) -> &'static str {
        match self {
            Confidence::High => "Cao",
            Confidence::Medium => "Vừa",
            Confidence::Unsure => "Chưa chắc",
        }
    }
}

/// Mục sổ tay đã được AI dùng; nhãn lấy từ sổ tay, không lấy từ AI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotebookRef {
    pub id: String,
    pub title: String,
    pub status: Status,
    pub kind: MatchKind,
    pub references: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Diagnosis {
    pub title: String,
    pub severity: Severity,
    pub evidence_ids: Vec<String>,
    pub cause: String,
    pub confidence: Confidence,
    pub remedy: String,
    pub more_checks: String,
    pub notebook: Vec<NotebookRef>,
    /// Nhãn nguồn do app gắn, ví dụ "Theo sổ tay (Có nguồn tham khảo)" hoặc "Gợi ý chưa kiểm chứng".
    pub label: String,
    /// Gợi ý hành động (giai đoạn 1 chỉ hiện, chưa có nút sửa).
    pub actions: Vec<&'static ActionInfo>,
    /// Những gì app đã sửa/gỡ khỏi câu trả lời của AI.
    pub app_notes: Vec<String>,
}

/// Mẫu JSON gửi trong trường `format` của Ollama.
pub fn schema() -> Value {
    let s = json!({ "type": "string" });
    let arr = json!({ "type": "array", "items": { "type": "string" } });
    json!({
        "type": "object",
        "properties": {
            "van_de": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "tieu_de": s,
                        "muc_do": { "type": "string", "enum": ["nghiem_trong", "canh_bao", "thong_tin"] },
                        "bang_chung": arr,
                        "nguyen_nhan": s,
                        "do_chac_chan": { "type": "string", "enum": ["cao", "vua", "chua_chac"] },
                        "cach_xu_ly": s,
                        "can_kiem_tra_them": s,
                        "muc_so_tay": arr,
                        "ma_hanh_dong": arr,
                    },
                    "required": ["tieu_de", "muc_do", "bang_chung", "nguyen_nhan", "do_chac_chan", "cach_xu_ly", "can_kiem_tra_them", "muc_so_tay", "ma_hanh_dong"],
                },
            },
        },
        "required": ["van_de"],
    })
}

/// Lỗi khi cả câu trả lời không dùng được.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadAnswer(pub String);

/// Lấy phần JSON trong câu trả lời (model đôi khi bọc ```json hoặc thêm <think>…</think>).
fn json_part(text: &str) -> &str {
    let t = match text.rfind("</think>") {
        Some(i) => &text[i + "</think>".len()..],
        None => text,
    };
    match (t.find('{'), t.rfind('}')) {
        (Some(a), Some(b)) if b > a => &t[a..=b],
        _ => t,
    }
}

fn str_list(v: &Value) -> Option<Vec<String>> {
    match v {
        Value::Null => Some(Vec::new()),
        Value::Array(a) => a
            .iter()
            .map(|x| x.as_str().map(|s| s.trim().to_string()))
            .collect(),
        Value::String(s) => Some(vec![s.trim().to_string()]),
        _ => None,
    }
}

/// Kiểm tra câu trả lời của AI cho một lần hỏi.
pub fn validate(
    text: &str,
    batch: &Batch<'_>,
    masker: &Masker,
) -> Result<(Vec<Diagnosis>, Vec<String>), BadAnswer> {
    let root: Value = serde_json::from_str(json_part(text))
        .map_err(|_| BadAnswer("AI trả lời không phải JSON hợp lệ.".into()))?;
    let Some(items) = root["van_de"].as_array() else {
        return Err(BadAnswer("AI trả lời thiếu danh sách \"van_de\".".into()));
    };
    let mut warnings = Vec::new();
    if items.len() > MAX_ISSUES {
        warnings.push(format!(
            "AI trả {} vấn đề, app chỉ giữ {MAX_ISSUES}.",
            items.len()
        ));
    }
    let mut out = Vec::new();
    for (i, it) in items.iter().take(MAX_ISSUES).enumerate() {
        match check_issue(it, batch, masker) {
            Ok(d) => out.push(d),
            Err(why) => warnings.push(format!("Bỏ vấn đề thứ {} của AI: {why}", i + 1)),
        }
    }
    Ok((out, warnings))
}

fn check_issue(it: &Value, batch: &Batch<'_>, masker: &Masker) -> Result<Diagnosis, String> {
    let text = |key: &str, max: usize| -> String {
        masker.mask(&truncate_chars(it[key].as_str().unwrap_or(""), max))
    };
    let title = text("tieu_de", MAX_TITLE);
    if title.is_empty() {
        return Err("thiếu tiêu đề".into());
    }
    let severity = match it["muc_do"].as_str() {
        Some("nghiem_trong") => Severity::Critical,
        Some("canh_bao") => Severity::Warning,
        Some("thong_tin") => Severity::Info,
        _ => return Err("mức độ không hợp lệ".into()),
    };
    let mut confidence = match it["do_chac_chan"].as_str() {
        Some("cao") => Confidence::High,
        Some("vua") => Confidence::Medium,
        Some("chua_chac") => Confidence::Unsure,
        _ => return Err("độ chắc chắn không hợp lệ".into()),
    };
    let mut notes = Vec::new();

    // Bằng chứng: chỉ giữ mã có thật trong lần hỏi này.
    let cited = str_list(&it["bang_chung"]).ok_or("danh sách bằng chứng sai kiểu")?;
    let (evidence_ids, fake): (Vec<String>, Vec<String>) =
        cited.into_iter().partition(|id| batch.has_evidence(id));
    let mut evidence_ids = dedup(evidence_ids);
    if !fake.is_empty() {
        notes.push(format!(
            "Đã gỡ mã bằng chứng không có thật: {}",
            truncate_chars(&fake.join(", "), 100)
        ));
    }
    if evidence_ids.is_empty() {
        confidence = Confidence::Unsure;
        notes.push("AI không dẫn được bằng chứng nào nên app ghi \"chưa chắc\".".into());
    }
    evidence_ids.truncate(20);

    // Sổ tay: chỉ mục đã gửi; nhãn lấy từ sổ.
    let refs = str_list(&it["muc_so_tay"]).ok_or("danh sách sổ tay sai kiểu")?;
    let mut notebook = Vec::new();
    for id in dedup(refs) {
        match batch.notebook_match(&id) {
            Some(m) => notebook.push(NotebookRef {
                id: m.entry.id.clone(),
                title: m.entry.title.clone(),
                status: m.entry.status,
                kind: m.kind,
                references: m.entry.references.clone(),
            }),
            None => notes.push(format!(
                "Đã gỡ mục sổ tay không có trong dữ liệu gửi đi: {}",
                truncate_chars(&id, 60)
            )),
        }
    }
    let label = if notebook.is_empty() {
        UNVERIFIED_LABEL.to_string()
    } else {
        let parts: Vec<String> = notebook
            .iter()
            .map(|n| format!("{} ({}, {})", n.title, n.status.label(), n.kind.label()))
            .collect();
        format!("Theo sổ tay: {}", parts.join("; "))
    };
    // Không có sổ tay hoặc chỉ khớp từ khóa → tối đa "Vừa".
    let strong = notebook
        .iter()
        .any(|n| n.kind == MatchKind::SourceAndCode && n.status != Status::Draft);
    if !strong && confidence == Confidence::High {
        confidence = Confidence::Medium;
        notes.push("App hạ độ chắc chắn xuống \"Vừa\" vì chưa khớp sổ tay theo nguồn + mã.".into());
    }

    // Trùng mã chưa đủ để kết luận: luôn phải có "cần kiểm tra thêm".
    let mut more_checks = text("can_kiem_tra_them", MAX_TEXT);
    if more_checks.is_empty() {
        let from_book: Vec<String> = notebook
            .iter()
            .filter_map(|n| batch.notebook_match(&n.id))
            .flat_map(|m| m.entry.checks.iter().take(2).cloned())
            .collect();
        more_checks = if from_book.is_empty() {
            "Cần kiểm tra thêm trên máy trước khi kết luận.".into()
        } else {
            masker.mask(&truncate_chars(&from_book.join(" "), MAX_TEXT))
        };
    }

    // Hành động: chỉ mã trong danh sách cho phép.
    let codes = str_list(&it["ma_hanh_dong"]).ok_or("danh sách hành động sai kiểu")?;
    let mut acts = Vec::new();
    for c in dedup(codes) {
        match actions::find(&c) {
            Some(a) => acts.push(a),
            None => notes.push(format!(
                "Đã gỡ mã hành động không được phép: {}",
                truncate_chars(&c, 60)
            )),
        }
    }

    Ok(Diagnosis {
        title,
        severity,
        evidence_ids,
        cause: text("nguyen_nhan", MAX_TEXT),
        confidence,
        remedy: text("cach_xu_ly", MAX_TEXT),
        more_checks,
        notebook,
        label,
        actions: acts,
        app_notes: notes,
    })
}

fn dedup(v: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in v {
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor::ai::prompt::plan;
    use crate::doctor::evidence::{Area, Evidence};
    use crate::doctor::notebook::{Entry, base_entries};
    use crate::doctor::scan::DoctorScan;

    fn scan() -> DoctorScan {
        let ev = |id: &str, source: &str, code: &str| Evidence {
            id: id.into(),
            area: Area::Events,
            source: source.into(),
            code: code.into(),
            severity: Severity::Critical,
            count: 2,
            first_seen: None,
            last_seen: None,
            summary: "s".into(),
            sample: "The system has rebooted without cleanly shutting down first.".into(),
        };
        DoctorScan {
            sections: vec![],
            evidence: vec![
                ev("E1", "Microsoft-Windows-Kernel-Power", "41"),
                ev("E2", "Vendor", "41"),
            ],
            dropped_evidence: 0,
            is_admin: Some(true),
            scanned_at: 0,
            cancelled: false,
            masker: Masker::new(&["zen"], &[]),
        }
    }

    fn run(answer: &str) -> Result<(Vec<Diagnosis>, Vec<String>), BadAnswer> {
        let s = scan();
        let entries: Vec<&Entry> = base_entries().iter().collect();
        let (batches, _) = plan(&s, &entries, 8192);
        validate(answer, &batches[0], &s.masker)
    }

    fn issue(extra: &str) -> String {
        format!(
            r#"{{"van_de":[{{"tieu_de":"Máy tắt đột ngột","muc_do":"nghiem_trong","bang_chung":["E1"],"nguyen_nhan":"Có thể do nguồn","do_chac_chan":"cao","cach_xu_ly":"Kiểm tra nguồn","can_kiem_tra_them":"Xem BugcheckCode","muc_so_tay":["kernel-power-41"],"ma_hanh_dong":[]{extra}}}]}}"#
        )
    }

    #[test]
    fn good_answer_is_kept_with_app_labels() {
        let (d, w) = run(&issue("")).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].confidence, Confidence::High);
        assert_eq!(d[0].notebook[0].status, Status::Sourced);
        assert!(d[0].label.starts_with("Theo sổ tay:"));
        assert!(d[0].label.contains("Có nguồn tham khảo"));
        assert!(!d[0].notebook[0].references.is_empty());
    }

    #[test]
    fn not_json_or_wrong_shape_is_rejected() {
        assert!(run("Tôi nghĩ máy bạn bị hỏng nguồn.").is_err());
        assert!(run(r#"{"issues":[]}"#).is_err());
        assert!(run(r#"{"van_de":"không phải mảng"}"#).is_err());
    }

    #[test]
    fn json_inside_think_or_code_fence_is_accepted() {
        let wrapped = format!("<think>{{nháp}}</think>\n```json\n{}\n```", issue(""));
        assert_eq!(run(&wrapped).unwrap().0.len(), 1);
    }

    #[test]
    fn bad_enum_values_drop_the_issue() {
        let a = issue("").replace("\"nghiem_trong\"", "\"rat_nang\"");
        let (d, w) = run(&a).unwrap();
        assert!(d.is_empty());
        assert!(w[0].contains("mức độ"));
        let a = issue("").replace("\"cao\"", "\"100%\"");
        assert!(run(&a).unwrap().0.is_empty());
    }

    #[test]
    fn fake_evidence_is_removed_and_marks_unsure() {
        let a = issue("").replace(r#"["E1"]"#, r#"["E99","E1000"]"#);
        let (d, _) = run(&a).unwrap();
        assert!(d[0].evidence_ids.is_empty());
        assert_eq!(d[0].confidence, Confidence::Unsure);
        assert!(d[0].app_notes.iter().any(|n| n.contains("E99")));
    }

    #[test]
    fn unknown_notebook_entry_gives_unverified_label_and_lower_confidence() {
        let a = issue("").replace(r#"["kernel-power-41"]"#, r#"["muc-bia-ra"]"#);
        let (d, _) = run(&a).unwrap();
        assert!(d[0].notebook.is_empty());
        assert_eq!(d[0].label, UNVERIFIED_LABEL);
        assert_eq!(d[0].confidence, Confidence::Medium);
    }

    #[test]
    fn ai_cannot_set_status_or_source_labels() {
        // AI tự thêm trường trạng thái: bị bỏ qua, nhãn vẫn lấy từ sổ tay.
        let a = issue(r#","trang_thai":"da_hieu_qua","nhan":"Đã kiểm chứng""#);
        let (d, _) = run(&a).unwrap();
        assert_eq!(d[0].notebook[0].status, Status::Sourced);
        assert!(!d[0].label.contains("Đã kiểm chứng"));
    }

    #[test]
    fn unknown_actions_are_removed() {
        let a = issue("").replace(
            r#""ma_hanh_dong":[]"#,
            r#""ma_hanh_dong":["flush_dns","powershell Remove-Item C:\\ -Recurse"]"#,
        );
        let (d, _) = run(&a).unwrap();
        assert_eq!(d[0].actions.len(), 1);
        assert_eq!(d[0].actions[0].code, "flush_dns");
        assert!(d[0].app_notes.iter().any(|n| n.contains("không được phép")));
    }

    #[test]
    fn missing_more_checks_is_filled_from_notebook() {
        let a = issue("").replace("Xem BugcheckCode", "");
        let (d, _) = run(&a).unwrap();
        assert!(!d[0].more_checks.is_empty());
    }

    #[test]
    fn ai_text_is_masked_and_trimmed() {
        let long = "a".repeat(5000);
        let a = issue("").replace(
            "Có thể do nguồn",
            &format!("Tài khoản zen, IP 10.0.0.5 {long}"),
        );
        let (d, _) = run(&a).unwrap();
        assert!(d[0].cause.contains("<người dùng>") && d[0].cause.contains("<IP>"));
        assert!(d[0].cause.chars().count() <= 1300);
    }

    #[test]
    fn too_many_issues_are_capped() {
        let one = issue("");
        let item = &one[r#"{"van_de":["#.len()..one.len() - 2];
        let many = format!(r#"{{"van_de":[{}]}}"#, vec![item; 30].join(","));
        let (d, w) = run(&many).unwrap();
        assert_eq!(d.len(), MAX_ISSUES);
        assert!(!w.is_empty());
    }

    #[test]
    fn schema_is_valid_json_schema_shape() {
        let s = schema();
        assert_eq!(s["required"][0], "van_de");
        assert_eq!(
            s["properties"]["van_de"]["items"]["properties"]["muc_do"]["enum"][0],
            "nghiem_trong"
        );
    }
}
