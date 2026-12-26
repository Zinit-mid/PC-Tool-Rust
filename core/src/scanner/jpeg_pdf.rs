//! Đóng gói danh sách ảnh JPEG đã scan thành một tệp PDF chuẩn (nhúng thẳng `/DCTDecode`).
//! Tự viết thuần Rust (không cần crate ngoài), ghi file tạm rồi đổi tên nguyên tử.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::connect::{random_hex, unique_receive_path};
use crate::framework::Error;

/// Đọc chiều rộng và chiều cao (pixel) từ header của tệp JPEG (SOF0..SOF3).
pub fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i + 3 < bytes.len() {
        while i < bytes.len() && bytes[i] != 0xFF {
            i += 1;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        // Standalone markers without length
        if marker == 0xD8 || marker == 0xD9 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if i + 1 >= bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            break;
        }
        if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
            if seg_len >= 7 && i + 7 <= bytes.len() {
                let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
                let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                if w > 0 && h > 0 {
                    return Some((w, h));
                }
            }
            return None;
        }
        i += seg_len;
    }
    None
}

/// Ghép nhiều ảnh JPEG thành một tệp PDF khổ A4 (tự xoay khổ ngang nếu ảnh ngang).
/// Không bao giờ ghi đè tệp đã có; ghi vào `.tmp` rồi đổi tên nguyên tử.
pub fn pack_jpegs_to_pdf(
    jpegs: &[PathBuf],
    out_dir: &Path,
    stem: &str,
) -> Result<PathBuf, Error> {
    if jpegs.is_empty() {
        return Err(Error::Other("Chưa có trang ảnh nào để xuất PDF.".into()));
    }
    fs::create_dir_all(out_dir)
        .map_err(|e| Error::Other(format!("Không tạo được thư mục xuất PDF: {e}")))?;

    let clean_stem = stem.trim().trim_end_matches(".pdf");
    let target_name = if clean_stem.is_empty() {
        "Scan.pdf".to_string()
    } else {
        format!("{clean_stem}.pdf")
    };
    let final_path = unique_receive_path(out_dir, &target_name);
    let tmp_path = out_dir.join(format!(
        ".scan-pdf-{}.tmp",
        random_hex(6).unwrap_or_else(|_| "tmp".into())
    ));

    let write_res = (|| -> Result<(), Error> {
        let mut pdf = File::create(&tmp_path)
            .map_err(|e| Error::Other(format!("Không tạo được file PDF tạm: {e}")))?;
        let mut pos: u64 = 0;
        let mut offsets: Vec<u64> = Vec::with_capacity(2 + jpegs.len() * 3);

        let write_bytes = |f: &mut File, pos: &mut u64, data: &[u8]| -> Result<(), Error> {
            f.write_all(data)
                .map_err(|e| Error::Other(format!("Lỗi ghi PDF: {e}")))?;
            *pos += data.len() as u64;
            Ok(())
        };

        write_bytes(&mut pdf, &mut pos, b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n")?;

        // Object 1: Catalog
        offsets.push(pos);
        write_bytes(&mut pdf, &mut pos, b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n")?;

        // Object 2: Pages
        offsets.push(pos);
        let kids: String = (0..jpegs.len())
            .map(|i| format!("{} 0 R", 3 + i * 3))
            .collect::<Vec<_>>()
            .join(" ");
        let pages_obj = format!(
            "2 0 obj\n<< /Type /Pages /Count {} /Kids [{kids}] >>\nendobj\n",
            jpegs.len()
        );
        write_bytes(&mut pdf, &mut pos, pages_obj.as_bytes())?;

        for (i, path) in jpegs.iter().enumerate() {
            let mut img_bytes = Vec::new();
            File::open(path)
                .and_then(|mut f| f.read_to_end(&mut img_bytes))
                .map_err(|e| Error::Other(format!("Không đọc được ảnh trang {}: {e}", i + 1)))?;
            let (w, h) = jpeg_dimensions(&img_bytes).ok_or_else(|| {
                Error::Other(format!("Trang {} không phải tệp JPEG hợp lệ.", i + 1))
            })?;

            // Khổ A4 (595 x 842 pt), tự xoay ngang nếu ảnh rộng hơn cao
            let (pw, ph) = if w > h { (842.0, 595.0) } else { (595.0, 842.0) };
            let scale = (pw / w as f64).min(ph / h as f64);
            let draw_w = w as f64 * scale;
            let draw_h = h as f64 * scale;
            let tx = (pw - draw_w) / 2.0;
            let ty = (ph - draw_h) / 2.0;
            let cmd = format!("q {draw_w:.4} 0 0 {draw_h:.4} {tx:.4} {ty:.4} cm /I Do Q\n");

            let page_id = 3 + i * 3;
            let content_id = page_id + 1;
            let image_id = page_id + 2;

            offsets.push(pos);
            let page_obj = format!(
                "{page_id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /XObject << /I {image_id} 0 R >> >> /Contents {content_id} 0 R >>\nendobj\n",
                pw as u32, ph as u32
            );
            write_bytes(&mut pdf, &mut pos, page_obj.as_bytes())?;

            offsets.push(pos);
            let content_obj = format!(
                "{content_id} 0 obj\n<< /Length {} >>\nstream\n{cmd}endstream\nendobj\n",
                cmd.len()
            );
            write_bytes(&mut pdf, &mut pos, content_obj.as_bytes())?;

            offsets.push(pos);
            let img_head = format!(
                "{image_id} 0 obj\n<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /DCTDecode /Length {} >>\nstream\n",
                img_bytes.len()
            );
            write_bytes(&mut pdf, &mut pos, img_head.as_bytes())?;
            write_bytes(&mut pdf, &mut pos, &img_bytes)?;
            write_bytes(&mut pdf, &mut pos, b"\nendstream\nendobj\n")?;
        }

        let xref_start = pos;
        let xref_head = format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
        write_bytes(&mut pdf, &mut pos, xref_head.as_bytes())?;
        for off in &offsets {
            let line = format!("{off:010} 00000 n \n");
            write_bytes(&mut pdf, &mut pos, line.as_bytes())?;
        }
        let trailer = format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_start}\n%%EOF\n",
            offsets.len() + 1
        );
        write_bytes(&mut pdf, &mut pos, trailer.as_bytes())?;
        pdf.sync_all()
            .map_err(|e| Error::Other(format!("Lỗi đồng bộ file PDF: {e}")))?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }

    fs::rename(&tmp_path, &final_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        Error::Other(format!("Không lưu được file PDF đích: {e}"))
    })?;
    Ok(final_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tạo khung JPEG tối thiểu có SOI + SOF0 (w x h) + EOI để test parser & PDF packer.
    fn minimal_jpeg(w: u16, h: u16) -> Vec<u8> {
        let mut b = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08];
        b.extend_from_slice(&h.to_be_bytes());
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&[0x03, 0x01, 0x11, 0x00, 0xFF, 0xD9]);
        b
    }

    #[test]
    fn parses_jpeg_dimensions_and_packs_multipage_pdf() {
        let j1 = minimal_jpeg(1200, 1700);
        let j2 = minimal_jpeg(1700, 1200);
        assert_eq!(jpeg_dimensions(&j1), Some((1200, 1700)));
        assert_eq!(jpeg_dimensions(&j2), Some((1700, 1200)));

        let dir = std::env::temp_dir().join(format!(
            "pctool-jpdf-test-{}",
            random_hex(6).unwrap()
        ));
        fs::create_dir_all(&dir).unwrap();
        let p1 = dir.join("p1.jpg");
        let p2 = dir.join("p2.jpg");
        fs::write(&p1, &j1).unwrap();
        fs::write(&p2, &j2).unwrap();

        let pdf = pack_jpegs_to_pdf(&[p1, p2], &dir, "Hop-dong").unwrap();
        assert!(pdf.is_file());
        let data = fs::read(&pdf).unwrap();
        let text = String::from_utf8_lossy(&data);
        assert!(text.starts_with("%PDF-1.4"));
        assert!(text.contains("/Count 2"));
        assert!(text.contains("/MediaBox [0 0 595 842]"));
        assert!(text.contains("/MediaBox [0 0 842 595]"));
        assert!(text.contains("/Filter /DCTDecode"));
        assert!(text.ends_with("%%EOF\n"));

        let _ = fs::remove_dir_all(&dir);
    }
}
