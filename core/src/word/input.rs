//! Kiểm tra file đưa vào, thư mục lưu, tên file mới và thời gian chờ.
//! Viết lại từ `PdfOps.CheckInput / CheckOutputDir / UniquePath` (C#).

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::ocr::input::check_input_with;
use crate::video::info::{full_path, unique_path};

/// Chiều chuyển.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    WordToPdf,
    PdfToWord,
    PdfLayout,
    PdfMath,
}

impl Direction {
    /// Đuôi file nhận vào (giống C#).
    pub fn input_extensions(self) -> &'static [&'static str] {
        match self {
            Direction::WordToPdf => &[".doc", ".docx"],
            Direction::PdfToWord | Direction::PdfLayout | Direction::PdfMath => &[".pdf"],
        }
    }

    /// Đuôi file kết quả.
    pub fn output_extension(self) -> &'static str {
        match self {
            Direction::WordToPdf => ".pdf",
            Direction::PdfToWord | Direction::PdfLayout | Direction::PdfMath => ".docx",
        }
    }

    /// Mã định dạng của Word khi lưu: 17 = PDF, 16 = DOCX (giống C#).
    pub fn word_format(self) -> u32 {
        match self {
            Direction::WordToPdf => 17,
            Direction::PdfToWord | Direction::PdfLayout | Direction::PdfMath => 16,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Direction::WordToPdf => "Word sang PDF",
            Direction::PdfToWord => "PDF sang Word",
            Direction::PdfLayout => "PDF sang Word giữ bố cục (ảnh)",
            Direction::PdfMath => "PDF sang Word với phương trình đơn giản",
        }
    }
}

/// Kiểm tra file người dùng chọn cho chiều chuyển `dir`. `None` = dùng được.
pub fn check_input(dir: Direction, path: Option<&Path>) -> Option<String> {
    check_input_with(path, dir.input_extensions())
}

/// Các thư mục hệ thống không được lưu vào (Windows, Program Files).
pub(crate) fn system_dirs() -> Vec<PathBuf> {
    [
        "SystemRoot",
        "windir",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
    ]
    .iter()
    .filter_map(std::env::var_os)
    .filter(|v| !v.is_empty())
    .map(PathBuf::from)
    .collect()
}

fn norm(p: &Path) -> String {
    p.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

/// Kiểm tra thư mục lưu. `None` = dùng được. Giống `PdfOps.CheckOutputDir` của C#.
pub fn check_output_dir(dir: Option<&Path>) -> Option<String> {
    check_output_dir_with(dir, &system_dirs())
}

pub(crate) fn check_output_dir_with(dir: Option<&Path>, forbidden: &[PathBuf]) -> Option<String> {
    let dir = match dir {
        Some(d) if !d.to_string_lossy().trim().is_empty() => d,
        _ => return Some("Chưa chọn thư mục lưu.".into()),
    };
    let Some(full) = full_path(dir) else {
        return Some("Thư mục lưu không hợp lệ.".into());
    };
    let text = full.to_string_lossy();
    if text.starts_with(r"\\") {
        return Some("Chưa hỗ trợ lưu vào đường dẫn mạng (UNC).".into());
    }
    if text.chars().any(char::is_control) {
        return Some("Thư mục lưu có ký tự lạ.".into());
    }
    if !full.is_dir() {
        return Some("Thư mục lưu không tồn tại.".into());
    }
    let f = norm(&full);
    for bad in forbidden {
        let b = norm(bad);
        if b.is_empty() {
            continue;
        }
        if f == b || f.starts_with(&format!("{b}\\")) {
            return Some("Không lưu vào thư mục hệ thống của Windows/Program Files.".into());
        }
    }
    None
}

/// Giữ chỗ một file MỚI trong `dir` (tạo file rỗng, không bao giờ đè file có sẵn):
/// `ten.pdf`, `ten (2).pdf`... Word sau đó ghi đè lên chính file rỗng này (file của PC Tool).
pub fn reserve_output(dir: &Path, input: &Path, dir_kind: Direction) -> std::io::Result<PathBuf> {
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    for _ in 0..50 {
        let target = unique_path(dir, &stem, dir_kind.output_extension());
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(_) => return Ok(target),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("Không tìm được tên file trống."))
}

/// Thời gian chờ cơ bản (Zen duyệt 28/11/2026): 5 phút + 2 giây mỗi trang, tối đa 20 phút.
pub const BASE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
pub const PER_PAGE: Duration = Duration::from_secs(2);
pub const MAX_TIMEOUT: Duration = Duration::from_secs(20 * 60);
/// Chưa biết số trang (file Word, hoặc chưa đọc được PDF): 10 phút.
pub const UNKNOWN_PAGES_TIMEOUT: Duration = Duration::from_secs(10 * 60);

pub fn timeout_for(pages: Option<usize>) -> Duration {
    match pages {
        Some(n) => (BASE_TIMEOUT + PER_PAGE * n.min(10_000) as u32).min(MAX_TIMEOUT),
        None => UNKNOWN_PAGES_TIMEOUT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;

    #[test]
    fn input_extension_depends_on_direction() {
        let d = TestDir::new("word-input");
        let docx = d.join("a.docx");
        let pdf = d.join("Báo cáo 2026.pdf");
        std::fs::write(&docx, "x").unwrap();
        std::fs::write(&pdf, "x").unwrap();
        assert_eq!(check_input(Direction::WordToPdf, Some(&docx)), None);
        assert_eq!(check_input(Direction::PdfToWord, Some(&pdf)), None);
        // Tương đương C#: PDF sang Word mà đưa file .docx thì từ chối.
        assert!(check_input(Direction::PdfToWord, Some(&docx)).is_some());
        assert!(check_input(Direction::WordToPdf, Some(&pdf)).is_some());
        // File không tồn tại.
        let e = check_input(Direction::WordToPdf, Some(&d.join("none.docx"))).unwrap();
        assert!(e.contains("Không thấy"), "{e}");
        assert!(check_input(Direction::WordToPdf, None).is_some());
        // Chỉ nhận .doc/.docx, không nhận .docm (có macro).
        let docm = d.join("a.docm");
        std::fs::write(&docm, "x").unwrap();
        assert!(check_input(Direction::WordToPdf, Some(&docm)).is_some());
    }

    #[test]
    fn output_dir_rules() {
        let d = TestDir::new("word-outdir");
        assert_eq!(check_output_dir_with(Some(&d.path), &[]), None);
        assert!(check_output_dir_with(None, &[]).is_some());
        assert!(check_output_dir_with(Some(&d.join("khong-co")), &[]).is_some());
        let e = check_output_dir_with(Some(&d.path), std::slice::from_ref(&d.path)).unwrap();
        assert!(e.contains("hệ thống"), "{e}");
        let sub = d.join("con");
        std::fs::create_dir(&sub).unwrap();
        assert!(check_output_dir_with(Some(&sub), std::slice::from_ref(&d.path)).is_some());
        // Thư mục cùng tiền tố nhưng khác tên thì vẫn được ("C:\Windows2" không phải "C:\Windows").
        let sibling = PathBuf::from(format!("{}2", d.path.display()));
        std::fs::create_dir_all(&sibling).unwrap();
        assert_eq!(
            check_output_dir_with(Some(&sibling), std::slice::from_ref(&d.path)),
            None
        );
        let _ = std::fs::remove_dir_all(&sibling);
    }

    #[cfg(windows)]
    #[test]
    fn unc_output_dir_is_rejected() {
        let e = check_output_dir_with(Some(Path::new(r"\\may-chu\chia-se")), &[]).unwrap();
        assert!(e.contains("mạng"), "{e}");
    }

    #[test]
    fn reserve_never_overwrites_and_keeps_vietnamese_names() {
        let d = TestDir::new("word-reserve");
        let input = d.join("Hợp đồng số 12.docx");
        std::fs::write(&input, "goc").unwrap();
        let existing = d.join("Hợp đồng số 12.pdf");
        std::fs::write(&existing, "cu").unwrap();
        let a = reserve_output(&d.path, &input, Direction::WordToPdf).unwrap();
        assert_eq!(a, d.join("Hợp đồng số 12 (2).pdf"));
        let b = reserve_output(&d.path, &input, Direction::WordToPdf).unwrap();
        assert_eq!(b, d.join("Hợp đồng số 12 (3).pdf"));
        assert_eq!(std::fs::read(&existing).unwrap(), b"cu");
        assert_eq!(std::fs::read(&input).unwrap(), b"goc");
        let w = reserve_output(&d.path, &d.join("x.pdf"), Direction::PdfToWord).unwrap();
        assert_eq!(w, d.join("x.docx"));
    }

    #[test]
    fn timeout_rule() {
        assert_eq!(timeout_for(Some(0)), Duration::from_secs(300));
        assert_eq!(timeout_for(Some(30)), Duration::from_secs(360));
        assert_eq!(timeout_for(Some(450)), Duration::from_secs(1200));
        assert_eq!(timeout_for(Some(100_000)), Duration::from_secs(1200));
        assert_eq!(timeout_for(None), Duration::from_secs(600));
    }

    #[test]
    fn formats_match_word_constants() {
        assert_eq!(Direction::WordToPdf.word_format(), 17);
        assert_eq!(Direction::PdfToWord.word_format(), 16);
    }
}
