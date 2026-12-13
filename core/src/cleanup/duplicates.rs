//! Tìm file trùng nội dung và chuyển bản thừa vào thư mục riêng (KHÔNG xóa).
//! Viết lại từ `DuplicateScanner` và `DuplicateMoveFix` trong PCTool.Core/Folders/SmartFolder.cs.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use super::fs_util;
use super::trash::Trasher;
use super::{FOLDER_PREFIX, folder_guard, size_text};
use crate::framework::local_time::LocalTime;
use crate::framework::{CancelToken, Error, Fix, FixResult};

/// Bỏ qua file nhỏ hơn 1 KB cho đỡ nhiễu.
pub const MIN_BYTES: u64 = 1024;
/// Quét tối đa bấy nhiêu file.
pub const MAX_FILES: usize = 100_000;
/// Mỗi lần chuyển tối đa bấy nhiêu file.
pub const MAX_FILES_PER_RUN: usize = 5000;

/// Một file lúc quét (để biết file có bị đổi sau khi quét không).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub path: PathBuf,
    pub len: u64,
    pub created: SystemTime,
    pub modified: SystemTime,
}

/// Một nhóm file trùng nội dung. File đầu tiên là bản được giữ lại.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateGroup {
    pub hash: String,
    pub len: u64,
    pub files: Vec<FileEntry>,
}

impl DuplicateGroup {
    /// Bản giữ lại: bản cũ nhất (tạo sớm nhất, rồi đường dẫn ngắn nhất).
    pub fn keep(&self) -> &FileEntry {
        &self.files[0]
    }

    pub fn extras(&self) -> &[FileEntry] {
        &self.files[1..]
    }

    pub fn wasted_bytes(&self) -> u64 {
        self.len * (self.files.len() as u64 - 1)
    }
}

fn entry_of(path: &Path, meta: &std::fs::Metadata) -> FileEntry {
    FileEntry {
        path: path.to_path_buf(),
        len: meta.len(),
        created: meta.created().unwrap_or(SystemTime::UNIX_EPOCH),
        modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
    }
}

fn name_has_prefix(p: &Path) -> bool {
    p.file_name().is_some_and(|n| {
        n.to_string_lossy()
            .to_lowercase()
            .starts_with(&FOLDER_PREFIX.to_lowercase())
    })
}

/// Đọc bấy nhiêu byte ở đầu và ở cuối file để lọc nhanh trước khi băm cả file.
pub const PARTIAL_BYTES: u64 = 64 * 1024;

/// SHA256 của 64 KB đầu + 64 KB cuối (file nhỏ hơn 128 KB thì cả file). Rẻ hơn nhiều so với băm
/// cả file: hai file khác nhau gần như luôn khác ở đầu hoặc cuối (ảnh, video có phần đầu riêng).
pub fn partial_hash(path: &Path, len: u64) -> std::io::Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let mut h = crate::sha256::Sha256::new();
    let mut buf = vec![0u8; PARTIAL_BYTES as usize];
    let head = len.min(PARTIAL_BYTES) as usize;
    f.read_exact(&mut buf[..head])?;
    h.update(&buf[..head]);
    if len > 2 * PARTIAL_BYTES {
        f.seek(SeekFrom::Start(len - PARTIAL_BYTES))?;
        f.read_exact(&mut buf)?;
        h.update(&buf);
    } else if len > PARTIAL_BYTES {
        let rest = (len - PARTIAL_BYTES) as usize;
        f.read_exact(&mut buf[..rest])?;
        h.update(&buf[..rest]);
    }
    Ok(crate::sha256::to_hex(&h.finish()))
}

/// Tìm file trùng. CHỈ ĐỌC. Lọc 3 tầng cho nhanh (giống bản C#): cùng dung lượng → cùng 64 KB
/// đầu + cuối → mới băm SHA256 cả file.
/// Bỏ qua: file < 1 KB, file chạy được (.exe, .dll, .bat...), file/thư mục ẩn hoặc hệ thống, liên kết, thư mục `_PCTool_…`.
pub fn scan(root: &Path, cancel: &CancelToken) -> Result<Vec<DuplicateGroup>, Error> {
    let _io = crate::perf::BackgroundIoScope::when_low_end();
    scan_with(root, cancel, &|p| crate::sha256::hex_of_file(p))
}

/// Như [`scan`] nhưng tự chọn hàm băm (dùng cho test).
pub fn scan_with(
    root: &Path,
    cancel: &CancelToken,
    hash: &dyn Fn(&Path) -> std::io::Result<String>,
) -> Result<Vec<DuplicateGroup>, Error> {
    let mut all = Vec::new();
    fs_util::walk_files(
        root,
        true,
        cancel,
        &|p, meta| !name_has_prefix(p) && !fs_util::is_hidden_or_system(meta),
        &mut |p, meta| {
            // File chạy được (.exe, .dll...) không bao giờ coi là "trùng": bản sao app để ở
            // nhiều nơi thường là cố ý.
            if !fs_util::is_hidden_or_system(meta)
                && meta.len() >= MIN_BYTES
                && !super::is_program_file(p)
            {
                all.push(entry_of(p, meta));
            }
            all.len() < MAX_FILES
        },
    )?;

    let mut by_size: BTreeMap<u64, Vec<FileEntry>> = BTreeMap::new();
    for f in all {
        by_size.entry(f.len).or_default().push(f);
    }

    let mut groups = Vec::new();
    for (len, files) in by_size {
        if files.len() < 2 {
            continue;
        }
        // Tầng 2: file lớn hơn 128 KB thì lọc bằng phần đầu + cuối trước.
        let candidates: Vec<Vec<FileEntry>> = if len > 2 * PARTIAL_BYTES {
            let mut by_part: BTreeMap<String, Vec<FileEntry>> = BTreeMap::new();
            for f in files {
                cancel.check()?;
                if let Ok(h) = partial_hash(&f.path, len) {
                    by_part.entry(h).or_default().push(f);
                }
            }
            by_part.into_values().filter(|g| g.len() >= 2).collect()
        } else {
            vec![files]
        };
        let mut by_hash: BTreeMap<String, Vec<FileEntry>> = BTreeMap::new();
        for f in candidates.into_iter().flatten() {
            cancel.check()?;
            // File đang mở/khóa: bỏ qua.
            if let Ok(h) = hash(&f.path) {
                by_hash.entry(h).or_default().push(f);
            }
        }
        for (h, mut files) in by_hash {
            if files.len() < 2 {
                continue;
            }
            files.sort_by(|a, b| {
                a.created
                    .cmp(&b.created)
                    .then(a.path.as_os_str().len().cmp(&b.path.as_os_str().len()))
                    .then_with(|| {
                        a.path
                            .to_string_lossy()
                            .to_lowercase()
                            .cmp(&b.path.to_string_lossy().to_lowercase())
                    })
            });
            groups.push(DuplicateGroup {
                hash: h,
                len,
                files,
            });
        }
    }
    groups.sort_by(|a, b| {
        Reverse(a.wasted_bytes())
            .cmp(&Reverse(b.wasted_bytes()))
            .then(a.hash.cmp(&b.hash))
    });
    Ok(groups)
}

/// Giữ lại bản nào trong mỗi nhóm trùng.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeepRule {
    /// Bản cũ nhất (tạo sớm nhất). Mặc định, giống C#.
    #[default]
    Oldest,
    /// Bản mới nhất (ngày sửa gần nhất).
    Newest,
}

impl KeepRule {
    pub fn label(self) -> &'static str {
        match self {
            KeepRule::Oldest => "bản cũ nhất",
            KeepRule::Newest => "bản mới nhất (sửa gần đây nhất)",
        }
    }
}

/// Vị trí bản mới nhất trong nhóm (ngày sửa lớn nhất; bằng nhau thì lấy bản đứng trước).
pub fn newest_index(g: &DuplicateGroup) -> usize {
    let mut best = 0;
    for (i, f) in g.files.iter().enumerate() {
        if f.modified > g.files[best].modified {
            best = i;
        }
    }
    best
}

/// Đưa bản cần giữ lên đầu mỗi nhóm theo `rule` (các file còn lại giữ thứ tự cũ).
pub fn arrange(mut groups: Vec<DuplicateGroup>, rule: KeepRule) -> Vec<DuplicateGroup> {
    if rule == KeepRule::Newest {
        for g in &mut groups {
            let i = newest_index(g);
            let f = g.files.remove(i);
            g.files.insert(0, f);
        }
    }
    groups
}

/// File vẫn y như lúc quét (còn đó, cùng dung lượng, cùng giờ sửa).
pub(crate) fn unchanged(f: &FileEntry) -> bool {
    match fs_util::link_meta(&f.path) {
        Ok(m) => {
            !fs_util::is_link(&m)
                && m.is_file()
                && m.len() == f.len
                && m.modified().ok() == Some(f.modified)
        }
        Err(_) => false,
    }
}

// Không tin riêng dung lượng và thời gian sửa. Đọc từng khối để nút Dừng
// vẫn phản hồi khi kiểm tra video lớn.
fn matches_scan(f: &FileEntry, hash: &str, cancel: &CancelToken) -> bool {
    use std::io::Read;
    if cancel.is_cancelled() || !unchanged(f) {
        return false;
    }
    let Ok(mut input) = std::fs::File::open(&f.path) else {
        return false;
    };
    let mut sha = crate::sha256::Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    while !cancel.is_cancelled() {
        match input.read(&mut buffer) {
            Ok(0) => return unchanged(f) && crate::sha256::to_hex(&sha.finish()) == hash,
            Ok(n) => sha.update(&buffer[..n]),
            Err(_) => return false,
        }
    }
    false
}

/// Dạng `yyyyMMdd-HHmm` cho tên thư mục.
pub(crate) fn stamp_minutes(t: &LocalTime) -> String {
    format!(
        "{:04}{:02}{:02}-{:02}{:02}",
        t.year, t.month, t.day, t.hour, t.minute
    )
}

#[derive(Default)]
struct MoveState {
    moved_to: Vec<PathBuf>,
    keepers: Vec<PathBuf>,
}

/// Chuyển các bản TRÙNG (trừ 1 bản giữ lại) sang `_PCTool_Trung_<ngày giờ>` ngay trong thư mục đã chọn.
/// KHÔNG XÓA gì. Ghi `vi-tri-cu.csv` để kéo lại nếu cần. File đã đổi/mất kể từ lúc quét, hoặc
/// bản giữ lại đã mất, thì bỏ qua.
pub struct DuplicateMoveFix {
    root: String,
    groups: Vec<DuplicateGroup>,
    keep: KeepRule,
    folder: PathBuf,
    title: String,
    recovery: Option<Arc<Recovery>>,
    state: Mutex<MoveState>,
}

impl DuplicateMoveFix {
    pub fn new(
        root: &str,
        groups: Vec<DuplicateGroup>,
        now: Option<LocalTime>,
    ) -> Result<Self, String> {
        let root = folder_guard::check(root)?;
        if groups.is_empty() {
            return Err("Không có file trùng để chuyển.".into());
        }
        let extras: usize = groups.iter().map(|g| g.files.len().saturating_sub(1)).sum();
        if extras > MAX_FILES_PER_RUN {
            return Err(format!(
                "Quá nhiều file trùng trong một lần (tối đa {MAX_FILES_PER_RUN}). Hãy chọn thư mục nhỏ hơn."
            ));
        }
        for g in &groups {
            if g.files.len() < 2 {
                return Err("Nhóm trùng phải có ít nhất 2 file.".into());
            }
            if g.files
                .iter()
                .any(|f| !folder_guard::is_inside(&root, &f.path.to_string_lossy()))
            {
                return Err("Có file nằm ngoài thư mục đã chọn.".into());
            }
        }
        let now = now.unwrap_or_else(crate::framework::local_time::now);
        let base = PathBuf::from(format!(
            "{root}\\{FOLDER_PREFIX}Trung_{}",
            stamp_minutes(&now)
        ));
        let folder = (0..10000)
            .map(|i| {
                if i == 0 {
                    base.clone()
                } else {
                    PathBuf::from(format!("{}-{i}", base.display()))
                }
            })
            .find(|p| matches!(p.try_exists(), Ok(false)))
            .ok_or("Không tìm được thư mục trống để lưu file trùng.")?;
        Ok(Self {
            title: format!("Chuyển các file trùng trong {root}"),
            root,
            groups,
            keep: KeepRule::Oldest,
            folder,
            recovery: None,
            state: Mutex::new(MoveState::default()),
        })
    }

    /// Chọn bản giữ lại (mặc định: bản cũ nhất).
    pub fn keeping(mut self, rule: KeepRule) -> Self {
        self.groups = arrange(std::mem::take(&mut self.groups), rule);
        self.keep = rule;
        self
    }

    pub fn with_recovery(mut self, recovery: Arc<Recovery>) -> Self {
        self.recovery = Some(recovery);
        self
    }

    pub fn quarantine_folder(&self) -> &Path {
        &self.folder
    }

    pub fn root(&self) -> &str {
        &self.root
    }
}

impl Fix for DuplicateMoveFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        let extras: usize = self.groups.iter().map(|g| g.files.len() - 1).sum();
        let bytes: u64 = self.groups.iter().map(|g| g.wasted_bytes()).sum();
        vec![
            format!(
                "Giữ lại 1 bản ({}) của mỗi nhóm trùng: {} nhóm",
                self.keep.label(),
                self.groups.len()
            ),
            format!(
                "Chuyển {extras} file trùng ({}) sang thư mục {}",
                size_text(bytes),
                self.folder.display()
            ),
            "KHÔNG xóa file nào; ghi vi-tri-cu.csv để bạn kéo file về chỗ cũ nếu cần".into(),
            "File đã bị sửa hoặc mất kể từ lúc quét sẽ được bỏ qua".into(),
        ]
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    /// Kéo lại bằng tay theo vi-tri-cu.csv.
    fn is_undoable(&self) -> bool {
        true
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        cancel.check()?;
        std::fs::create_dir(&self.folder)
            .map_err(|e| Error::other(format!("Không tạo được thư mục chứa: {e}")))?;
        // Lưu ánh xạ trước khi di chuyển. Nếu mất điện có thể đối chiếu với file còn trong thư mục.
        use std::io::Write;
        let mut journal = std::fs::File::create_new(self.folder.join("khoi-phuc.tsv"))
            .map_err(|e| Error::other(format!("Không tạo được nhật ký khôi phục: {e}")))?;
        let mut rows = Vec::new();
        let mut state = self.state.lock().unwrap();
        let (mut skipped, mut i) = (0usize, 0usize);
        let mut result: Result<(), Error> = Ok(());

        'groups: for g in &self.groups {
            if let Err(e) = cancel.check() {
                result = Err(e);
                break;
            }
            // Bản giữ lại đã mất/đổi: không đụng bản nào trong nhóm.
            if !matches_scan(g.keep(), &g.hash, cancel) {
                skipped += g.files.len() - 1;
                continue;
            }
            for f in g.extras() {
                if let Err(e) = cancel.check() {
                    result = Err(e);
                    break 'groups;
                }
                if !matches_scan(f, &g.hash, cancel)
                    || !unchanged(g.keep())
                    || cancel.is_cancelled()
                {
                    skipped += 1;
                    continue;
                }
                i += 1;
                let name = f.path.file_name().unwrap_or_default().to_string_lossy();
                let dest = self.folder.join(format!("{i:04}_{name}"));
                if dest.exists() {
                    skipped += 1;
                    continue;
                }
                if let Err(e) = writeln!(
                    journal,
                    "{}\t{}\t{}",
                    f.path.display(),
                    dest.display(),
                    g.hash
                )
                .and_then(|_| journal.sync_data())
                {
                    result = Err(Error::other(format!(
                        "Đã dừng vì không ghi được nhật ký khôi phục: {e}"
                    )));
                    break 'groups;
                }
                if let Err(e) = cancel.check() {
                    result = Err(e);
                    break 'groups;
                }
                match std::fs::rename(&f.path, &dest) {
                    Ok(()) => {
                        rows.push((f.path.display().to_string(), dest.display().to_string()));
                        if let Some(history) = &self.recovery {
                            history.0.lock().unwrap().push(RecoveryItem {
                                source: FileEntry {
                                    path: dest.clone(),
                                    ..f.clone()
                                },
                                original: f.path.clone(),
                                hash: g.hash.clone(),
                            });
                        }
                        state.moved_to.push(dest);
                    }
                    Err(_) => skipped += 1,
                }
            }
            state.keepers.push(g.keep().path.clone());
            progress(&format!("Đã chuyển {} file trùng...", state.moved_to.len()));
        }

        // Luôn ghi CSV (kể cả khi bị dừng giữa chừng) để biết file nào đã đi đâu.
        fs_util::write_moves_csv(&self.folder.join("vi-tri-cu.csv"), &rows)
            .map_err(|e| Error::other(format!("Không ghi được vi-tri-cu.csv: {e}")))?;
        result?;
        cancel.check()?;

        let moved = state.moved_to.len();
        if moved == 0 {
            return Ok(FixResult::failed(
                "Không chuyển được file nào (file đã đổi hoặc mất kể từ lúc quét). Hãy quét lại.",
            ));
        }
        let mut msg = format!(
            "Đã chuyển {moved} file trùng sang {}",
            self.folder.display()
        );
        if skipped > 0 {
            msg.push_str(&format!(", bỏ qua {skipped} file đã thay đổi"));
        }
        msg.push('.');
        Ok(FixResult::succeeded(msg))
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        let s = self.state.lock().unwrap();
        Ok(!s.moved_to.is_empty()
            && s.moved_to.iter().all(|p| p.exists())
            && s.keepers.iter().all(|p| p.exists())
            && self.folder.join("vi-tri-cu.csv").exists())
    }
}

/// Chuyển các bản TRÙNG (trừ 1 bản giữ lại) vào Thùng rác của Windows (lấy lại được).
/// File đã đổi/mất kể từ lúc quét, hoặc bản giữ lại đã mất, thì bỏ qua.
pub struct DuplicateTrashFix {
    root: String,
    groups: Vec<DuplicateGroup>,
    keep: KeepRule,
    trash: Arc<dyn Trasher>,
    title: String,
    state: Mutex<MoveState>,
}

impl DuplicateTrashFix {
    pub fn new(
        root: &str,
        groups: Vec<DuplicateGroup>,
        keep: KeepRule,
        trash: Arc<dyn Trasher>,
    ) -> Result<Self, String> {
        // Dùng chung bộ kiểm tra của DuplicateMoveFix (thư mục, số file, file nằm trong thư mục).
        let checked = DuplicateMoveFix::new(root, groups, None)?;
        Ok(Self {
            title: format!("Xóa file trùng (vào Thùng rác) trong {}", checked.root),
            root: checked.root,
            groups: arrange(checked.groups, keep),
            keep,
            trash,
            state: Mutex::new(MoveState::default()),
        })
    }

    pub fn root(&self) -> &str {
        &self.root
    }
}

impl Fix for DuplicateTrashFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        let extras: usize = self.groups.iter().map(|g| g.files.len() - 1).sum();
        let bytes: u64 = self.groups.iter().map(|g| g.wasted_bytes()).sum();
        vec![
            format!(
                "Giữ lại 1 bản ({}) của mỗi nhóm trùng: {} nhóm",
                self.keep.label(),
                self.groups.len()
            ),
            format!(
                "Chuyển {extras} file trùng ({}) vào Thùng rác của Windows (lấy lại được từ Thùng rác)",
                size_text(bytes)
            ),
            "File đã bị sửa hoặc mất kể từ lúc quét sẽ được bỏ qua".into(),
            "Ổ USB / ổ mạng không có Thùng rác: file ở đó được giữ nguyên".into(),
        ]
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    /// Lấy lại từ Thùng rác.
    fn is_undoable(&self) -> bool {
        true
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        let mut state = self.state.lock().unwrap();
        let mut skipped = 0usize;
        let mut first_error: Option<String> = None;
        'groups: for g in &self.groups {
            cancel.check()?;
            if !matches_scan(g.keep(), &g.hash, cancel) {
                skipped += g.files.len() - 1;
                continue;
            }
            for f in g.extras() {
                if cancel.is_cancelled() {
                    break 'groups;
                }
                if !matches_scan(f, &g.hash, cancel)
                    || !unchanged(g.keep())
                    || cancel.is_cancelled()
                {
                    skipped += 1;
                    continue;
                }
                match self.trash.to_recycle_bin(&f.path) {
                    Ok(()) => state.moved_to.push(f.path.clone()),
                    Err(e) => {
                        skipped += 1;
                        first_error.get_or_insert(e);
                    }
                }
            }
            state.keepers.push(g.keep().path.clone());
            progress(&format!(
                "Đã chuyển {} file trùng vào Thùng rác...",
                state.moved_to.len()
            ));
        }
        cancel.check()?;
        let moved = state.moved_to.len();
        if moved == 0 {
            return Ok(FixResult::failed(match first_error {
                Some(e) => format!("Không chuyển được file nào: {e}"),
                None => "Không chuyển được file nào (file đã đổi hoặc mất kể từ lúc quét). Hãy quét lại.".into(),
            }));
        }
        let mut msg = format!("Đã chuyển {moved} file trùng vào Thùng rác");
        if skipped > 0 {
            msg.push_str(&format!(", bỏ qua {skipped} file"));
            if let Some(e) = first_error {
                msg.push_str(&format!(" ({e})"));
            }
        }
        msg.push('.');
        Ok(FixResult::succeeded(msg))
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        let s = self.state.lock().unwrap();
        Ok(!s.moved_to.is_empty()
            && s.moved_to.iter().all(|p| !p.exists())
            && s.keepers.iter().all(|p| p.exists()))
    }
}

// Chỉ dùng đường dẫn đã chuyển thật trong phiên hiện tại. Không nhận đường dẫn
// từ giao diện hay đọc lại đường dẫn trong các file nhật ký có thể bị chỉnh sửa.
#[derive(Clone)]
struct RecoveryItem {
    source: FileEntry,
    original: PathBuf,
    hash: String,
}

#[derive(Default)]
pub struct Recovery(Mutex<Vec<RecoveryItem>>);

pub struct RestoreDuplicates {
    items: Vec<RecoveryItem>,
    history: Arc<Recovery>,
    restored: Mutex<Vec<PathBuf>>,
}

impl Recovery {
    /// Chỉ nhận các cặp nằm trong cùng thư mục gốc, khớp tên file và mã băm.
    pub fn from_folder(self: &Arc<Self>, chosen: &str) -> Result<RestoreDuplicates, String> {
        use std::io::Read;
        let folder = PathBuf::from(folder_guard::check(chosen)?);
        let name = folder
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("Sai tên thư mục.")?;
        let suffix = name
            .strip_prefix("_PCTool_Trung_")
            .ok_or("Chọn thư mục _PCTool_Trung_ do Tool PC tạo.")?;
        if suffix.len() < 13 || !suffix.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
            return Err("Tên thư mục không đúng.".into());
        }
        let root = folder.parent().ok_or("Thiếu thư mục gốc.")?;
        folder_guard::check(root.to_str().ok_or("Sai đường dẫn.")?)?;
        let safe = |p: &Path| {
            p.ancestors()
                .all(|d| fs_util::link_meta(d).is_ok_and(|m| m.is_dir() && !fs_util::is_link(&m)))
        };
        if !safe(&folder) {
            return Err("Không khôi phục qua liên kết.".into());
        }
        let log = folder.join("khoi-phuc.tsv");
        let limit = 16 * 1024 * 1024;
        if !fs_util::link_meta(&log)
            .is_ok_and(|m| m.is_file() && !fs_util::is_link(&m) && m.len() <= limit)
        {
            return Err("Thiếu hoặc sai nhật ký khoi-phuc.tsv.".into());
        }
        let mut data = String::new();
        std::fs::File::open(log)
            .and_then(|f| f.take(limit + 1).read_to_string(&mut data))
            .map_err(|e| e.to_string())?;
        if data.len() as u64 > limit || data.lines().count() > MAX_FILES_PER_RUN {
            return Err("Nhật ký quá lớn.".into());
        }
        let mut items = Vec::new();
        for line in data.lines() {
            let fields: Vec<_> = line.split('\t').collect();
            let [original, src, hash] = fields.as_slice() else {
                return Err("Dòng nhật ký không hợp lệ.".into());
            };
            let dest = Path::new(original);
            let source = Path::new(src);
            let filename = dest
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or("Thiếu tên file.")?;
            let file = source
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or("Thiếu tên bản sao.")?;
            let (seq, tail) = file.split_once('_').ok_or("Sai tên bản sao.")?;
            let rel = dest
                .strip_prefix(root)
                .map_err(|_| "Đích nằm ngoài thư mục gốc.")?;
            if source.parent() != Some(folder.as_path())
                || seq.len() != 4
                || !seq.bytes().all(|b| b.is_ascii_digit())
                || tail != filename
                || hash.len() != 64
                || !hash.bytes().all(|b| b.is_ascii_hexdigit())
                || !rel
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                || rel.to_string_lossy().split(['\\', '/']).any(|s| {
                    s.is_empty()
                        || s.contains(':')
                        || s.ends_with([' ', '.'])
                        || s.starts_with(FOLDER_PREFIX)
                })
                || super::is_program_file(dest)
                || !matches!(
                    dest.extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .as_str(),
                    "png"
                        | "jpg"
                        | "jpeg"
                        | "webp"
                        | "gif"
                        | "heic"
                        | "tif"
                        | "bmp"
                        | "pdf"
                        | "mp4"
                        | "mkv"
                        | "avi"
                        | "mov"
                        | "webm"
                        | "mp3"
                        | "wav"
                        | "flac"
                        | "m4a"
                        | "txt"
                        | "docx"
                        | "xlsx"
                        | "pptx"
                        | "csv"
                        | "zip"
                        | "rar"
                        | "7z"
                        | "srt"
                        | "vtt"
                        | "bin"
                )
            {
                continue;
            }
            let parent = dest.parent().ok_or("Thiếu thư mục đích.")?;
            if !safe(parent)
                || folder_guard::check(&parent.to_string_lossy()).is_err()
                || !matches!(dest.try_exists(), Ok(false))
            {
                continue;
            }
            let Ok(meta) = fs_util::link_meta(source) else {
                continue;
            };
            if meta.is_file() && !fs_util::is_link(&meta) {
                items.push(RecoveryItem {
                    source: entry_of(source, &meta),
                    original: dest.to_path_buf(),
                    hash: hash.to_string(),
                });
            }
        }
        if items.is_empty() {
            return Err("Không có file dữ liệu hỗ trợ còn cần khôi phục. Kiểm tra vi-tri-cu.csv nếu file đã có ở đích hoặc đã đổi chỗ.".into());
        }
        Ok(RestoreDuplicates {
            items,
            history: Arc::clone(self),
            restored: Mutex::new(Vec::new()),
        })
    }

    pub fn preview(self: &Arc<Self>) -> Result<RestoreDuplicates, String> {
        let items = self.0.lock().unwrap();
        let folder = items
            .last()
            .and_then(|x| x.source.path.parent())
            .ok_or("Chưa có lần chuyển file trùng nào cần khôi phục trong phiên này.")?;
        Ok(RestoreDuplicates {
            items: items
                .iter()
                .filter(|x| x.source.path.parent() == Some(folder))
                .cloned()
                .collect(),
            history: Arc::clone(self),
            restored: Mutex::new(Vec::new()),
        })
    }
}

#[cfg(windows)]
fn restore_without_overwrite(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(existing: *const u16, new_name: *const u16) -> i32;
    }
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let a = wide(from);
    let b = wide(to);
    // SAFETY: hai chuỗi UTF-16 có NUL và còn sống trong lời gọi. MoveFileW từ chối ghi đè.
    if unsafe { MoveFileW(a.as_ptr(), b.as_ptr()) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn restore_without_overwrite(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

impl Fix for RestoreDuplicates {
    fn title(&self) -> &str {
        "Khôi phục file trùng"
    }
    fn actions(&self) -> Vec<String> {
        let mut lines = vec![
            format!(
                "Nguồn: {}",
                self.items[0]
                    .source
                    .path
                    .parent()
                    .unwrap_or(Path::new(""))
                    .display()
            ),
            format!(
                "Trả {} file về vị trí cũ. Bỏ qua file đã đổi hoặc trùng tên. Không ghi đè.",
                self.items.len()
            ),
        ];
        lines.extend(
            self.items
                .iter()
                .take(30)
                .map(|i| i.original.display().to_string()),
        );
        if self.items.len() > 30 {
            lines.push(format!(
                "Và {} file khác trong cùng lần chuyển.",
                self.items.len() - 30
            ));
        }
        lines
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
        let mut restored = self.restored.lock().unwrap();
        let safe_parent = |p: &Path| {
            p.ancestors()
                .skip(1)
                .all(|d| fs_util::link_meta(d).is_ok_and(|m| m.is_dir() && !fs_util::is_link(&m)))
        };
        for item in &self.items {
            cancel.check()?;
            let from = &item.source.path;
            let to = &item.original;
            if !safe_parent(from)
                || !safe_parent(to)
                || !matches_scan(&item.source, &item.hash, cancel)
            {
                continue;
            }
            cancel.check()?;
            if restore_without_overwrite(from, to).is_ok() {
                restored.push(to.clone());
                self.history
                    .0
                    .lock()
                    .unwrap()
                    .retain(|x| x.source.path != *from);
                progress(&format!(
                    "Đã khôi phục {}/{} file",
                    restored.len(),
                    self.items.len()
                ));
            }
        }
        cancel.check()?;
        let msg = format!("Đã khôi phục {}/{} file.", restored.len(), self.items.len());
        if restored.len() != self.items.len() {
            return Ok(FixResult::failed(format!(
                "{msg} Các file bị đổi, đang khóa hoặc trùng tên được giữ nguyên. Xem vi-tri-cu.csv."
            )));
        }
        Ok(FixResult::succeeded(msg))
    }
    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        for i in &self.items {
            cancel.check()?;
            if !i.original.is_file() || i.source.path.exists() {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// Tổng dung lượng logic và các mục lớn nhất ở cấp đầu tiên của thư mục.
pub fn usage(root: &Path, cancel: &CancelToken) -> Result<(u64, u64, Vec<(String, u64)>), Error> {
    let _io = crate::perf::BackgroundIoScope::when_low_end();
    std::fs::read_dir(root).map_err(|e| Error::other(e.to_string()))?;
    let mut sizes = BTreeMap::<String, u64>::new();
    let (mut total, mut count) = (0u64, 0u64);
    fs_util::walk_files(root, true, cancel, &|_, _| true, &mut |p, m| {
        if let Ok(rel) = p.strip_prefix(root) {
            if let Some(name) = rel.iter().next() {
                *sizes
                    .entry(name.to_string_lossy().into_owned())
                    .or_default() += m.len();
                total += m.len();
                count += 1;
            }
        }
        true
    })?;
    let mut rows: Vec<_> = sizes.into_iter().collect();
    rows.sort_by_key(|r| Reverse(r.1));
    rows.truncate(30);
    Ok((total, count, rows))
}

#[cfg(test)]
mod tests {
    // Nhiều test chỉ chạy trên Windows; ngoài Windows một số hàm phụ không dùng tới.
    #![cfg_attr(not(windows), allow(dead_code, unused_imports))]

    use std::sync::Arc;

    use super::*;
    use crate::cleanup::fs_util::test_support::{TestDir, set_created, utc};
    use crate::framework::test_doubles::FakeRestorePoints;
    use crate::framework::{FixExecutor, FixOptions, FixOutcome};

    const REAL: FixOptions = FixOptions {
        dry_run: false,
        safe_mode: false,
        create_restore_point: false,
    };

    fn exec(fix: &dyn Fix, o: FixOptions) -> FixResult {
        FixExecutor::new(Arc::new(FakeRestorePoints::default())).run(
            fix,
            o,
            &mut |_| {},
            &CancelToken::new(),
        )
    }

    fn file_created(t: &TestDir, rel: &str, fill: u8, year: i32) -> PathBuf {
        let p = t.file(rel, 2048, fill);
        set_created(&p, utc(year, 1, 1));
        p
    }

    fn s(t: &TestDir) -> String {
        t.path.to_string_lossy().into_owned()
    }

    fn time(y: u16, mo: u16, d: u16, h: u16, mi: u16) -> LocalTime {
        LocalTime {
            year: y,
            month: mo,
            day: d,
            hour: h,
            minute: mi,
            second: 0,
        }
    }

    #[test]
    fn scan_finds_groups_keeps_oldest_skips_small_and_own_folders() {
        let t = TestDir::new("dup-scan");
        let old = file_created(&t, "a.bin", 7, 2020);
        let copy = file_created(&t, "sub/copy.bin", 7, 2024);
        t.file("other.bin", 2048, 8); // cùng dung lượng, khác nội dung
        t.file("tiny1.txt", 10, 3); // quá nhỏ
        t.file("tiny2.txt", 10, 3);
        t.file("_PCTool_Trung_x/dup.bin", 2048, 7); // thư mục của PCTool: bỏ qua

        let groups = scan(&t.path, &CancelToken::new()).unwrap();

        assert_eq!(groups.len(), 1);
        let g = &groups[0];
        assert_eq!(g.files.len(), 2);
        // Ngoài Windows không đặt được ngày tạo; khi đó bản giữ là bản đường dẫn ngắn hơn (a.bin) -> vẫn đúng.
        assert_eq!(g.keep().path, old);
        assert_eq!(g.extras()[0].path, copy);
        assert_eq!(g.wasted_bytes(), 2048);
    }

    /// Tầng 2 (64 KB đầu + cuối): file to khác phần cuối bị loại mà không phải băm cả file;
    /// file chỉ khác ở GIỮA vẫn được băm đầy đủ nên không bị nhận nhầm là trùng.
    #[test]
    fn large_files_use_head_and_tail_filter_before_full_hash() {
        use std::sync::Mutex;
        let t = TestDir::new("dup-3tang");
        let size = 300 * 1024;
        let mut base = vec![5u8; size];
        let write = |rel: &str, data: &[u8]| std::fs::write(t.join(rel), data).unwrap();
        write("a.bin", &base);
        write("b.bin", &base);
        base[size - 1] = 6;
        write("khac-cuoi.bin", &base);
        base[size - 1] = 5;
        base[size / 2] = 9;
        write("khac-giua.bin", &base);

        let hashed = Mutex::new(Vec::new());
        let groups = scan_with(&t.path, &CancelToken::new(), &|p| {
            hashed
                .lock()
                .unwrap()
                .push(p.file_name().unwrap().to_string_lossy().into_owned());
            crate::sha256::hex_of_file(p)
        })
        .unwrap();

        assert_eq!(groups.len(), 1);
        let names: Vec<_> = groups[0]
            .files
            .iter()
            .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["a.bin", "b.bin"]);
        let mut hashed = hashed.into_inner().unwrap();
        hashed.sort();
        assert_eq!(
            hashed,
            ["a.bin", "b.bin", "khac-giua.bin"],
            "khac-cuoi.bin bị loại ở tầng 2"
        );
    }

    #[test]
    fn partial_hash_covers_small_medium_and_large_files() {
        let t = TestDir::new("dup-partial");
        for (name, n) in [("nho", 1000usize), ("vua", 100 * 1024), ("to", 200 * 1024)] {
            let p = t.join(name);
            std::fs::write(&p, vec![1u8; n]).unwrap();
            let h = partial_hash(&p, n as u64).unwrap();
            if n <= 2 * PARTIAL_BYTES as usize {
                assert_eq!(
                    h,
                    crate::sha256::hex_of_file(&p).unwrap(),
                    "{name}: cả file"
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn scan_keeps_oldest_even_if_path_is_longer() {
        let t = TestDir::new("dup-oldest");
        let old = file_created(&t, "thu-muc-dai/ban-goc.bin", 7, 2019);
        file_created(&t, "b.bin", 7, 2023);
        let groups = scan(&t.path, &CancelToken::new()).unwrap();
        assert_eq!(groups[0].keep().path, old);
    }

    #[cfg(windows)]
    #[test]
    fn scan_skips_hidden_files() {
        let t = TestDir::new("dup-hidden");
        t.file("a.bin", 2048, 7);
        let h = t.file("b.bin", 2048, 7);
        crate::cleanup::fs_util::test_support::set_hidden(&h);
        assert!(scan(&t.path, &CancelToken::new()).unwrap().is_empty());
    }

    #[test]
    fn scan_never_lists_program_files_as_duplicates() {
        let t = TestDir::new("dup-exe");
        t.file("a/app.exe", 2048, 7);
        t.file("b/app.exe", 2048, 7);
        t.file("a/lib.DLL", 2048, 8);
        t.file("b/lib.DLL", 2048, 8);
        t.file("a/chay.bat", 2048, 9);
        t.file("b/chay.bat", 2048, 9);
        assert!(scan(&t.path, &CancelToken::new()).unwrap().is_empty());
        // File thường cùng nội dung vẫn được tìm thấy.
        t.file("a/anh.jpg", 2048, 3);
        t.file("b/anh.jpg", 2048, 3);
        assert_eq!(scan(&t.path, &CancelToken::new()).unwrap().len(), 1);
    }

    #[test]
    fn scan_skips_unreadable_files() {
        let t = TestDir::new("dup-unread");
        t.file("a.bin", 2048, 5);
        t.file("b.bin", 2048, 5);
        let groups = scan_with(&t.path, &CancelToken::new(), &|_| {
            Err(std::io::Error::other("đang mở"))
        })
        .unwrap();
        assert!(groups.is_empty());
    }

    #[test]
    fn scan_cancelled_returns_cancelled() {
        let t = TestDir::new("dup-cancel");
        let c = CancelToken::new();
        c.cancel();
        assert_eq!(scan(&t.path, &c), Err(Error::Cancelled));
    }

    #[test]
    fn stamp_has_minutes() {
        assert_eq!(stamp_minutes(&time(2026, 11, 21, 10, 5)), "20261121-1005");
    }

    #[cfg(windows)]
    #[test]
    fn move_moves_extras_not_keeper_and_writes_csv() {
        let t = TestDir::new("dup-move");
        let a = file_created(&t, "a.bin", 7, 2020);
        let b = file_created(&t, "b.bin", 7, 2022);
        let c = file_created(&t, "c.bin", 7, 2023);
        let groups = scan(&t.path, &CancelToken::new()).unwrap();
        let fix = DuplicateMoveFix::new(&s(&t), groups, Some(time(2026, 11, 21, 10, 0))).unwrap();

        let r = exec(&fix, REAL);

        assert_eq!(r.outcome, FixOutcome::Succeeded, "{}", r.message);
        assert!(a.exists());
        assert!(!b.exists());
        assert!(!c.exists());
        assert!(
            fix.quarantine_folder()
                .to_string_lossy()
                .ends_with("_PCTool_Trung_20261121-1000")
        );
        let bins = std::fs::read_dir(fix.quarantine_folder())
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "bin"))
            .count();
        assert_eq!(bins, 2);
        let csv = std::fs::read_to_string(fix.quarantine_folder().join("vi-tri-cu.csv")).unwrap();
        assert!(csv.contains(&b.display().to_string()));
        assert!(csv.contains(&c.display().to_string()));
    }

    #[cfg(windows)]
    #[test]
    fn same_size_same_timestamp_but_changed_bytes_and_existing_folder() {
        let t = TestDir::new("dup-safe");
        file_created(&t, "a.bin", 7, 2020);
        let b = file_created(&t, "b.bin", 7, 2022);
        let groups = scan(&t.path, &CancelToken::new()).unwrap();
        let old = groups[0].extras()[0].modified;
        let first =
            DuplicateMoveFix::new(&s(&t), groups.clone(), Some(time(2026, 11, 21, 10, 0))).unwrap();
        std::fs::create_dir(first.quarantine_folder()).unwrap();
        let second =
            DuplicateMoveFix::new(&s(&t), groups, Some(time(2026, 11, 21, 10, 0))).unwrap();
        assert_ne!(first.quarantine_folder(), second.quarantine_folder());
        std::fs::write(&b, [8; 2048]).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&b)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert_eq!(exec(&second, REAL).outcome, FixOutcome::Failed);
        assert!(b.exists());
    }

    #[cfg(windows)]
    #[test]
    fn recovery_refuses_overwrite_and_can_retry() {
        let t = TestDir::new("dup-recover");
        file_created(&t, "a.bin", 7, 2020);
        let b = file_created(&t, "b.bin", 7, 2022);
        let c = CancelToken::new();
        let (total, n, _) = usage(&t.path, &c).unwrap();
        assert_eq!((total, n), (4096, 2));
        let groups = scan(&t.path, &c).unwrap();
        let history = Arc::new(Recovery::default());
        let fix = DuplicateMoveFix::new(&s(&t), groups, None)
            .unwrap()
            .with_recovery(history.clone());
        assert_eq!(exec(&fix, REAL).outcome, FixOutcome::Succeeded);
        let reopened = Arc::new(Recovery::default())
            .from_folder(fix.quarantine_folder().to_str().unwrap())
            .unwrap();
        assert_eq!(reopened.items.len(), 1);
        std::fs::write(&b, b"keep").unwrap();
        assert_eq!(
            exec(&history.preview().unwrap(), REAL).outcome,
            FixOutcome::Failed
        );
        assert_eq!(std::fs::read(&b).unwrap(), b"keep");
        std::fs::remove_file(&b).unwrap();
        assert_eq!(
            exec(&history.preview().unwrap(), REAL).outcome,
            FixOutcome::Succeeded
        );
        assert_eq!(std::fs::read(&b).unwrap(), vec![7; 2048]);
        assert!(history.preview().is_err());
    }

    #[cfg(windows)]
    #[test]
    fn move_skips_file_changed_after_scan() {
        let t = TestDir::new("dup-changed");
        file_created(&t, "a.bin", 7, 2020);
        let b = file_created(&t, "b.bin", 7, 2022);
        let groups = scan(&t.path, &CancelToken::new()).unwrap();
        let mut f = std::fs::OpenOptions::new().append(true).open(&b).unwrap();
        std::io::Write::write_all(&mut f, "sửa sau khi quét".as_bytes()).unwrap();
        drop(f);

        let r = exec(&DuplicateMoveFix::new(&s(&t), groups, None).unwrap(), REAL);

        assert_eq!(r.outcome, FixOutcome::Failed);
        assert!(b.exists());
    }

    #[cfg(windows)]
    #[test]
    fn move_does_nothing_when_keeper_is_gone() {
        let t = TestDir::new("dup-keeper");
        let a = file_created(&t, "a.bin", 7, 2020);
        let b = file_created(&t, "b.bin", 7, 2022);
        let groups = scan(&t.path, &CancelToken::new()).unwrap();
        std::fs::remove_file(&a).unwrap();

        let r = exec(&DuplicateMoveFix::new(&s(&t), groups, None).unwrap(), REAL);

        assert_eq!(r.outcome, FixOutcome::Failed);
        assert!(b.exists()); // không có bản giữ lại thì không đụng bản nào
    }

    #[test]
    fn arrange_puts_newest_first() {
        let e = |p: &str, m: u64| FileEntry {
            path: PathBuf::from(p),
            len: 2048,
            created: SystemTime::UNIX_EPOCH,
            modified: SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(m),
        };
        let g = DuplicateGroup {
            hash: "h".into(),
            len: 2048,
            files: vec![e("a", 10), e("b", 30), e("c", 20)],
        };
        assert_eq!(newest_index(&g), 1);
        let kept = |r| arrange(vec![g.clone()], r)[0].keep().path.clone();
        assert_eq!(kept(KeepRule::Oldest), PathBuf::from("a"));
        assert_eq!(kept(KeepRule::Newest), PathBuf::from("b"));
        let n = arrange(vec![g.clone()], KeepRule::Newest);
        assert_eq!(n[0].files.len(), 3, "không mất file nào");
        assert!(KeepRule::Newest.label().contains("mới nhất"));
    }

    /// Thùng rác giả: chuyển file sang thư mục khác.
    struct FakeTrash(PathBuf, Mutex<Vec<PathBuf>>);
    impl Trasher for FakeTrash {
        fn to_recycle_bin(&self, path: &Path) -> Result<(), String> {
            let dest = self.0.join(format!("{}", self.1.lock().unwrap().len()));
            std::fs::rename(path, dest).map_err(|e| e.to_string())?;
            self.1.lock().unwrap().push(path.to_path_buf());
            Ok(())
        }
    }

    #[cfg(windows)]
    #[test]
    fn trash_keeps_newest_and_recycles_others() {
        let t = TestDir::new("dup-trash");
        let bin = TestDir::new("dup-trash-bin");
        let a = file_created(&t, "a.bin", 7, 2020);
        let b = file_created(&t, "b.bin", 7, 2022);
        std::thread::sleep(std::time::Duration::from_millis(20));
        // c sửa sau cùng -> bản mới nhất.
        let c = file_created(&t, "c.bin", 7, 2021);
        let mut f = std::fs::OpenOptions::new().write(true).open(&c).unwrap();
        std::io::Write::write_all(&mut f, &[7u8; 2048]).unwrap();
        drop(f);
        let groups = scan(&t.path, &CancelToken::new()).unwrap();
        let trash = Arc::new(FakeTrash(bin.path.clone(), Mutex::new(Vec::new())));
        let fix = DuplicateTrashFix::new(&s(&t), groups.clone(), KeepRule::Newest, trash.clone())
            .unwrap();
        assert!(fix.actions()[0].contains("mới nhất"));

        let dry = FixExecutor::new(Arc::new(FakeRestorePoints::default())).run(
            &fix,
            FixOptions {
                dry_run: true,
                ..FixOptions::default()
            },
            &mut |_| {},
            &CancelToken::new(),
        );
        assert_eq!(dry.outcome, FixOutcome::Simulated);
        assert!(a.exists() && b.exists());

        let r = FixExecutor::new(Arc::new(FakeRestorePoints::default())).run(
            &fix,
            REAL,
            &mut |_| {},
            &CancelToken::new(),
        );
        assert_eq!(r.outcome, FixOutcome::Succeeded, "{}", r.message);
        assert!(c.exists(), "giữ bản mới nhất");
        assert!(!a.exists() && !b.exists());
        assert_eq!(trash.1.lock().unwrap().len(), 2);

        // Thùng rác báo lỗi: không mất file nào.
        struct Broken;
        impl Trasher for Broken {
            fn to_recycle_bin(&self, _: &Path) -> Result<(), String> {
                Err("ổ USB".into())
            }
        }
        let t2 = TestDir::new("dup-trash-err");
        let x = file_created(&t2, "x.bin", 7, 2020);
        let y = file_created(&t2, "y.bin", 7, 2022);
        let groups = scan(&t2.path, &CancelToken::new()).unwrap();
        let fix =
            DuplicateTrashFix::new(&s(&t2), groups, KeepRule::Oldest, Arc::new(Broken)).unwrap();
        let r = exec_any(&fix, REAL);
        assert_eq!(r.outcome, FixOutcome::Failed);
        assert!(r.message.contains("ổ USB"));
        assert!(x.exists() && y.exists());
    }

    fn exec_any(fix: &dyn Fix, o: FixOptions) -> FixResult {
        FixExecutor::new(Arc::new(FakeRestorePoints::default())).run(
            fix,
            o,
            &mut |_| {},
            &CancelToken::new(),
        )
    }

    #[cfg(windows)]
    #[test]
    fn dry_run_and_safe_mode_change_nothing() {
        let t = TestDir::new("dup-dry");
        t.file("a.bin", 2048, 7);
        let b = t.file("b.bin", 2048, 7);
        let groups = scan(&t.path, &CancelToken::new()).unwrap();
        let fix = DuplicateMoveFix::new(&s(&t), groups, None).unwrap();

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

        assert!(b.exists());
        assert!(!fix.quarantine_folder().exists());
    }

    #[cfg(windows)]
    #[test]
    fn ctor_rejects_bad_input() {
        let t = TestDir::new("dup-ctor");
        t.file("a.bin", 2048, 7);
        t.file("b.bin", 2048, 7);
        let groups = scan(&t.path, &CancelToken::new()).unwrap();
        assert!(DuplicateMoveFix::new(&s(&t), vec![], None).is_err());
        assert!(DuplicateMoveFix::new(r"C:\", groups.clone(), None).is_err());
        let other = TestDir::new("dup-ctor-other");
        // File nằm ngoài thư mục đã chọn.
        assert!(DuplicateMoveFix::new(&s(&other), groups.clone(), None).is_err());
        let one = vec![DuplicateGroup {
            hash: "h".into(),
            len: 1,
            files: vec![groups[0].files[0].clone()],
        }];
        assert!(DuplicateMoveFix::new(&s(&t), one, None).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn actions_say_nothing_is_deleted() {
        let t = TestDir::new("dup-actions");
        t.file("a.bin", 2048, 7);
        t.file("b.bin", 2048, 7);
        let fix = DuplicateMoveFix::new(&s(&t), scan(&t.path, &CancelToken::new()).unwrap(), None)
            .unwrap();
        assert!(fix.actions().iter().any(|a| a.contains("KHÔNG xóa")));
        assert!(!fix.requires_restore_point());
    }
}
