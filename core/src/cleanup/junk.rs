//! Dọn rác: file tạm, cache, crash dump, ảnh thu nhỏ, thùng rác.
//! Viết lại từ PCTool.Core/Optimize/CleanupScanner.cs.
//!
//! Hàm xóa ([`clean`]) chỉ dùng trong crate: bên ngoài phải đi qua `CleanupFix` + FixExecutor.

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::fs_util::{self, ATTR_READONLY};
use crate::framework::{CancelToken, Error, logger};

/// Kiểu một loại rác.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JunkKind {
    /// Mọi file trong thư mục (cả thư mục con).
    Files,
    /// Chỉ các file `*cache_*.db` nằm trực tiếp trong thư mục (thumbcache/iconcache của Explorer).
    ThumbnailCache,
    /// Thùng rác trên mọi ổ (dùng API của Windows, không có đường dẫn).
    RecycleBin,
}

/// Một loại rác có thể dọn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupItem {
    /// Mã ổn định cho nhật ký/báo cáo.
    pub id: String,
    pub name: String,
    pub description: String,
    pub paths: Vec<PathBuf>,
    pub kind: JunkKind,
    /// Có chọn sẵn để dọn không.
    pub selected: bool,
    /// Chỉ dọn file sửa lần cuối cách đây ít nhất bấy lâu (0 = mọi file).
    pub min_age: Duration,
}

/// Thư mục Temp: chỉ xóa file cũ hơn 1 ngày (file mới có thể là app đang chạy / đang giải nén).
pub const TEMP_MIN_AGE: Duration = Duration::from_secs(24 * 60 * 60);

impl CleanupItem {
    pub fn files(
        id: &str,
        name: &str,
        description: &str,
        paths: impl IntoIterator<Item = PathBuf>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            paths: paths.into_iter().collect(),
            kind: JunkKind::Files,
            selected: true,
            min_age: Duration::ZERO,
        }
    }

    /// Như [`CleanupItem::files`] nhưng chỉ dọn file cũ hơn `age`.
    pub fn older_than(mut self, age: Duration) -> Self {
        self.min_age = age;
        self
    }
}

/// Dung lượng đếm được khi quét.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanSize {
    pub bytes: u64,
    pub files: u64,
}

/// Kết quả dọn một loại rác.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CleanupResult {
    pub freed_bytes: u64,
    pub deleted_files: u64,
    /// File đang được dùng hoặc không đủ quyền: bỏ qua.
    pub skipped_files: u64,
}

/// Dạng dễ đọc: 0 B, 512 B, 1.5 KB, 1 MB (giống C# `FormatSize`, một số lẻ).
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    let mut text = format!("{v:.1}");
    if text.ends_with(".0") {
        text.truncate(text.len() - 2);
    }
    format!("{text} {}", UNITS[i])
}

/// Thùng rác của Windows. Bản thật gọi shell32; kiểm thử dùng bản giả.
pub trait RecycleBin: Send + Sync {
    /// Dung lượng và số mục trong thùng rác mọi ổ.
    fn query(&self) -> Result<ScanSize, Error>;
    /// Dọn sạch thùng rác mọi ổ. KHÔNG khôi phục được.
    fn empty(&self) -> Result<(), Error>;
}

/// Thùng rác thật (SHQueryRecycleBinW / SHEmptyRecycleBinW).
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsRecycleBin;

#[cfg(windows)]
mod win {
    /// Trên Windows 64-bit cấu trúc này căn lề 8 byte (24 byte). Bản C# khai báo Pack = 4 (20 byte),
    /// có thể làm Windows từ chối và luôn báo thùng rác trống.
    #[repr(C)]
    pub struct ShQueryRbInfo {
        pub cb_size: u32,
        pub size: i64,
        pub num_items: i64,
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        pub fn SHQueryRecycleBinW(root: *const u16, info: *mut ShQueryRbInfo) -> i32;
        pub fn SHEmptyRecycleBinW(hwnd: isize, root: *const u16, flags: u32) -> i32;
    }

    pub const SHERB_NOCONFIRMATION: u32 = 0x1;
    pub const SHERB_NOPROGRESSUI: u32 = 0x2;
    pub const SHERB_NOSOUND: u32 = 0x4;
}

impl RecycleBin for WindowsRecycleBin {
    #[cfg(windows)]
    fn query(&self) -> Result<ScanSize, Error> {
        let mut info = win::ShQueryRbInfo {
            cb_size: std::mem::size_of::<win::ShQueryRbInfo>() as u32,
            size: 0,
            num_items: 0,
        };
        // SAFETY: root NULL = mọi ổ; info đúng bố cục SHQUERYRBINFO và cb_size đã điền.
        let hr = unsafe { win::SHQueryRecycleBinW(std::ptr::null(), &mut info) };
        if hr != 0 {
            return Err(Error::other(format!(
                "Không đọc được thùng rác (mã {:X}).",
                hr as u32
            )));
        }
        Ok(ScanSize {
            bytes: info.size.max(0) as u64,
            files: info.num_items.max(0) as u64,
        })
    }

    #[cfg(windows)]
    fn empty(&self) -> Result<(), Error> {
        let flags = win::SHERB_NOCONFIRMATION | win::SHERB_NOPROGRESSUI | win::SHERB_NOSOUND;
        // SAFETY: hwnd 0, root NULL = mọi ổ.
        let hr = unsafe { win::SHEmptyRecycleBinW(0, std::ptr::null(), flags) };
        // Thùng rác đã trống thì Windows trả lỗi "không có gì" (0x8000FFFF) trên một số máy: coi là xong.
        if hr == 0 || hr as u32 == 0x8000_FFFF {
            Ok(())
        } else {
            Err(Error::other(format!(
                "Không dọn được thùng rác (mã {:X}).",
                hr as u32
            )))
        }
    }

    #[cfg(not(windows))]
    fn query(&self) -> Result<ScanSize, Error> {
        Ok(ScanSize::default())
    }

    #[cfg(not(windows))]
    fn empty(&self) -> Result<(), Error> {
        Err(Error::other("Chỉ dọn được thùng rác trên Windows."))
    }
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn windows_dir() -> PathBuf {
    env_dir("SystemRoot").unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

/// Danh sách loại rác an toàn. Chỉ gồm thư mục tạm/cache, không đụng dữ liệu người dùng.
pub fn build_items() -> Vec<CleanupItem> {
    let win = windows_dir();
    let local = env_dir("LOCALAPPDATA");
    let under_local = |parts: &[&str]| -> Vec<PathBuf> {
        local
            .iter()
            .map(|l| parts.iter().fold(l.clone(), |p, s| p.join(s)))
            .collect()
    };
    let browser = |vendor: &[&str]| -> Vec<PathBuf> {
        ["Cache", "Code Cache", "GPUCache"]
            .iter()
            .flat_map(|leaf| {
                let mut parts = vendor.to_vec();
                parts.extend(["User Data", "Default", leaf]);
                under_local(&parts)
            })
            .collect()
    };

    let mut crash = under_local(&["CrashDumps"]);
    crash.push(
        crate::framework::paths::program_data()
            .join("Microsoft")
            .join("Windows")
            .join("WER")
            .join("ReportQueue"),
    );
    crash.push(win.join("Minidump"));

    vec![
        CleanupItem::files(
            "temp-user",
            "File tạm của người dùng",
            "%TEMP% của tài khoản hiện tại (chỉ file cũ hơn 1 ngày, không đụng file .exe)",
            [std::env::temp_dir()],
        )
        .older_than(TEMP_MIN_AGE),
        CleanupItem::files(
            "temp-windows",
            "File tạm của Windows",
            r"C:\Windows\Temp (chỉ file cũ hơn 1 ngày, không đụng file .exe)",
            [win.join("Temp")],
        )
        .older_than(TEMP_MIN_AGE),
        CleanupItem::files(
            "windows-update-cache",
            "Cache Windows Update đã tải",
            r"SoftwareDistribution\Download (Windows tự tải lại khi cần)",
            [win.join("SoftwareDistribution").join("Download")],
        ),
        CleanupItem::files(
            "crash-dumps",
            "Báo cáo lỗi / crash dump",
            "WER, Minidump, CrashDumps",
            crash,
        ),
        CleanupItem {
            kind: JunkKind::ThumbnailCache,
            ..CleanupItem::files(
                "thumbnails",
                "Ảnh thu nhỏ (thumbnail cache)",
                "Explorer tự tạo lại",
                under_local(&["Microsoft", "Windows", "Explorer"]),
            )
        },
        CleanupItem::files(
            "chrome-cache",
            "Cache Google Chrome",
            "Không xóa mật khẩu, lịch sử hay cookie",
            browser(&["Google", "Chrome"]),
        ),
        CleanupItem::files(
            "edge-cache",
            "Cache Microsoft Edge",
            "Không xóa mật khẩu, lịch sử hay cookie",
            browser(&["Microsoft", "Edge"]),
        ),
        CleanupItem {
            id: "recycle-bin".into(),
            name: "Thùng rác".into(),
            description: "Toàn bộ thùng rác trên mọi ổ (không thể khôi phục sau khi dọn)".into(),
            paths: Vec::new(),
            kind: JunkKind::RecycleBin,
            // Mất vĩnh viễn nên KHÔNG chọn sẵn.
            selected: false,
            min_age: Duration::ZERO,
        },
    ]
}

/// Bộ chặn thêm (bản C# không có): thư mục rác phải là đường dẫn đầy đủ, sâu ít nhất 2 cấp
/// (không phải gốc ổ hay `C:\Users`), không phải liên kết, và không phải chính thư mục
/// Windows / hồ sơ người dùng / ProgramData / Program Files.
pub fn junk_root_ok(root: &Path) -> bool {
    if !root.is_absolute() {
        return false;
    }
    if root
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return false;
    }
    let depth = root
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .count();
    if depth < 2 {
        return false;
    }
    let norm = |p: &Path| {
        p.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    };
    let me = norm(root);
    let blocked = [
        env_dir("SystemRoot"),
        env_dir("USERPROFILE"),
        env_dir("ProgramFiles"),
        env_dir("ProgramFiles(x86)"),
        Some(crate::framework::paths::program_data()),
        env_dir("HOME"),
    ];
    if blocked.iter().flatten().any(|b| norm(b) == me) {
        return false;
    }
    match fs_util::link_meta(root) {
        Ok(meta) => meta.is_dir() && !fs_util::is_link(&meta),
        Err(_) => false,
    }
}

fn is_thumb_cache(name: &str) -> bool {
    let n = name.to_lowercase();
    n.ends_with(".db") && n.contains("cache_")
}

/// Liệt kê file rác của một loại (không đi theo liên kết, bỏ qua chỗ không đọc được).
fn for_each_file(
    item: &CleanupItem,
    cancel: &CancelToken,
    on_file: &mut dyn FnMut(&Path, u64),
) -> Result<(), Error> {
    let thumb_only = item.kind == JunkKind::ThumbnailCache;
    let now = SystemTime::now();
    // File chạy được (.exe, .dll, .bat...) KHÔNG BAO GIỜ bị dọn; file mới hơn `min_age` cũng bỏ qua.
    let old_enough = |meta: &std::fs::Metadata| {
        item.min_age.is_zero()
            || meta
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .is_some_and(|age| age >= item.min_age)
    };
    for root in &item.paths {
        cancel.check()?;
        if !junk_root_ok(root) {
            continue;
        }
        fs_util::walk_files(
            root,
            !thumb_only,
            cancel,
            &|_, _| true,
            &mut |path, meta| {
                let wanted = (!thumb_only
                    || path
                        .file_name()
                        .is_some_and(|n| is_thumb_cache(&n.to_string_lossy())))
                    && !super::is_program_file(path)
                    && old_enough(meta);
                if wanted {
                    on_file(path, meta.len());
                }
                true
            },
        )?;
    }
    Ok(())
}

/// Quét (chỉ đọc) dung lượng một loại rác.
pub fn scan(
    item: &CleanupItem,
    bin: &dyn RecycleBin,
    cancel: &CancelToken,
) -> Result<ScanSize, Error> {
    cancel.check()?;
    if item.kind == JunkKind::RecycleBin {
        // Không đọc được thùng rác thì coi như trống (giống bản C#), nhưng ghi nhật ký.
        return Ok(bin.query().unwrap_or_else(|e| {
            logger::warn(&e.to_string());
            ScanSize::default()
        }));
    }
    // Máy yếu: đọc đĩa ở chế độ nền của Windows để máy không đơ khi quét.
    let _io = crate::perf::BackgroundIoScope::when_low_end();
    let mut size = ScanSize::default();
    for_each_file(item, cancel, &mut |_, len| {
        size.bytes += len;
        size.files += 1;
    })?;
    Ok(size)
}

/// Dọn một loại rác. `dry_run = true` chỉ ghi nhật ký, không xóa gì.
/// `known` là dung lượng lúc quét (dùng cho thùng rác).
pub(crate) fn clean(
    item: &CleanupItem,
    known: ScanSize,
    bin: &dyn RecycleBin,
    dry_run: bool,
    cancel: &CancelToken,
) -> Result<CleanupResult, Error> {
    cancel.check()?;
    let tag = if dry_run { "[CHẠY THỬ] " } else { "" };
    let mut result = CleanupResult::default();

    if item.kind == JunkKind::RecycleBin {
        logger::info(&format!(
            "{tag}Dọn thùng rác ({})",
            format_size(known.bytes)
        ));
        if !dry_run {
            bin.empty()?;
        }
        result.freed_bytes = known.bytes;
        result.deleted_files = known.files;
        return Ok(result);
    }

    let mut files = Vec::new();
    for_each_file(item, cancel, &mut |p, len| {
        files.push((p.to_path_buf(), len))
    })?;

    for (file, len) in files {
        cancel.check()?;
        if dry_run {
            logger::info(&format!("[CHẠY THỬ] Sẽ xóa: {}", file.display()));
            result.freed_bytes += len;
            result.deleted_files += 1;
            continue;
        }
        if let Ok(meta) = fs_util::link_meta(&file)
            && fs_util::attributes(&meta) & ATTR_READONLY != 0
        {
            fs_util::clear_readonly(&file);
        }
        match std::fs::remove_file(&file) {
            Ok(()) => {
                result.freed_bytes += len;
                result.deleted_files += 1;
            }
            // File đang được dùng hoặc không đủ quyền: bỏ qua, không làm gián đoạn.
            Err(_) => result.skipped_files += 1,
        }
    }

    if !dry_run {
        for root in &item.paths {
            if junk_root_ok(root) {
                remove_empty_dirs(root, true);
            }
        }
    }

    logger::info(&format!(
        "{tag}{}: {} file, {}, bỏ qua {}",
        item.name,
        result.deleted_files,
        format_size(result.freed_bytes),
        result.skipped_files
    ));
    Ok(result)
}

/// Xóa thư mục con rỗng (không đụng thư mục gốc đã khai báo, không đi theo liên kết).
fn remove_empty_dirs(dir: &Path, is_root: bool) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if let Ok(meta) = entry.metadata()
            && meta.is_dir()
            && !fs_util::is_link(&meta)
        {
            remove_empty_dirs(&entry.path(), false);
        }
    }
    if !is_root {
        // remove_dir chỉ xóa được thư mục RỖNG nên không thể mất file.
        let _ = std::fs::remove_dir(dir);
    }
}

#[cfg(test)]
pub(crate) mod test_bins {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// Thùng rác giả: trả dung lượng định sẵn, đếm số lần dọn.
    #[derive(Default)]
    pub struct FakeBin {
        pub size: ScanSize,
        pub empties: AtomicUsize,
    }

    impl RecycleBin for FakeBin {
        fn query(&self) -> Result<ScanSize, Error> {
            Ok(self.size)
        }
        fn empty(&self) -> Result<(), Error> {
            self.empties.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::test_bins::FakeBin;
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;

    fn item(t: &TestDir) -> CleanupItem {
        CleanupItem::files("test", "Test", "Thư mục thử", [t.path.clone()])
    }

    #[test]
    fn format_size_returns_readable_text() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(1_048_576), "1 MB");
    }

    #[test]
    fn scan_counts_files_and_size_including_subfolders() {
        let t = TestDir::new("junk-scan");
        t.file("a.tmp", 100, 0);
        t.file("sub/b.tmp", 50, 0);
        let s = scan(&item(&t), &FakeBin::default(), &CancelToken::new()).unwrap();
        assert_eq!(
            s,
            ScanSize {
                bytes: 150,
                files: 2
            }
        );
    }

    #[test]
    fn scan_missing_folder_returns_zero_without_error() {
        let t = TestDir::new("junk-missing");
        let it = CleanupItem::files("none", "Không có", "d", [t.join("khong-co")]);
        let s = scan(&it, &FakeBin::default(), &CancelToken::new()).unwrap();
        assert_eq!(s, ScanSize::default());
    }

    #[test]
    fn clean_dry_run_reports_but_deletes_nothing() {
        let t = TestDir::new("junk-dry");
        let a = t.file("a.tmp", 100, 0);
        let b = t.file("sub/b.tmp", 50, 0);
        let r = clean(
            &item(&t),
            ScanSize::default(),
            &FakeBin::default(),
            true,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(r.deleted_files, 2);
        assert_eq!(r.freed_bytes, 150);
        assert!(a.exists() && b.exists());
    }

    #[test]
    fn clean_real_run_deletes_files_and_empty_subfolders_but_keeps_root() {
        let t = TestDir::new("junk-real");
        let a = t.file("a.tmp", 100, 0);
        t.file("sub/b.tmp", 50, 0);
        let r = clean(
            &item(&t),
            ScanSize::default(),
            &FakeBin::default(),
            false,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(r.deleted_files, 2);
        assert_eq!(r.skipped_files, 0);
        assert!(!a.exists());
        assert!(!t.join("sub").exists());
        assert!(t.path.exists());
    }

    #[test]
    fn clean_deletes_read_only_file() {
        let t = TestDir::new("junk-ro");
        let a = t.file("ro.tmp", 10, 0);
        let mut perms = std::fs::metadata(&a).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&a, perms).unwrap();
        let r = clean(
            &item(&t),
            ScanSize::default(),
            &FakeBin::default(),
            false,
            &CancelToken::new(),
        )
        .unwrap();
        // Trên Linux xóa file chỉ-đọc vẫn được; trên Windows nhờ bỏ thuộc tính trước.
        assert_eq!(r.deleted_files, 1);
        assert!(!a.exists());
    }

    #[cfg(windows)]
    #[test]
    fn clean_skips_locked_file_and_still_deletes_the_rest() {
        use std::io::Write;
        use std::os::windows::fs::OpenOptionsExt;
        let t = TestDir::new("junk-locked");
        let a = t.file("a.tmp", 10, 0);
        let locked_path = t.join("locked.tmp");
        let mut locked = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .share_mode(0) // FileShare.None
            .open(&locked_path)
            .unwrap();
        locked.write_all(&[0u8; 20]).unwrap();
        locked.flush().unwrap();

        let r = clean(
            &item(&t),
            ScanSize::default(),
            &FakeBin::default(),
            false,
            &CancelToken::new(),
        )
        .unwrap();

        // File bị khóa vẫn liệt kê được, nhưng xóa thì lỗi nên bị bỏ qua.
        assert_eq!(r.deleted_files, 1);
        assert_eq!(r.skipped_files, 1);
        assert!(!a.exists());
        assert!(locked_path.exists());
        drop(locked);
    }

    #[test]
    fn clean_when_cancelled_returns_cancelled() {
        let t = TestDir::new("junk-cancel");
        t.file("a.tmp", 10, 0);
        let c = CancelToken::new();
        c.cancel();
        let r = clean(
            &item(&t),
            ScanSize::default(),
            &FakeBin::default(),
            true,
            &c,
        );
        assert_eq!(r, Err(Error::Cancelled));
    }

    #[test]
    fn build_items_defaults_are_safe() {
        let items = build_items();
        assert!(!items.is_empty());
        // Thùng rác (mất vĩnh viễn) không được chọn sẵn.
        for i in items.iter().filter(|i| i.kind == JunkKind::RecycleBin) {
            assert!(!i.selected);
        }
        // Không mục nào trỏ vào thư mục người dùng như Documents/Desktop/Downloads/Pictures.
        for p in items.iter().flat_map(|i| &i.paths) {
            let s = p.to_string_lossy().to_lowercase();
            for f in ["documents", "desktop", "downloads", "pictures"] {
                assert!(
                    !s.contains(&format!("{}{f}", std::path::MAIN_SEPARATOR)),
                    "{s}"
                );
            }
        }
    }

    #[test]
    fn clean_never_deletes_program_files() {
        let t = TestDir::new("junk-exe");
        let keep = [
            t.file("app.exe", 100, 0),
            t.file("sub/Tool.EXE", 100, 0),
            t.file("sub/setup.msi", 100, 0),
            t.file("lib.dll", 100, 0),
            t.file("chay.bat", 100, 0),
        ];
        let gone = t.file("sub/rac.tmp", 50, 0);
        let s = scan(&item(&t), &FakeBin::default(), &CancelToken::new()).unwrap();
        assert_eq!(
            s,
            ScanSize {
                bytes: 50,
                files: 1
            }
        );
        let r = clean(
            &item(&t),
            ScanSize::default(),
            &FakeBin::default(),
            false,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(r.deleted_files, 1);
        assert!(!gone.exists());
        for k in &keep {
            assert!(k.exists(), "{}", k.display());
        }
    }

    #[test]
    fn clean_with_min_age_keeps_new_files() {
        use crate::cleanup::fs_util::test_support::set_modified;
        let t = TestDir::new("junk-age");
        let old = t.file("cu.tmp", 10, 0); // 2 ngày trước
        let fresh = t.file("moi.tmp", 10, 0);
        set_modified(&fresh, SystemTime::now() - Duration::from_secs(3600));
        let future = t.file("tuong-lai.tmp", 10, 0);
        set_modified(&future, SystemTime::now() + Duration::from_secs(86_400));
        let it = item(&t).older_than(TEMP_MIN_AGE);
        let r = clean(
            &it,
            ScanSize::default(),
            &FakeBin::default(),
            false,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(r.deleted_files, 1);
        assert!(!old.exists());
        assert!(fresh.exists() && future.exists());
    }

    #[test]
    fn temp_items_only_clean_files_older_than_one_day() {
        let items = build_items();
        for id in ["temp-user", "temp-windows"] {
            let i = items.iter().find(|i| i.id == id).unwrap();
            assert_eq!(i.min_age, TEMP_MIN_AGE, "{id}");
        }
    }

    #[test]
    fn build_items_have_unique_non_empty_ids() {
        let ids: Vec<String> = build_items().into_iter().map(|i| i.id).collect();
        assert!(ids.iter().all(|i| !i.is_empty()));
        let mut u = ids.clone();
        u.sort();
        u.dedup();
        assert_eq!(u.len(), ids.len());
    }

    #[test]
    fn thumbnail_kind_only_takes_cache_db_at_top_level() {
        let t = TestDir::new("junk-thumb");
        t.file("thumbcache_256.db", 10, 0);
        t.file("iconcache_32.DB", 10, 0);
        t.file("other.db", 10, 0);
        t.file("sub/thumbcache_1.db", 10, 0);
        let it = CleanupItem {
            kind: JunkKind::ThumbnailCache,
            ..item(&t)
        };
        let s = scan(&it, &FakeBin::default(), &CancelToken::new()).unwrap();
        assert_eq!(s.files, 2);
    }

    #[test]
    fn recycle_bin_dry_run_does_not_empty_real_run_does() {
        let bin = FakeBin {
            size: ScanSize { bytes: 9, files: 3 },
            ..FakeBin::default()
        };
        let it = build_items()
            .into_iter()
            .find(|i| i.kind == JunkKind::RecycleBin)
            .unwrap();
        let known = scan(&it, &bin, &CancelToken::new()).unwrap();
        assert_eq!(known.files, 3);
        clean(&it, known, &bin, true, &CancelToken::new()).unwrap();
        assert_eq!(bin.empties.load(Ordering::SeqCst), 0);
        let r = clean(&it, known, &bin, false, &CancelToken::new()).unwrap();
        assert_eq!(bin.empties.load(Ordering::SeqCst), 1);
        assert_eq!(r.freed_bytes, 9);
    }

    #[test]
    fn junk_root_guard_rejects_dangerous_roots() {
        let t = TestDir::new("junk-guard");
        assert!(junk_root_ok(&t.path));
        assert!(!junk_root_ok(Path::new("relative/dir")));
        assert!(!junk_root_ok(&t.join("khong-co")));
        #[cfg(windows)]
        {
            assert!(!junk_root_ok(Path::new(r"C:\")));
            assert!(!junk_root_ok(Path::new(r"C:\Users")));
            assert!(!junk_root_ok(&windows_dir()));
            assert!(!junk_root_ok(&crate::framework::paths::program_data()));
            if let Some(profile) = env_dir("USERPROFILE") {
                assert!(!junk_root_ok(&profile));
            }
        }
        #[cfg(not(windows))]
        assert!(!junk_root_ok(Path::new("/tmp")));
    }

    #[cfg(windows)]
    #[test]
    fn clean_never_goes_through_junction_and_never_cleans_a_junction_root() {
        let t = TestDir::new("junk-junction");
        let outside = TestDir::new("junk-outside");
        let keep = outside.file("keep.txt", 10, 0);
        crate::cleanup::fs_util::test_support::make_junction(&t.join("link"), &outside.path);
        clean(
            &item(&t),
            ScanSize::default(),
            &FakeBin::default(),
            false,
            &CancelToken::new(),
        )
        .unwrap();
        let as_root = CleanupItem::files("j", "j", "j", [t.join("link")]);
        clean(
            &as_root,
            ScanSize::default(),
            &FakeBin::default(),
            false,
            &CancelToken::new(),
        )
        .unwrap();
        assert!(keep.exists());
    }

    /// Gọi thật API thùng rác của Windows (chỉ đọc): kiểm bố cục cấu trúc 64-bit là đúng.
    #[cfg(windows)]
    #[test]
    fn real_recycle_bin_query_succeeds() {
        assert_eq!(std::mem::size_of::<win::ShQueryRbInfo>(), 24);
        WindowsRecycleBin
            .query()
            .expect("SHQueryRecycleBinW phải chạy được");
    }
}
