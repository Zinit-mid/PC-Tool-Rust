//! Trình xem PDF: đọc thông tin file, dựng ảnh màu một trang, đóng gói ảnh để hiện / lưu.
//! Không có thư viện nén ảnh (muốn có cần thêm crate), nên:
//! - Ảnh hiện trên màn hình là BMP 24 bit (gửi sang giao diện dạng `data:image/bmp;base64,...`).
//! - Ảnh lưu ra file là PNG KHÔNG nén (mở được ở mọi phần mềm, nhưng nặng: ~6 MB/trang A4).

use std::path::{Path, PathBuf};

use pdfium_render::prelude::*;

use crate::framework::{CancelToken, Error};
use crate::ocr::pdfium::open_error;
use crate::system::powershell::base64;
use crate::video::info::{full_path, unique_path};

/// Bề rộng ảnh tối thiểu / tối đa (điểm ảnh) khi dựng một trang.
pub const MIN_WIDTH: u32 = 40;
pub const MAX_WIDTH: u32 = 4000;
/// Không dựng ảnh cao hơn chừng này (trang rất dài): thu nhỏ bề rộng cho vừa.
pub const MAX_HEIGHT: u32 = 6000;

/// Thông tin file để vẽ khung xem.
#[derive(Debug, Clone, PartialEq)]
pub struct DocInfo {
    pub pages: usize,
    /// Tỉ lệ cao / rộng của từng trang (đã tính xoay), để giữ chỗ trước khi dựng ảnh.
    pub ratios: Vec<f32>,
}

/// Ảnh RGB, hàng trên cùng trước, không đệm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageImage {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

fn open<'a>(pdfium: &'a Pdfium, path: &Path) -> Result<PdfDocument<'a>, String> {
    pdfium.load_pdf_from_file(path, None).map_err(open_error)
}

/// PDFium trả về bề rộng / cao ĐÃ tính xoay trang (test `renders_real_pages_in_color` kiểm).
fn page_ratio(page: &PdfPage) -> f32 {
    let (w, h) = (page.width().value, page.height().value);
    if w > 0.0 { h / w } else { 1.414 }
}

/// Số trang và tỉ lệ từng trang.
pub fn doc_info(pdfium: &Pdfium, path: &Path) -> Result<DocInfo, String> {
    let doc = open(pdfium, path)?;
    let ratios: Vec<f32> = doc.pages().iter().map(|p| page_ratio(&p)).collect();
    if ratios.is_empty() {
        return Err("File PDF không có trang nào.".into());
    }
    Ok(DocInfo {
        pages: ratios.len(),
        ratios,
    })
}

/// Bề rộng thật sẽ dựng: kẹp trong [MIN_WIDTH, MAX_WIDTH] và không để ảnh cao quá MAX_HEIGHT.
pub fn fit_width(width: u32, ratio: f32) -> u32 {
    let mut w = width.clamp(MIN_WIDTH, MAX_WIDTH);
    if ratio > 0.0 && (w as f32 * ratio) > MAX_HEIGHT as f32 {
        w = ((MAX_HEIGHT as f32 / ratio).floor() as u32).max(1);
    }
    w
}

/// Dựng trang `index` (đếm từ 0) thành ảnh màu rộng khoảng `width` điểm ảnh, nền trắng.
pub fn render_page(
    pdfium: &Pdfium,
    path: &Path,
    index: usize,
    width: u32,
) -> Result<PageImage, String> {
    let doc = open(pdfium, path)?;
    render_doc_page(&doc, index, width)
}

pub(crate) fn render_doc_page(
    doc: &PdfDocument,
    index: usize,
    width: u32,
) -> Result<PageImage, String> {
    let n = doc.pages().len().max(0) as usize;
    if index >= n {
        return Err(format!("Không có trang {} (file có {n} trang).", index + 1));
    }
    let page = doc
        .pages()
        .get(index as i32)
        .map_err(|e| format!("Không đọc được trang {}: {e}", index + 1))?;
    let w = fit_width(width, page_ratio(&page));
    let cfg = PdfRenderConfig::new()
        .set_target_width(w as i32)
        .render_form_data(true)
        // Mặc định pdfium-render đảo thứ tự byte (ra RGBA); tắt để đúng BGR(A) như `format()` báo.
        .set_reverse_byte_order(false)
        .set_clear_color(PdfColor::WHITE);
    let bmp = page
        .render_with_config(&cfg)
        .map_err(|e| format!("Không dựng được ảnh trang {}: {e}", index + 1))?;
    let (bw, bh) = (bmp.width().max(0) as usize, bmp.height().max(0) as usize);
    if bw == 0 || bh == 0 {
        return Err(format!("Trang {} có kích thước 0.", index + 1));
    }
    let bpp = match bmp.format() {
        Ok(PdfBitmapFormat::Gray) => 1,
        Ok(PdfBitmapFormat::BGR) => 3,
        _ => 4,
    };
    let raw = bmp.as_raw_bytes();
    let stride = raw.len() / bh;
    if stride < bw * bpp {
        return Err(format!("Ảnh trang {} không hợp lệ.", index + 1));
    }
    let mut rgb = Vec::with_capacity(bw * bh * 3);
    for y in 0..bh {
        for px in raw[y * stride..y * stride + bw * bpp].chunks_exact(bpp) {
            if bpp == 1 {
                rgb.extend_from_slice(&[px[0], px[0], px[0]]);
            } else {
                // BGR(A/x): nền đã tô trắng nên bỏ kênh A.
                rgb.extend_from_slice(&[px[2], px[1], px[0]]);
            }
        }
    }
    Ok(PageImage {
        width: bw as u32,
        height: bh as u32,
        rgb,
    })
}

/// BMP 24 bit (hàng dưới cùng ghi trước, mỗi hàng đệm tới bội số 4).
pub fn encode_bmp(img: &PageImage) -> Vec<u8> {
    let (w, h) = (img.width as usize, img.height as usize);
    let row = (w * 3).div_ceil(4) * 4;
    let offset = 14 + 40;
    let size = offset + row * h;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(offset as u32).to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&((row * h) as u32).to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for y in (0..h).rev() {
        for px in img.rgb[y * w * 3..(y + 1) * w * 3].chunks_exact(3) {
            out.extend_from_slice(&[px[2], px[1], px[0]]);
        }
        out.extend(std::iter::repeat_n(0u8, row - w * 3));
    }
    out
}

/// Ảnh để hiện trong giao diện.
pub fn bmp_data_url(img: &PageImage) -> String {
    format!("data:image/bmp;base64,{}", base64(&encode_bmp(img)))
}

fn crc32(chunks: &[&[u8]]) -> u32 {
    let mut table = [0u32; 256];
    for (i, t) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *t = c;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for part in chunks {
        for &b in *part {
            crc = table[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
        }
    }
    crc ^ 0xFFFF_FFFF
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(&[kind, data]).to_be_bytes());
}

/// PNG RGB 8 bit, dữ liệu để dạng "stored" (không nén) của zlib. Hợp lệ theo chuẩn PNG.
pub fn encode_png(img: &PageImage) -> Vec<u8> {
    let (w, h) = (img.width as usize, img.height as usize);
    // Mỗi hàng: 1 byte bộ lọc (0 = không lọc) + dữ liệu RGB.
    let mut raw = Vec::with_capacity(h * (w * 3 + 1));
    for y in 0..h {
        raw.push(0);
        raw.extend_from_slice(&img.rgb[y * w * 3..(y + 1) * w * 3]);
    }
    let mut z = Vec::with_capacity(raw.len() + raw.len() / 65535 * 5 + 16);
    z.extend_from_slice(&[0x78, 0x01]);
    let blocks: Vec<&[u8]> = if raw.is_empty() {
        vec![&[][..]]
    } else {
        raw.chunks(65535).collect()
    };
    for (i, block) in blocks.iter().enumerate() {
        z.push(u8::from(i + 1 == blocks.len()));
        let len = block.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(block);
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = Vec::with_capacity(z.len() + 64);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    png_chunk(&mut out, b"IHDR", &ihdr);
    png_chunk(&mut out, b"IDAT", &z);
    png_chunk(&mut out, b"IEND", &[]);
    out
}

/// "Lưu mọi trang thành ảnh" chỉ cho file tối đa chừng này trang (giống C#).
pub const MAX_SAVE_ALL: usize = 200;
/// Bề rộng ảnh lưu ra (khoảng 150 dpi với trang A4).
pub const SAVE_WIDTH: u32 = 1240;

/// Lưu ảnh trang nào.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageTarget {
    /// Một trang (đếm từ 0) → `tên-trang-N.png` cạnh file PDF.
    OnePage(usize),
    /// Mọi trang → thư mục MỚI `tên-anh` cạnh file PDF, trong đó `trang-001.png`...
    AllPages,
}

/// Kết quả lưu ảnh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedImages {
    pub files: Vec<PathBuf>,
    pub folder: Option<PathBuf>,
}

impl SavedImages {
    pub fn summary(&self) -> String {
        match (&self.folder, self.files.as_slice()) {
            (Some(d), f) => format!("Đã lưu {} ảnh vào thư mục mới: {}", f.len(), d.display()),
            (None, [one]) => format!("Đã lưu ảnh: {}", one.display()),
            (None, f) => format!("Đã lưu {} ảnh.", f.len()),
        }
    }
}

fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    f.write_all(bytes)
}

/// Lưu ảnh PNG các trang của PDF `path` thành file MỚI cạnh file `name_from` (file người dùng
/// mở: chính file PDF, hoặc file Word / Excel / PowerPoint đã chuyển sang PDF tạm), không bao giờ đè.
/// Lỗi / Dừng: xóa mọi ảnh lần này đã tạo (và thư mục mới nếu đã rỗng).
pub fn save_images(
    pdfium: &Pdfium,
    path: &Path,
    name_from: &Path,
    target: ImageTarget,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(&str),
) -> Result<SavedImages, Error> {
    let full = full_path(name_from).unwrap_or_else(|| name_from.to_path_buf());
    let dir = full
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| Error::other("Không biết thư mục của file PDF."))?;
    if let Some(e) = crate::word::input::check_output_dir(Some(&dir)) {
        return Err(Error::other(format!(
            "Không lưu ảnh cạnh file này được: {e} Hãy chép file PDF ra chỗ khác (ví dụ Desktop)."
        )));
    }
    let stem = full
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let doc = open(pdfium, path).map_err(Error::other)?;
    let n = doc.pages().len().max(0) as usize;
    let mut made: Vec<PathBuf> = Vec::new();
    let mut folder: Option<PathBuf> = None;
    let result = (|| {
        let jobs: Vec<(usize, PathBuf)> = match target {
            ImageTarget::OnePage(i) => {
                if i >= n {
                    return Err(Error::other(format!(
                        "Không có trang {} (file có {n} trang).",
                        i + 1
                    )));
                }
                vec![(
                    i,
                    unique_path(&dir, &format!("{stem}-trang-{}", i + 1), ".png"),
                )]
            }
            ImageTarget::AllPages => {
                if n > MAX_SAVE_ALL {
                    return Err(Error::other(format!(
                        "File có {n} trang, quá {MAX_SAVE_ALL} trang. Hãy lưu từng trang, hoặc tách PDF trước."
                    )));
                }
                let mut d = None;
                for _ in 0..50 {
                    let t = unique_path(&dir, &format!("{stem}-anh"), "");
                    match std::fs::create_dir(&t) {
                        Ok(()) => {
                            d = Some(t);
                            break;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                        Err(e) => {
                            return Err(Error::other(format!("Không tạo được thư mục ảnh: {e}")));
                        }
                    }
                }
                let d = d.ok_or_else(|| Error::other("Không tìm được tên thư mục trống."))?;
                folder = Some(d.clone());
                let width = n.to_string().len().max(3);
                (0..n)
                    .map(|i| (i, d.join(format!("trang-{:0width$}.png", i + 1))))
                    .collect()
            }
        };
        for (k, (i, out)) in jobs.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            progress(&format!(
                "Đang lưu ảnh trang {} ({}/{})...",
                i + 1,
                k + 1,
                jobs.len()
            ));
            let img = render_doc_page(&doc, *i, SAVE_WIDTH).map_err(Error::other)?;
            write_new(out, &encode_png(&img))
                .map_err(|e| Error::other(format!("Không ghi được ảnh: {e}")))?;
            made.push(out.clone());
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(SavedImages {
            files: made,
            folder,
        }),
        Err(e) => {
            for f in &made {
                let _ = std::fs::remove_file(f);
            }
            if let Some(d) = &folder {
                let _ = std::fs::remove_dir(d);
            }
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::ocr::real_tests::pdfium;

    fn img() -> PageImage {
        // 2x2: đỏ, xanh lá / xanh dương, trắng.
        PageImage {
            width: 2,
            height: 2,
            rgb: vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255],
        }
    }

    #[test]
    fn fit_width_limits() {
        assert_eq!(fit_width(10, 1.4), MIN_WIDTH);
        assert_eq!(fit_width(9000, 1.0), MAX_WIDTH);
        assert_eq!(fit_width(1000, 1.414), 1000);
        // Trang rất dài: thu bề rộng để ảnh không cao quá MAX_HEIGHT.
        assert_eq!(fit_width(1000, 20.0), 300);
    }

    #[test]
    fn bmp_layout_is_bottom_up_bgr_with_padding() {
        let b = encode_bmp(&img());
        assert_eq!(&b[0..2], b"BM");
        assert_eq!(
            u32::from_le_bytes(b[2..6].try_into().unwrap()) as usize,
            b.len()
        );
        assert_eq!(u16::from_le_bytes([b[28], b[29]]), 24);
        // Hàng dưới (xanh dương, trắng) ghi trước; mỗi hàng 6 byte + 2 byte đệm.
        assert_eq!(&b[54..62], &[255, 0, 0, 255, 255, 255, 0, 0]);
        assert_eq!(&b[62..70], &[0, 0, 255, 0, 255, 0, 0, 0]);
        assert!(bmp_data_url(&img()).starts_with("data:image/bmp;base64,Qk"));
    }

    #[test]
    fn png_is_valid_with_correct_checksums() {
        assert_eq!(crc32(&[b"IEND"]), 0xAE42_6082);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        let p = encode_png(&img());
        assert_eq!(&p[0..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&p[12..16], b"IHDR");
        assert!(p.ends_with(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]));
        // Ảnh lớn hơn 65535 byte: nhiều khối stored, khối cuối có cờ 1.
        let big = PageImage {
            width: 200,
            height: 200,
            rgb: vec![7; 200 * 200 * 3],
        };
        let p = encode_png(&big);
        let idat_len = u32::from_be_bytes(p[33..37].try_into().unwrap()) as usize;
        let raw_len = 200 * (200 * 3 + 1);
        assert_eq!(idat_len, 2 + raw_len + 2 * 5 + 4);
    }

    #[test]
    fn renders_real_pages_in_color() {
        let Some(p) = pdfium() else { return };
        let dir = TestDir::new("pdfview");
        let mut d = p.create_new_pdf().unwrap();
        let size = PdfPagePaperSize::from_points(PdfPoints::new(200.0), PdfPoints::new(400.0));
        let mut page = d.pages_mut().create_page_at_end(size).unwrap();
        // Ô vuông đỏ góc trên bên trái.
        page.objects_mut()
            .create_path_object_rect(
                PdfRect::new_from_values(300.0, 0.0, 400.0, 100.0),
                None,
                None,
                Some(PdfColor::new(255, 0, 0, 255)),
            )
            .unwrap();
        let mut second = d.pages_mut().create_page_at_end(size).unwrap();
        second.set_rotation(PdfPageRenderRotation::Degrees90);
        drop(second);
        drop(page);
        let path = dir.join("mau.pdf");
        d.save_to_file(&path).unwrap();

        let info = doc_info(p, &path).unwrap();
        assert_eq!(info.pages, 2);
        assert!((info.ratios[0] - 2.0).abs() < 0.01);
        assert!(
            (info.ratios[1] - 0.5).abs() < 0.01,
            "trang xoay: ngang {:?}",
            info.ratios
        );

        let im = render_page(p, &path, 0, 100).unwrap();
        assert_eq!((im.width, im.height), (100, 200));
        assert_eq!(&im.rgb[0..3], &[255, 0, 0], "góc trên trái đỏ");
        let last = im.rgb.len() - 3;
        assert_eq!(&im.rgb[last..], &[255, 255, 255], "góc dưới phải trắng");
        let im2 = render_page(p, &path, 1, 100).unwrap();
        assert_eq!((im2.width, im2.height), (100, 50));
        assert!(
            render_page(p, &path, 2, 100)
                .unwrap_err()
                .contains("trang 3")
        );
    }
    #[test]
    fn saves_one_page_and_all_pages_as_new_png_files() {
        let Some(p) = pdfium() else { return };
        let dir = TestDir::new("pdfview-save");
        let mut d = p.create_new_pdf().unwrap();
        for _ in 0..3 {
            d.pages_mut()
                .create_page_at_end(PdfPagePaperSize::from_points(
                    PdfPoints::new(100.0),
                    PdfPoints::new(100.0),
                ))
                .unwrap();
        }
        let path = dir.join("Tài liệu.pdf");
        d.save_to_file(&path).unwrap();
        let none = &mut |_: &str| {};
        let c = CancelToken::new();
        let one = save_images(p, &path, &path, ImageTarget::OnePage(1), &c, none).unwrap();
        assert_eq!(one.files, [dir.join("Tài liệu-trang-2.png")]);
        let png = std::fs::read(&one.files[0]).unwrap();
        assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(
            u32::from_be_bytes(png[16..20].try_into().unwrap()),
            SAVE_WIDTH
        );
        let again = save_images(p, &path, &path, ImageTarget::OnePage(1), &c, none).unwrap();
        assert_eq!(again.files, [dir.join("Tài liệu-trang-2 (2).png")]);
        assert!(save_images(p, &path, &path, ImageTarget::OnePage(3), &c, none).is_err());
        // File Office đã chuyển sang PDF tạm: ảnh đặt cạnh file Office, theo tên file Office.
        let office = dir.join("Bảng lương.xlsx");
        let o = save_images(p, &path, &office, ImageTarget::OnePage(0), &c, none).unwrap();
        assert_eq!(o.files, [dir.join("Bảng lương-trang-1.png")]);

        let all = save_images(p, &path, &path, ImageTarget::AllPages, &c, none).unwrap();
        assert_eq!(all.folder.clone().unwrap(), dir.join("Tài liệu-anh"));
        assert_eq!(all.files.len(), 3);
        assert!(all.files[2].ends_with("trang-003.png"));

        // Bấm Dừng giữa chừng: không còn ảnh / thư mục dở.
        let stop = CancelToken::new();
        let mut k = 0;
        let r = save_images(p, &path, &path, ImageTarget::AllPages, &stop, &mut |_| {
            k += 1;
            if k == 2 {
                stop.cancel();
            }
        });
        assert!(matches!(r, Err(Error::Cancelled)));
        assert!(!dir.join("Tài liệu-anh (2)").exists());
    }
}
