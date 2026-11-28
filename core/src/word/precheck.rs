//! Xem trước file PDF (CHỈ ĐỌC) để cảnh báo trước khi chuyển sang Word: trang scan, trang lẫn
//! ảnh chứa chữ, chữ lỗi font/dấu, nhiều cột, bảng, file nhiều trang.
//! Dùng lại quy tắc nhận diện trang của module Đọc chữ PDF (`ocr::classify`, `ocr::layout`).
//! Đây là quy tắc ĐOÁN: không có cảnh báo không có nghĩa là Word chắc chắn chuyển đẹp.

use crate::framework::{CancelToken, Error};
use crate::ocr::classify::{PageMethod, decide, garble_stats};
use crate::ocr::layout::{LayoutShape, chars_to_items, layout_shape, layout_text};
use crate::ocr::pdfium::PdfSource;

/// Thông tin một trang PDF.
#[derive(Debug, Clone, PartialEq)]
pub struct PageInfo {
    /// Số trang, đếm từ 1.
    pub number: usize,
    pub method: PageMethod,
    pub reason: String,
    /// Chữ có sẵn của trang (theo thứ tự đọc). Trống nếu trang không có lớp chữ.
    pub text: String,
    pub shape: LayoutShape,
    /// Lớp chữ lỗi font/dấu.
    pub garbled: bool,
    /// Trang không có chữ lẫn ảnh (trống, hoặc chữ vẽ thành hình).
    pub blank: bool,
    /// Lỗi khi đọc trang (khi đó các trường khác để trống).
    pub error: Option<String>,
}

impl PageInfo {
    /// Có so được chữ của trang này không (trang lấy được lớp chữ thật, không lỗi font).
    pub fn text_checkable(&self) -> bool {
        self.error.is_none()
            && !self.garbled
            && matches!(
                self.method,
                PageMethod::TextLayer | PageMethod::TextLayerPlusImageOcr
            )
    }
}

/// Đọc từng trang: cách đọc, chữ có sẵn, hình dạng bố cục.
pub fn analyze(src: &dyn PdfSource, cancel: &CancelToken) -> Result<Vec<PageInfo>, Error> {
    let mut out = Vec::new();
    for i in 0..src.page_count() {
        cancel.check()?;
        let number = i + 1;
        match src.page(i) {
            Ok(data) => {
                let d = decide(&data);
                let garbled = garble_stats(data.chars.iter()).is_garbled();
                let blank =
                    data.images.is_empty() && data.chars.iter().all(|c| c.ch.is_whitespace());
                let items = chars_to_items(data.chars.iter().filter(|c| !c.invisible));
                out.push(PageInfo {
                    number,
                    method: d.method,
                    reason: d.reason,
                    text: layout_text(&items),
                    shape: layout_shape(&items),
                    garbled,
                    blank,
                    error: None,
                });
            }
            Err(e) => out.push(PageInfo {
                number,
                method: PageMethod::FullOcr,
                reason: String::new(),
                text: String::new(),
                shape: LayoutShape::default(),
                garbled: false,
                blank: false,
                error: Some(e),
            }),
        }
    }
    Ok(out)
}

/// Loại cảnh báo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarningKind {
    /// Trang scan / chỉ có ảnh: Word giữ dạng ảnh, không sửa chữ được.
    Scanned,
    /// Trang scan có lớp chữ ẩn do phần mềm OCR khác tạo.
    HiddenOcrLayer,
    /// Trang có chữ và có ảnh có thể chứa chữ.
    ImageWithText,
    /// Chữ lỗi font/dấu (TCVN3, VNI...).
    GarbledFont,
    /// Trang không có chữ (trống hoặc chữ vẽ thành hình).
    NoText,
    MultiColumn,
    Table,
    /// Không đọc được trang.
    Unreadable,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageWarning {
    pub page: usize,
    pub kind: WarningKind,
    pub text: String,
}

/// Kết quả xem trước.
#[derive(Debug, Clone, PartialEq)]
pub struct PreCheck {
    pub page_count: usize,
    pub warnings: Vec<PageWarning>,
    /// Cảnh báo chung (file nhiều trang...).
    pub general: Vec<String>,
}

/// File nhiều trang hơn thì nhắc có thể chạy lâu.
pub const MANY_PAGES: usize = 100;

impl PreCheck {
    pub fn from_pages(pages: &[PageInfo]) -> Self {
        let mut warnings = Vec::new();
        for p in pages {
            let mut add = |kind, text: String| {
                warnings.push(PageWarning {
                    page: p.number,
                    kind,
                    text,
                })
            };
            if let Some(e) = &p.error {
                add(
                    WarningKind::Unreadable,
                    format!("Không đọc được trang này: {e}"),
                );
                continue;
            }
            match p.method {
                _ if p.garbled => add(
                    WarningKind::GarbledFont,
                    format!("{}. Chữ sang Word có thể sai dấu.", p.reason),
                ),
                PageMethod::FullOcr if p.blank => add(
                    WarningKind::NoText,
                    format!("{}. Word không lấy được chữ ở trang này.", p.reason),
                ),
                PageMethod::FullOcr => add(
                    WarningKind::Scanned,
                    format!(
                        "{}. Word sẽ giữ trang này dạng ảnh, không sửa chữ được. Muốn lấy chữ hãy dùng Đọc chữ PDF.",
                        p.reason
                    ),
                ),
                PageMethod::ExistingOcrLayer => add(
                    WarningKind::HiddenOcrLayer,
                    format!(
                        "{}. Word có thể chỉ giữ ảnh hoặc lấy chữ OCR sai.",
                        p.reason
                    ),
                ),
                PageMethod::TextLayerPlusImageOcr => add(
                    WarningKind::ImageWithText,
                    "Trang có ảnh có thể chứa chữ. Chữ trong ảnh sẽ không sửa được trong Word."
                        .into(),
                ),
                PageMethod::TextLayer => {}
            }
            if p.shape.max_columns >= 2 {
                add(
                    WarningKind::MultiColumn,
                    format!(
                        "Trang có {} cột. Bố cục trong Word có thể bị lệch.",
                        p.shape.max_columns
                    ),
                );
            }
            if p.shape.tables > 0 {
                add(
                    WarningKind::Table,
                    "Trang có bảng. Bảng trong Word có thể bị lệch ô hoặc tách thành chữ thường."
                        .into(),
                );
            }
        }
        let mut general = Vec::new();
        if pages.len() > MANY_PAGES {
            general.push(format!(
                "File có {} trang, Word có thể chạy lâu.",
                pages.len()
            ));
        }
        Self {
            page_count: pages.len(),
            warnings,
            general,
        }
    }

    pub fn has_warnings(&self) -> bool {
        !self.warnings.is_empty() || !self.general.is_empty()
    }

    /// Các trang có cảnh báo loại `kind`.
    pub fn pages_with(&self, kind: WarningKind) -> Vec<usize> {
        self.warnings
            .iter()
            .filter(|w| w.kind == kind)
            .map(|w| w.page)
            .collect()
    }

    /// Tóm tắt cho người dùng. Không có cảnh báo cũng KHÔNG hứa "chắc chắn đẹp".
    pub fn summary(&self) -> String {
        if !self.has_warnings() {
            return format!(
                "{} trang. Không thấy dấu hiệu khó (trang scan, nhiều cột, bảng, lỗi font). Bố cục vẫn có thể lệch, hãy xem lại file sau khi chuyển.",
                self.page_count
            );
        }
        let mut parts = Vec::new();
        let named = [
            (WarningKind::Scanned, "trang scan"),
            (WarningKind::HiddenOcrLayer, "trang scan có lớp chữ ẩn"),
            (WarningKind::ImageWithText, "trang có ảnh chứa chữ"),
            (WarningKind::GarbledFont, "trang lỗi font/dấu"),
            (WarningKind::NoText, "trang không có chữ"),
            (WarningKind::MultiColumn, "trang nhiều cột"),
            (WarningKind::Table, "trang có bảng"),
            (WarningKind::Unreadable, "trang không đọc được"),
        ];
        for (kind, name) in named {
            let pages = self.pages_with(kind);
            if !pages.is_empty() {
                parts.push(format!("{name}: {}", page_list(&pages)));
            }
        }
        let mut s = format!(
            "{} trang. Cần chú ý: {}.",
            self.page_count,
            parts.join("; ")
        );
        for g in &self.general {
            s.push(' ');
            s.push_str(g);
        }
        s
    }
}

/// "1, 2, 5" hoặc "1, 2, 3, 4, 5... (12 trang)" khi dài.
pub(crate) fn page_list(pages: &[usize]) -> String {
    const SHOW: usize = 10;
    let shown: Vec<String> = pages.iter().take(SHOW).map(usize::to_string).collect();
    if pages.len() > SHOW {
        format!("{}... ({} trang)", shown.join(", "), pages.len())
    } else {
        shown.join(", ")
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    pub fn info(number: usize, method: PageMethod, text: &str) -> PageInfo {
        PageInfo {
            number,
            method,
            reason: String::new(),
            text: text.into(),
            shape: LayoutShape::default(),
            garbled: false,
            blank: false,
            error: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::info;
    use super::*;
    use crate::ocr::model::{PageData, Rect, TextChar};

    fn chars(text: &str, x: f32, y: f32) -> Vec<TextChar> {
        crate::ocr::layout::test_support::line_items(text, x, y)
            .into_iter()
            .map(|i| TextChar::plain(i.text.chars().next().unwrap(), i.rect))
            .collect()
    }

    struct FakePdf(Vec<Result<PageData, String>>);
    impl PdfSource for FakePdf {
        fn page_count(&self) -> usize {
            self.0.len()
        }
        fn page(&self, i: usize) -> Result<PageData, String> {
            self.0[i].clone()
        }
        fn render(
            &self,
            _: usize,
            _: u32,
            _: &std::path::Path,
        ) -> Result<crate::ocr::pdfium::Rendered, String> {
            Err("không dùng".into())
        }
    }

    fn page(chars: Vec<TextChar>, images: Vec<Rect>) -> PageData {
        PageData {
            width: 595.0,
            height: 842.0,
            rotation: 0,
            chars,
            images,
        }
    }

    #[test]
    fn plain_text_has_no_warning_but_no_promise() {
        let src = FakePdf(vec![Ok(page(
            chars(
                "Hà Nội, ngày 28 tháng 11 năm 2026 có nhiều chữ",
                50.0,
                700.0,
            ),
            vec![],
        ))]);
        let pages = analyze(&src, &CancelToken::new()).unwrap();
        assert!(pages[0].text.contains("Hà Nội"));
        assert!(pages[0].text_checkable());
        let p = PreCheck::from_pages(&pages);
        assert!(!p.has_warnings(), "{:?}", p.warnings);
        let s = p.summary();
        assert!(s.contains("Không thấy dấu hiệu khó"));
        assert!(s.contains("vẫn có thể lệch"));
        assert!(!s.contains("100%"));
    }

    #[test]
    fn scanned_mixed_garbled_and_blank_pages_are_warned() {
        let full = Rect::new(0.0, 0.0, 595.0, 842.0);
        let mut mixed = chars(
            "Phần chữ thật của trang có ảnh minh họa ở dưới",
            50.0,
            780.0,
        );
        mixed.extend(chars(
            "Dòng thứ hai của phần chữ thật trên trang",
            50.0,
            760.0,
        ));
        let src = FakePdf(vec![
            Ok(page(vec![], vec![full])),
            Ok(page(mixed, vec![Rect::new(50.0, 100.0, 545.0, 500.0)])),
            Ok(page(
                chars("Tr\u{AD}êng ®¹i häc Quèc gia Hµ Néi ¸ ¹ µ", 50.0, 700.0),
                vec![],
            )),
            Ok(page(vec![], vec![])),
            Err("hỏng".into()),
        ]);
        let pages = analyze(&src, &CancelToken::new()).unwrap();
        let p = PreCheck::from_pages(&pages);
        assert_eq!(p.pages_with(WarningKind::Scanned), [1]);
        assert_eq!(p.pages_with(WarningKind::ImageWithText), [2]);
        assert_eq!(p.pages_with(WarningKind::GarbledFont), [3]);
        assert_eq!(p.pages_with(WarningKind::NoText), [4]);
        assert_eq!(p.pages_with(WarningKind::Unreadable), [5]);
        assert!(!pages[0].text_checkable());
        assert!(pages[1].text_checkable());
        assert!(!pages[2].text_checkable());
        let s = p.summary();
        assert!(s.contains("trang scan: 1"), "{s}");
        assert!(s.contains("lỗi font/dấu: 3"), "{s}");
    }

    #[test]
    fn columns_and_tables_are_warned() {
        let mut two_cols = Vec::new();
        for i in 0..4 {
            let y = 700.0 - i as f32 * 14.0;
            two_cols.extend(chars("Cột trái có dòng chữ dài", 40.0, y));
            two_cols.extend(chars("Cột phải có dòng chữ dài", 330.0, y));
        }
        let mut table = Vec::new();
        for (r, row) in [
            ["STT", "Tên", "Số lượng"],
            ["1", "Bút", "10"],
            ["2", "Vở", "3"],
        ]
        .iter()
        .enumerate()
        {
            for (c, cell) in row.iter().enumerate() {
                table.extend(chars(
                    cell,
                    60.0 + c as f32 * 150.0,
                    700.0 - r as f32 * 14.0,
                ));
            }
        }
        let src = FakePdf(vec![Ok(page(two_cols, vec![])), Ok(page(table, vec![]))]);
        let p = PreCheck::from_pages(&analyze(&src, &CancelToken::new()).unwrap());
        assert_eq!(
            p.pages_with(WarningKind::MultiColumn),
            [1],
            "{:?}",
            p.warnings
        );
        assert_eq!(p.pages_with(WarningKind::Table), [2], "{:?}", p.warnings);
    }

    #[test]
    fn many_pages_and_cancel() {
        let pages: Vec<PageInfo> = (1..=101)
            .map(|n| info(n, PageMethod::TextLayer, "x"))
            .collect();
        let p = PreCheck::from_pages(&pages);
        assert!(p.general[0].contains("101 trang"));
        let c = CancelToken::new();
        c.cancel();
        let src = FakePdf(vec![Ok(page(vec![], vec![]))]);
        assert!(matches!(analyze(&src, &c), Err(Error::Cancelled)));
    }

    #[test]
    fn page_list_is_short() {
        assert_eq!(page_list(&[1, 2, 5]), "1, 2, 5");
        let many: Vec<usize> = (1..=12).collect();
        assert!(page_list(&many).ends_with("... (12 trang)"));
    }
}
