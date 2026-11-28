//! Kiểm tra thư mục người dùng chọn để dọn/sắp xếp.
//! Viết lại từ `FolderGuard` trong PCTool.Core/Folders/SmartFolder.cs.
//!
//! Phải là thư mục có thật kiểu `D:\Thư mục`, không phải gốc ổ, không thuộc Windows / Program Files /
//! ProgramData, không phải cả thư mục người dùng, không nằm trong AppData, không phải đường dẫn mạng,
//! không phải liên kết (junction/symlink). Khác bản C#: từ chối luôn đoạn `.` / `..` thay vì tự rút gọn.

use std::path::Path;

use super::fs_util;

/// Kiểm tra với danh sách thư mục hệ thống thật của máy.
/// `Ok` trả đường dẫn đã chuẩn hóa (dấu `\`, không có `\` ở cuối).
pub fn check(path: &str) -> Result<String, String> {
    let profile = std::env::var("USERPROFILE").ok();
    check_with(path, &system_roots(), profile.as_deref())
}

/// Như [`check`] nhưng tự chọn danh sách thư mục bị chặn (dùng cho test).
pub fn check_with(path: &str, blocked: &[String], profile: Option<&str>) -> Result<String, String> {
    let full = normalize(path)?;

    if full.len() <= 2 {
        return Err("Không dọn cả ổ đĩa. Hãy chọn một thư mục cụ thể, ví dụ Downloads.".into());
    }
    if full.split('\\').any(|s| s.eq_ignore_ascii_case("AppData")) {
        return Err("Không dọn trong AppData (dữ liệu của chương trình).".into());
    }
    for b in blocked {
        let b = b.trim().trim_end_matches(['\\', '/']);
        if b.is_empty() {
            continue;
        }
        let b = b.replace('/', "\\");
        if full.eq_ignore_ascii_case(&b) || is_inside(&b, &full) {
            return Err("Không dọn trong thư mục hệ thống của Windows/chương trình.".into());
        }
    }
    if let Some(p) = profile {
        let p = p.trim_end_matches('\\');
        if !p.is_empty() && full.to_lowercase() == p.to_lowercase() {
            return Err(
                "Đừng chọn cả thư mục người dùng. Hãy chọn Downloads, Desktop hoặc một thư mục con."
                    .into(),
            );
        }
    }

    match fs_util::link_meta(Path::new(&full)) {
        Ok(meta) if fs_util::is_link(&meta) => Err(
            "Thư mục này là liên kết (junction/symlink), không dọn để tránh đụng nhầm nơi khác."
                .into(),
        ),
        Ok(meta) if meta.is_dir() => Ok(full),
        _ => Err("Thư mục không tồn tại.".into()),
    }
}

/// Chuẩn hóa và kiểm tra hình thức: phải là `X:\...` trên máy này.
fn normalize(path: &str) -> Result<String, String> {
    let p = path.trim();
    if p.is_empty() {
        return Err("Chưa chọn thư mục.".into());
    }
    let b = p.as_bytes();
    let local = b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b[2] == b'\\' || b[2] == b'/');
    if p.starts_with(r"\\") || p.starts_with("//") || !local {
        return Err(
            "Chỉ nhận đường dẫn kiểu D:\\Thư mục trên máy này (không nhận đường dẫn mạng).".into(),
        );
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split(['\\', '/']) {
        match seg {
            "" => {}
            "." | ".." => return Err("Đường dẫn không hợp lệ.".into()),
            s => parts.push(s),
        }
    }
    Ok(parts.join("\\"))
}

/// Thư mục hệ thống bị chặn: Windows, Program Files (cả x86), ProgramData.
pub fn system_roots() -> Vec<String> {
    let mut v: Vec<String> = ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(|n| std::env::var(n).ok())
        .collect();
    v.push(
        crate::framework::paths::program_data()
            .to_string_lossy()
            .into_owned(),
    );
    v
}

/// `true` nếu `file` nằm BÊN TRONG `root` (so theo ranh giới thư mục, không phân biệt hoa thường).
pub fn is_inside(root: &str, file: &str) -> bool {
    let prefix = format!("{}\\", root.trim_end_matches('\\')).to_lowercase();
    file.to_lowercase().starts_with(&prefix)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn rejects_bad_paths() {
        let b = blocked(&[r"C:\Windows"]);
        for p in [
            "",
            "   ",
            r"C:\",
            "D:",
            r"\\server\share\x",
            "Downloads",
            r"C:\Users\An\AppData\Local\Temp",
            r"C:\Users\An\appdata",
            r"D:\x\..\y",
            r"D:\x\.\y",
            "C:x",
        ] {
            assert!(check_with(p, &b, None).is_err(), "{p}");
        }
    }

    #[test]
    fn rejects_system_roots() {
        let b = blocked(&[r"C:\Windows", r"C:\Program Files", r"C:\ProgramData"]);
        for p in [
            r"C:\Windows",
            r"C:\windows\system32",
            r"C:\Program Files\App",
            r"C:\ProgramData\x",
        ] {
            let e = check_with(p, &b, None).unwrap_err();
            assert!(e.contains("hệ thống"), "{p}: {e}");
        }
    }

    #[test]
    fn rejects_whole_profile() {
        let e = check_with(r"C:\Users\An", &[], Some(r"C:\Users\An")).unwrap_err();
        assert!(e.contains("thư mục người dùng"));
    }

    #[test]
    fn is_inside_uses_folder_boundary() {
        assert!(is_inside(r"D:\A", r"D:\A\b.txt"));
        assert!(is_inside(r"D:\A\", r"d:\a\b.txt"));
        assert!(!is_inside(r"D:\A", r"D:\A2\b.txt"));
        assert!(!is_inside(r"D:\A", r"D:\A"));
    }

    #[cfg(windows)]
    #[test]
    fn does_not_confuse_similar_names() {
        let t = crate::cleanup::fs_util::test_support::TestDir::new("guard-similar");
        let p = t.path.to_string_lossy().into_owned();
        let b = vec![format!("{p}2")];
        assert!(check_with(&p, &b, None).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn rejects_missing_accepts_existing_and_rejects_junction() {
        use crate::cleanup::fs_util::test_support::{TestDir, make_junction};
        let t = TestDir::new("guard-exists");
        let p = t.path.to_string_lossy().into_owned();
        assert_eq!(check(&p), Ok(p.clone()));
        assert_eq!(check(&format!("{p}\\")), Ok(p.clone()));
        assert!(check(&format!("{p}\\khong-co")).is_err());
        let other = TestDir::new("guard-target");
        make_junction(&t.join("lien-ket"), &other.path);
        let e = check(&format!("{p}\\lien-ket")).unwrap_err();
        assert!(e.contains("liên kết"));
    }
}
