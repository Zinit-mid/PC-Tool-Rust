//! Quy tắc chung cho file đưa vào và file chữ kết quả.
//! Viết lại từ PCTool.Core/Ocr/OcrSupport.cs và phần kiểm tra file của PdfOps.cs (C#).

use std::path::{Path, PathBuf};

use crate::video::info::{full_path, unique_path};

/// Đuôi ảnh đọc được.
pub const IMAGE_EXTENSIONS: &[&str] = &[".png", ".jpg", ".jpeg", ".bmp", ".tif", ".tiff"];
/// Đuôi file nhận vào: ảnh và PDF.
pub const INPUT_EXTENSIONS: &[&str] = &[".png", ".jpg", ".jpeg", ".bmp", ".tif", ".tiff", ".pdf"];

/// File PDF nhiều hơn số trang này thì từ chối (giống bản C#); hãy tách PDF trước.
pub const MAX_PDF_PAGES: usize = 100;
/// File lớn hơn thì từ chối (giống `PdfOps.MaxFileBytes`: 500 MB).
pub const MAX_FILE_BYTES: u64 = 500 * 1024 * 1024;

fn extension_lower(p: &Path) -> String {
    p.extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

pub fn is_pdf(path: &Path) -> bool {
    extension_lower(path) == ".pdf"
}

/// Kiểm tra file người dùng chọn. `None` = dùng được, `Some(lý do)` = không dùng được.
pub fn check_input(path: Option<&Path>) -> Option<String> {
    check_input_with(path, INPUT_EXTENSIONS)
}

/// Như [`check_input`] nhưng chỉ nhận các đuôi trong `allowed` (viết thường, có dấu chấm).
pub fn check_input_with(path: Option<&Path>, allowed: &[&str]) -> Option<String> {
    let path = match path {
        Some(p) if !p.to_string_lossy().trim().is_empty() => p,
        _ => return Some("Chưa chọn file.".into()),
    };
    let Some(full) = full_path(path) else {
        return Some("Đường dẫn không hợp lệ.".into());
    };
    let text = full.to_string_lossy();
    if text.starts_with(r"\\") {
        return Some("Chưa hỗ trợ đường dẫn mạng (UNC); hãy chép file về ổ máy.".into());
    }
    if text.chars().any(char::is_control) {
        return Some("Đường dẫn có ký tự lạ.".into());
    }
    let name = full
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !allowed.contains(&extension_lower(&full).as_str()) {
        return Some(format!("Chỉ nhận file {}: {name}", allowed.join(", ")));
    }
    match std::fs::metadata(&full) {
        Ok(m) if m.is_file() => {
            if m.len() > MAX_FILE_BYTES {
                Some(format!("File quá lớn (tối đa 500 MB): {name}"))
            } else {
                None
            }
        }
        _ => Some(format!("Không thấy file: {name}")),
    }
}

/// Chỉ xem trước ảnh cục bộ do người dùng vừa chọn. Ảnh lớn và TIFF vẫn có thể OCR.
pub fn image_preview(path: &Path) -> Option<String> {
    use std::io::Read;
    const LIMIT: u64 = 16 * 1024 * 1024;
    check_input_with(Some(path), IMAGE_EXTENSIONS)
        .is_none()
        .then_some(())?;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    let mime = match bytes.as_slice() {
        [137, 80, 78, 71, 13, 10, 26, 10, ..] => "png",
        [255, 216, 255, ..] => "jpeg",
        [66, 77, ..] => "bmp",
        _ => return None,
    };
    Some(format!(
        "data:image/{mime};base64,{}",
        crate::system::powershell::base64(&bytes)
    ))
}

/// File chữ nằm cạnh file gốc, không ghi đè file nào: `ten-chu.txt`, `ten-chu (2).txt`...
pub fn output_path(input: &Path) -> PathBuf {
    let full = full_path(input).unwrap_or_else(|| input.to_path_buf());
    let dir = full.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = full
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    unique_path(&dir, &format!("{stem}-chu"), ".txt")
}

/// Ghép chữ của từng trang. Một trang thì giữ nguyên; nhiều trang thì có dòng phân cách
/// `--- Trang N ---` (N là số trang thật trong file, kể cả khi chỉ đọc vài trang).
pub fn join_pages(pages: &[(usize, String)]) -> String {
    match pages {
        [] => String::new(),
        [(_, only)] => only.trim().to_string(),
        _ => {
            let mut out = String::new();
            for (i, (number, text)) in pages.iter().enumerate() {
                if i > 0 {
                    out.push_str("\r\n\r\n");
                }
                out.push_str(&format!("--- Trang {number} ---\r\n"));
                out.push_str(text.trim());
            }
            out
        }
    }
}

/// Đổi xuống dòng thành CRLF cho Notepad cũ.
pub fn to_crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// Lưu chữ ra file MỚI cạnh file gốc (UTF-8 có BOM như bản C#). Không bao giờ ghi đè:
/// nếu tên vừa chọn bị chiếm trong lúc lưu thì thử tên kế tiếp.
pub fn save_text(input: &Path, text: &str) -> std::io::Result<PathBuf> {
    use std::io::Write;
    let mut data = vec![0xEF, 0xBB, 0xBF];
    data.extend_from_slice(to_crlf(text).as_bytes());
    for _ in 0..20 {
        let target = output_path(input);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(mut f) => {
                if let Err(e) = f.write_all(&data).and_then(|_| f.sync_all()) {
                    drop(f);
                    let _ = std::fs::remove_file(&target);
                    return Err(e);
                }
                return Ok(target);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("Không tìm được tên file trống."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;

    // Tương đương OcrTests.CheckInput_RejectsMissing.
    #[test]
    fn check_input_rejects_missing() {
        assert!(check_input(None).is_some());
        assert!(check_input(Some(Path::new(""))).is_some());
        assert!(check_input(Some(Path::new(r"C:\khong-co\a.png"))).is_some());
    }

    // Tương đương OcrTests.CheckInput_RejectsWrongExtension_AndAcceptsImagesAndPdf.
    #[test]
    fn check_input_rejects_wrong_extension_accepts_images_and_pdf() {
        let dir = TestDir::new("ocr-input");
        for ext in [".png", ".JPG", ".tiff", ".pdf"] {
            let f = dir.join(&format!("a{ext}"));
            std::fs::write(&f, "x").unwrap();
            assert_eq!(check_input(Some(&f)), None, "{ext}");
        }
        let bad = dir.join("a.exe");
        std::fs::write(&bad, "x").unwrap();
        assert!(check_input(Some(&bad)).is_some());
        assert!(check_input(Some(Path::new(r"\\server\share\a.png"))).is_some());
    }

    #[test]
    fn preview_only_local_supported_image_bytes() {
        let dir = TestDir::new("ocr-preview");
        let png = dir.join("file.png");
        let pdf = dir.join("file.pdf");
        let header = [137u8, 80, 78, 71, 13, 10, 26, 10];
        std::fs::write(&png, header).unwrap();
        std::fs::write(&pdf, header).unwrap();
        assert_eq!(
            image_preview(&png).as_deref(),
            Some("data:image/png;base64,iVBORw0KGgo=")
        );
        assert!(image_preview(&pdf).is_none());
        std::fs::write(&png, "invalid").unwrap();
        assert!(image_preview(&png).is_none());
    }

    #[test]
    fn check_input_with_pdf_only() {
        let dir = TestDir::new("ocr-input-pdf");
        let png = dir.join("a.png");
        std::fs::write(&png, "x").unwrap();
        assert!(check_input_with(Some(&png), &[".pdf"]).is_some());
    }

    // Tương đương OcrTests.OutputPath_IsBesideInput_NeverOverwrites.
    #[test]
    fn output_path_is_beside_input_never_overwrites() {
        let dir = TestDir::new("ocr-output");
        let input = dir.join("bien-lai.pdf");
        let p1 = output_path(&input);
        assert_eq!(p1, full_path(&dir.join("bien-lai-chu.txt")).unwrap());
        std::fs::write(&p1, "x").unwrap();
        let p2 = output_path(&input);
        assert_ne!(p1, p2);
        assert_eq!(p2.parent(), p1.parent());
    }

    // Tương đương OcrTests.JoinPages_SinglePageIsPlain_ManyPagesHaveSeparators.
    #[test]
    fn join_pages_single_plain_many_separated() {
        assert_eq!(join_pages(&[(1, " abc ".into())]), "abc");
        let many = join_pages(&[(1, "a".into()), (2, "b".into())]);
        assert!(many.contains("--- Trang 1 ---"));
        assert!(many.contains("--- Trang 2 ---"));
        assert_eq!(join_pages(&[]), "");
        // Số trang thật được giữ khi chỉ đọc vài trang.
        assert!(join_pages(&[(3, "c".into()), (7, "d".into())]).contains("--- Trang 7 ---"));
    }

    #[test]
    fn save_text_writes_new_file_with_bom_and_crlf_never_overwrites() {
        let dir = TestDir::new("ocr-save");
        let input = dir.join("tài liệu.pdf");
        std::fs::write(&input, "pdf").unwrap();
        let a = save_text(&input, "Dòng 1\nDòng 2").unwrap();
        let b = save_text(&input, "khác").unwrap();
        assert_ne!(a, b);
        let bytes = std::fs::read(&a).unwrap();
        assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF]);
        assert_eq!(
            String::from_utf8(bytes[3..].to_vec()).unwrap(),
            "Dòng 1\r\nDòng 2"
        );
        assert_eq!(std::fs::read(&input).unwrap(), b"pdf");
    }
}
