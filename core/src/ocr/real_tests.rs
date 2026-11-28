//! Kiểm thử với PDFium và Tesseract THẬT (không phải bản giả).
//! Tự tạo các file PDF mẫu bằng PDFium: trang có chữ, trang scan (ảnh chụp chữ), trang lẫn lộn,
//! hai cột, bảng, danh sách đánh số, chữ lỗi bảng mã cũ, tên file có dấu tiếng Việt.
//!
//! Cần biến môi trường:
//! - `PCTOOL_PDFIUM_LIB`: đường dẫn pdfium.dll / libpdfium.so. Không có thì bỏ qua, trừ khi
//!   `PCTOOL_REQUIRE_PDFIUM=1` (CI đặt) thì báo LỖI.
//! - Tesseract: tìm ở Program Files, hoặc `PCTOOL_TESSERACT_EXE` (+ `PCTOOL_TESSDATA`). Không có thì
//!   bỏ các test OCR, trừ khi `PCTOOL_REQUIRE_TESSERACT=1` thì báo LỖI.

use std::path::{Path, PathBuf};

use pdfium_render::prelude::*;

use super::classify::PageMethod;
use super::job::{ReadOptions, read_pdf, reocr_pages};
use super::pdfium::{PdfSource, PdfiumDocument, load_for_tests};
use super::tesseract::{OcrEngine, OcrLayout, Tesseract, find_exe, missing_data, tessdata_dir};
use crate::cleanup::fs_util::test_support::TestDir;
use crate::framework::CancelToken;
use crate::system::SystemProcessRunner;

pub(crate) fn required(var: &str) -> bool {
    std::env::var(var).is_ok_and(|v| v == "1")
}

pub(crate) fn pdfium() -> Option<&'static Pdfium> {
    let lib = std::env::var_os("PCTOOL_PDFIUM_LIB").map(PathBuf::from);
    match lib {
        Some(p) if p.is_file() => Some(load_for_tests(&p).expect("nạp được pdfium")),
        _ => {
            assert!(
                !required("PCTOOL_REQUIRE_PDFIUM"),
                "CI cần pdfium nhưng không thấy PCTOOL_PDFIUM_LIB"
            );
            eprintln!("Bỏ qua: không có PCTOOL_PDFIUM_LIB");
            None
        }
    }
}

fn tesseract_paths() -> Option<(PathBuf, PathBuf)> {
    let exe = std::env::var_os("PCTOOL_TESSERACT_EXE")
        .map(PathBuf::from)
        .or_else(find_exe);
    let found = exe.filter(|e| e.is_file()).map(|e| {
        let data = std::env::var_os("PCTOOL_TESSDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| tessdata_dir(&e));
        (e, data)
    });
    let ok = found.as_ref().is_some_and(|(_, d)| {
        missing_data(Path::new("x"), "vie+eng", &|p| {
            d.join(p.file_name().unwrap()).is_file()
        })
        .is_empty()
    });
    if !ok {
        assert!(
            !required("PCTOOL_REQUIRE_TESSERACT"),
            "CI cần Tesseract + dữ liệu vie, eng nhưng không thấy"
        );
        eprintln!("Bỏ qua phần OCR: không có Tesseract hoặc dữ liệu vie/eng");
        return None;
    }
    found
}

pub(crate) fn font_file() -> PathBuf {
    let candidates = [
        r"C:\Windows\Fonts\arial.ttf",
        // Liberation Sans cùng số đo với Arial: chạy trên Linux giống Windows hơn.
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ];
    candidates
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .expect("cần một font TrueType có tiếng Việt (Arial trên Windows)")
}

/// Một dòng chữ cần đặt lên trang: (x, y, cỡ chữ, nội dung).
pub(crate) type Line<'a> = (f32, f32, f32, &'a str);

/// Tạo một trang A4 có các dòng chữ (font TrueType nhúng, có bảng ToUnicode).
pub(crate) fn add_text_page(doc: &mut PdfDocument<'static>, font: PdfFontToken, lines: &[Line]) {
    let mut page = doc
        .pages_mut()
        .create_page_at_end(PdfPagePaperSize::a4())
        .unwrap();
    for (x, y, size, t) in lines {
        page.objects_mut()
            .create_text_object(
                PdfPoints::new(*x),
                PdfPoints::new(*y),
                *t,
                font,
                PdfPoints::new(*size),
            )
            .unwrap();
    }
}

/// Dựng trang 0 của `src` thành ảnh rồi đặt ảnh đó vào vùng `rect` của một trang mới (giả lập scan).
pub(crate) fn add_image_of(
    pdfium: &'static Pdfium,
    doc: &mut PdfDocument<'static>,
    src_pdf: &Path,
    rect: (f32, f32, f32, f32),
    extra: &[Line],
    font: Option<PdfFontToken>,
) {
    let src = pdfium.load_pdf_from_file(src_pdf, None).unwrap();
    let sp = src.pages().get(0).unwrap();
    let bmp = sp
        .render_with_config(
            &PdfRenderConfig::new()
                .scale_page_by_factor(200.0 / 72.0)
                .set_clear_color(PdfColor::WHITE),
        )
        .unwrap();
    let mut page = doc
        .pages_mut()
        .create_page_at_end(PdfPagePaperSize::a4())
        .unwrap();
    let mut img = PdfPageImageObject::new(doc).unwrap();
    img.set_bitmap(&bmp).unwrap();
    let (x0, y0, x1, y1) = rect;
    img.scale(x1 - x0, y1 - y0).unwrap();
    img.translate(PdfPoints::new(x0), PdfPoints::new(y0))
        .unwrap();
    page.objects_mut().add_image_object(img).unwrap();
    if let Some(f) = font {
        for (x, y, size, t) in extra {
            page.objects_mut()
                .create_text_object(
                    PdfPoints::new(*x),
                    PdfPoints::new(*y),
                    *t,
                    f,
                    PdfPoints::new(*size),
                )
                .unwrap();
        }
    }
}

pub(crate) fn new_doc(pdfium: &'static Pdfium) -> (PdfDocument<'static>, PdfFontToken) {
    let mut doc = pdfium.create_new_pdf().unwrap();
    let font = doc
        .fonts_mut()
        .load_true_type_from_file(&font_file(), true)
        .unwrap();
    (doc, font)
}

pub(crate) const VI_1: &str = "Cộng hòa xã hội chủ nghĩa Việt Nam";
pub(crate) const VI_2: &str = "Độc lập - Tự do - Hạnh phúc";
pub(crate) const VI_3: &str = "Hà Nội, ngày 28 tháng 11 năm 2026";

/// File một trang chỉ có chữ, để dùng làm "ảnh chụp".
pub(crate) fn make_source(
    pdfium: &'static Pdfium,
    dir: &TestDir,
    name: &str,
    lines: &[Line],
) -> PathBuf {
    let (mut doc, font) = new_doc(pdfium);
    add_text_page(&mut doc, font, lines);
    let p = dir.join(name);
    doc.save_to_file(&p).unwrap();
    p
}

fn opts() -> ReadOptions {
    ReadOptions::default()
}

#[test]
fn text_layer_pages_are_read_without_ocr_and_keep_vietnamese() {
    let Some(pdfium) = pdfium() else { return };
    let dir = TestDir::new("ocr-real-text");
    let (mut doc, font) = new_doc(pdfium);
    add_text_page(
        &mut doc,
        font,
        &[
            (60.0, 780.0, 14.0, VI_1),
            (60.0, 760.0, 14.0, VI_2),
            (60.0, 740.0, 12.0, VI_3),
        ],
    );
    // Tên file có dấu tiếng Việt và dấu cách.
    let path = dir.join("Tài liệu số 1.pdf");
    doc.save_to_file(&path).unwrap();
    drop(doc);
    let before = std::fs::read(&path).unwrap();

    let src = PdfiumDocument::open_with(pdfium, &path).unwrap();
    assert_eq!(src.page_count(), 1);
    let r = read_pdf(&src, None, &opts(), &CancelToken::new(), &mut |_| {}).unwrap();
    let p = &r.pages[0];
    assert_eq!(p.method, PageMethod::TextLayer, "{}", p.reason);
    assert!(p.error.is_none());
    let lines: Vec<&str> = p.text.lines().collect();
    assert_eq!(lines, [VI_1, VI_2, VI_3], "{}", p.text);
    // Không sửa file gốc.
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn two_columns_table_and_numbered_list_keep_reading_order() {
    let Some(pdfium) = pdfium() else { return };
    let dir = TestDir::new("ocr-real-layout");
    let (mut doc, font) = new_doc(pdfium);
    let mut lines: Vec<Line> = vec![(60.0, 800.0, 14.0, "BẢN TIN HÀNG TUẦN CỦA CÔNG TY")];
    let left = [
        "Cột trái dòng một có chữ dài",
        "Cột trái dòng hai có chữ dài",
        "Cột trái dòng ba có chữ dài",
    ];
    let right = [
        "Cột phải dòng một có chữ dài",
        "Cột phải dòng hai có chữ dài",
        "Cột phải dòng ba có chữ dài",
    ];
    for (i, (l, r)) in left.iter().zip(right.iter()).enumerate() {
        let y = 770.0 - i as f32 * 14.0;
        lines.push((60.0, y, 11.0, l));
        lines.push((320.0, y, 11.0, r));
    }
    add_text_page(&mut doc, font, &lines);

    let table = [
        ["STT", "Tên hàng", "Số lượng", "Đơn giá"],
        ["1", "Bút bi", "10", "5.000"],
        ["2", "Vở kẻ ngang", "3", "12.000"],
    ];
    let mut t: Vec<Line> = Vec::new();
    for (r, row) in table.iter().enumerate() {
        for (c, cell) in row.iter().enumerate() {
            t.push((60.0 + c as f32 * 120.0, 700.0 - r as f32 * 22.0, 11.0, cell));
        }
    }
    add_text_page(&mut doc, font, &t);

    let items = [
        "Mở máy và đăng nhập vào tài khoản",
        "Chọn mục Cài đặt",
        "Bấm Lưu để hoàn tất",
    ];
    let nums = ["1.", "2.", "3."];
    let mut l: Vec<Line> = Vec::new();
    for i in 0..3 {
        let y = 700.0 - i as f32 * 16.0;
        l.push((60.0, y, 11.0, nums[i]));
        l.push((85.0, y, 11.0, items[i]));
    }
    add_text_page(&mut doc, font, &l);
    let path = dir.join("bo-cuc.pdf");
    doc.save_to_file(&path).unwrap();
    drop(doc);

    let src = PdfiumDocument::open_with(pdfium, &path).unwrap();
    let r = read_pdf(&src, None, &opts(), &CancelToken::new(), &mut |_| {}).unwrap();

    let cols = &r.pages[0].text;
    assert!(cols.starts_with("BẢN TIN"), "{cols}");
    assert!(
        cols.find("Cột trái dòng ba").unwrap() < cols.find("Cột phải dòng một").unwrap(),
        "{cols}"
    );

    let tab = &r.pages[1].text;
    assert_eq!(
        tab.lines().collect::<Vec<_>>(),
        [
            "STT\tTên hàng\tSố lượng\tĐơn giá",
            "1\tBút bi\t10\t5.000",
            "2\tVở kẻ ngang\t3\t12.000"
        ],
        "{tab}"
    );

    let list: Vec<&str> = r.pages[2].text.lines().collect();
    assert_eq!(list.len(), 3, "{}", r.pages[2].text);
    for (i, line) in list.iter().enumerate() {
        assert!(line.starts_with(nums[i]), "{line}");
        assert!(line.ends_with(items[i]), "{line}");
    }
}

#[test]
fn legacy_encoded_text_is_detected_as_garbled() {
    let Some(pdfium) = pdfium() else { return };
    let dir = TestDir::new("ocr-real-garbled");
    let mut doc = pdfium.create_new_pdf().unwrap();
    let helv = doc.fonts_mut().helvetica();
    // "Trường đại học Quốc gia Hà Nội" gõ bảng mã TCVN3 nhưng hiện bằng font thường.
    add_text_page(
        &mut doc,
        helv,
        &[(
            60.0,
            780.0,
            14.0,
            "Tr\u{AD}êng ®¹i häc Quèc gia Hµ Néi ¸ ¹ µ",
        )],
    );
    let path = dir.join("loi-dau.pdf");
    doc.save_to_file(&path).unwrap();
    drop(doc);
    let src = PdfiumDocument::open_with(pdfium, &path).unwrap();
    let d = super::classify::decide(&src.page(0).unwrap());
    assert_eq!(d.method, PageMethod::FullOcr, "{}", d.reason);
    assert!(d.reason.contains("lỗi font"), "{}", d.reason);
}

#[test]
fn corrupt_file_is_rejected_cleanly() {
    let Some(pdfium) = pdfium() else { return };
    let dir = TestDir::new("ocr-real-corrupt");
    let p = dir.join("hong.pdf");
    std::fs::write(&p, b"%PDF-1.7\nkhong phai pdf").unwrap();
    let e = PdfiumDocument::open_with(pdfium, &p).err().unwrap();
    assert!(e.contains("hỏng") || e.contains("Không mở được"), "{e}");
}

/// Tỉ lệ từ của `expected` tìm thấy trong `got` (không phân biệt hoa thường).
fn word_hit_ratio(expected: &str, got: &str) -> f32 {
    let g = got.to_lowercase();
    let words: Vec<String> = expected
        .split_whitespace()
        .map(str::to_lowercase)
        .filter(|w| w.len() > 1)
        .collect();
    words.iter().filter(|w| g.contains(w.as_str())).count() as f32 / words.len().max(1) as f32
}

#[test]
fn scanned_and_mixed_pages_are_ocred_without_duplicates() {
    let Some(pdfium) = pdfium() else { return };
    let Some((exe, data)) = tesseract_paths() else {
        return;
    };
    let dir = TestDir::new("ocr-real-scan");
    let scan_src = make_source(
        pdfium,
        &dir,
        "nguon-scan.pdf",
        &[
            (60.0, 780.0, 20.0, VI_1),
            (60.0, 750.0, 20.0, VI_2),
            (60.0, 720.0, 18.0, VI_3),
        ],
    );
    let photo_src = make_source(
        pdfium,
        &dir,
        "nguon-anh.pdf",
        &[
            (40.0, 800.0, 28.0, "HÓA ĐƠN SỐ 12345"),
            (40.0, 760.0, 28.0, "Tổng tiền 250.000 đồng"),
        ],
    );

    let (mut doc, font) = new_doc(pdfium);
    // Trang 1: scan cả trang.
    add_image_of(
        pdfium,
        &mut doc,
        &scan_src,
        (0.0, 0.0, 595.0, 842.0),
        &[],
        None,
    );
    // Trang 2: chữ thật ở trên + ảnh chụp hóa đơn ở dưới (phần trên của ảnh có chữ).
    add_image_of(
        pdfium,
        &mut doc,
        &photo_src,
        (40.0, 100.0, 400.0, 100.0 + 360.0 * 842.0 / 595.0),
        &[(
            60.0,
            800.0,
            12.0,
            "Đoạn chữ thật ở đầu trang, có sẵn trong file PDF này.",
        )],
        Some(font),
    );
    let path = dir.join("lan-lon.pdf");
    doc.save_to_file(&path).unwrap();
    drop(doc);

    let runner = SystemProcessRunner;
    let mut t = Tesseract::new(&runner, &exe);
    t.tessdata = data;
    let src = PdfiumDocument::open_with(pdfium, &path).unwrap();
    let r = read_pdf(
        &src,
        Some(&t as &dyn OcrEngine),
        &opts(),
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap();

    for p in &r.pages {
        eprintln!(
            "--- Trang {} ({}; {}): {:?}\n{}",
            p.number,
            p.method.title(),
            p.reason,
            p.ocr_confidence,
            p.text
        );
    }
    let p1 = &r.pages[0];
    assert_eq!(p1.method, PageMethod::FullOcr, "{}", p1.reason);
    assert!(p1.error.is_none(), "{:?}", p1.error);
    let expected = format!("{VI_1} {VI_2} {VI_3}");
    let hit = word_hit_ratio(&expected, &p1.text);
    assert!(hit >= 0.7, "OCR chỉ khớp {hit}: {}", p1.text);
    assert!(
        p1.ocr_confidence.unwrap_or(0.0) > 50.0,
        "{:?}",
        p1.ocr_confidence
    );

    let p2 = &r.pages[1];
    assert_eq!(
        p2.method,
        PageMethod::TextLayerPlusImageOcr,
        "{}",
        p2.reason
    );
    assert!(p2.error.is_none(), "{:?}", p2.error);
    assert_eq!(p2.text.matches("Đoạn chữ thật").count(), 1, "{}", p2.text);
    assert!(p2.text.contains("12345"), "{}", p2.text);
    assert!(p2.text.contains("250.000"), "{}", p2.text);
    assert!(
        p2.text.find("Đoạn chữ thật").unwrap() < p2.text.find("12345").unwrap(),
        "{}",
        p2.text
    );

    // OCR lại trang 2 với bố cục "một khối": cả trang thành OCR, chữ thật vẫn có (một lần).
    let mut r2 = r.clone();
    let o = ReadOptions {
        layout: OcrLayout::Block,
        ..opts()
    };
    reocr_pages(
        &src,
        &t,
        &mut r2,
        &[2],
        &o,
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(r2.pages[1].method, PageMethod::FullOcr);
    assert!(r2.pages[1].forced_ocr);
    assert_eq!(r2.pages[0], r.pages[0]);
    assert!(r2.pages[1].text.contains("12345"), "{}", r2.pages[1].text);
}

#[test]
fn stopping_mid_run_cleans_temp_files() {
    let Some(pdfium) = pdfium() else { return };
    let Some((exe, data)) = tesseract_paths() else {
        return;
    };
    let dir = TestDir::new("ocr-real-cancel");
    let src_pdf = make_source(pdfium, &dir, "nguon.pdf", &[(60.0, 780.0, 20.0, VI_1)]);
    let (mut doc, _font) = new_doc(pdfium);
    for _ in 0..3 {
        add_image_of(
            pdfium,
            &mut doc,
            &src_pdf,
            (0.0, 0.0, 595.0, 842.0),
            &[],
            None,
        );
    }
    let path = dir.join("ba-trang-scan.pdf");
    doc.save_to_file(&path).unwrap();
    drop(doc);
    let runner = SystemProcessRunner;
    let mut t = Tesseract::new(&runner, &exe);
    t.tessdata = data;
    let src = PdfiumDocument::open_with(pdfium, &path).unwrap();
    let cancel = CancelToken::new();
    let c2 = cancel.clone();
    let temp_root = dir.join("tam");
    std::fs::create_dir(&temp_root).unwrap();
    let o = ReadOptions {
        temp_root: Some(temp_root.clone()),
        ..opts()
    };
    let e = read_pdf(&src, Some(&t as &dyn OcrEngine), &o, &cancel, &mut |m| {
        if m.contains("2/3") {
            c2.cancel();
        }
    })
    .unwrap_err();
    assert_eq!(e, crate::framework::Error::Cancelled);
    let left: Vec<_> = std::fs::read_dir(&temp_root).unwrap().collect();
    assert!(left.is_empty(), "còn file tạm: {left:?}");
}
