//! Xét từng trang PDF để chọn cách đọc: dùng lớp chữ có sẵn, OCR cả trang, hay dùng lớp chữ
//! và chỉ OCR các vùng ảnh. Cũng phát hiện chữ bị lỗi font/dấu (font TCVN3/VNI cũ, ký tự lạ...).
//! Đây là quy tắc ĐOÁN theo số liệu của trang, không đúng tuyệt đối; người dùng luôn có thể
//! chọn OCR lại từng trang.

use super::model::{PageData, Rect, TextChar};

/// Trang được đọc bằng cách nào.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageMethod {
    /// Lấy lớp chữ có sẵn.
    TextLayer,
    /// Lớp chữ ẩn có sẵn (file đã được OCR trước đó): dùng luôn.
    ExistingOcrLayer,
    /// Lấy lớp chữ có sẵn và OCR thêm các vùng ảnh không có chữ.
    TextLayerPlusImageOcr,
    /// OCR cả trang.
    FullOcr,
}

impl PageMethod {
    pub fn title(self) -> &'static str {
        match self {
            PageMethod::TextLayer => "Lấy chữ có sẵn",
            PageMethod::ExistingOcrLayer => "Lấy lớp chữ OCR có sẵn trong file",
            PageMethod::TextLayerPlusImageOcr => "Lấy chữ có sẵn + OCR vùng ảnh",
            PageMethod::FullOcr => "OCR cả trang",
        }
    }

    pub fn needs_ocr(self) -> bool {
        matches!(
            self,
            PageMethod::FullOcr | PageMethod::TextLayerPlusImageOcr
        )
    }
}

/// Quyết định cho một trang.
#[derive(Debug, Clone, PartialEq)]
pub struct PageDecision {
    pub method: PageMethod,
    /// Lý do, tiếng Việt dễ hiểu, hiện cho người dùng.
    pub reason: String,
    /// Các vùng ảnh cần OCR (chỉ khi `TextLayerPlusImageOcr`).
    pub ocr_regions: Vec<Rect>,
}

/// Số liệu về chữ lỗi.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GarbleStats {
    /// Số ký tự có nghĩa (không tính khoảng trắng).
    pub total: usize,
    /// Số ký tự đáng ngờ.
    pub bad: usize,
    /// Tên font kiểu cũ (TCVN3 `.Vn...`, VNI `VNI-...`) nếu có.
    pub legacy_font: Option<String>,
}

impl GarbleStats {
    pub fn ratio(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            self.bad as f32 / self.total as f32
        }
    }

    /// Lớp chữ có vẻ hỏng: font kiểu cũ, hoặc từ 10% ký tự đáng ngờ trở lên (ít nhất 3 ký tự).
    pub fn is_garbled(&self) -> bool {
        self.legacy_font.is_some() || (self.bad >= 3 && self.ratio() >= 0.10)
    }
}

/// Chữ cái Latin-1 có trong tiếng Việt (à á â ã è é ê ì í ò ó ô õ ù ú ý và chữ hoa).
const VIETNAMESE_LATIN1: &str = "ÀÁÂÃÈÉÊÌÍÒÓÔÕÙÚÝàáâãèéêìíòóôõùúý";
/// Ký hiệu Latin-1 hay gặp trong văn bản thật, không tính là đáng ngờ.
/// Không tính © ® « · µ vì bảng mã TCVN3 dùng chúng cho â đ ô ã à.
const COMMON_LATIN1: &str = "\u{a0}°±×÷»§¼½¾²³¢£¥¿¡";

/// Ký tự đáng ngờ: ký tự thay thế �, vùng riêng (PUA), ký tự điều khiển, và chữ Latin-1 không có
/// trong tiếng Việt (dấu hiệu bảng mã TCVN3 / VNI cũ, ví dụ "Tr­êng", "Tröôøng").
pub fn is_suspicious(c: char) -> bool {
    let u = c as u32;
    if c == '\u{FFFD}' || (0xE000..=0xF8FF).contains(&u) || (0xF0000..=0x10FFFF).contains(&u) {
        return true;
    }
    if c.is_control() && !matches!(c, '\t' | '\n' | '\r') {
        return true;
    }
    if (0xA0..=0xFF).contains(&u) {
        return !VIETNAMESE_LATIN1.contains(c) && !COMMON_LATIN1.contains(c);
    }
    false
}

/// Tên font gốc, bỏ tiền tố tập con kiểu `ABCDEF+`.
pub fn base_font_name(name: &str) -> &str {
    match name.split_once('+') {
        Some((prefix, rest))
            if prefix.len() == 6 && prefix.chars().all(|c| c.is_ascii_uppercase()) =>
        {
            rest
        }
        _ => name,
    }
}

/// Font tiếng Việt kiểu cũ (không phải Unicode): TCVN3 (`.VnTime`, `VnTimeH`...) hoặc VNI (`VNI-Times`).
pub fn is_legacy_vietnamese_font(name: &str) -> bool {
    let base = base_font_name(name).trim();
    let lower = base.to_ascii_lowercase();
    // TCVN3 (ABC): ".VnTime", ".VnArialH"...; đôi khi mất dấu chấm: "VnTime".
    let tcvn3 = (base.starts_with('.') && lower[1..].starts_with("vn"))
        || [
            "vntime",
            "vnarial",
            "vnhelvetins",
            "vnavant",
            "vncourier",
            "vnbook",
            "vnlinus",
        ]
        .iter()
        .any(|p| lower.starts_with(p));
    // VNI: "VNI-Times", "VNI Helve"...
    let vni = ["vni-", "vni ", "vni_"]
        .iter()
        .any(|p| lower.starts_with(p));
    tcvn3 || vni
}

/// Dấu gạch nối mềm (U+00AD) đứng riêng (cạnh khoảng trắng hoặc đầu/cuối) là dấu gạch "-" thật:
/// nhiều font (Arial...) dùng chung một hình cho "-" và U+00AD nên PDF ghi nhầm (kiểm chứng trên
/// CI Windows). U+00AD nằm giữa chữ (kiểu TCVN3 "Tr­êng") thì giữ nguyên để còn nhận ra lỗi bảng mã.
pub fn fix_lone_soft_hyphens(chars: &mut [TextChar]) {
    let n = chars.len();
    for i in 0..n {
        if chars[i].ch != '\u{AD}' {
            continue;
        }
        let prev_space = i == 0 || chars[i - 1].ch.is_whitespace();
        let next_space = i + 1 >= n || chars[i + 1].ch.is_whitespace();
        if prev_space || next_space {
            chars[i].ch = '-';
        }
    }
}

pub fn garble_stats<'a>(chars: impl IntoIterator<Item = &'a TextChar>) -> GarbleStats {
    let mut s = GarbleStats::default();
    for c in chars {
        if c.ch.is_whitespace() {
            continue;
        }
        s.total += 1;
        if c.map_error || is_suspicious(c.ch) {
            s.bad += 1;
        }
        if s.legacy_font.is_none() && !c.font.is_empty() && is_legacy_vietnamese_font(&c.font) {
            s.legacy_font = Some(base_font_name(&c.font).to_string());
        }
    }
    s
}

/// Phần diện tích trang bị ảnh che (0..1). Ảnh chồng nhau được tính gần đúng bằng lưới 50x50.
pub fn image_coverage(page: &PageData) -> f32 {
    let pr = page.page_rect();
    if pr.area() <= 0.0 || page.images.is_empty() {
        return 0.0;
    }
    let clipped: Vec<Rect> = page.images.iter().filter_map(|r| r.clip(&pr)).collect();
    const N: usize = 50;
    let (cw, ch) = (pr.width() / N as f32, pr.height() / N as f32);
    let mut covered = 0usize;
    for i in 0..N {
        for j in 0..N {
            let x = (i as f32 + 0.5) * cw;
            let y = (j as f32 + 0.5) * ch;
            if clipped.iter().any(|r| r.contains_point(x, y)) {
                covered += 1;
            }
        }
    }
    covered as f32 / (N * N) as f32
}

/// Số ký tự có nghĩa (không phải khoảng trắng) có tâm nằm trong `r`.
fn chars_inside(chars: &[TextChar], r: &Rect) -> usize {
    chars
        .iter()
        .filter(|c| !c.ch.is_whitespace())
        .filter(|c| {
            let (x, y) = c.rect.center();
            r.contains_point(x, y)
        })
        .count()
}

/// Ngưỡng: ảnh nhỏ hơn 2% trang hoặc cạnh dưới 36 pt (nửa inch) thì bỏ qua (biểu tượng, đường kẻ).
const MIN_REGION_FRACTION: f32 = 0.02;
const MIN_REGION_SIDE: f32 = 36.0;
/// Trang có ít hơn số ký tự này mà ảnh phủ từ 50% trở lên thì coi như trang scan.
const SCAN_MAX_CHARS: usize = 30;

fn pct(x: f32) -> u32 {
    (x * 100.0).round() as u32
}

/// Chọn cách đọc cho một trang.
pub fn decide(page: &PageData) -> PageDecision {
    let visible: Vec<&TextChar> = page
        .chars
        .iter()
        .filter(|c| !c.invisible && !c.ch.is_whitespace())
        .collect();
    let invisible = page
        .chars
        .iter()
        .filter(|c| c.invisible && !c.ch.is_whitespace())
        .count();
    let total = visible.len() + invisible;
    let coverage = image_coverage(page);

    if total == 0 {
        let reason = if page.images.is_empty() {
            "Trang không có lớp chữ (có thể chữ được vẽ thành hình, hoặc trang trống)".to_string()
        } else {
            format!(
                "Trang không có lớp chữ, ảnh phủ {}% trang (trang scan)",
                pct(coverage)
            )
        };
        return PageDecision {
            method: PageMethod::FullOcr,
            reason,
            ocr_regions: vec![],
        };
    }

    let g = garble_stats(page.chars.iter());
    if g.is_garbled() {
        let reason = match &g.legacy_font {
            Some(f) => format!(
                "Lớp chữ dùng font tiếng Việt kiểu cũ \"{f}\" (không phải Unicode), lấy ra sẽ lỗi dấu"
            ),
            None => format!(
                "Lớp chữ có dấu hiệu lỗi font/dấu: {} trên {} ký tự ({}%) là ký tự lạ",
                g.bad,
                g.total,
                pct(g.ratio())
            ),
        };
        return PageDecision {
            method: PageMethod::FullOcr,
            reason,
            ocr_regions: vec![],
        };
    }

    if invisible * 10 >= total * 8 && coverage >= 0.5 {
        return PageDecision {
            method: PageMethod::ExistingOcrLayer,
            reason: format!(
                "Trang scan đã có lớp chữ ẩn ({invisible} ký tự) do phần mềm OCR khác tạo; có thể chọn OCR lại nếu chữ sai"
            ),
            ocr_regions: vec![],
        };
    }

    if visible.len() < SCAN_MAX_CHARS && coverage >= 0.5 {
        return PageDecision {
            method: PageMethod::FullOcr,
            reason: format!(
                "Gần như chỉ có ảnh: ảnh phủ {}% trang, lớp chữ chỉ có {} ký tự",
                pct(coverage),
                visible.len()
            ),
            ocr_regions: vec![],
        };
    }

    let pr = page.page_rect();
    let page_area = pr.area().max(1.0);
    let mut regions: Vec<Rect> = Vec::new();
    for img in &page.images {
        let Some(r) = img.clip(&pr) else { continue };
        if r.area() < MIN_REGION_FRACTION * page_area
            || r.width() < MIN_REGION_SIDE
            || r.height() < MIN_REGION_SIDE
        {
            continue;
        }
        // Ảnh đã có chữ đè lên (chữ thật hoặc lớp chữ ẩn) thì không OCR, tránh lặp chữ.
        if chars_inside(&page.chars, &r) > 3 {
            continue;
        }
        if !regions
            .iter()
            .any(|x| x.intersection_area(&r) >= 0.9 * r.area())
        {
            regions.push(r);
        }
    }

    if regions.is_empty() {
        PageDecision {
            method: PageMethod::TextLayer,
            reason: format!("Trang có lớp chữ sạch ({} ký tự)", visible.len()),
            ocr_regions: vec![],
        }
    } else {
        PageDecision {
            method: PageMethod::TextLayerPlusImageOcr,
            reason: format!(
                "Trang có lớp chữ ({} ký tự) và {} ảnh không có chữ đè lên; OCR thêm các ảnh này",
                visible.len(),
                regions.len()
            ),
            ocr_regions: regions,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, x: f32, y: f32) -> Vec<TextChar> {
        text.chars()
            .enumerate()
            .map(|(i, ch)| {
                TextChar::plain(
                    ch,
                    Rect::new(x + i as f32 * 6.0, y, x + i as f32 * 6.0 + 5.0, y + 10.0),
                )
            })
            .collect()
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

    const BODY: &str = "Hôm nay trời đẹp, chúng tôi đi học ở trường Nguyễn Trãi.";

    #[test]
    fn text_page_uses_text_layer() {
        let d = decide(&page(line(BODY, 50.0, 700.0), vec![]));
        assert_eq!(d.method, PageMethod::TextLayer);
        assert!(d.reason.contains("sạch"));
    }

    #[test]
    fn scanned_page_is_ocr() {
        let d = decide(&page(vec![], vec![Rect::new(0.0, 0.0, 595.0, 842.0)]));
        assert_eq!(d.method, PageMethod::FullOcr);
        assert!(d.reason.contains("scan"), "{}", d.reason);
        // Không có gì cả (chữ vẽ thành hình) vẫn OCR, không bỏ qua.
        assert_eq!(decide(&page(vec![], vec![])).method, PageMethod::FullOcr);
    }

    #[test]
    fn scan_with_small_stamp_text_is_ocr() {
        let d = decide(&page(
            line("Trang 1", 50.0, 20.0),
            vec![Rect::new(0.0, 0.0, 595.0, 842.0)],
        ));
        assert_eq!(d.method, PageMethod::FullOcr);
        assert!(d.reason.contains("Gần như chỉ có ảnh"));
    }

    #[test]
    fn mixed_page_ocrs_only_images_without_text_on_top() {
        let mut chars = line(BODY, 50.0, 780.0);
        // Ảnh 1: không có chữ đè -> OCR. Ảnh 2: có chú thích đè lên -> không OCR.
        let img1 = Rect::new(50.0, 400.0, 300.0, 600.0);
        let img2 = Rect::new(320.0, 400.0, 545.0, 600.0);
        chars.extend(line("Chú thích ảnh hai", 330.0, 500.0));
        // Biểu tượng nhỏ: bỏ qua.
        let icon = Rect::new(10.0, 10.0, 30.0, 30.0);
        let d = decide(&page(chars, vec![img1, img2, icon]));
        assert_eq!(d.method, PageMethod::TextLayerPlusImageOcr);
        assert_eq!(d.ocr_regions, vec![img1]);
    }

    #[test]
    fn existing_invisible_ocr_layer_is_reused() {
        let mut chars = line(BODY, 50.0, 700.0);
        for c in &mut chars {
            c.invisible = true;
        }
        let d = decide(&page(chars, vec![Rect::new(0.0, 0.0, 595.0, 842.0)]));
        assert_eq!(d.method, PageMethod::ExistingOcrLayer);
    }

    #[test]
    fn tcvn3_and_vni_text_is_garbled() {
        // "Trường đại học" gõ bằng TCVN3 hiện ra thành các ký tự Latin-1 lạ.
        let tcvn3 = line("Tr\u{AD}êng ®¹i häc Quèc gia Hµ Néi", 50.0, 700.0);
        let d = decide(&page(tcvn3, vec![]));
        assert_eq!(d.method, PageMethod::FullOcr);
        assert!(d.reason.contains("lỗi font"), "{}", d.reason);

        let vni = line("Tröôøng ñaïi hoïc Quoác gia", 50.0, 700.0);
        assert_eq!(decide(&page(vni, vec![])).method, PageMethod::FullOcr);
    }

    #[test]
    fn legacy_font_name_is_garbled_even_if_chars_look_ascii() {
        let mut chars = line("Truong dai hoc", 50.0, 700.0);
        for c in &mut chars {
            c.font = "ABCDEF+.VnTime".into();
        }
        let d = decide(&page(chars, vec![]));
        assert_eq!(d.method, PageMethod::FullOcr);
        assert!(d.reason.contains(".VnTime"), "{}", d.reason);
        assert!(is_legacy_vietnamese_font("VNI-Times"));
        assert!(is_legacy_vietnamese_font(".VnArialH"));
        assert!(!is_legacy_vietnamese_font("ArialMT"));
        assert!(!is_legacy_vietnamese_font("Verdana"));
        assert!(!is_legacy_vietnamese_font("TimesNewRomanPSMT"));
    }

    #[test]
    fn pua_replacement_and_map_errors_are_garbled() {
        let d = decide(&page(
            line("\u{E001}\u{E002}\u{E003}\u{E004}abc", 50.0, 700.0),
            vec![],
        ));
        assert_eq!(d.method, PageMethod::FullOcr);
        let d = decide(&page(line("���� chữ", 50.0, 700.0), vec![]));
        assert_eq!(d.method, PageMethod::FullOcr);
        let mut chars = line("abcdefghij", 50.0, 700.0);
        for c in chars.iter_mut().take(4) {
            c.map_error = true;
        }
        assert_eq!(decide(&page(chars, vec![])).method, PageMethod::FullOcr);
    }

    #[test]
    fn real_vietnamese_and_few_symbols_are_not_garbled() {
        let t = "Giá 25.000 đ, nhiệt độ 30°C, © 2024 Công ty « Ánh Dương », Đà Nẵng, Huế, Cần Thơ.";
        let g = garble_stats(line(t, 0.0, 0.0).iter());
        assert!(g.bad <= 2, "{g:?}");
        assert!(!g.is_garbled());
        // Một chữ "für" lẻ trong văn bản dài không bị coi là lỗi.
        let long = format!("{BODY} {BODY} für {BODY}");
        assert!(!garble_stats(line(&long, 0.0, 0.0).iter()).is_garbled());
    }

    #[test]
    fn lone_soft_hyphen_becomes_dash_but_mid_word_stays() {
        let mut cs = line("Độc lập \u{AD} Tự do Tr\u{AD}êng \u{AD}", 0.0, 0.0);
        fix_lone_soft_hyphens(&mut cs);
        let t: String = cs.iter().map(|c| c.ch).collect();
        assert_eq!(t, "Độc lập - Tự do Tr\u{AD}êng -");
    }

    #[test]
    fn coverage_counts_overlaps_once() {
        let half = Rect::new(0.0, 0.0, 595.0, 421.0);
        let p = page(vec![], vec![half, half]);
        let c = image_coverage(&p);
        assert!((c - 0.5).abs() < 0.03, "{c}");
        assert_eq!(base_font_name("ABCDEF+Arial"), "Arial");
        assert_eq!(base_font_name("Arial+Bold"), "Arial+Bold");
    }
}
