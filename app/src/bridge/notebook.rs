//! Trang "Sổ tay lỗi": xem, tìm, thêm, sửa, xóa (mục gốc chỉ ẩn), hiện lại, đánh dấu
//! "Đã hiệu quả trên máy này" (đủ 3 ô), nhập / xuất.
//!
//! Sổ tay chỉ là file dữ liệu của app nên ghi trực tiếp qua lõi (ghi an toàn, giữ 3 bản .bak),
//! như danh sách Cài nhanh. Lõi kiểm tra mã mục, link https, độ dài, file nhập ≤1.000.000 byte
//! và ≤500 mục. Nội dung sổ chỉ là CHỮ, app không chạy lệnh nào trong sổ.

use std::path::Path;

use pctool_core::doctor::notebook::{
    Entry, Notebook, NotebookState, OpResult, Origin, Status, WorkedConfirmation,
};
use pctool_core::framework::local_time;
use serde::{Deserialize, Serialize};

const MAX_PATH: usize = 4096;
const MAX_QUERY: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryView {
    pub form: EntryForm,
    pub status_label: &'static str,
    /// `base` (sổ gốc), `user` (của bạn), `override` (gốc đã sửa).
    pub origin: &'static str,
    pub updated: String,
    pub worked: bool,
    /// Mã hành động gợi ý (chỉ là chữ, chưa có nút sửa).
    pub actions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotebookView {
    pub entries: Vec<EntryView>,
    pub total: usize,
    pub hidden_count: usize,
    pub read_only: bool,
    pub warnings: Vec<String>,
}

/// Các ô của form Thêm / Sửa (cũng là bản nháp AI gửi lên form).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct EntryForm {
    pub id: String,
    pub title: String,
    pub source: String,
    pub codes: Vec<String>,
    pub keywords: Vec<String>,
    pub applies_to: String,
    pub symptoms: String,
    pub causes: Vec<String>,
    pub checks: Vec<String>,
    pub fix_steps: Vec<String>,
    pub risks: String,
    pub undo: String,
    pub references: Vec<String>,
    /// `draft` hoặc `sourced` ("Đã hiệu quả" chỉ đặt bằng nút riêng).
    pub status: String,
}

impl EntryForm {
    pub fn from_entry(e: &Entry) -> Self {
        Self {
            id: e.id.clone(),
            title: e.title.clone(),
            source: e.source.clone(),
            codes: e.codes.clone(),
            keywords: e.keywords.clone(),
            applies_to: e.applies_to.clone(),
            symptoms: e.symptoms.clone(),
            causes: e.causes.clone(),
            checks: e.checks.clone(),
            fix_steps: e.fix_steps.clone(),
            risks: e.risks.clone(),
            undo: e.undo.clone(),
            references: e.references.clone(),
            status: match e.status {
                Status::Draft => "draft",
                Status::Sourced | Status::WorkedHere => "sourced",
            }
            .into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeView {
    pub ok: bool,
    pub message: String,
    pub view: NotebookView,
}

fn origin_code(o: Origin) -> &'static str {
    match o {
        Origin::Base => "base",
        Origin::User => "user",
        Origin::UserOverride => "override",
    }
}

fn view_of(state: &NotebookState, query: &str) -> NotebookView {
    let shown: Vec<&str> = state
        .search_text(query)
        .into_iter()
        .map(|e| e.id.as_str())
        .collect();
    let entries = state
        .entries
        .iter()
        .filter(|(e, _)| shown.contains(&e.id.as_str()))
        .map(|(e, o)| EntryView {
            form: EntryForm::from_entry(e),
            status_label: e.status.label(),
            origin: origin_code(*o),
            updated: e.updated.clone(),
            worked: e.status == Status::WorkedHere,
            actions: e.actions.clone(),
        })
        .collect();
    NotebookView {
        entries,
        total: state.entries.len(),
        hidden_count: state.hidden_base.len(),
        read_only: state.read_only,
        warnings: state.warnings.clone(),
    }
}

/// Danh sách mục, lọc theo ô Tìm (rỗng = tất cả).
pub fn list(nb: &Notebook, query: &str) -> Result<NotebookView, String> {
    if query.len() > MAX_QUERY {
        return Err("Chữ tìm quá dài.".into());
    }
    Ok(view_of(&nb.load(), query))
}

fn changed(nb: &Notebook, r: OpResult) -> ChangeView {
    ChangeView {
        ok: r.ok,
        message: r.message,
        view: view_of(&nb.load(), ""),
    }
}

fn clean_list(v: &[String]) -> Vec<String> {
    v.iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Ngày hôm nay dạng YYYY-MM-DD (giờ máy).
pub fn today() -> String {
    let t = local_time::now();
    format!("{:04}-{:02}-{:02}", t.year, t.month, t.day)
}

/// Nút Lưu của form. `new_entry`: đang Thêm (mã trùng mục đã có thì từ chối, không ghi đè).
/// Khi Sửa: giữ mã hành động và trạng thái "Đã hiệu quả" sẵn có (form không đặt được chúng).
pub fn save(nb: &Notebook, form: &EntryForm, new_entry: bool, today: &str) -> ChangeView {
    let state = nb.load();
    let id = form.id.trim().to_string();
    let existing = state.get(&id);
    if new_entry && existing.is_some() {
        return changed(
            nb,
            OpResult {
                ok: false,
                message: format!("Đã có mục mã \"{id}\". Hãy đổi mã hoặc bấm Sửa mục đó."),
            },
        );
    }
    let status = match form.status.as_str() {
        "draft" => Status::Draft,
        "sourced" => Status::Sourced,
        _ => {
            return changed(
                nb,
                OpResult {
                    ok: false,
                    message: "Trạng thái không hợp lệ.".into(),
                },
            );
        }
    };
    let worked = existing.is_some_and(|e| e.status == Status::WorkedHere);
    let entry = Entry {
        id,
        title: form.title.trim().to_string(),
        source: form.source.trim().to_string(),
        codes: clean_list(&form.codes),
        keywords: clean_list(&form.keywords),
        applies_to: form.applies_to.trim().to_string(),
        symptoms: form.symptoms.trim().to_string(),
        causes: clean_list(&form.causes),
        checks: clean_list(&form.checks),
        fix_steps: clean_list(&form.fix_steps),
        risks: form.risks.trim().to_string(),
        undo: form.undo.trim().to_string(),
        references: clean_list(&form.references),
        updated: today.to_string(),
        status: if worked && status == Status::Sourced {
            Status::WorkedHere
        } else {
            status
        },
        actions: existing.map(|e| e.actions.clone()).unwrap_or_default(),
    };
    let r = nb.save_entry(&entry);
    changed(nb, r)
}

/// Nút Xóa: mục của bạn thì xóa; mục gốc thì chỉ ẩn.
pub fn remove(nb: &Notebook, id: &str) -> ChangeView {
    let r = nb.remove(id);
    changed(nb, r)
}

pub fn restore_hidden(nb: &Notebook) -> ChangeView {
    let r = nb.restore_hidden_base();
    changed(nb, r)
}

/// "Đã hiệu quả trên máy này": cả 3 ô phải được tick (lõi kiểm tra lại).
pub fn mark_worked(
    nb: &Notebook,
    id: &str,
    fixed: bool,
    rescanned_clean: bool,
    user_confirmed: bool,
) -> ChangeView {
    let r = nb.mark_worked(
        id,
        WorkedConfirmation {
            fixed,
            rescanned_clean,
            user_confirmed,
        },
    );
    changed(nb, r)
}

/// Nút Xuất: `path` do hộp Lưu file trả về.
pub fn export_to(nb: &Notebook, path: &str) -> Result<String, String> {
    if path.len() > MAX_PATH {
        return Err("Đường dẫn quá dài.".into());
    }
    std::fs::write(path, nb.export()).map_err(|e| format!("Không ghi được file: {e}"))?;
    Ok(format!(
        "Đã xuất sổ của bạn (mục bạn thêm và mục gốc đã sửa) ra {path}."
    ))
}

/// Nút Nhập: `path` do hộp Mở file trả về. Mục nhập vào thành "Nháp", mã trùng thì bỏ qua.
pub fn import_from(nb: &Notebook, path: &str) -> Result<ChangeView, String> {
    if path.len() > MAX_PATH {
        return Err("Đường dẫn quá dài.".into());
    }
    let r = nb.import_file(Path::new(path));
    if let Some(e) = r.error {
        return Err(e);
    }
    let mut message = format!("Đã nhập {} mục (đều là Nháp).", r.added);
    if !r.skipped.is_empty() {
        let shown: Vec<&str> = r.skipped.iter().take(10).map(String::as_str).collect();
        message.push_str(&format!(
            " Bỏ qua {} mục: {}",
            r.skipped.len(),
            shown.join("; ")
        ));
    }
    for n in &r.notes {
        message.push(' ');
        message.push_str(n);
    }
    Ok(changed(nb, OpResult { ok: true, message }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::test_support::TempDir;
    use pctool_core::doctor::notebook::base_entries;

    fn form(id: &str) -> EntryForm {
        EntryForm {
            id: id.into(),
            title: "Lỗi thử".into(),
            source: "disk".into(),
            codes: vec!["153".into(), " ".into()],
            keywords: vec!["retried".into()],
            references: vec!["https://learn.microsoft.com/x".into()],
            status: "sourced".into(),
            ..Default::default()
        }
    }

    fn find<'a>(v: &'a NotebookView, id: &str) -> Option<&'a EntryView> {
        v.entries.iter().find(|e| e.form.id == id)
    }

    #[test]
    fn add_edit_delete_hide_restore_and_search() {
        let dir = TempDir::new("nb-crud");
        let nb = Notebook::new(dir.0.join("so.json"));
        let base = base_entries()[0].id.clone();
        let base_count = list(&nb, "").unwrap().total;
        assert!(base_count > 0);
        assert_eq!(find(&list(&nb, "").unwrap(), &base).unwrap().origin, "base");

        let c = save(&nb, &form("loi-thu"), true, "2026-11-29");
        assert!(c.ok, "{}", c.message);
        let e = find(&c.view, "loi-thu").unwrap();
        assert_eq!(e.origin, "user");
        assert_eq!(e.form.codes, vec!["153"], "dòng trống bị bỏ");
        assert_eq!(e.updated, "2026-11-29");

        // Thêm trùng mã: từ chối, không ghi đè.
        let mut dup = form("loi-thu");
        dup.title = "Khác lạ".into();
        let c = save(&nb, &dup, true, "2026-11-29");
        assert!(!c.ok);
        assert_eq!(find(&c.view, "loi-thu").unwrap().form.title, "Lỗi thử");

        // Sửa.
        let c = save(&nb, &dup, false, "2026-11-30");
        assert!(c.ok, "{}", c.message);
        assert_eq!(find(&c.view, "loi-thu").unwrap().form.title, "Khác lạ");

        // Tìm.
        assert_eq!(list(&nb, "KHÁC LẠ").unwrap().entries.len(), 1);
        assert!(list(&nb, &"x".repeat(300)).is_err());

        // Dữ liệu sai: lõi từ chối.
        let mut bad = form("Mã Sai");
        bad.references = vec!["http://x.example".into()];
        assert!(!save(&nb, &bad, true, "2026-11-29").ok);
        let mut bad = form("loi-2");
        bad.status = "da_hieu_qua".into();
        assert!(
            !save(&nb, &bad, true, "2026-11-29").ok,
            "không tự đặt Đã hiệu quả"
        );

        // Sửa mục gốc -> gốc đã sửa.
        let mut b = EntryForm::from_entry(&base_entries()[0]);
        b.title = "Gốc đã sửa".into();
        let c = save(&nb, &b, false, "2026-11-29");
        assert!(c.ok, "{}", c.message);
        assert_eq!(find(&c.view, &base).unwrap().origin, "override");

        // Xóa mục của bạn.
        let c = remove(&nb, "loi-thu");
        assert!(c.ok);
        assert!(find(&c.view, "loi-thu").is_none());

        // Xóa mục gốc: chỉ ẩn; hiện lại được.
        let other = base_entries()[1].id.clone();
        let c = remove(&nb, &other);
        assert!(c.ok);
        assert!(find(&c.view, &other).is_none());
        assert_eq!(c.view.hidden_count, 1);
        let c = restore_hidden(&nb);
        assert!(find(&c.view, &other).is_some());
        assert_eq!(c.view.hidden_count, 0);
        assert!(dir.0.join("so.json").exists());
    }

    #[test]
    fn worked_needs_all_three_boxes_and_is_kept_on_edit() {
        let dir = TempDir::new("nb-worked");
        let nb = Notebook::new(dir.0.join("so.json"));
        assert!(save(&nb, &form("loi-thu"), true, "2026-11-29").ok);
        for (a, b, c) in [
            (false, true, true),
            (true, false, true),
            (true, true, false),
        ] {
            let r = mark_worked(&nb, "loi-thu", a, b, c);
            assert!(!r.ok);
            assert!(!find(&r.view, "loi-thu").unwrap().worked);
        }
        let r = mark_worked(&nb, "loi-thu", true, true, true);
        assert!(r.ok, "{}", r.message);
        assert!(find(&r.view, "loi-thu").unwrap().worked);
        // Sửa lại mục: vẫn giữ "Đã hiệu quả".
        let r = save(&nb, &form("loi-thu"), false, "2026-11-30");
        assert!(r.ok, "{}", r.message);
        let e = find(&r.view, "loi-thu").unwrap();
        assert!(e.worked);
        assert_eq!(e.status_label, Status::WorkedHere.label());
    }

    #[test]
    fn export_import_round_trip_and_limits() {
        let dir = TempDir::new("nb-io");
        let nb = Notebook::new(dir.0.join("so.json"));
        assert!(save(&nb, &form("loi-thu"), true, "2026-11-29").ok);
        let out = dir.0.join("xuat.json");
        export_to(&nb, out.to_str().unwrap()).unwrap();

        let other = Notebook::new(dir.0.join("khac.json"));
        let c = import_from(&other, out.to_str().unwrap()).unwrap();
        assert!(c.message.contains("Đã nhập 1"), "{}", c.message);
        let e = find(&c.view, "loi-thu").unwrap();
        assert_eq!(e.form.status, "draft", "mục nhập vào thành Nháp");
        // Nhập lại: trùng mã thì bỏ qua.
        let c = import_from(&other, out.to_str().unwrap()).unwrap();
        assert!(c.message.contains("Đã nhập 0"), "{}", c.message);

        // Quá lớn.
        let big = dir.0.join("lon.json");
        std::fs::write(&big, vec![b' '; 1_000_001]).unwrap();
        assert!(
            import_from(&other, big.to_str().unwrap())
                .unwrap_err()
                .contains("quá lớn")
        );
        // Quá nhiều mục.
        let mut items = Vec::new();
        for i in 0..501 {
            items.push(format!(
                r#"{{"ma":"m{i}","ten":"t","nguon":"","tu_khoa":["abc"]}}"#
            ));
        }
        let many = dir.0.join("nhieu.json");
        std::fs::write(
            &many,
            format!(r#"{{"phien_ban":1,"muc":[{}]}}"#, items.join(",")),
        )
        .unwrap();
        assert!(
            import_from(&other, many.to_str().unwrap())
                .unwrap_err()
                .contains("quá nhiều")
        );
        // File không có / hỏng.
        assert!(import_from(&other, dir.0.join("khong-co.json").to_str().unwrap()).is_err());
        let broken = dir.0.join("hong.json");
        std::fs::write(&broken, "không phải json").unwrap();
        assert!(import_from(&other, broken.to_str().unwrap()).is_err());
        assert!(export_to(&nb, &"x".repeat(5000)).is_err());
        assert_eq!(today().len(), 10);
    }
}
