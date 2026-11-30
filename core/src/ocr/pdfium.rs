//! Đọc PDF bằng PDFium (thư viện PDF của Chrome, BSD-3/Apache-2.0) qua crate pdfium-render.
//! pdfium.dll không đi kèm mã nguồn: PCTool tải bản ghim bằng [`super::download::PdfiumFix`]
//! và KIỂM TRA SHA256 MỖI LẦN trước khi nạp, để không nạp nhầm dll giả mạo đặt cùng tên.
//! Không bao giờ nạp pdfium từ thư mục hiện tại hay PATH.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use pdfium_render::prelude::*;

use super::bmp::{PixelFormat, write_gray_bmp};
use super::download::{PDFIUM_DLL_SHA256, file_matches, pdfium_install_dir};
use super::model::{PageData, PixelToPage, Rect, TextChar};

/// Ảnh trang đã dựng ra file.
#[derive(Debug, Clone, PartialEq)]
pub struct Rendered {
    pub width_px: u32,
    pub height_px: u32,
    /// Độ phân giải thật đã dùng (có thể thấp hơn yêu cầu nếu trang quá lớn).
    pub dpi: u32,
    pub to_page: PixelToPage,
}

/// Một file PDF đã mở. Bản thật là [`PdfiumDocument`]; kiểm thử dùng bản giả.
pub trait PdfSource {
    fn page_count(&self) -> usize;
    /// Lớp chữ, ảnh, kích thước của trang `index` (đếm từ 0).
    fn page(&self, index: usize) -> Result<PageData, String>;
    /// Dựng trang thành ảnh BMP xám ở `out` (file chưa có).
    fn render(&self, index: usize, dpi: u32, out: &Path) -> Result<Rendered, String>;
}

/// Giới hạn số điểm ảnh một trang dựng ra (khoảng 40 triệu, tránh hết RAM với trang khổ lớn).
pub const MAX_PIXELS: f64 = 40_000_000.0;

/// Độ phân giải dùng được cho trang `w` x `h` point: giữ `dpi` nếu không vượt [`MAX_PIXELS`].
pub fn fit_dpi(w_pt: f32, h_pt: f32, dpi: u32) -> u32 {
    let px = |d: f64| (w_pt as f64 * d / 72.0) * (h_pt as f64 * d / 72.0);
    let mut d = dpi.clamp(72, 600) as f64;
    if px(d) > MAX_PIXELS {
        d = (MAX_PIXELS / px(1.0)).sqrt().floor();
    }
    (d as u32).max(36)
}

/// Các chỗ PCTool tìm pdfium.dll: cạnh PCTool.exe (bản đóng gói) rồi `%ProgramData%\PCTool\pdfium`.
pub fn library_candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        v.push(dir.join(Pdfium::pdfium_platform_library_name()));
    }
    v.push(pdfium_install_dir().join(Pdfium::pdfium_platform_library_name()));
    v
}

/// Tình trạng thư viện PDFium trên máy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryStatus {
    Ready(PathBuf),
    /// Có file nhưng sai mã SHA256 (không nạp).
    WrongHash(PathBuf),
    Missing,
}

pub fn library_status() -> LibraryStatus {
    let mut wrong = None;
    for p in library_candidates() {
        if p.is_file() {
            if file_matches(&p, PDFIUM_DLL_SHA256) {
                return LibraryStatus::Ready(p);
            }
            wrong.get_or_insert(p);
        }
    }
    wrong.map_or(LibraryStatus::Missing, LibraryStatus::WrongHash)
}

/// PDFium chỉ nạp được một lần mỗi tiến trình: giữ lại bản đã nạp.
static PDFIUM: Mutex<Option<&'static Pdfium>> = Mutex::new(None);

/// Nạp PDFium từ đúng file `lib` (không kiểm tra mã: nơi gọi phải kiểm tra trước).
fn bind(lib: &Path) -> Result<&'static Pdfium, String> {
    let mut g = PDFIUM.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = *g {
        return Ok(p);
    }
    let bindings = Pdfium::bind_to_library(lib)
        .map_err(|e| format!("Không nạp được thư viện đọc PDF: {e}"))?;
    let p: &'static Pdfium = Box::leak(Box::new(Pdfium::new(bindings)));
    *g = Some(p);
    Ok(p)
}

/// Nạp PDFium đã cài, kiểm tra SHA256 trước.
pub fn load_verified() -> Result<&'static Pdfium, String> {
    if let Some(p) = *PDFIUM.lock().unwrap_or_else(|e| e.into_inner()) {
        return Ok(p);
    }
    match library_status() {
        LibraryStatus::Ready(p) => bind(&p),
        LibraryStatus::WrongHash(p) => Err(format!(
            "File {} không đúng bản Tool PC cần (sai mã SHA256) nên không dùng. Bấm \"Tải thư viện đọc PDF\" để tải lại.",
            p.display()
        )),
        LibraryStatus::Missing => Err(
            "Chưa có thư viện đọc PDF (pdfium.dll). Bấm \"Tải thư viện đọc PDF\" (cần Internet)."
                .into(),
        ),
    }
}

/// Chỉ dùng trong kiểm thử: nạp pdfium từ đường dẫn cho trước.
#[cfg(test)]
pub(crate) fn load_for_tests(lib: &Path) -> Result<&'static Pdfium, String> {
    bind(lib)
}

pub(crate) fn open_error(e: PdfiumError) -> String {
    match e {
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => {
            "File PDF có mật khẩu. Tool PC không mở file có mật khẩu; hãy bỏ mật khẩu bằng phần mềm của bạn rồi thử lại."
                .into()
        }
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::FormatError) => {
            "File PDF hỏng hoặc không phải PDF.".into()
        }
        other => format!("Không mở được file PDF (file hỏng, có mật khẩu hoặc định dạng lạ): {other}"),
    }
}

/// File PDF mở bằng PDFium.
pub struct PdfiumDocument {
    doc: PdfDocument<'static>,
}

impl PdfiumDocument {
    pub fn open_with(pdfium: &'static Pdfium, path: &Path) -> Result<Self, String> {
        let doc = pdfium.load_pdf_from_file(path, None).map_err(open_error)?;
        Ok(Self { doc })
    }

    /// Mở bằng PDFium đã cài (kiểm tra SHA256 trước khi nạp).
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::open_with(load_verified()?, path)
    }

    fn get(&self, index: usize) -> Result<PdfPage<'_>, String> {
        let i = PdfPageIndex::try_from(index).map_err(|_| "Số trang quá lớn.".to_string())?;
        self.doc
            .pages()
            .get(i)
            .map_err(|e| format!("Không đọc được trang {}: {e}", index + 1))
    }
}

fn rect_of(r: PdfRect) -> Rect {
    Rect::new(
        r.left().value,
        r.bottom().value,
        r.right().value,
        r.top().value,
    )
}

/// Gom vị trí các ảnh, kể cả ảnh nằm trong nhóm (Form XObject): khi đó lấy khung của cả nhóm.
fn collect_images<'a>(objects: impl Iterator<Item = PdfPageObject<'a>>, out: &mut Vec<Rect>) {
    for obj in objects {
        if obj.as_image_object().is_some() {
            if let Ok(b) = obj.bounds() {
                out.push(rect_of(b.to_rect()));
            }
        } else if let Some(form) = obj.as_x_object_form_object() {
            let mut inner = Vec::new();
            collect_images(form.iter(), &mut inner);
            if !inner.is_empty() {
                if let Ok(b) = obj.bounds() {
                    out.push(rect_of(b.to_rect()));
                }
            }
        }
    }
}

impl PdfSource for PdfiumDocument {
    fn page_count(&self) -> usize {
        self.doc.pages().len() as usize
    }

    fn page(&self, index: usize) -> Result<PageData, String> {
        let page = self.get(index)?;
        let rotation = match page.rotation() {
            Ok(PdfPageRenderRotation::Degrees90) => 90,
            Ok(PdfPageRenderRotation::Degrees180) => 180,
            Ok(PdfPageRenderRotation::Degrees270) => 270,
            _ => 0,
        };
        let mut chars = Vec::new();
        let text = page
            .text()
            .map_err(|e| format!("Không đọc được lớp chữ trang {}: {e}", index + 1))?;
        for c in text.chars().iter() {
            if c.is_generated().unwrap_or(false) {
                continue;
            }
            let ch = c.unicode_char().unwrap_or('\u{FFFD}');
            let Ok(b) = c.loose_bounds().or_else(|_| c.tight_bounds()) else {
                continue;
            };
            chars.push(TextChar {
                ch,
                rect: rect_of(b),
                font: super::classify::base_font_name(&c.font_name()).to_string(),
                invisible: matches!(c.render_mode(), Ok(PdfPageTextRenderMode::Invisible)),
                // Không dùng has_unicode_map_error(): pdfium-render 0.9.6 trả kết quả NGƯỢC
                // (kiểm chứng 28/11/2026: chữ chuẩn có ToUnicode cũng bị báo lỗi). Ký tự không đổi
                // được sang Unicode vẫn bị bắt qua mã 0 / vùng riêng (PUA) / ký tự lạ.
                map_error: false,
            });
        }
        super::classify::fix_lone_soft_hyphens(&mut chars);
        let mut images = Vec::new();
        collect_images(page.objects().iter(), &mut images);
        Ok(PageData {
            width: page.width().value,
            height: page.height().value,
            rotation,
            chars,
            images,
        })
    }

    fn render(&self, index: usize, dpi: u32, out: &Path) -> Result<Rendered, String> {
        let page = self.get(index)?;
        let dpi = fit_dpi(page.width().value, page.height().value, dpi);
        let cfg = PdfRenderConfig::new()
            .scale_page_by_factor(dpi as f32 / 72.0)
            .render_form_data(true)
            .set_clear_color(PdfColor::WHITE);
        let bmp = page
            .render_with_config(&cfg)
            .map_err(|e| format!("Không dựng được ảnh trang {}: {e}", index + 1))?;
        let (w, h) = (bmp.width().max(0) as usize, bmp.height().max(0) as usize);
        let format = match bmp.format() {
            Ok(PdfBitmapFormat::Gray) => PixelFormat::Gray,
            Ok(PdfBitmapFormat::BGR) => PixelFormat::Bgr,
            Ok(PdfBitmapFormat::BGRx) => PixelFormat::Bgrx,
            _ => PixelFormat::Bgra,
        };
        let bytes = bmp.as_raw_bytes();
        if h == 0 || w == 0 {
            return Err(format!("Trang {} có kích thước 0.", index + 1));
        }
        let stride = bytes.len() / h;
        write_gray_bmp(out, w, h, stride, format, &bytes)
            .map_err(|e| format!("Không ghi được ảnh tạm của trang {}: {e}", index + 1))?;
        let pt = |x: i32, y: i32| {
            page.pixels_to_points(x, y, &cfg)
                .map(|(a, b)| (a.value, b.value))
                .map_err(|e| format!("Không đổi được tọa độ trang {}: {e}", index + 1))
        };
        let to_page = PixelToPage::from_corners(
            w as f32,
            h as f32,
            pt(0, 0)?,
            pt(w as i32, 0)?,
            pt(0, h as i32)?,
        );
        Ok(Rendered {
            width_px: w as u32,
            height_px: h as u32,
            dpi,
            to_page,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_dpi_keeps_a4_and_shrinks_huge_pages() {
        assert_eq!(fit_dpi(595.0, 842.0, 300), 300);
        // Bản vẽ A0 (2384 x 3370 pt) ở 300 dpi quá 40 triệu điểm ảnh: giảm dpi.
        let d = fit_dpi(2384.0, 3370.0, 300);
        assert!((36..300).contains(&d), "{d}");
        let px = (2384.0 * d as f64 / 72.0) * (3370.0 * d as f64 / 72.0);
        assert!(px <= MAX_PIXELS);
        assert_eq!(fit_dpi(595.0, 842.0, 5000), 600);
    }

    #[test]
    fn candidates_never_include_current_dir() {
        for p in library_candidates() {
            assert!(
                p.is_absolute() || p.starts_with(std::env::temp_dir()),
                "{}",
                p.display()
            );
            assert_ne!(p.parent(), Some(Path::new(".")));
        }
    }
}
