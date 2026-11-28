//! Dữ liệu chung: hình chữ nhật trên trang, ký tự của lớp chữ, chữ đọc được bằng OCR.
//! Tọa độ trang tính bằng point (1/72 inch), gốc ở góc dưới bên trái, trục y hướng lên (như PDF).

/// Hình chữ nhật trên trang (point). Luôn giữ `x0 <= x1`, `y0 <= y1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    pub fn new(xa: f32, ya: f32, xb: f32, yb: f32) -> Self {
        Self {
            x0: xa.min(xb),
            y0: ya.min(yb),
            x1: xa.max(xb),
            y1: ya.max(yb),
        }
    }

    pub fn width(&self) -> f32 {
        self.x1 - self.x0
    }

    pub fn height(&self) -> f32 {
        self.y1 - self.y0
    }

    pub fn area(&self) -> f32 {
        self.width().max(0.0) * self.height().max(0.0)
    }

    pub fn center(&self) -> (f32, f32) {
        ((self.x0 + self.x1) / 2.0, (self.y0 + self.y1) / 2.0)
    }

    pub fn contains_point(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x <= self.x1 && y >= self.y0 && y <= self.y1
    }

    /// Diện tích phần chung.
    pub fn intersection_area(&self, o: &Rect) -> f32 {
        let w = self.x1.min(o.x1) - self.x0.max(o.x0);
        let h = self.y1.min(o.y1) - self.y0.max(o.y0);
        if w <= 0.0 || h <= 0.0 { 0.0 } else { w * h }
    }

    /// Cắt cho nằm trong `o`. `None` nếu không có phần chung.
    pub fn clip(&self, o: &Rect) -> Option<Rect> {
        let r = Rect {
            x0: self.x0.max(o.x0),
            y0: self.y0.max(o.y0),
            x1: self.x1.min(o.x1),
            y1: self.y1.min(o.y1),
        };
        (r.x0 < r.x1 && r.y0 < r.y1).then_some(r)
    }

    pub fn union(&self, o: &Rect) -> Rect {
        Rect {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }
}

/// Một ký tự trong lớp chữ có sẵn của PDF.
#[derive(Debug, Clone, PartialEq)]
pub struct TextChar {
    pub ch: char,
    pub rect: Rect,
    /// Tên font (đã bỏ tiền tố tập con kiểu `ABCDEF+`).
    pub font: String,
    /// Chữ ẩn (chế độ vẽ "invisible"): thường là lớp chữ do một phần mềm OCR khác thêm vào.
    pub invisible: bool,
    /// PDFium báo không đổi được ký tự này sang Unicode (thiếu bảng ToUnicode...).
    pub map_error: bool,
}

impl TextChar {
    /// Ký tự thường, dùng trong test.
    pub fn plain(ch: char, rect: Rect) -> Self {
        Self {
            ch,
            rect,
            font: String::new(),
            invisible: false,
            map_error: false,
        }
    }
}

/// Thông tin một trang PDF cần để quyết định cách đọc.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PageData {
    pub width: f32,
    pub height: f32,
    /// Góc xoay khi hiển thị (0, 90, 180, 270).
    pub rotation: u16,
    pub chars: Vec<TextChar>,
    /// Vị trí các ảnh trên trang.
    pub images: Vec<Rect>,
}

impl PageData {
    pub fn page_rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.width, self.height)
    }
}

/// Một chữ do OCR đọc được. Tọa độ tính bằng điểm ảnh của ảnh đưa vào OCR
/// (gốc ở góc trên bên trái, y hướng xuống), giống đầu ra TSV của Tesseract.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrWord {
    pub text: String,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    /// Độ tin cậy 0..100 do Tesseract báo.
    pub conf: f32,
    /// Khối / đoạn / dòng theo Tesseract, để giữ thứ tự đọc của Tesseract.
    pub block: u32,
    pub par: u32,
    pub line: u32,
}

/// Đổi tọa độ điểm ảnh của ảnh trang sang tọa độ trang (point), kể cả khi trang bị xoay.
/// `page = (a*px + b*py + c, d*px + e*py + f)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PixelToPage {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl PixelToPage {
    /// Trang không xoay, vẽ với `scale` điểm ảnh mỗi point, gốc trang (0,0), cao `page_height`.
    pub fn simple(scale: f32, page_height: f32) -> Self {
        Self {
            a: 1.0 / scale,
            b: 0.0,
            c: 0.0,
            d: 0.0,
            e: -1.0 / scale,
            f: page_height,
        }
    }

    /// Dựng từ ba điểm đã đổi sẵn: (0,0), (w,0), (0,h) trong ảnh.
    pub fn from_corners(w: f32, h: f32, p00: (f32, f32), pw0: (f32, f32), p0h: (f32, f32)) -> Self {
        let w = w.max(1.0);
        let h = h.max(1.0);
        Self {
            a: (pw0.0 - p00.0) / w,
            b: (p0h.0 - p00.0) / h,
            c: p00.0,
            d: (pw0.1 - p00.1) / w,
            e: (p0h.1 - p00.1) / h,
            f: p00.1,
        }
    }

    pub fn point(&self, px: f32, py: f32) -> (f32, f32) {
        (
            self.a * px + self.b * py + self.c,
            self.d * px + self.e * py + self.f,
        )
    }

    /// Hình chữ nhật của một chữ OCR trên trang.
    pub fn word_rect(&self, w: &OcrWord) -> Rect {
        let (xa, ya) = self.point(w.left, w.top);
        let (xb, yb) = self.point(w.left + w.width, w.top + w.height);
        Rect::new(xa, ya, xb, yb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_math() {
        let a = Rect::new(10.0, 10.0, 0.0, 0.0);
        assert_eq!(
            a,
            Rect {
                x0: 0.0,
                y0: 0.0,
                x1: 10.0,
                y1: 10.0
            }
        );
        let b = Rect::new(5.0, 5.0, 15.0, 15.0);
        assert_eq!(a.intersection_area(&b), 25.0);
        assert_eq!(a.clip(&b), Some(Rect::new(5.0, 5.0, 10.0, 10.0)));
        assert_eq!(a.clip(&Rect::new(20.0, 20.0, 30.0, 30.0)), None);
        assert!(a.contains_point(10.0, 0.0));
        assert_eq!(a.union(&b).area(), 225.0);
    }

    #[test]
    fn pixel_to_page_simple_flips_y() {
        // A4 cao 842 pt, vẽ 2 điểm ảnh/pt.
        let m = PixelToPage::simple(2.0, 842.0);
        assert_eq!(m.point(0.0, 0.0), (0.0, 842.0));
        assert_eq!(m.point(200.0, 100.0), (100.0, 792.0));
        let w = OcrWord {
            text: "a".into(),
            left: 0.0,
            top: 0.0,
            width: 20.0,
            height: 10.0,
            conf: 90.0,
            block: 1,
            par: 1,
            line: 1,
        };
        assert_eq!(m.word_rect(&w), Rect::new(0.0, 837.0, 10.0, 842.0));
    }

    #[test]
    fn pixel_to_page_from_corners_matches_simple() {
        let s = PixelToPage::simple(2.0, 842.0);
        let c = PixelToPage::from_corners(
            1190.0,
            1684.0,
            s.point(0.0, 0.0),
            s.point(1190.0, 0.0),
            s.point(0.0, 1684.0),
        );
        let (x, y) = c.point(300.0, 400.0);
        let (ex, ey) = s.point(300.0, 400.0);
        assert!((x - ex).abs() < 1e-3 && (y - ey).abs() < 1e-3);
    }
}
