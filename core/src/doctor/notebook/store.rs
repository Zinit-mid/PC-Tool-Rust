//! Lưu/đọc Sổ tay lỗi.
//! - Sổ gốc (`base.json`) nhúng trong file chạy: cập nhật app chỉ thay sổ gốc.
//! - Sổ người dùng: `%ProgramData%\PCTool\notebook.user.json`, cập nhật app không đụng tới.
//!   Cùng mã thì bản người dùng thắng.
//!
//! Ghi nguyên tử, giữ 3 bản .bak; file hỏng thì đổi tên `.corrupt` (không xóa) và dùng bản .bak
//! mới nhất còn tốt; file do bản app mới hơn tạo thì chỉ đọc.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::model::{CURRENT_SCHEMA, Entry, NotebookFile, Status, validate};
use crate::framework::atomic_file::{with_suffix, write_atomic};
use crate::framework::{logger, paths};

/// Giới hạn file nhập và file sổ (CLAUDE.md quy tắc 3).
pub const MAX_IMPORT_BYTES: usize = 1_000_000;
pub const MAX_IMPORT_ITEMS: usize = 500;

const BASE_JSON: &str = include_str!("base.json");

/// Sổ gốc đi kèm app. Hỏng (chỉ xảy ra khi lập trình sai) thì trả rỗng; test bảo đảm không hỏng.
pub fn base_entries() -> &'static [Entry] {
    static BASE: OnceLock<Vec<Entry>> = OnceLock::new();
    BASE.get_or_init(|| match parse_base(BASE_JSON) {
        Ok(v) => v,
        Err(e) => {
            logger::error(&format!("Sổ tay gốc bị hỏng: {e}"));
            Vec::new()
        }
    })
}

fn parse_base(json: &str) -> Result<Vec<Entry>, String> {
    let file: NotebookFile = serde_json::from_str(json).map_err(|e| e.to_string())?;
    for e in &file.entries {
        if let Some(err) = validate(e).first() {
            return Err(format!("{}: {err}", e.id));
        }
    }
    Ok(file.entries)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Base,
    User,
    /// Mục gốc đã được người dùng sửa (bản người dùng thắng).
    UserOverride,
}

#[derive(Debug, Clone)]
pub struct NotebookState {
    pub entries: Vec<(Entry, Origin)>,
    pub hidden_base: Vec<String>,
    pub read_only: bool,
    pub warnings: Vec<String>,
}

impl NotebookState {
    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|(e, _)| e.id == id)
            .map(|(e, _)| e)
    }

    pub fn list(&self) -> Vec<&Entry> {
        self.entries.iter().map(|(e, _)| e).collect()
    }

    /// Tìm trong tên, mã, nguồn, từ khóa, triệu chứng (không phân biệt hoa/thường).
    pub fn search_text(&self, query: &str) -> Vec<&Entry> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return self.list();
        }
        self.list()
            .into_iter()
            .filter(|e| {
                let hay = format!(
                    "{} {} {} {} {} {}",
                    e.id,
                    e.title,
                    e.source,
                    e.codes.join(" "),
                    e.keywords.join(" "),
                    e.symptoms
                )
                .to_lowercase();
                hay.contains(&q)
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpResult {
    pub ok: bool,
    pub message: String,
}

impl OpResult {
    fn ok(m: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: m.into(),
        }
    }
    fn fail(m: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: m.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportResult {
    pub added: usize,
    /// Lý do từng mục bị bỏ qua.
    pub skipped: Vec<String>,
    pub notes: Vec<String>,
    pub error: Option<String>,
}

/// Xác nhận để đánh dấu "Đã hiệu quả trên máy này". Cả ba đều phải đúng.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkedConfirmation {
    /// Đã sửa theo mục này.
    pub fixed: bool,
    /// Đã quét lại và lỗi không còn.
    pub rescanned_clean: bool,
    /// Người dùng tự bấm xác nhận.
    pub user_confirmed: bool,
}

pub struct Notebook {
    path: PathBuf,
}

impl Notebook {
    pub fn open_default() -> Self {
        Self::new(paths::data_dir().join("notebook.user.json"))
    }

    pub fn new(user_file: impl Into<PathBuf>) -> Self {
        Self {
            path: user_file.into(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> NotebookState {
        let (file, read_only, mut warnings) = self.read_user_file();
        let mut user = Vec::new();
        for e in file.entries {
            match validate(&e).first() {
                Some(err) => warnings.push(format!("Bỏ qua mục \"{}\": {err}", e.id)),
                None if user.iter().any(|u: &Entry| u.id == e.id) => {
                    warnings.push(format!("Mục \"{}\" bị trùng mã, dùng bản sau cùng.", e.id));
                    user.retain(|u: &Entry| u.id != e.id);
                    user.push(e);
                }
                None => user.push(e),
            }
        }
        let mut entries = Vec::new();
        for b in base_entries() {
            if let Some(pos) = user.iter().position(|u| u.id == b.id) {
                entries.push((user.remove(pos), Origin::UserOverride));
            } else if !file.hidden_base.contains(&b.id) {
                entries.push((b.clone(), Origin::Base));
            }
        }
        entries.extend(user.into_iter().map(|u| (u, Origin::User)));
        NotebookState {
            entries,
            hidden_base: file.hidden_base,
            read_only,
            warnings,
        }
    }

    /// Lưu (thêm hoặc sửa) một mục SAU KHI người dùng đã xem và đồng ý.
    /// Không cho tự đặt "Đã hiệu quả trên máy này" ở đây (dùng [`Notebook::mark_worked`]).
    pub fn save_entry(&self, entry: &Entry) -> OpResult {
        let errors = validate(entry);
        if let Some(e) = errors.first() {
            return OpResult::fail(e.clone());
        }
        let current = self.load();
        let was_worked = current
            .get(&entry.id)
            .is_some_and(|e| e.status == Status::WorkedHere);
        if entry.status == Status::WorkedHere && !was_worked {
            return OpResult::fail(
                "Chỉ ghi \"Đã hiệu quả trên máy này\" sau khi bạn xác nhận lỗi đã hết khi quét lại.",
            );
        }
        self.modify(|f| {
            f.entries.retain(|e| e.id != entry.id);
            f.entries.push(entry.clone());
            f.hidden_base.retain(|h| h != &entry.id);
            Ok(format!("Đã lưu \"{}\".", entry.title))
        })
    }

    /// Xóa mục của người dùng; mục gốc thì chỉ ẩn (sổ gốc không bị sửa).
    pub fn remove(&self, id: &str) -> OpResult {
        let is_base = base_entries().iter().any(|b| b.id == id);
        self.modify(|f| {
            let before = f.entries.len();
            f.entries.retain(|e| e.id != id);
            if is_base {
                if !f.hidden_base.iter().any(|h| h == id) {
                    f.hidden_base.push(id.to_string());
                }
                Ok("Đã ẩn mục của sổ gốc (có thể hiện lại).".into())
            } else if f.entries.len() < before {
                Ok("Đã xóa mục khỏi sổ của bạn.".into())
            } else {
                Err("Không tìm thấy mục này.".into())
            }
        })
    }

    pub fn restore_hidden_base(&self) -> OpResult {
        self.modify(|f| {
            f.hidden_base.clear();
            Ok("Đã hiện lại các mục của sổ gốc.".into())
        })
    }

    /// Đánh dấu "Đã hiệu quả trên máy này": chỉ khi đã sửa, quét lại sạch VÀ người dùng xác nhận.
    pub fn mark_worked(&self, id: &str, c: WorkedConfirmation) -> OpResult {
        if !(c.fixed && c.rescanned_clean && c.user_confirmed) {
            return OpResult::fail(
                "Cần sửa xong, quét lại thấy lỗi đã hết và bạn xác nhận thì mới ghi \"Đã hiệu quả trên máy này\".",
            );
        }
        let state = self.load();
        let Some(mut e) = state.get(id).cloned() else {
            return OpResult::fail("Không tìm thấy mục này.");
        };
        if e.references.is_empty() {
            return OpResult::fail("Mục chưa có link tham khảo nên chưa ghi được trạng thái này.");
        }
        e.status = Status::WorkedHere;
        self.modify(|f| {
            f.entries.retain(|x| x.id != e.id);
            f.entries.push(e.clone());
            Ok(format!(
                "Đã ghi \"{}\" là đã hiệu quả trên máy này.",
                e.title
            ))
        })
    }

    /// Xuất sổ của người dùng (gồm mục gốc đã sửa) ra JSON.
    pub fn export(&self) -> String {
        let (file, _, _) = self.read_user_file();
        let out = NotebookFile {
            schema_version: CURRENT_SCHEMA,
            hidden_base: Vec::new(),
            entries: file.entries,
        };
        serde_json::to_string_pretty(&out).unwrap_or_default()
    }

    pub fn import_file(&self, path: &Path) -> ImportResult {
        match fs::metadata(path) {
            Ok(m) if m.len() > MAX_IMPORT_BYTES as u64 => {
                return ImportResult {
                    error: Some(format!("File quá lớn (tối đa {MAX_IMPORT_BYTES} byte).")),
                    ..Default::default()
                };
            }
            Err(e) => {
                return ImportResult {
                    error: Some(format!("Không đọc được file: {e}")),
                    ..Default::default()
                };
            }
            _ => {}
        }
        match fs::read_to_string(path) {
            Ok(s) => self.import(&s),
            Err(e) => ImportResult {
                error: Some(format!("Không đọc được file: {e}")),
                ..Default::default()
            },
        }
    }

    /// Nhập sổ từ JSON. Mọi mục nhập vào thành "Nháp" và bị bỏ hành động sửa (file nhập không được
    /// thêm hành động sửa). Mục trùng mã với mục đã có thì bỏ qua để không ghi đè.
    pub fn import(&self, json: &str) -> ImportResult {
        let fail = |m: String| ImportResult {
            error: Some(m),
            ..Default::default()
        };
        if json.len() > MAX_IMPORT_BYTES {
            return fail(format!("File quá lớn (tối đa {MAX_IMPORT_BYTES} byte)."));
        }
        let file: NotebookFile = match serde_json::from_str(json) {
            Ok(f) => f,
            Err(e) => return fail(format!("File không đúng định dạng sổ tay: {e}")),
        };
        if file.schema_version == 0 || file.schema_version > CURRENT_SCHEMA {
            return fail(format!(
                "Phiên bản sổ {} không hỗ trợ (bản này đọc tới {CURRENT_SCHEMA}).",
                file.schema_version
            ));
        }
        if file.entries.len() > MAX_IMPORT_ITEMS {
            return fail(format!(
                "File có quá nhiều mục (tối đa {MAX_IMPORT_ITEMS})."
            ));
        }
        let existing = self.load();
        if existing.read_only {
            return fail("Sổ đang ở chế độ chỉ đọc.".into());
        }
        let mut result = ImportResult::default();
        let mut accepted: Vec<Entry> = Vec::new();
        let mut dropped_actions = false;
        for mut e in file.entries {
            if !e.actions.is_empty() {
                dropped_actions = true;
                e.actions.clear();
            }
            e.status = Status::Draft;
            if existing.get(&e.id).is_some()
                || base_entries().iter().any(|b| b.id == e.id)
                || accepted.iter().any(|a| a.id == e.id)
            {
                result
                    .skipped
                    .push(format!("\"{}\": đã có mục cùng mã.", e.id));
                continue;
            }
            match validate(&e).first() {
                Some(err) => result.skipped.push(format!("\"{}\": {err}", e.id)),
                None => accepted.push(e),
            }
        }
        if dropped_actions {
            result.notes.push(
                "Đã bỏ hành động sửa trong file nhập; bạn tự chọn lại trong app nếu cần.".into(),
            );
        }
        result
            .notes
            .push("Mọi mục nhập vào đều là \"Nháp\".".into());
        if accepted.is_empty() {
            return result;
        }
        let n = accepted.len();
        let r = self.modify(move |f| {
            f.entries.extend(accepted);
            Ok(String::new())
        });
        if r.ok {
            result.added = n;
        } else {
            result.error = Some(r.message);
        }
        result
    }

    // ------------------------------------------------------------------ file

    fn modify(&self, change: impl FnOnce(&mut NotebookFile) -> Result<String, String>) -> OpResult {
        let (mut file, read_only, _) = self.read_user_file();
        if read_only {
            return OpResult::fail("Sổ do bản app mới hơn tạo nên đang chỉ đọc. Hãy cập nhật app.");
        }
        let message = match change(&mut file) {
            Ok(m) => m,
            Err(m) => return OpResult::fail(m),
        };
        if file.entries.len() > MAX_IMPORT_ITEMS * 2 {
            return OpResult::fail("Sổ của bạn đã quá nhiều mục.");
        }
        file.schema_version = CURRENT_SCHEMA;
        let json = match serde_json::to_string_pretty(&file) {
            Ok(j) => j,
            Err(e) => return OpResult::fail(format!("Không tạo được dữ liệu: {e}")),
        };
        match write_atomic(&self.path, json.as_bytes()) {
            Ok(()) => OpResult::ok(message),
            Err(e) => {
                logger::error(&format!("Không ghi được sổ tay: {e}"));
                OpResult::fail(format!("Không ghi được sổ tay: {e}"))
            }
        }
    }

    /// Đọc sổ người dùng. Trả (dữ liệu, chỉ đọc?, cảnh báo).
    fn read_user_file(&self) -> (NotebookFile, bool, Vec<String>) {
        let mut warnings = Vec::new();
        match read_one(&self.path) {
            Read::Missing => return (empty(), false, warnings),
            Read::Ok(f) => return check_version(f, warnings),
            Read::Bad(reason) => {
                let corrupt = with_suffix(&self.path, ".corrupt");
                let _ = fs::rename(&self.path, &corrupt);
                logger::warn(&format!(
                    "Sổ tay người dùng bị hỏng ({reason}), đã đổi tên thành .corrupt."
                ));
                warnings.push("Sổ tay của bạn bị hỏng. Đã giữ lại bản hỏng (.corrupt) và thử dùng bản sao lưu.".into());
            }
        }
        for n in 1..=3 {
            if let Read::Ok(f) = read_one(&with_suffix(&self.path, &format!(".bak{n}"))) {
                warnings.push(format!("Đang dùng bản sao lưu .bak{n}."));
                return check_version(f, warnings);
            }
        }
        warnings
            .push("Không có bản sao lưu dùng được; sổ của bạn đang trống (chỉ có sổ gốc).".into());
        (empty(), false, warnings)
    }
}

enum Read {
    Missing,
    Ok(NotebookFile),
    Bad(String),
}

fn read_one(path: &Path) -> Read {
    match fs::metadata(path) {
        Err(_) => return Read::Missing,
        Ok(m) if m.len() > MAX_IMPORT_BYTES as u64 * 2 => return Read::Bad("file quá lớn".into()),
        _ => {}
    }
    match fs::read_to_string(path) {
        Ok(s) => match serde_json::from_str::<NotebookFile>(&s) {
            Ok(f) => Read::Ok(f),
            Err(e) => Read::Bad(e.to_string()),
        },
        Err(e) => Read::Bad(e.to_string()),
    }
}

fn empty() -> NotebookFile {
    NotebookFile {
        schema_version: CURRENT_SCHEMA,
        ..Default::default()
    }
}

fn check_version(f: NotebookFile, mut warnings: Vec<String>) -> (NotebookFile, bool, Vec<String>) {
    if f.schema_version > CURRENT_SCHEMA {
        warnings.push("Sổ tay do bản app mới hơn tạo nên chỉ đọc.".into());
        return (f, true, warnings);
    }
    (f, false, warnings)
}

#[cfg(test)]
mod tests {
    use super::super::model::sample;
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;

    struct T {
        _dir: TestDir,
        nb: Notebook,
    }

    fn t(name: &str) -> T {
        let dir = TestDir::new(name);
        let nb = Notebook::new(dir.path.join("notebook.user.json"));
        T { _dir: dir, nb }
    }

    #[test]
    fn base_notebook_is_valid_and_sourced() {
        let base = parse_base(BASE_JSON).expect("sổ gốc hợp lệ");
        assert!(base.len() >= 20, "sổ gốc có {} mục", base.len());
        let mut ids = std::collections::HashSet::new();
        for e in &base {
            assert!(ids.insert(&e.id), "trùng mã {}", e.id);
            assert_eq!(e.status, Status::Sourced, "{}", e.id);
            assert!(!e.references.is_empty(), "{} thiếu nguồn", e.id);
            for r in &e.references {
                assert!(
                    r.starts_with("https://learn.microsoft.com/")
                        || r.starts_with("https://support.microsoft.com/"),
                    "{}: nguồn không phải Microsoft: {r}",
                    e.id
                );
            }
        }
    }

    #[test]
    fn missing_user_file_gives_base_only() {
        let t = t("nb-missing");
        let s = t.nb.load();
        assert_eq!(s.entries.len(), base_entries().len());
        assert!(s.warnings.is_empty());
        assert!(s.entries.iter().all(|(_, o)| *o == Origin::Base));
    }

    #[test]
    fn user_entry_overrides_base_and_survives_app_update() {
        let t = t("nb-override");
        let mut e = base_entries()[0].clone();
        e.title = "Bản của tôi".into();
        assert!(t.nb.save_entry(&e).ok);
        let mine = sample("cua-toi");
        assert!(t.nb.save_entry(&mine).ok);

        let s = t.nb.load();
        assert_eq!(s.get(&e.id).unwrap().title, "Bản của tôi");
        assert!(
            s.entries
                .iter()
                .any(|(x, o)| x.id == e.id && *o == Origin::UserOverride)
        );
        assert!(s.get("cua-toi").is_some());
        // "Cập nhật app" = sổ gốc đổi; sổ người dùng là file riêng nên vẫn còn nguyên.
        let reopened = Notebook::new(t.nb.path().to_path_buf()).load();
        assert!(reopened.get("cua-toi").is_some());
    }

    #[test]
    fn cannot_set_worked_here_without_confirmation() {
        let t = t("nb-worked");
        let mut e = sample("x");
        e.status = Status::WorkedHere;
        assert!(!t.nb.save_entry(&e).ok);

        e.status = Status::Sourced;
        assert!(t.nb.save_entry(&e).ok);
        let partial = WorkedConfirmation {
            fixed: true,
            rescanned_clean: false,
            user_confirmed: true,
        };
        assert!(!t.nb.mark_worked("x", partial).ok);
        let full = WorkedConfirmation {
            fixed: true,
            rescanned_clean: true,
            user_confirmed: true,
        };
        assert!(t.nb.mark_worked("x", full).ok);
        assert_eq!(t.nb.load().get("x").unwrap().status, Status::WorkedHere);
    }

    #[test]
    fn removing_base_entry_only_hides_it() {
        let t = t("nb-hide");
        let id = base_entries()[0].id.clone();
        assert!(t.nb.remove(&id).ok);
        assert!(t.nb.load().get(&id).is_none());
        assert!(t.nb.restore_hidden_base().ok);
        assert!(t.nb.load().get(&id).is_some());
        assert!(!t.nb.remove("khong-co").ok);
    }

    #[test]
    fn corrupt_file_is_kept_and_backup_is_used() {
        let t = t("nb-corrupt");
        assert!(t.nb.save_entry(&sample("mot")).ok);
        assert!(t.nb.save_entry(&sample("hai")).ok); // tạo .bak1 chứa "mot"
        fs::write(t.nb.path(), "{ hỏng").unwrap();

        let s = t.nb.load();
        assert!(with_suffix(t.nb.path(), ".corrupt").exists());
        assert!(s.get("mot").is_some());
        assert!(s.warnings.iter().any(|w| w.contains(".bak1")));
    }

    #[test]
    fn corrupt_file_without_backup_gives_base_only() {
        let t = t("nb-corrupt2");
        fs::write(t.nb.path(), "[]").unwrap();
        let s = t.nb.load();
        assert_eq!(s.entries.len(), base_entries().len());
        assert!(with_suffix(t.nb.path(), ".corrupt").exists());
        assert!(!s.warnings.is_empty());
    }

    #[test]
    fn newer_schema_is_read_only() {
        let t = t("nb-newer");
        fs::write(t.nb.path(), r#"{"phien_ban":99,"muc":[]}"#).unwrap();
        assert!(t.nb.load().read_only);
        assert!(!t.nb.save_entry(&sample("a")).ok);
    }

    #[test]
    fn import_forces_draft_drops_actions_and_skips_duplicates() {
        let t = t("nb-import");
        let mut a = sample("nhap-a");
        a.actions = vec!["flush_dns".into()];
        a.status = Status::WorkedHere;
        let dup = base_entries()[0].clone();
        let mut bad = sample("BAD ID");
        bad.title.clear();
        let file = NotebookFile {
            schema_version: 1,
            hidden_base: vec![],
            entries: vec![a, dup, bad],
        };
        let r = t.nb.import(&serde_json::to_string(&file).unwrap());
        assert_eq!(r.added, 1, "{r:?}");
        assert_eq!(r.skipped.len(), 2);
        assert!(r.notes.iter().any(|n| n.contains("bỏ hành động")));
        let e = t.nb.load().get("nhap-a").cloned().unwrap();
        assert_eq!(e.status, Status::Draft);
        assert!(e.actions.is_empty());
    }

    #[test]
    fn import_rejects_bad_format_big_file_and_too_many_items() {
        let t = t("nb-import-bad");
        assert!(t.nb.import("không phải json").error.is_some());
        assert!(t.nb.import(r#"{"phien_ban":2,"muc":[]}"#).error.is_some());
        assert!(
            t.nb.import(&" ".repeat(MAX_IMPORT_BYTES + 1))
                .error
                .is_some()
        );
        let many: Vec<Entry> = (0..=MAX_IMPORT_ITEMS)
            .map(|i| sample(&format!("m{i}")))
            .collect();
        let file = NotebookFile {
            schema_version: 1,
            hidden_base: vec![],
            entries: many,
        };
        assert!(
            t.nb.import(&serde_json::to_string(&file).unwrap())
                .error
                .is_some()
        );
    }

    #[test]
    fn export_then_import_round_trip() {
        let a = t("nb-exp-a");
        assert!(a.nb.save_entry(&sample("chia-se")).ok);
        let json = a.nb.export();
        let b = t("nb-exp-b");
        let r = b.nb.import(&json);
        assert_eq!(r.added, 1);
        assert_eq!(b.nb.load().get("chia-se").unwrap().status, Status::Draft);
    }

    #[test]
    fn text_search_finds_by_code_and_title() {
        let t = t("nb-search");
        let s = t.nb.load();
        assert!(!s.search_text("kernel-power").is_empty());
        assert!(s.search_text("zzz-khong-co").is_empty());
    }
}
