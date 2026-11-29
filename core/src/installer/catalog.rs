//! Danh sách cài nhanh = mục mặc định (có sẵn trong app) + mục người dùng (`apps.user.json`).
//! Cùng mã thì bản người dùng thắng. Viết lại từ PCTool.Core/AppInstaller/AppCatalog.cs và AppProfiles.cs (C#).
//!
//! Quy tắc ghi file: ghi nguyên tử, giữ 3 bản .bak, file hỏng thì đổi tên .corrupt chứ không xóa,
//! file do bản app MỚI HƠN tạo thì chỉ đọc.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::entry::{AppEntry, AppKind, validate};
use crate::framework::atomic_file::{with_suffix, write_atomic};
use crate::framework::{local_time, logger, paths};

pub const CURRENT_SCHEMA: i32 = 1;
/// Giới hạn file nhập (CLAUDE.md quy tắc 3).
pub const MAX_IMPORT_ITEMS: usize = 500;
pub const MAX_IMPORT_BYTES: usize = 1_000_000;

/// Kết quả một thao tác sửa danh sách.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogOpResult {
    pub ok: bool,
    pub message: String,
}

impl CatalogOpResult {
    fn new(ok: bool, message: impl Into<String>) -> Self {
        Self {
            ok,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportResult {
    pub added: usize,
    pub replaced: usize,
    pub kept_existing: usize,
    /// Các mục bị bỏ qua, kèm lý do.
    pub skipped: Vec<String>,
}

/// Lỗi khi nhập file danh sách app.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ImportError {
    /// File sai (không phải JSON, không đúng dạng, quá lớn, bản mới hơn...). Chưa thay đổi gì.
    #[error("{0}")]
    BadFile(String),
    /// Đọc được file nhưng không ghi được danh sách.
    #[error("{0}")]
    WriteFailed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CatalogState {
    pub items: Vec<AppEntry>,
    pub hidden_built_in: Vec<String>,
    /// true nếu file do bản app MỚI HƠN tạo: chỉ đọc, không ghi để khỏi làm hỏng.
    pub read_only: bool,
    pub warnings: Vec<String>,
}

/// Bộ app chọn sẵn. Chỉ là danh sách mã mục; cài đặt vẫn do người dùng bấm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppProfile {
    pub name: &'static str,
    pub ids: &'static [&'static str],
}

pub const PROFILES: &[AppProfile] = &[
    AppProfile {
        name: "Văn phòng",
        ids: &["chrome", "zalo", "unikey", "7zip", "foxit", "google-drive"],
    },
    AppProfile {
        name: "Gia đình",
        ids: &["chrome", "zalo", "unikey", "vlc", "7zip", "sumatrapdf"],
    },
    AppProfile {
        name: "Chơi game / giải trí",
        ids: &["chrome", "discord", "telegram", "vlc", "7zip"],
    },
    AppProfile {
        name: "Hỗ trợ từ xa",
        ids: &["chrome", "ultraviewer", "teamviewer", "anydesk", "7zip"],
    },
];

/// 3 mục mặc định, đã tick sẵn.
pub fn defaults() -> Vec<AppEntry> {
    let built_in = |mut e: AppEntry, group: &str| {
        e.group = Some(group.into());
        e.selected_by_default = true;
        e.built_in = true;
        e
    };
    vec![
        built_in(AppEntry::winget("zalo", "Zalo", "VNGCorp.Zalo"), "Liên lạc"),
        built_in(
            AppEntry::winget("chrome", "Google Chrome", "Google.Chrome"),
            "Trình duyệt",
        ),
        built_in(
            AppEntry::link(
                "facebook",
                "Facebook",
                AppKind::WebShortcut,
                "https://www.facebook.com",
            ),
            "Liên lạc",
        ),
    ]
}

/// Bộ app gợi ý (mã winget đã đối chiếu với kho winget-pkgs của Microsoft, theo bản C#).
/// Mặc định không tick. Chưa có: Notepad++ và VC++ 2015+ (mã chứa dấu +, bộ kiểm tra không nhận),
/// WhatsApp (chỉ có trên Microsoft Store), EVKey (không thấy trong kho).
pub fn suggested() -> Vec<AppEntry> {
    const LIST: &[(&str, &str, &str, &str)] = &[
        ("unikey", "UniKey", "UniKey.UniKey", "Tiện ích"),
        ("7zip", "7-Zip", "7zip.7zip", "Tiện ích"),
        ("winrar", "WinRAR", "RARLab.WinRAR", "Tiện ích"),
        (
            "hibit-uninstaller",
            "HiBit Uninstaller",
            "HiBitSoftware.HiBitUninstaller",
            "Tiện ích",
        ),
        (
            "google-drive",
            "Google Drive",
            "Google.GoogleDrive",
            "Lưu trữ",
        ),
        ("onedrive", "OneDrive", "Microsoft.OneDrive", "Lưu trữ"),
        ("firefox", "Firefox", "Mozilla.Firefox", "Trình duyệt"),
        ("coccoc", "Cốc Cốc", "CocCoc.CocCoc", "Trình duyệt"),
        ("brave", "Brave", "Brave.Brave", "Trình duyệt"),
        (
            "klite",
            "K-Lite Codec Pack",
            "CodecGuide.K-LiteCodecPack.Standard",
            "Xem phim",
        ),
        ("vlc", "VLC", "VideoLAN.VLC", "Xem phim"),
        (
            "videomass",
            "Videomass (cắt/ghép video)",
            "GianlucaPernigotto.Videomass",
            "Cắt ghép video",
        ),
        ("foxit", "Foxit Reader", "Foxit.FoxitReader", "Đọc PDF"),
        (
            "sumatrapdf",
            "SumatraPDF",
            "SumatraPDF.SumatraPDF",
            "Đọc PDF",
        ),
        (
            "ultraviewer",
            "UltraViewer",
            "DucFabulous.UltraViewer",
            "Điều khiển từ xa",
        ),
        (
            "teamviewer",
            "TeamViewer",
            "TeamViewer.TeamViewer",
            "Điều khiển từ xa",
        ),
        ("anydesk", "AnyDesk", "AnyDesk.AnyDesk", "Điều khiển từ xa"),
        (
            "telegram",
            "Telegram",
            "Telegram.TelegramDesktop",
            "Liên lạc",
        ),
        ("discord", "Discord", "Discord.Discord", "Liên lạc"),
        ("zoom", "Zoom", "Zoom.Zoom", "Liên lạc"),
        ("viber", "Viber", "Rakuten.Viber", "Liên lạc"),
        ("teams", "Microsoft Teams", "Microsoft.Teams", "Liên lạc"),
    ];
    LIST.iter()
        .map(|(id, name, winget_id, group)| {
            let mut e = AppEntry::winget(id, name, winget_id);
            e.group = Some((*group).into());
            e
        })
        .collect()
}

/// Nội dung `apps.user.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserFile {
    #[serde(default = "current_schema")]
    schema_version: i32,
    #[serde(default)]
    items: Vec<AppEntry>,
    #[serde(default)]
    hidden_built_in: Vec<String>,
}

fn current_schema() -> i32 {
    CURRENT_SCHEMA
}

impl Default for UserFile {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA,
            items: Vec::new(),
            hidden_built_in: Vec::new(),
        }
    }
}

/// File xuất: chỉ mục người dùng tự thêm.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportFile<'a> {
    schema_version: i32,
    exported_at: String,
    items: Vec<&'a AppEntry>,
}

pub struct AppCatalog {
    path: PathBuf,
}

impl AppCatalog {
    /// Mở danh sách ở chỗ chuẩn: `%ProgramData%\PCTool\apps.user.json`.
    pub fn open_default() -> Self {
        Self::new(paths::data_dir().join("apps.user.json"))
    }

    pub fn new(user_file: impl Into<PathBuf>) -> Self {
        Self {
            path: user_file.into(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    // ------------------------------------------------------------------ đọc

    pub fn load(&self) -> CatalogState {
        let (file, read_only, mut warnings) = self.read_user_file();
        let hidden: HashSet<&str> = file.hidden_built_in.iter().map(String::as_str).collect();

        // Mục hợp lệ của người dùng; trùng mã trong file thì mục sau cùng thắng.
        let mut user_by_id: HashMap<&str, usize> = HashMap::new();
        for (i, u) in file.items.iter().enumerate() {
            let errors = validate(u);
            if let Some(first) = errors.first() {
                warnings.push(format!("Bỏ qua mục \"{}\": {first}", u.name));
                continue;
            }
            user_by_id.insert(u.id.as_str(), i);
        }

        let mut merged = Vec::new();
        for d in defaults() {
            if let Some(i) = user_by_id.remove(d.id.as_str()) {
                merged.push(file.items[i].clone());
            } else if !hidden.contains(d.id.as_str()) {
                merged.push(d);
            }
        }
        for (i, u) in file.items.iter().enumerate() {
            if user_by_id.get(u.id.as_str()) == Some(&i) {
                merged.push(u.clone());
            }
        }

        let mut hidden_list = Vec::new();
        for h in &file.hidden_built_in {
            if !hidden_list.contains(h) {
                hidden_list.push(h.clone());
            }
        }

        CatalogState {
            items: merged,
            hidden_built_in: hidden_list,
            read_only,
            warnings,
        }
    }

    /// Như [`AppCatalog::load`] nhưng thêm sẵn toàn bộ app gợi ý (chưa có và chưa bị ẩn) để giao diện
    /// hiện đủ mà không cần bấm nút. Không ghi file. Mục gợi ý coi như mục mặc định: bấm ẩn thì chỉ ẩn.
    pub fn load_all(&self) -> CatalogState {
        let mut s = self.load();
        let have: HashSet<String> = s.items.iter().map(|i| i.id.clone()).collect();
        for mut e in suggested() {
            if have.contains(&e.id) || s.hidden_built_in.contains(&e.id) {
                continue;
            }
            e.built_in = true;
            s.items.push(e);
        }
        s
    }

    // ------------------------------------------------------------------ sửa

    /// Thêm các app gợi ý còn thiếu. Mục đã có (cùng mã) giữ nguyên, không ghi đè.
    pub fn add_suggested(&self) -> CatalogOpResult {
        let mut added = 0;
        let r = self.mutate(
            |file| {
                let defaults = defaults();
                for e in suggested() {
                    if file.items.iter().any(|i| i.id == e.id)
                        || defaults.iter().any(|d| d.id == e.id)
                        || !validate(&e).is_empty()
                    {
                        continue;
                    }
                    file.items.push(e);
                    added += 1;
                }
            },
            "",
        );
        if !r.ok {
            return r;
        }
        CatalogOpResult::new(
            true,
            if added == 0 {
                "Các app gợi ý đã có đủ trong danh sách.".to_string()
            } else {
                format!("Đã thêm {added} app gợi ý (chưa tick, bạn tự chọn).")
            },
        )
    }

    pub fn add_or_update(&self, entry: &AppEntry) -> CatalogOpResult {
        let mut copy = entry.clone();
        copy.name = copy.name.trim().to_string();
        copy.built_in = false;
        if let Some(first) = validate(&copy).into_iter().next() {
            return CatalogOpResult::new(false, first);
        }
        let message = format!("Đã lưu \"{}\".", copy.name);
        self.mutate(
            move |file| {
                file.items.retain(|i| i.id != copy.id);
                file.hidden_built_in.retain(|h| *h != copy.id);
                file.items.push(copy);
            },
            &message,
        )
    }

    /// Mục tự thêm: xóa hẳn. Mục mặc định / gợi ý: chỉ ẩn (hiện lại được).
    pub fn remove(&self, id: &str) -> CatalogOpResult {
        let is_default =
            defaults().iter().any(|d| d.id == id) || suggested().iter().any(|d| d.id == id);
        self.mutate(
            |file| {
                file.items.retain(|i| i.id != id);
                if is_default && !file.hidden_built_in.iter().any(|h| h == id) {
                    file.hidden_built_in.push(id.to_string());
                }
            },
            if is_default {
                "Đã ẩn mục mặc định (có thể hiện lại)."
            } else {
                "Đã xóa mục."
            },
        )
    }

    pub fn restore_hidden_defaults(&self) -> CatalogOpResult {
        self.mutate(
            |file| file.hidden_built_in.clear(),
            "Đã hiện lại các mục mặc định.",
        )
    }

    // ------------------------------------------------------------------ xuất / nhập

    /// File xuất chỉ chứa mục người dùng tự thêm (mục mặc định đã có sẵn trong app).
    /// `now_unix_utc`: thời điểm xuất (giây Unix), ghi dạng `2026-11-20T00:00:00Z`.
    pub fn export(&self, now_unix_utc: u64) -> String {
        let (file, _, _) = self.read_user_file();
        let t = local_time::from_unix_utc(now_unix_utc);
        let out = ExportFile {
            schema_version: CURRENT_SCHEMA,
            exported_at: format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
                t.year, t.month, t.day, t.hour, t.minute, t.second
            ),
            items: file
                .items
                .iter()
                .filter(|i| validate(i).is_empty())
                .collect(),
        };
        serde_json::to_string_pretty(&out).unwrap_or_default()
    }

    /// Nhập từ file trên đĩa. Kiểm tra kích thước TRƯỚC khi đọc để file khổng lồ không làm treo app.
    pub fn import_file(
        &self,
        path: &Path,
        replace_on_conflict: impl FnMut(&AppEntry, &AppEntry) -> bool,
    ) -> Result<ImportResult, ImportError> {
        let len = fs::metadata(path)
            .map_err(|e| ImportError::BadFile(format!("Không đọc được file: {e}")))?
            .len();
        if len > MAX_IMPORT_BYTES as u64 {
            return Err(too_big());
        }
        let bytes = fs::read(path)
            .map_err(|e| ImportError::BadFile(format!("Không đọc được file: {e}")))?;
        let text = String::from_utf8(bytes)
            .map_err(|_| ImportError::BadFile("File không đúng định dạng JSON.".into()))?;
        self.import(text.trim_start_matches('\u{FEFF}'), replace_on_conflict)
    }

    /// Mục sai bị bỏ qua và báo lại. Mục trùng mã thì hỏi `replace_on_conflict(mục đang có, mục mới)`.
    pub fn import(
        &self,
        json: &str,
        mut replace_on_conflict: impl FnMut(&AppEntry, &AppEntry) -> bool,
    ) -> Result<ImportResult, ImportError> {
        if json.len() > MAX_IMPORT_BYTES {
            return Err(too_big());
        }
        let bad = |m: &str| ImportError::BadFile(m.to_string());

        let root: serde_json::Value =
            serde_json::from_str(json).map_err(|_| bad("File không đúng định dạng JSON."))?;
        let items = root
            .as_object()
            .and_then(|o| o.get("items"))
            .and_then(|v| v.as_array())
            .ok_or_else(|| bad("Đây không phải file danh sách app của Tool PC."))?;
        if let Some(ver) = root.get("schemaVersion").and_then(|v| v.as_i64()) {
            if ver > CURRENT_SCHEMA as i64 {
                return Err(bad(
                    "File do bản Tool PC mới hơn tạo ra. Hãy cập nhật Tool PC rồi nhập lại.",
                ));
            }
        }
        if items.len() > MAX_IMPORT_ITEMS {
            return Err(ImportError::BadFile(format!(
                "File có quá nhiều mục (tối đa {MAX_IMPORT_ITEMS})."
            )));
        }

        let mut result = ImportResult::default();
        let mut incoming = Vec::new();
        for el in items {
            if el.is_null() {
                result.skipped.push("Một mục trống.".into());
                continue;
            }
            let mut e: AppEntry = match serde_json::from_value(el.clone()) {
                Ok(e) => e,
                Err(_) => {
                    result.skipped.push("Một mục có định dạng sai.".into());
                    continue;
                }
            };
            e.built_in = false; // mục nhập vào không bao giờ là mục mặc định
            e.name = e.name.trim().to_string();
            if let Some(first) = validate(&e).into_iter().next() {
                result.skipped.push(format!("\"{}\": {first}", e.name));
                continue;
            }
            incoming.push(e);
        }

        let mut current: HashMap<String, AppEntry> = self
            .load()
            .items
            .into_iter()
            .map(|i| (i.id.clone(), i))
            .collect();

        let write = self.mutate(
            |file| {
                for e in incoming {
                    let decision = current
                        .get(&e.id)
                        .map(|existing| replace_on_conflict(existing, &e));
                    match decision {
                        Some(replace) => {
                            if replace {
                                file.items.retain(|i| i.id != e.id);
                                file.hidden_built_in.retain(|h| *h != e.id);
                                file.items.push(e.clone());
                                current.insert(e.id.clone(), e);
                                result.replaced += 1;
                            } else {
                                result.kept_existing += 1;
                            }
                        }
                        None => {
                            file.items.push(e.clone());
                            current.insert(e.id.clone(), e);
                            result.added += 1;
                        }
                    }
                }
            },
            "",
        );

        if !write.ok {
            return Err(ImportError::WriteFailed(write.message));
        }
        Ok(result)
    }

    // ------------------------------------------------------------------ file

    fn read_user_file(&self) -> (UserFile, bool, Vec<String>) {
        let mut warnings = Vec::new();
        if !self.path.exists() {
            return (UserFile::default(), false, warnings);
        }

        let parsed = fs::metadata(&self.path)
            .map_err(|e| e.to_string())
            .and_then(|m| {
                if m.len() > MAX_IMPORT_BYTES as u64 {
                    Err(format!("file quá lớn ({} byte)", m.len()))
                } else {
                    fs::read_to_string(&self.path).map_err(|e| e.to_string())
                }
            })
            .and_then(|text| {
                serde_json::from_str::<UserFile>(text.trim_start_matches('\u{FEFF}'))
                    .map_err(|e| e.to_string())
            });

        match parsed {
            Ok(file) => {
                let newer = file.schema_version > CURRENT_SCHEMA;
                if newer {
                    warnings.push(
                        "Danh sách app do bản Tool PC mới hơn tạo ra nên đang ở chế độ chỉ đọc."
                            .into(),
                    );
                }
                (file, newer, warnings)
            }
            Err(e) => {
                // Không xóa: giữ bản hỏng để người hỗ trợ xem.
                let _ = fs::rename(&self.path, with_suffix(&self.path, ".corrupt"));
                logger::warn(&format!(
                    "apps.user.json bị hỏng ({e}), đã đổi tên thành .corrupt."
                ));
                warnings.push(
                    "File danh sách app của bạn bị hỏng. Đã giữ lại bản hỏng (.corrupt) và dùng danh sách mặc định.".into(),
                );
                (UserFile::default(), false, warnings)
            }
        }
    }

    fn mutate(&self, change: impl FnOnce(&mut UserFile), ok_message: &str) -> CatalogOpResult {
        let (mut file, read_only, _) = self.read_user_file();
        if read_only {
            return CatalogOpResult::new(
                false,
                "Danh sách app do bản Tool PC mới hơn tạo ra nên không ghi được. Hãy cập nhật Tool PC.",
            );
        }

        change(&mut file);
        file.schema_version = CURRENT_SCHEMA;

        let written = serde_json::to_string_pretty(&file)
            .map_err(std::io::Error::other)
            .and_then(|json| write_atomic(&self.path, json.as_bytes()));
        match written {
            Ok(()) => CatalogOpResult::new(true, ok_message),
            Err(e) => {
                logger::warn(&format!("Không ghi được apps.user.json: {e}"));
                CatalogOpResult::new(false, format!("Không ghi được danh sách app: {e}"))
            }
        }
    }
}

fn too_big() -> ImportError {
    ImportError::BadFile("File quá lớn, không phải danh sách app.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::installer::entry::validate;

    struct T {
        dir: TestDir,
    }

    impl T {
        fn new(name: &str) -> Self {
            Self {
                dir: TestDir::new(name),
            }
        }
        fn file(&self) -> PathBuf {
            self.dir.join("data/apps.user.json")
        }
        fn catalog(&self) -> AppCatalog {
            AppCatalog::new(self.file())
        }
        fn write(&self, text: &str) {
            fs::create_dir_all(self.file().parent().unwrap()).unwrap();
            fs::write(self.file(), text).unwrap();
        }
    }

    fn mine(id: &str, name: &str, winget_id: &str) -> AppEntry {
        AppEntry::winget(id, name, winget_id)
    }

    fn seven_zip() -> AppEntry {
        mine("7zip", "7-Zip", "7zip.7zip")
    }

    fn ids(items: &[AppEntry]) -> Vec<&str> {
        items.iter().map(|i| i.id.as_str()).collect()
    }

    #[test]
    fn no_file_returns_three_defaults_in_order() {
        let t = T::new("cat-nofile");
        let s = t.catalog().load();

        assert_eq!(ids(&s.items), ["zalo", "chrome", "facebook"]);
        assert!(s.items.iter().all(|i| i.built_in));
        assert_eq!(
            s.items.iter().find(|i| i.id == "facebook").unwrap().kind,
            AppKind::WebShortcut
        );
        assert!(!s.read_only);
        assert!(!t.file().exists()); // đọc không tự tạo file
    }

    #[test]
    fn defaults_are_all_valid() {
        for d in defaults() {
            assert!(validate(&d).is_empty(), "{}", d.id);
        }
    }

    #[test]
    fn add_persists_and_appears_after_defaults() {
        let t = T::new("cat-add");
        assert!(t.catalog().add_or_update(&seven_zip()).ok);

        let items = t.catalog().load().items;
        assert_eq!(items.last().unwrap().id, "7zip");
        assert!(!items.last().unwrap().built_in);
        assert_eq!(items.len(), 4);
    }

    #[test]
    fn add_cannot_mark_itself_built_in_and_name_is_trimmed() {
        let t = T::new("cat-add-flag");
        let mut e = mine("x1", "  Tên  ", "A.B");
        e.built_in = true;
        t.catalog().add_or_update(&e);

        let x = t
            .catalog()
            .load()
            .items
            .into_iter()
            .find(|i| i.id == "x1")
            .unwrap();
        assert!(!x.built_in);
        assert_eq!(x.name, "Tên");
    }

    #[test]
    fn add_invalid_is_rejected_and_nothing_written() {
        let t = T::new("cat-add-bad");
        let r = t
            .catalog()
            .add_or_update(&mine("7zip", "7-Zip", "--source"));

        assert!(!r.ok);
        assert!(!t.file().exists());
    }

    #[test]
    fn user_entry_with_same_id_overrides_default() {
        let t = T::new("cat-override");
        t.catalog()
            .add_or_update(&mine("chrome", "Chrome của tôi", "Google.Chrome.Beta"));

        let items = t.catalog().load().items;
        let chrome = items.iter().find(|i| i.id == "chrome").unwrap();
        assert_eq!(chrome.name, "Chrome của tôi");
        assert_eq!(items.len(), 3); // không bị nhân đôi
        assert_eq!(ids(&items), ["zalo", "chrome", "facebook"]); // giữ đúng chỗ
    }

    #[test]
    fn remove_built_in_only_hides_and_can_be_restored() {
        let t = T::new("cat-hide");
        let r = t.catalog().remove("zalo");
        assert!(r.ok);
        assert!(r.message.contains("ẩn"));
        assert!(!t.catalog().load().items.iter().any(|i| i.id == "zalo"));

        t.catalog().restore_hidden_defaults();
        assert!(t.catalog().load().items.iter().any(|i| i.id == "zalo"));
    }

    #[test]
    fn remove_user_entry_deletes_it() {
        let t = T::new("cat-del");
        t.catalog().add_or_update(&mine("my-app", "Của tôi", "A.B"));
        let r = t.catalog().remove("my-app");

        assert_eq!(r.message, "Đã xóa mục.");
        assert!(!t.catalog().load().items.iter().any(|i| i.id == "my-app"));
        assert!(t.catalog().load().hidden_built_in.is_empty());
    }

    #[test]
    fn remove_override_reveals_default_again_after_restore() {
        let t = T::new("cat-rm-override");
        t.catalog()
            .add_or_update(&mine("chrome", "Chrome", "Google.Chrome.Beta"));
        t.catalog().restore_hidden_defaults();

        // Gỡ bản ghi đè = xóa mục người dùng cùng mã và ẩn mặc định; khôi phục thì mặc định hiện lại.
        t.catalog().remove("chrome");
        t.catalog().restore_hidden_defaults();

        let items = t.catalog().load().items;
        let chrome = items.iter().find(|i| i.id == "chrome").unwrap();
        assert!(chrome.built_in);
        assert_eq!(chrome.winget_id.as_deref(), Some("Google.Chrome"));
    }

    #[test]
    fn corrupt_file_is_renamed_not_deleted_and_defaults_used() {
        let t = T::new("cat-corrupt");
        t.write("{ hỏng");

        let s = t.catalog().load();

        assert_eq!(s.items.len(), 3);
        assert!(!s.warnings.is_empty());
        assert!(with_suffix(&t.file(), ".corrupt").exists());
        assert!(!t.file().exists());
    }

    #[test]
    fn too_big_file_is_treated_as_corrupt() {
        let t = T::new("cat-huge");
        t.write(&" ".repeat(MAX_IMPORT_BYTES + 1));

        let s = t.catalog().load();

        assert_eq!(s.items.len(), 3);
        assert!(with_suffix(&t.file(), ".corrupt").exists());
    }

    #[test]
    fn unknown_kind_in_user_file_is_treated_as_corrupt() {
        // Giống C#: cả file đọc không được thì coi là hỏng, giữ bản .corrupt.
        let t = T::new("cat-kind");
        t.write(r#"{"schemaVersion":1,"items":[{"id":"a","name":"A","kind":"khongco"}]}"#);

        let s = t.catalog().load();

        assert_eq!(s.items.len(), 3);
        assert!(with_suffix(&t.file(), ".corrupt").exists());
    }

    #[test]
    fn newer_schema_is_read_only_and_refuses_to_write() {
        let t = T::new("cat-newer");
        t.write(r#"{"schemaVersion":99,"items":[],"hiddenBuiltIn":[]}"#);
        let before = fs::read_to_string(t.file()).unwrap();

        let s = t.catalog().load();
        let r = t.catalog().add_or_update(&seven_zip());

        assert!(s.read_only);
        assert!(!s.warnings.is_empty());
        assert!(!r.ok);
        assert_eq!(before, fs::read_to_string(t.file()).unwrap());
        assert!(matches!(
            t.catalog().import(r#"{"items":[]}"#, |_, _| false),
            Err(ImportError::WriteFailed(_))
        ));
    }

    #[test]
    fn invalid_items_inside_file_are_skipped_with_warning() {
        let t = T::new("cat-invalid-items");
        t.write(
            r#"{"schemaVersion":1,"items":[
              {"id":"ok","name":"OK","kind":"winget","wingetId":"A.B"},
              {"id":"bad","name":"Bad","kind":"winget","wingetId":"--evil"}
            ],"hiddenBuiltIn":[]}"#,
        );

        let s = t.catalog().load();

        assert!(s.items.iter().any(|i| i.id == "ok"));
        assert!(!s.items.iter().any(|i| i.id == "bad"));
        assert_eq!(s.warnings.len(), 1);
    }

    #[test]
    fn duplicate_ids_in_file_last_one_wins_once() {
        let t = T::new("cat-dup");
        t.write(
            r#"{"schemaVersion":1,"items":[
              {"id":"a","name":"Cũ","kind":"winget","wingetId":"A.B"},
              {"id":"a","name":"Mới","kind":"winget","wingetId":"A.B"}
            ]}"#,
        );

        let items = t.catalog().load().items;
        let a: Vec<_> = items.iter().filter(|i| i.id == "a").collect();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].name, "Mới");
    }

    #[test]
    fn save_keeps_up_to_three_backups() {
        let t = T::new("cat-bak");
        for i in 0..6 {
            assert!(
                t.catalog()
                    .add_or_update(&mine(
                        &format!("a{i}"),
                        &format!("A{i}"),
                        &format!("A.B{i}")
                    ))
                    .ok
            );
        }

        for n in 1..=3 {
            assert!(
                with_suffix(&t.file(), &format!(".bak{n}")).exists(),
                "bak{n}"
            );
        }
        assert!(!with_suffix(&t.file(), ".bak4").exists());
        assert!(!with_suffix(&t.file(), ".tmp").exists());
    }

    #[test]
    fn json_uses_documented_names() {
        let t = T::new("cat-json");
        t.catalog().add_or_update(&AppEntry::link(
            "fb2",
            "FB2",
            AppKind::WebShortcut,
            "https://example.com",
        ));

        let text = fs::read_to_string(t.file()).unwrap();

        assert!(text.contains("\"kind\": \"webShortcut\""), "{text}");
        assert!(text.contains("\"schemaVersion\": 1"), "{text}");
        assert!(text.contains("\"hiddenBuiltIn\""), "{text}");
        assert!(text.contains("\"builtIn\": false"), "{text}");
        assert!(!text.contains("wingetId"), "không ghi trường trống: {text}");
    }

    #[test]
    fn reads_file_written_by_csharp_version() {
        let t = T::new("cat-csharp");
        t.write(
            "\u{FEFF}{\n  \"schemaVersion\": 1,\n  \"items\": [\n    {\n      \"id\": \"my\",\n      \"name\": \"Của tôi\",\n      \"kind\": \"downloadPage\",\n      \"url\": \"https://example.com/get\",\n      \"group\": \"Khác\",\n      \"selectedByDefault\": true,\n      \"builtIn\": false\n    }\n  ],\n  \"hiddenBuiltIn\": [\"facebook\"]\n}",
        );

        let s = t.catalog().load();

        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        assert_eq!(ids(&s.items), ["zalo", "chrome", "my"]);
        let my = s.items.last().unwrap();
        assert_eq!(my.kind, AppKind::DownloadPage);
        assert!(my.selected_by_default);
    }

    // ------------------------------------------------------------------ xuất / nhập

    // 2026-11-20 00:00:00 UTC
    const NOV_20_2026: u64 = 1_795_132_800;

    #[test]
    fn export_contains_only_user_items_and_round_trips() {
        let t = T::new("cat-export");
        t.catalog().add_or_update(&seven_zip());
        let json = t.catalog().export(NOV_20_2026);

        let other = AppCatalog::new(t.dir.join("other/apps.user.json"));
        let result = other.import(&json, |_, _| false).unwrap();

        assert_eq!(result.added, 1);
        assert!(other.load().items.iter().any(|i| i.id == "7zip"));
        assert!(json.contains("\"schemaVersion\": 1"), "{json}");
        assert!(
            json.contains("\"exportedAt\": \"2026-11-20T00:00:00Z\""),
            "{json}"
        );
        assert!(!json.contains("zalo"));
    }

    #[test]
    fn import_skips_invalid_items_and_reports_them() {
        let t = T::new("cat-imp-skip");
        let json = r#"{"schemaVersion":1,"items":[
          {"id":"good","name":"Good","kind":"winget","wingetId":"A.B"},
          {"id":"bad1","name":"Bad1","kind":"winget","wingetId":"a b"},
          {"id":"bad2","name":"Bad2","kind":"webShortcut","url":"http://x.com"},
          {"id":"bad3","name":"Bad3","kind":"khongco"},
          null
        ]}"#;

        let r = t.catalog().import(json, |_, _| false).unwrap();

        assert_eq!(r.added, 1);
        assert_eq!(r.skipped.len(), 4);
    }

    #[test]
    fn import_conflict_follows_decision() {
        for (replace, replaced, kept) in [(true, 1, 0), (false, 0, 1)] {
            let t = T::new("cat-imp-conflict");
            t.catalog().add_or_update(&mine("7zip", "Cũ", "7zip.7zip"));
            let json = r#"{"schemaVersion":1,"items":[{"id":"7zip","name":"Mới","kind":"winget","wingetId":"7zip.7zip"}]}"#;

            let r = t.catalog().import(json, |_, _| replace).unwrap();

            assert_eq!(r.replaced, replaced);
            assert_eq!(r.kept_existing, kept);
            let name = t
                .catalog()
                .load()
                .items
                .into_iter()
                .find(|i| i.id == "7zip")
                .unwrap()
                .name;
            assert_eq!(name, if replace { "Mới" } else { "Cũ" });
        }
    }

    #[test]
    fn import_conflict_with_hidden_default_unhides_when_replaced() {
        let t = T::new("cat-imp-hidden");
        t.catalog().remove("zalo");
        let json = r#"{"items":[{"id":"zalo","name":"Zalo PC","kind":"winget","wingetId":"VNGCorp.Zalo"}]}"#;

        let r = t.catalog().import(json, |_, _| true).unwrap();

        // Mục mặc định đang ẩn không còn trong danh sách nên coi là mục mới.
        assert_eq!(r.added, 1);
        let s = t.catalog().load();
        assert_eq!(
            s.items.iter().find(|i| i.id == "zalo").unwrap().name,
            "Zalo PC"
        );
    }

    #[test]
    fn import_cannot_smuggle_built_in_flag() {
        let t = T::new("cat-imp-flag");
        let json = r#"{"schemaVersion":1,"items":[{"id":"x1","name":"X","kind":"winget","wingetId":"A.B","builtIn":true}]}"#;

        t.catalog().import(json, |_, _| false).unwrap();

        let x = t
            .catalog()
            .load()
            .items
            .into_iter()
            .find(|i| i.id == "x1")
            .unwrap();
        assert!(!x.built_in);
    }

    #[test]
    fn import_bad_file_fails_and_changes_nothing() {
        for json in [
            "không phải json",
            "[1,2,3]",
            r#"{"foo":1}"#,
            r#"{"items":{}}"#,
            r#"{"schemaVersion":99,"items":[]}"#,
        ] {
            let t = T::new("cat-imp-bad");
            assert!(
                matches!(
                    t.catalog().import(json, |_, _| false),
                    Err(ImportError::BadFile(_))
                ),
                "{json}"
            );
            assert!(!t.file().exists(), "{json}");
        }
    }

    #[test]
    fn import_too_big_or_too_many_items_fails() {
        let t = T::new("cat-imp-big");
        let huge = " ".repeat(MAX_IMPORT_BYTES + 1);
        assert!(matches!(
            t.catalog().import(&huge, |_, _| false),
            Err(ImportError::BadFile(_))
        ));

        let many: Vec<String> = (0..=MAX_IMPORT_ITEMS)
            .map(|i| format!(r#"{{"id":"a{i}","name":"A","kind":"winget","wingetId":"A.B"}}"#))
            .collect();
        let json = format!("{{\"items\":[{}]}}", many.join(","));
        assert!(matches!(
            t.catalog().import(&json, |_, _| false),
            Err(ImportError::BadFile(_))
        ));
        assert!(!t.file().exists());

        // Đúng 500 mục thì vẫn nhận.
        let ok: Vec<String> = (0..MAX_IMPORT_ITEMS)
            .map(|i| format!(r#"{{"id":"a{i}","name":"A","kind":"winget","wingetId":"A.B"}}"#))
            .collect();
        let r = t
            .catalog()
            .import(&format!("{{\"items\":[{}]}}", ok.join(",")), |_, _| false)
            .unwrap();
        assert_eq!(r.added, MAX_IMPORT_ITEMS);
    }

    #[test]
    fn import_file_checks_size_before_reading_and_accepts_bom() {
        let t = T::new("cat-imp-file");
        let big = t.dir.join("big.json");
        fs::write(&big, vec![b' '; MAX_IMPORT_BYTES + 1]).unwrap();
        assert!(matches!(
            t.catalog().import_file(&big, |_, _| false),
            Err(ImportError::BadFile(_))
        ));

        let good = t.dir.join("good.json");
        fs::write(
            &good,
            "\u{FEFF}{\"items\":[{\"id\":\"x\",\"name\":\"X\",\"kind\":\"winget\",\"wingetId\":\"A.B\"}]}",
        )
        .unwrap();
        assert_eq!(
            t.catalog().import_file(&good, |_, _| false).unwrap().added,
            1
        );

        let missing = t.dir.join("khong-co.json");
        assert!(t.catalog().import_file(&missing, |_, _| false).is_err());
    }

    // ------------------------------------------------------------------ app gợi ý / bộ chọn sẵn

    #[test]
    fn suggested_all_valid_unique_ids_no_clash_with_defaults() {
        let s = suggested();
        assert_eq!(s.len(), 22);
        for e in &s {
            assert!(validate(e).is_empty(), "{}", e.id);
            assert!(!e.selected_by_default);
            assert!(!e.built_in);
        }
        let mut all: Vec<String> = s.iter().map(|e| e.id.clone()).collect();
        all.extend(defaults().into_iter().map(|d| d.id));
        let unique: HashSet<&String> = all.iter().collect();
        assert_eq!(unique.len(), all.len());
    }

    #[test]
    fn videomass_is_in_suggested_with_valid_winget_id() {
        let v = suggested()
            .into_iter()
            .find(|e| e.id == "videomass")
            .unwrap();
        assert_eq!(v.winget_id.as_deref(), Some("GianlucaPernigotto.Videomass"));
        assert!(validate(&v).is_empty());
    }

    #[test]
    fn profiles_only_use_known_ids() {
        let known: HashSet<String> = defaults()
            .into_iter()
            .chain(suggested())
            .map(|e| e.id)
            .collect();
        assert_eq!(PROFILES.len(), 4);
        for p in PROFILES {
            for id in p.ids {
                assert!(known.contains(*id), "{}: {id}", p.name);
            }
        }
    }

    #[test]
    fn add_suggested_adds_once_keeps_existing() {
        let t = T::new("cat-sugg");
        t.catalog()
            .add_or_update(&mine("vlc", "VLC của tôi", "VideoLAN.VLC"));

        let r1 = t.catalog().add_suggested();
        assert!(r1.ok);
        assert_eq!(t.catalog().load().items.len(), 3 + suggested().len());
        assert_eq!(
            t.catalog()
                .load()
                .items
                .into_iter()
                .find(|i| i.id == "vlc")
                .unwrap()
                .name,
            "VLC của tôi"
        );

        let r2 = t.catalog().add_suggested();
        assert!(r2.message.contains("đủ"));
        assert_eq!(t.catalog().load().items.len(), 3 + suggested().len());
    }

    #[test]
    fn load_all_shows_everything_without_writing_file() {
        let t = T::new("cat-loadall");
        let s = t.catalog().load_all();

        assert_eq!(s.items.len(), 3 + suggested().len());
        assert_eq!(s.items[0].id, "zalo");
        let unique: HashSet<&str> = s.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(unique.len(), s.items.len());
        assert!(s.items.iter().all(|i| i.built_in));
        assert!(!t.file().parent().unwrap().exists());
    }

    #[test]
    fn load_all_after_add_suggested_no_duplicates() {
        let t = T::new("cat-loadall-dup");
        t.catalog().add_suggested();
        let s = t.catalog().load_all();

        assert_eq!(s.items.len(), 3 + suggested().len());
        let unique: HashSet<&str> = s.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(unique.len(), s.items.len());
    }

    #[test]
    fn load_all_hide_suggested_then_restore() {
        let t = T::new("cat-loadall-hide");
        assert!(t.catalog().remove("vlc").ok);
        assert!(!t.catalog().load_all().items.iter().any(|i| i.id == "vlc"));

        t.catalog().restore_hidden_defaults();
        assert!(t.catalog().load_all().items.iter().any(|i| i.id == "vlc"));
    }
}
