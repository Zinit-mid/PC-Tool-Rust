//! Sắp xếp file theo loại (Ảnh, Tài liệu, Video, ...). Không ghi đè, không xóa.
//! Viết lại từ `FileCategories`, `OrganizePlanner`, `OrganizeFix` trong PCTool.Core/Folders/SmartFolder.cs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use super::duplicates::stamp_minutes;
use super::fs_util;
use super::{FOLDER_PREFIX, folder_guard, size_text};
use crate::framework::local_time::LocalTime;
use crate::framework::{CancelToken, Error, Fix, FixResult};

/// Mỗi lần chuyển tối đa bấy nhiêu file.
pub const MAX_FILES_PER_RUN: usize = 5000;
/// File sửa trong vòng 10 phút: có thể đang tải/đang sửa, bỏ qua.
pub const RECENT_GUARD: Duration = Duration::from_secs(10 * 60);
/// Đuôi file không bao giờ chuyển (lối tắt, cấu hình thư mục, file đang tải dở).
const SKIP_EXT: [&str; 9] = [
    "lnk",
    "url",
    "ini",
    "crdownload",
    "part",
    "partial",
    "tmp",
    "download",
    "opdownload",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileCategory {
    Images,
    Documents,
    Videos,
    Music,
    Archives,
    Installers,
    Other,
}

impl FileCategory {
    /// Loại file theo đuôi (không phân biệt hoa thường).
    pub fn of(file_name: &str) -> Self {
        let ext = Path::new(file_name)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "heic" | "tif" | "tiff" => {
                Self::Images
            }
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "rtf" | "odt"
            | "csv" => Self::Documents,
            "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "webm" => Self::Videos,
            "mp3" | "wav" | "flac" | "aac" | "m4a" | "ogg" | "wma" => Self::Music,
            "zip" | "rar" | "7z" | "tar" | "gz" => Self::Archives,
            // .exe KHÔNG chuyển: có thể là app chạy tại chỗ (app tự viết để rải rác).
            "msi" | "msix" | "iso" => Self::Installers,
            _ => Self::Other,
        }
    }

    /// Tên thư mục đích (Khác thì rỗng: không chuyển).
    pub fn folder_name(self) -> &'static str {
        match self {
            Self::Images => "Ảnh",
            Self::Documents => "Tài liệu",
            Self::Videos => "Video",
            Self::Music => "Nhạc",
            Self::Archives => "File nén",
            Self::Installers => "Bộ cài",
            Self::Other => "",
        }
    }
}

/// Một file sẽ được chuyển.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveItem {
    pub source: PathBuf,
    pub dest_folder: PathBuf,
    pub len: u64,
    pub modified: SystemTime,
}

impl MoveItem {
    pub fn file_name(&self) -> String {
        self.source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// Lập kế hoạch sắp xếp file nằm TRỰC TIẾP trong thư mục (không đụng thư mục con, lối tắt,
/// file ẩn/hệ thống, file đang tải dở, file mới sửa trong 10 phút, file loại Khác).
pub fn plan(root: &Path, now: SystemTime) -> Vec<MoveItem> {
    let mut list = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return list;
    };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() || fs_util::is_link(&meta) || fs_util::is_hidden_or_system(&meta) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name
            .to_lowercase()
            .starts_with(&FOLDER_PREFIX.to_lowercase())
        {
            continue;
        }
        let ext = Path::new(&name)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if SKIP_EXT.contains(&ext.as_str()) {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        // Giờ sửa ở tương lai hoặc trong 10 phút gần đây: có thể đang tải/đang sửa.
        match now.duration_since(modified) {
            Ok(age) if age >= RECENT_GUARD => {}
            _ => continue,
        }
        let cat = FileCategory::of(&name);
        if cat == FileCategory::Other {
            continue;
        }
        list.push(MoveItem {
            source: entry.path(),
            dest_folder: root.join(cat.folder_name()),
            len: meta.len(),
            modified,
        });
    }
    list.sort_by_key(|m| m.source.to_string_lossy().to_lowercase());
    list
}

/// Tên chưa có ở thư mục đích: `a.txt`, rồi `a (2).txt`, `a (3).txt`...
pub fn unique_name(folder: &Path, file_name: &str) -> Result<PathBuf, Error> {
    let dest = folder.join(file_name);
    if fs_util::link_meta(&dest).is_err() {
        return Ok(dest);
    }
    let p = Path::new(file_name);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = p
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for n in 2..10_000 {
        let dest = folder.join(format!("{stem} ({n}){ext}"));
        if fs_util::link_meta(&dest).is_err() {
            return Ok(dest);
        }
    }
    Err(Error::other("Không tìm được tên file trống."))
}

#[derive(Default)]
struct OrganizeState {
    moved_from: Vec<PathBuf>,
    moved_to: Vec<PathBuf>,
}

/// Chuyển file vào thư mục theo loại. Không ghi đè, không xóa; ghi `_PCTool_SapXep_<ngày giờ>.csv`.
pub struct OrganizeFix {
    root: String,
    plan: Vec<MoveItem>,
    csv_path: PathBuf,
    title: String,
    state: Mutex<OrganizeState>,
}

fn same_dir(a: Option<&Path>, root: &str) -> bool {
    a.is_some_and(|p| {
        p.to_string_lossy().trim_end_matches('\\').to_lowercase() == root.to_lowercase()
    })
}

impl OrganizeFix {
    pub fn new(root: &str, plan: Vec<MoveItem>, now: Option<LocalTime>) -> Result<Self, String> {
        let root = folder_guard::check(root)?;
        if plan.is_empty() {
            return Err("Không có file nào cần sắp xếp.".into());
        }
        if plan.len() > MAX_FILES_PER_RUN {
            return Err(format!(
                "Quá nhiều file trong một lần (tối đa {MAX_FILES_PER_RUN})."
            ));
        }
        for m in &plan {
            if !folder_guard::is_inside(&root, &m.source.to_string_lossy())
                || !same_dir(m.source.parent(), &root)
            {
                return Err("Chỉ sắp xếp file nằm trực tiếp trong thư mục đã chọn.".into());
            }
            let valid_name = m
                .dest_folder
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .is_some_and(|n| !n.is_empty() && n != "." && n != "..");
            if !same_dir(m.dest_folder.parent(), &root) || !valid_name {
                return Err("Thư mục đích không hợp lệ.".into());
            }
        }
        let now = now.unwrap_or_else(crate::framework::local_time::now);
        let csv_path = PathBuf::from(format!(
            "{root}\\{FOLDER_PREFIX}SapXep_{}.csv",
            stamp_minutes(&now)
        ));
        Ok(Self {
            title: format!("Sắp xếp file theo loại trong {root}"),
            root,
            plan,
            csv_path,
            state: Mutex::new(OrganizeState::default()),
        })
    }

    pub fn csv_path(&self) -> &Path {
        &self.csv_path
    }

    pub fn root(&self) -> &str {
        &self.root
    }
}

impl Fix for OrganizeFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        let mut by_folder: BTreeMap<String, (usize, u64)> = BTreeMap::new();
        for m in &self.plan {
            let name = m
                .dest_folder
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let e = by_folder.entry(name).or_default();
            e.0 += 1;
            e.1 += m.len;
        }
        let mut list: Vec<String> = by_folder
            .into_iter()
            .map(|(name, (n, bytes))| {
                format!("{n} file vào thư mục \"{name}\" ({})", size_text(bytes))
            })
            .collect();
        list.push("Chỉ chuyển file nằm trực tiếp trong thư mục này; không đụng thư mục con, lối tắt, file ẩn, file đang tải dở, file mới sửa trong 10 phút".into());
        list.push(format!(
            "KHÔNG xóa, KHÔNG ghi đè (trùng tên thì thêm số); ghi {} để kéo về chỗ cũ nếu cần",
            self.csv_path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
        ));
        list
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
        let mut state = self.state.lock().unwrap();
        let mut rows = Vec::new();
        let mut skipped = 0usize;
        let mut result: Result<(), Error> = Ok(());

        for m in &self.plan {
            if let Err(e) = cancel.check() {
                result = Err(e);
                break;
            }
            let still_same = fs_util::link_meta(&m.source).is_ok_and(|meta| {
                meta.is_file() && meta.len() == m.len && meta.modified().ok() == Some(m.modified)
            });
            if !still_same {
                skipped += 1;
                continue;
            }
            if std::fs::create_dir_all(&m.dest_folder).is_err() {
                skipped += 1;
                continue;
            }
            let dest = match unique_name(&m.dest_folder, &m.file_name()) {
                Ok(d) => d,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            match std::fs::rename(&m.source, &dest) {
                Ok(()) => {
                    rows.push((m.source.display().to_string(), dest.display().to_string()));
                    state.moved_from.push(m.source.clone());
                    state.moved_to.push(dest);
                    if state.moved_to.len() % 50 == 0 {
                        progress(&format!("Đã chuyển {} file...", state.moved_to.len()));
                    }
                }
                Err(_) => skipped += 1,
            }
        }

        if !rows.is_empty() {
            fs_util::write_moves_csv(&self.csv_path, &rows).map_err(|e| {
                Error::other(format!(
                    "Đã chuyển {} file nhưng không ghi được file vị trí cũ: {e}",
                    rows.len()
                ))
            })?;
        }
        result?;

        let moved = state.moved_to.len();
        if moved == 0 {
            return Ok(FixResult::failed(
                "Không chuyển được file nào (file đã đổi hoặc mất kể từ lúc quét). Hãy xem lại gợi ý.",
            ));
        }
        let mut msg = format!("Đã sắp xếp {moved} file");
        if skipped > 0 {
            msg.push_str(&format!(", bỏ qua {skipped} file đã thay đổi"));
        }
        msg.push_str(&format!(
            ". Vị trí cũ ghi trong {}.",
            self.csv_path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
        ));
        Ok(FixResult::succeeded(msg))
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        let s = self.state.lock().unwrap();
        Ok(!s.moved_to.is_empty()
            && s.moved_to.iter().all(|p| p.exists())
            && s.moved_from.iter().all(|p| !p.exists())
            && self.csv_path.exists())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::{TestDir, set_modified};

    #[test]
    fn categories() {
        for (name, want) in [
            ("a.JPG", FileCategory::Images),
            ("b.pdf", FileCategory::Documents),
            ("c.mkv", FileCategory::Videos),
            ("d.mp3", FileCategory::Music),
            ("e.zip", FileCategory::Archives),
            ("f.msi", FileCategory::Installers),
            ("f.EXE", FileCategory::Other),
            ("g.xyz", FileCategory::Other),
            ("noext", FileCategory::Other),
        ] {
            assert_eq!(FileCategory::of(name), want, "{name}");
        }
    }

    #[test]
    fn plan_only_top_level_known_safe_old_files() {
        let t = TestDir::new("org-plan");
        for f in [
            "anh.jpg",
            "bai.docx",
            "sub/trong.jpg",
            "tat.lnk",
            "desktop.ini",
            "dang-tai.crdownload",
            "la.xyz",
            "app-tu-viet.exe",
            "_PCTool_x.csv",
        ] {
            t.file(f, 2048, 1);
        }
        let moi = t.file("moi.jpg", 2048, 1);
        set_modified(&moi, SystemTime::now()); // mới sửa: có thể đang tải
        #[cfg(windows)]
        {
            let an = t.file("an.jpg", 2048, 1);
            crate::cleanup::fs_util::test_support::set_hidden(&an);
        }

        let p = plan(&t.path, SystemTime::now());

        let names: Vec<String> = p.iter().map(|m| m.file_name()).collect();
        assert_eq!(names, ["anh.jpg", "bai.docx"]);
        let dests: Vec<String> = p
            .iter()
            .map(|m| {
                m.dest_folder
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(dests, ["Ảnh", "Tài liệu"]);
    }

    #[test]
    fn unique_name_adds_numbers() {
        let t = TestDir::new("org-unique");
        t.file("a.txt", 1, 0);
        t.file("a (2).txt", 1, 0);
        assert_eq!(unique_name(&t.path, "a.txt").unwrap(), t.join("a (3).txt"));
        assert_eq!(unique_name(&t.path, "b.txt").unwrap(), t.join("b.txt"));
    }

    #[cfg(windows)]
    mod windows_only {
        use std::sync::Arc;

        use super::*;
        use crate::framework::test_doubles::FakeRestorePoints;
        use crate::framework::{FixExecutor, FixOptions, FixOutcome};

        const REAL: FixOptions = FixOptions {
            dry_run: false,
            safe_mode: false,
            create_restore_point: false,
        };

        fn exec(fix: &OrganizeFix, o: FixOptions) -> FixResult {
            FixExecutor::new(Arc::new(FakeRestorePoints::default())).run(
                fix,
                o,
                &mut |_| {},
                &CancelToken::new(),
            )
        }

        fn s(t: &TestDir) -> String {
            t.path.to_string_lossy().into_owned()
        }

        #[test]
        fn fix_moves_without_overwriting_and_writes_csv() {
            let t = TestDir::new("org-fix");
            let a = t.file("anh.jpg", 2048, 1);
            let existing = t.file("Ảnh/anh.jpg", 2048, 9); // đã có file cùng tên ở đích
            let p = plan(&t.path, SystemTime::now());
            let fix = OrganizeFix::new(
                &s(&t),
                p,
                Some(LocalTime {
                    year: 2026,
                    month: 11,
                    day: 21,
                    hour: 10,
                    minute: 0,
                    second: 0,
                }),
            )
            .unwrap();

            let r = exec(&fix, REAL);

            assert_eq!(r.outcome, FixOutcome::Succeeded, "{}", r.message);
            assert!(!a.exists());
            assert_eq!(std::fs::read(&existing).unwrap()[0], 9); // file cũ nguyên vẹn
            assert!(t.join("Ảnh/anh (2).jpg").exists()); // bản mới thêm số
            assert!(
                fix.csv_path()
                    .to_string_lossy()
                    .ends_with("_PCTool_SapXep_20261121-1000.csv")
            );
            assert!(
                std::fs::read_to_string(fix.csv_path())
                    .unwrap()
                    .contains("anh.jpg")
            );
        }

        #[test]
        fn fix_skips_changed_file_and_dry_run_changes_nothing() {
            let t = TestDir::new("org-changed");
            let a = t.file("anh.jpg", 2048, 1);
            t.file("bai.pdf", 2048, 1);
            let fix = OrganizeFix::new(&s(&t), plan(&t.path, SystemTime::now()), None).unwrap();

            exec(
                &fix,
                FixOptions {
                    dry_run: true,
                    ..FixOptions::default()
                },
            );
            exec(
                &fix,
                FixOptions {
                    safe_mode: true,
                    ..REAL
                },
            );
            assert!(a.exists());
            assert!(!t.join("Ảnh").exists());

            let mut f = std::fs::OpenOptions::new().append(true).open(&a).unwrap();
            std::io::Write::write_all(&mut f, "đã sửa".as_bytes()).unwrap();
            drop(f);
            let r = exec(&fix, REAL);
            assert!(a.exists()); // file đổi: bỏ qua
            assert!(t.join("Tài liệu/bai.pdf").exists());
            assert_eq!(r.outcome, FixOutcome::Succeeded, "{}", r.message);
        }

        #[test]
        fn ctor_rejects_nested_source_blocked_folder_and_empty() {
            let t = TestDir::new("org-ctor");
            t.file("sub/x.jpg", 10, 1);
            let item = |src: PathBuf, dest: PathBuf| MoveItem {
                source: src,
                dest_folder: dest,
                len: 1,
                modified: SystemTime::now(),
            };
            let nested = vec![item(t.join("sub/x.jpg"), t.join("Ảnh"))];
            assert!(OrganizeFix::new(&s(&t), nested, None).is_err());
            assert!(OrganizeFix::new(&s(&t), vec![], None).is_err());
            let ok = vec![item(t.join("x.jpg"), t.join("Ảnh"))];
            assert!(OrganizeFix::new(r"C:\", ok.clone(), None).is_err());
            assert!(OrganizeFix::new(&s(&t), ok, None).is_ok());
            let escape = vec![item(t.join("x.jpg"), PathBuf::from(r"C:\Windows\Ảnh"))];
            assert!(OrganizeFix::new(&s(&t), escape, None).is_err());
            let dotdot = vec![item(t.join("x.jpg"), t.path.join(".."))];
            assert!(OrganizeFix::new(&s(&t), dotdot, None).is_err());
        }
    }
}
