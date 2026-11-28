//! Tiện ích file dùng chung cho phần Dọn dẹp: thuộc tính Windows, duyệt thư mục an toàn, ghi CSV.

use std::fs::Metadata;
use std::path::Path;

use crate::framework::{CancelToken, Error};

pub const ATTR_READONLY: u32 = 0x1;
pub const ATTR_HIDDEN: u32 = 0x2;
pub const ATTR_SYSTEM: u32 = 0x4;
pub const ATTR_REPARSE_POINT: u32 = 0x400;

/// Thuộc tính file của Windows (ngoài Windows luôn là 0).
pub fn attributes(meta: &Metadata) -> u32 {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes()
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        0
    }
}

/// Liên kết (symlink/junction): không đi theo để khỏi đụng nhầm nơi khác.
pub fn is_link(meta: &Metadata) -> bool {
    meta.file_type().is_symlink() || attributes(meta) & ATTR_REPARSE_POINT != 0
}

pub fn is_hidden_or_system(meta: &Metadata) -> bool {
    attributes(meta) & (ATTR_HIDDEN | ATTR_SYSTEM) != 0
}

/// Đọc thuộc tính KHÔNG đi theo liên kết.
pub fn link_meta(path: &Path) -> std::io::Result<Metadata> {
    std::fs::symlink_metadata(path)
}

/// Duyệt file trong `root`. `enter_dir` quyết định có vào thư mục con không (liên kết luôn bị bỏ qua).
/// Thư mục/file không đọc được thì bỏ qua. `on_file` trả `false` để dừng sớm.
pub fn walk_files(
    root: &Path,
    recurse: bool,
    cancel: &CancelToken,
    enter_dir: &dyn Fn(&Path, &Metadata) -> bool,
    on_file: &mut dyn FnMut(&Path, &Metadata) -> bool,
) -> Result<(), Error> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        cancel.check()?;
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            cancel.check()?;
            // DirEntry::metadata không đi theo liên kết (cả Windows lẫn nơi khác).
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let path = entry.path();
            if is_link(&meta) {
                continue;
            }
            if meta.is_dir() {
                if recurse && enter_dir(&path, &meta) {
                    stack.push(path);
                }
            } else if meta.is_file() && !on_file(&path, &meta) {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Bỏ thuộc tính chỉ-đọc để xóa được (giống C# `File.SetAttributes(Normal)`).
pub fn clear_readonly(path: &Path) {
    if let Ok(meta) = link_meta(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
}

/// Ghi file CSV "vị trí cũ, vị trí mới" (UTF-8 có BOM để Excel đọc đúng dấu tiếng Việt).
pub fn write_moves_csv(path: &Path, rows: &[(String, String)]) -> std::io::Result<()> {
    let mut text = String::from("\u{FEFF}vi tri cu,vi tri moi\r\n");
    for (old, new) in rows {
        text.push_str(&format!("{},{}\r\n", csv_field(old), csv_field(new)));
    }
    std::fs::write(path, text)
}

fn csv_field(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// Ghi file văn bản UTF-8 có BOM.
pub fn write_text_bom(path: &Path, text: &str) -> std::io::Result<()> {
    std::fs::write(path, format!("\u{FEFF}{text}"))
}

#[cfg(test)]
pub mod test_support {
    // Nhiều test chỉ chạy trên Windows; ngoài Windows một số hàm phụ không dùng tới.
    #![cfg_attr(not(windows), allow(dead_code, unused_imports))]

    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, SystemTime};

    /// Thư mục thử nằm trong `target\test-tmp` của repo (KHÔNG nằm trong AppData, vì bộ chặn
    /// thư mục không cho dọn AppData). Tự xóa khi xong.
    pub struct TestDir {
        pub path: PathBuf,
    }

    impl TestDir {
        pub fn new(prefix: &str) -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .expect("thư mục repo")
                .join("target")
                .join("test-tmp");
            let path = root.join(format!(
                "{prefix}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        pub fn join(&self, rel: &str) -> PathBuf {
            let mut p = self.path.clone();
            for part in rel.split(['/', '\\']) {
                p.push(part);
            }
            p
        }

        pub fn dir(&self, rel: &str) -> PathBuf {
            let p = self.join(rel);
            std::fs::create_dir_all(&p).unwrap();
            p
        }

        /// Tạo file `size` byte toàn giá trị `fill`, sửa lần cuối 2 ngày trước (như bản C#).
        pub fn file(&self, rel: &str, size: usize, fill: u8) -> PathBuf {
            let p = self.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, vec![fill; size]).unwrap();
            set_modified(&p, SystemTime::now() - Duration::from_secs(2 * 86_400));
            p
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    pub fn set_modified(p: &Path, t: SystemTime) {
        let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
        f.set_times(std::fs::FileTimes::new().set_modified(t))
            .unwrap();
    }

    /// Đặt ngày tạo file (chỉ Windows có). Ngoài Windows không làm gì.
    pub fn set_created(p: &Path, t: SystemTime) {
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileTimesExt;
            let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
            f.set_times(std::fs::FileTimes::new().set_created(t))
                .unwrap();
        }
        #[cfg(not(windows))]
        let _ = (p, t);
    }

    /// Thời điểm UTC từ năm/tháng/ngày (đủ dùng cho test).
    pub fn utc(year: i32, month: u32, day: u32) -> SystemTime {
        // Số ngày từ 1970-01-01 (thuật toán "days from civil").
        let y = if month <= 2 { year - 1 } else { year } as i64;
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let m = month as i64;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day as i64 - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        SystemTime::UNIX_EPOCH + Duration::from_secs((days * 86_400) as u64)
    }

    /// Đặt thuộc tính Ẩn (chỉ Windows).
    #[cfg(windows)]
    pub fn set_hidden(p: &Path) {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetFileAttributesW(name: *const u16, attrs: u32) -> i32;
        }
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: chuỗi UTF-16 kết thúc bằng 0, sống đến hết lời gọi.
        let ok = unsafe { SetFileAttributesW(wide.as_ptr(), super::ATTR_HIDDEN) };
        assert!(ok != 0, "không đặt được thuộc tính Ẩn");
    }

    /// Tạo junction bằng `mklink /J` (test thôi; tham số riêng từng cái, không ghép chuỗi lệnh).
    #[cfg(windows)]
    pub fn make_junction(link: &Path, target: &Path) {
        let cmd = crate::system::process::windows_path(r"System32\cmd.exe");
        let st = std::process::Command::new(cmd)
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(st.status.success(), "mklink lỗi: {st:?}");
    }

    #[test]
    fn utc_matches_known_dates() {
        assert_eq!(utc(1970, 1, 1), SystemTime::UNIX_EPOCH);
        let secs = utc(2020, 1, 1)
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(secs, 1_577_836_800);
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::TestDir;
    use super::*;

    #[test]
    fn csv_has_bom_header_and_quoted_rows() {
        let t = TestDir::new("csv");
        let p = t.join("x.csv");
        write_moves_csv(&p, &[(r"D:\a b\c.txt".into(), r"D:\x\c.txt".into())]).unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.starts_with('\u{FEFF}'));
        assert!(s.contains("vi tri cu,vi tri moi\r\n"));
        assert!(s.contains("\"D:\\a b\\c.txt\",\"D:\\x\\c.txt\"\r\n"));
    }

    #[test]
    fn walk_skips_links_and_respects_enter_dir() {
        let t = TestDir::new("walk");
        t.file("a.txt", 1, 0);
        t.file("sub/b.txt", 1, 0);
        t.file("skip/c.txt", 1, 0);
        let mut seen = Vec::new();
        walk_files(
            &t.path,
            true,
            &CancelToken::new(),
            &|p, _| !p.ends_with("skip"),
            &mut |p, _| {
                seen.push(p.file_name().unwrap().to_string_lossy().into_owned());
                true
            },
        )
        .unwrap();
        seen.sort();
        assert_eq!(seen, ["a.txt", "b.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn walk_does_not_follow_symlinked_dir() {
        let t = TestDir::new("walk-link");
        let outside = TestDir::new("walk-outside");
        outside.file("secret.txt", 1, 0);
        std::os::unix::fs::symlink(&outside.path, t.join("link")).unwrap();
        let mut n = 0;
        walk_files(
            &t.path,
            true,
            &CancelToken::new(),
            &|_, _| true,
            &mut |_, _| {
                n += 1;
                true
            },
        )
        .unwrap();
        assert_eq!(n, 0);
    }

    #[cfg(windows)]
    #[test]
    fn walk_does_not_follow_junction() {
        let t = TestDir::new("walk-junction");
        let outside = TestDir::new("walk-outside");
        outside.file("secret.txt", 1, 0);
        super::test_support::make_junction(&t.join("link"), &outside.path);
        let mut n = 0;
        walk_files(
            &t.path,
            true,
            &CancelToken::new(),
            &|_, _| true,
            &mut |_, _| {
                n += 1;
                true
            },
        )
        .unwrap();
        assert_eq!(n, 0);
        assert!(outside.join("secret.txt").exists());
    }
}
