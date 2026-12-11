//! Đọc chữ từ PDF theo từng trang: lấy lớp chữ có sẵn trước, chỉ OCR trang scan / trang thiếu
//! chữ / trang lỗi font, hoặc chỉ OCR vùng ảnh của trang lẫn lộn (bỏ chữ OCR trùng chỗ với chữ
//! có sẵn để không lặp). Báo từng trang được đọc bằng cách nào và cho OCR lại từng trang.
//! Ảnh trang dựng ra thư mục tạm riêng của lần chạy, xóa khi xong, khi dừng và khi lỗi.
//! Chỉ ĐỌC file; không sửa file gốc. Lưu kết quả là một file .txt MỚI ([`super::input::save_text`]).

use std::path::{Path, PathBuf};

use super::classify::{PageDecision, PageMethod, decide};
use super::input::{MAX_PDF_PAGES, check_input, is_pdf, join_pages};
use super::layout::{Item, chars_to_items, layout_text};
use super::model::{PageData, Rect};
use super::pdfium::{PdfSource, PdfiumDocument};
use super::tesseract::{
    self, OcrEngine, OcrLayout, Tesseract, is_spec_allowed, mean_confidence, missing_data,
    words_to_text,
};
use crate::framework::{CancelToken, Error, logger};
use crate::system::SystemProcessRunner;
use crate::video::info::full_path;

/// Tùy chọn đọc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOptions {
    /// Mã ngôn ngữ, một trong [`tesseract::MODES`].
    pub spec: String,
    pub layout: OcrLayout,
    /// Độ phân giải dựng ảnh trang để OCR.
    pub dpi: u32,
    /// Thư mục chứa thư mục tạm (mặc định: thư mục tạm của Windows).
    pub temp_root: Option<PathBuf>,
    /// Tự thử xoay 180°/90°/270° khi độ tin cậy OCR thấp (xử lý trang scan bị ngược).
    pub auto_rotate: bool,
    /// Nếu có (ví dụ `Some("qwen2.5vl:7b")`), dùng AI cục bộ Ollama Vision thay cho Tesseract.
    pub vision_model: Option<String>,
}

impl Default for ReadOptions {
    fn default() -> Self {
        Self {
            spec: "vie+eng".into(),
            layout: OcrLayout::Auto,
            dpi: 300,
            temp_root: None,
            auto_rotate: true,
            vision_model: None,
        }
    }
}

/// Dưới mức này coi là đọc kém, nên xem lại.
pub const LOW_CONFIDENCE: f32 = 60.0;

/// Kết quả một trang.
#[derive(Debug, Clone, PartialEq)]
pub struct PageReport {
    /// Số trang trong file (đếm từ 1).
    pub number: usize,
    pub method: PageMethod,
    pub reason: String,
    pub text: String,
    /// Số ký tự lấy từ lớp chữ có sẵn.
    pub layer_chars: usize,
    /// Số chữ lấy từ OCR (sau khi bỏ chữ trùng).
    pub ocr_words: usize,
    /// Số chữ OCR bị bỏ vì trùng chỗ với chữ có sẵn.
    pub duplicates_dropped: usize,
    pub ocr_confidence: Option<f32>,
    /// Trang do người dùng chọn OCR lại.
    pub forced_ocr: bool,
    /// Lỗi của riêng trang này (các trang khác vẫn giữ kết quả).
    pub error: Option<String>,
}

impl PageReport {
    fn new(number: usize, d: &PageDecision) -> Self {
        Self {
            number,
            method: d.method,
            reason: d.reason.clone(),
            text: String::new(),
            layer_chars: 0,
            ocr_words: 0,
            duplicates_dropped: 0,
            ocr_confidence: None,
            forced_ocr: false,
            error: None,
        }
    }

    pub fn low_confidence(&self) -> bool {
        self.ocr_confidence.is_some_and(|c| c < LOW_CONFIDENCE)
    }
}

/// Kết quả cả file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OcrReport {
    pub pages: Vec<PageReport>,
}

impl OcrReport {
    /// Toàn bộ chữ, mỗi trang có dòng phân cách; trang lỗi có ghi chú để không bị lẫn là trang trống.
    pub fn text(&self) -> String {
        let pages: Vec<(usize, String)> = self
            .pages
            .iter()
            .map(|p| {
                let t = match (&p.error, p.text.trim().is_empty()) {
                    (Some(e), true) => format!("[Không đọc được trang này: {e}]"),
                    (Some(e), false) => format!("{}\n[Ghi chú: {e}]", p.text),
                    (None, _) => p.text.clone(),
                };
                (p.number, t)
            })
            .collect();
        join_pages(&pages)
    }

    /// Tóm tắt cho người dùng: bao nhiêu trang đọc bằng cách nào, trang nào cần xem lại.
    pub fn summary(&self) -> String {
        let count = |m: PageMethod| {
            self.pages
                .iter()
                .filter(|p| p.method == m && p.error.is_none())
                .count()
        };
        let mut parts = Vec::new();
        for m in [
            PageMethod::TextLayer,
            PageMethod::ExistingOcrLayer,
            PageMethod::TextLayerPlusImageOcr,
            PageMethod::FullOcr,
        ] {
            let n = count(m);
            if n > 0 {
                parts.push(format!("{n} trang {}", m.title().to_lowercase()));
            }
        }
        let mut s = format!("{} trang: {}.", self.pages.len(), parts.join(", "));
        let list = |f: &dyn Fn(&PageReport) -> bool| {
            self.pages
                .iter()
                .filter(|p| f(p))
                .map(|p| p.number.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let low = list(&|p| p.low_confidence());
        if !low.is_empty() {
            s.push_str(&format!(" Trang OCR đọc kém, nên xem lại: {low}."));
        }
        let failed = list(&|p| p.error.is_some());
        if !failed.is_empty() {
            s.push_str(&format!(" Trang có lỗi: {failed}."));
        }
        s
    }
}

/// Thư mục tạm riêng cho một lần chạy; tự xóa khi xong, khi dừng hay khi lỗi.
struct TempDir(PathBuf);

impl TempDir {
    fn new(root: Option<&Path>) -> Result<Self, Error> {
        let p = crate::video::job::temp_file("PCTool-ocr", "");
        let p = match (root, p.file_name()) {
            (Some(r), Some(name)) => r.join(name),
            _ => p,
        };
        std::fs::create_dir(&p)
            .map_err(|e| Error::other(format!("Không tạo được thư mục tạm: {e}")))?;
        Ok(Self(p))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            if self.0.exists() {
                logger::warn(&format!(
                    "Không xóa được thư mục tạm {}: {e}",
                    self.0.display()
                ));
            }
        }
    }
}

/// Chữ OCR được giữ ở trang lẫn lộn: tâm nằm trong một vùng ảnh cần OCR, và không trùng chỗ với
/// chữ có sẵn (phần bị chữ có sẵn che dưới 30% diện tích chữ OCR).
pub fn keep_region_word(word: &Rect, regions: &[Rect], layer: &[Rect]) -> bool {
    let (cx, cy) = word.center();
    if !regions.iter().any(|r| r.contains_point(cx, cy)) {
        return false;
    }
    let area = word.area().max(0.01);
    let covered: f32 = layer.iter().map(|c| c.intersection_area(word)).sum();
    covered < 0.3 * area
}

fn check_options(opts: &ReadOptions) -> Result<(), Error> {
    if !is_spec_allowed(Some(&opts.spec)) {
        return Err(Error::other("Kiểu ngôn ngữ không hợp lệ."));
    }
    Ok(())
}

fn layer_text(data: &PageData) -> (String, usize) {
    let items = chars_to_items(data.chars.iter());
    let n = items.len();
    (layout_text(&items), n)
}

/// Đọc một trang. `Err` chỉ khi người dùng bấm dừng; lỗi khác ghi vào `error` của trang.
fn read_page(
    src: &dyn PdfSource,
    ocr: Option<&dyn OcrEngine>,
    index: usize,
    opts: &ReadOptions,
    force_ocr: bool,
    temp: &TempDir,
    cancel: &CancelToken,
) -> Result<PageReport, Error> {
    let number = index + 1;
    let (data, decision) = match src.page(index) {
        Ok(d) => {
            let dec = if force_ocr {
                PageDecision {
                    method: PageMethod::FullOcr,
                    reason: "Bạn chọn OCR lại trang này".into(),
                    ocr_regions: vec![],
                }
            } else {
                decide(&d)
            };
            (d, dec)
        }
        Err(e) => (
            PageData::default(),
            PageDecision {
                method: PageMethod::FullOcr,
                reason: format!("Không đọc được lớp chữ ({e}), thử OCR"),
                ocr_regions: vec![],
            },
        ),
    };
    let mut rep = PageReport::new(number, &decision);
    rep.forced_ocr = force_ocr;

    if !decision.method.needs_ocr() {
        let (t, n) = layer_text(&data);
        rep.text = t;
        rep.layer_chars = n;
        return Ok(rep);
    }

    let plus = decision.method == PageMethod::TextLayerPlusImageOcr;
    let mut items: Vec<Item> = if plus {
        chars_to_items(data.chars.iter())
    } else {
        Vec::new()
    };
    if plus {
        rep.layer_chars = items.len();
        rep.text = layout_text(&items);
    }

    // Nhánh 1: Dùng AI cục bộ Ollama Vision nếu người dùng chọn.
    if let Some(model) = opts
        .vision_model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        cancel.check()?;
        let img = temp.0.join(format!("trang-{number:03}.bmp"));
        let vision_dpi = opts.dpi.min(200);
        if let Err(e) = src.render(index, vision_dpi, &img) {
            rep.error = Some(e);
            return Ok(rep);
        }
        let res = super::vision::recognize_image(&img, model, cancel);
        let _ = std::fs::remove_file(&img);
        match res {
            Ok(text) => {
                rep.ocr_words = text.split_whitespace().count();
                rep.ocr_confidence = Some(95.0);
                rep.text = text;
                rep.reason = format!("AI Vision ({model})");
                if rep.ocr_words == 0 {
                    rep.reason.push_str(". Không thấy chữ nào trên trang");
                }
            }
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => {
                rep.error = Some(e.to_string());
            }
        }
        return Ok(rep);
    }

    let Some(engine) = ocr else {
        rep.error = Some(if plus {
            "Chưa OCR được vùng ảnh vì chưa cài Tesseract hoặc thiếu dữ liệu ngôn ngữ".into()
        } else {
            "Trang này cần OCR nhưng chưa cài Tesseract hoặc thiếu dữ liệu ngôn ngữ".into()
        });
        return Ok(rep);
    };

    cancel.check()?;
    let img = temp.0.join(format!("trang-{number:03}.bmp"));
    let rendered = match src.render(index, opts.dpi, &img) {
        Ok(r) => r,
        Err(e) => {
            rep.error = Some(e);
            return Ok(rep);
        }
    };
    let mut words =
        match engine.recognize(&img, &opts.spec, opts.layout, Some(rendered.dpi), cancel) {
            Ok(w) => w,
            Err(Error::Cancelled) => {
                let _ = std::fs::remove_file(&img);
                return Err(Error::Cancelled);
            }
            Err(e) => {
                let _ = std::fs::remove_file(&img);
                rep.error = Some(format!("Tesseract báo lỗi: {e}"));
                return Ok(rep);
            }
        };

    // Tự động thử xoay 180° / 90° / 270° nếu độ tin cậy thấp (trang scan bị ngược/nghiêng).
    if !plus && opts.auto_rotate {
        let base_conf = mean_confidence(&words).unwrap_or(0.0);
        if words.len() < 3 || base_conf < 65.0 {
            let mut best_deg = 0u16;
            let mut best_conf = base_conf;
            let mut best_words = words;
            for deg in [180u16, 90, 270] {
                cancel.check()?;
                let rot_img = temp.0.join(format!("trang-{number:03}-rot{deg}.bmp"));
                if super::bmp::rotate_gray_bmp(&img, &rot_img, deg).is_ok() {
                    let try_res = engine.recognize(
                        &rot_img,
                        &opts.spec,
                        opts.layout,
                        Some(rendered.dpi),
                        cancel,
                    );
                    let _ = std::fs::remove_file(&rot_img);
                    match try_res {
                        Ok(rw) => {
                            let rconf = mean_confidence(&rw).unwrap_or(0.0);
                            let better = (best_words.len() < 3 && rw.len() >= 3)
                                || (rw.len() >= 3 && rconf >= best_conf + 10.0);
                            if better {
                                best_deg = deg;
                                best_conf = rconf;
                                best_words = rw;
                                if best_conf >= 75.0 {
                                    break;
                                }
                            }
                        }
                        Err(Error::Cancelled) => {
                            let _ = std::fs::remove_file(&img);
                            return Err(Error::Cancelled);
                        }
                        Err(_) => {}
                    }
                }
            }
            words = best_words;
            if best_deg != 0 {
                rep.reason.push_str(&format!(" (tự xoay {best_deg}°)"));
            }
        }
    }
    let _ = std::fs::remove_file(&img);

    if plus {
        let layer: Vec<Rect> = data
            .chars
            .iter()
            .filter(|c| !c.ch.is_whitespace())
            .map(|c| c.rect)
            .collect();
        let mut kept = Vec::new();
        for w in &words {
            let r = rendered.to_page.word_rect(w);
            let (cx, cy) = r.center();
            if !decision
                .ocr_regions
                .iter()
                .any(|g| g.contains_point(cx, cy))
            {
                continue;
            }
            if keep_region_word(&r, &decision.ocr_regions, &layer) {
                items.push(Item::new(w.text.clone(), r));
                kept.push(w.clone());
            } else {
                rep.duplicates_dropped += 1;
            }
        }
        rep.ocr_words = kept.len();
        rep.ocr_confidence = mean_confidence(&kept);
        rep.text = layout_text(&items);
        if kept.is_empty() {
            rep.reason.push_str(". Vùng ảnh không có chữ đọc được");
        }
    } else {
        rep.ocr_words = words.len();
        rep.ocr_confidence = mean_confidence(&words);
        rep.text = words_to_text(&words);
        if words.is_empty() {
            rep.reason
                .push_str(". OCR không thấy chữ nào (trang trống hoặc ảnh không có chữ)");
        }
    }
    Ok(rep)
}

/// Đọc cả file PDF. `progress` nhận câu báo tiến độ. Bấm dừng: `Err(Error::Cancelled)`, thư mục
/// tạm đã được xóa. `ocr = None` (chưa cài Tesseract): trang có chữ vẫn đọc được, trang cần
/// OCR được đánh dấu lỗi.
pub fn read_pdf(
    src: &dyn PdfSource,
    ocr: Option<&dyn OcrEngine>,
    opts: &ReadOptions,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(&str),
) -> Result<OcrReport, Error> {
    check_options(opts)?;
    let n = src.page_count();
    if n == 0 {
        return Err(Error::other("File PDF không có trang nào."));
    }
    if n > MAX_PDF_PAGES {
        return Err(Error::other(format!(
            "File có {n} trang, nhiều hơn {MAX_PDF_PAGES}. Hãy tách PDF ra từng phần rồi đọc."
        )));
    }
    let temp = TempDir::new(opts.temp_root.as_deref())?;
    let mut report = OcrReport::default();
    for i in 0..n {
        cancel.check()?;
        progress(&format!("Đang đọc trang {}/{n}...", i + 1));
        report
            .pages
            .push(read_page(src, ocr, i, opts, false, &temp, cancel)?);
    }
    Ok(report)
}

/// OCR lại các trang người dùng chọn (số trang đếm từ 1), có thể đổi ngôn ngữ / bố cục.
/// Trang đã làm xong trước khi bấm dừng giữ kết quả mới; các trang khác giữ nguyên.
pub fn reocr_pages(
    src: &dyn PdfSource,
    ocr: &dyn OcrEngine,
    report: &mut OcrReport,
    numbers: &[usize],
    opts: &ReadOptions,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(&str),
) -> Result<(), Error> {
    check_options(opts)?;
    let n = src.page_count();
    let mut todo: Vec<usize> = numbers
        .iter()
        .copied()
        .filter(|&p| p >= 1 && p <= n)
        .collect();
    todo.sort_unstable();
    todo.dedup();
    if todo.is_empty() {
        return Err(Error::other("Chưa chọn trang nào để OCR lại."));
    }
    let temp = TempDir::new(opts.temp_root.as_deref())?;
    for (k, &p) in todo.iter().enumerate() {
        cancel.check()?;
        progress(&format!(
            "Đang OCR lại trang {p} ({}/{})...",
            k + 1,
            todo.len()
        ));
        let rep = read_page(src, Some(ocr), p - 1, opts, true, &temp, cancel)?;
        match report.pages.iter_mut().find(|x| x.number == p) {
            Some(slot) => *slot = rep,
            None => {
                report.pages.push(rep);
                report.pages.sort_by_key(|x| x.number);
            }
        }
    }
    Ok(())
}

/// Đọc một file ảnh bằng OCR (như bản C#).
pub fn read_image(
    image: &Path,
    ocr: &dyn OcrEngine,
    opts: &ReadOptions,
    cancel: &CancelToken,
) -> Result<OcrReport, Error> {
    check_options(opts)?;
    let full = full_path(image).ok_or_else(|| Error::other("Đường dẫn không hợp lệ."))?;
    let d = PageDecision {
        method: PageMethod::FullOcr,
        reason: "File ảnh: đọc bằng OCR".into(),
        ocr_regions: vec![],
    };
    let mut rep = PageReport::new(1, &d);
    match ocr.recognize(&full, &opts.spec, opts.layout, None, cancel) {
        Ok(words) => {
            rep.ocr_words = words.len();
            rep.ocr_confidence = mean_confidence(&words);
            rep.text = words_to_text(&words);
            if words.is_empty() {
                rep.reason.push_str(
                    ". Không đọc ra chữ nào: thử ảnh nét hơn, đúng chiều, hoặc đổi kiểu đọc",
                );
            }
        }
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(e) => rep.error = Some(format!("Tesseract báo lỗi: {e}")),
    }
    Ok(OcrReport { pages: vec![rep] })
}

/// Tesseract sẵn sàng cho `spec` chưa. `Err(lý do)` nếu chưa cài hoặc thiếu dữ liệu.
pub fn find_tesseract(spec: &str) -> Result<PathBuf, String> {
    let exe = tesseract::find_exe().ok_or("Chưa cài Tesseract. Bấm \"Cài Tesseract\" trước.")?;
    let missing = missing_data(&exe, spec, &|p| p.is_file());
    if !missing.is_empty() {
        return Err(format!(
            "Thiếu dữ liệu ngôn ngữ: {}. Bấm \"Tải dữ liệu Việt + Anh\".",
            missing.join(", ")
        ));
    }
    Ok(exe)
}

/// Đọc file người dùng chọn trên máy thật: PDF (theo từng trang) hoặc ảnh.
pub fn read_file(
    path: &Path,
    opts: &ReadOptions,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(&str),
) -> Result<OcrReport, Error> {
    if let Some(e) = check_input(Some(path)) {
        return Err(Error::Other(e));
    }
    let tess = find_tesseract(&opts.spec);
    let runner = SystemProcessRunner;
    let engine = tess.as_ref().ok().map(|exe| Tesseract::new(&runner, exe));
    if is_pdf(path) {
        let doc = PdfiumDocument::open(path).map_err(Error::Other)?;
        let r = read_pdf(
            &doc,
            engine.as_ref().map(|e| e as &dyn OcrEngine),
            opts,
            cancel,
            progress,
        )?;
        if let Err(why) = &tess {
            if r.pages.iter().any(|p| p.error.is_some()) {
                logger::warn(&format!("OCR: {why}"));
            }
        }
        Ok(r)
    } else {
        let engine = engine.ok_or_else(|| Error::Other(tess.clone().err().unwrap_or_default()))?;
        read_image(path, &engine, opts, cancel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::layout::test_support::line_items;
    use crate::ocr::model::{OcrWord, PixelToPage, TextChar};
    use crate::ocr::pdfium::Rendered;
    use std::sync::Mutex;

    /// PDF giả: các trang dựng sẵn; ảnh trang ghi ra file rỗng để kiểm tra việc dọn file tạm.
    struct FakePdf {
        pages: Vec<PageData>,
        rendered: Mutex<Vec<PathBuf>>,
        fail_render: bool,
    }

    impl FakePdf {
        fn new(pages: Vec<PageData>) -> Self {
            Self {
                pages,
                rendered: Mutex::new(Vec::new()),
                fail_render: false,
            }
        }
    }

    impl PdfSource for FakePdf {
        fn page_count(&self) -> usize {
            self.pages.len()
        }
        fn page(&self, index: usize) -> Result<PageData, String> {
            Ok(self.pages[index].clone())
        }
        fn render(&self, index: usize, dpi: u32, out: &Path) -> Result<Rendered, String> {
            if self.fail_render {
                return Err("hỏng".into());
            }
            std::fs::write(out, b"bmp").unwrap();
            self.rendered.lock().unwrap().push(out.to_path_buf());
            let p = &self.pages[index];
            // 1 điểm ảnh = 1 point cho dễ tính.
            let _ = dpi;
            Ok(Rendered {
                width_px: p.width as u32,
                height_px: p.height as u32,
                dpi: 72,
                to_page: PixelToPage::simple(1.0, p.height),
            })
        }
    }

    /// OCR giả: trả các chữ định sẵn theo thứ tự gọi; có thể bấm dừng hoặc báo lỗi.
    struct FakeOcr {
        results: Mutex<Vec<Result<Vec<OcrWord>, Error>>>,
        calls: Mutex<Vec<(PathBuf, String, OcrLayout)>>,
        cancel_on_call: Option<CancelToken>,
    }

    impl FakeOcr {
        fn new(results: Vec<Result<Vec<OcrWord>, Error>>) -> Self {
            Self {
                results: Mutex::new(results),
                calls: Mutex::new(Vec::new()),
                cancel_on_call: None,
            }
        }
    }

    impl OcrEngine for FakeOcr {
        fn recognize(
            &self,
            image: &Path,
            spec: &str,
            layout: OcrLayout,
            _dpi: Option<u32>,
            _cancel: &CancelToken,
        ) -> Result<Vec<OcrWord>, Error> {
            assert!(image.exists() || image.extension().is_some_and(|e| e == "png"));
            self.calls
                .lock()
                .unwrap()
                .push((image.to_path_buf(), spec.into(), layout));
            if let Some(c) = &self.cancel_on_call {
                c.cancel();
                return Err(Error::Cancelled);
            }
            let mut r = self.results.lock().unwrap();
            if r.is_empty() {
                Ok(vec![])
            } else {
                r.remove(0)
            }
        }
    }

    /// Chữ OCR ở tọa độ ảnh (gốc trên-trái), trang cao 842.
    fn word(text: &str, left: f32, top: f32, line: u32) -> OcrWord {
        OcrWord {
            text: text.into(),
            left,
            top,
            width: 6.0 * text.chars().count() as f32,
            height: 10.0,
            conf: 90.0,
            block: 1,
            par: 1,
            line,
        }
    }

    fn chars(text: &str, x: f32, y: f32) -> Vec<TextChar> {
        line_items(text, x, y)
            .into_iter()
            .map(|i| TextChar::plain(i.text.chars().next().unwrap(), i.rect))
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

    fn text_page(t: &str) -> PageData {
        page(chars(t, 50.0, 700.0), vec![])
    }

    fn scan_page() -> PageData {
        page(vec![], vec![Rect::new(0.0, 0.0, 595.0, 842.0)])
    }

    fn opts() -> ReadOptions {
        ReadOptions::default()
    }

    #[test]
    fn text_pages_are_not_ocred_scan_pages_are() {
        let pdf = FakePdf::new(vec![
            text_page("Trang một có chữ thật đầy đủ để đọc thẳng."),
            scan_page(),
            text_page("Trang ba cũng có chữ thật đầy đủ để đọc."),
        ]);
        let ocr = FakeOcr::new(vec![Ok(vec![
            word("Chữ", 50.0, 100.0, 1),
            word("scan", 80.0, 100.0, 1),
        ])]);
        let r = read_pdf(&pdf, Some(&ocr), &opts(), &CancelToken::new(), &mut |_| {}).unwrap();
        assert_eq!(r.pages.len(), 3);
        assert_eq!(r.pages[0].method, PageMethod::TextLayer);
        assert_eq!(r.pages[1].method, PageMethod::FullOcr);
        assert_eq!(r.pages[2].method, PageMethod::TextLayer);
        assert_eq!(ocr.calls.lock().unwrap().len(), 1, "chỉ OCR trang scan");
        assert_eq!(
            r.pages[0].text,
            "Trang một có chữ thật đầy đủ để đọc thẳng."
        );
        assert_eq!(r.pages[1].text, "Chữ scan");
        let all = r.text();
        assert!(all.contains("--- Trang 2 ---\r\nChữ scan"), "{all}");
        assert!(
            r.summary().contains("2 trang lấy chữ có sẵn"),
            "{}",
            r.summary()
        );
        assert!(
            r.summary().contains("1 trang ocr cả trang"),
            "{}",
            r.summary()
        );
    }

    #[test]
    fn temp_images_are_removed_after_run_and_after_cancel() {
        let pdf = FakePdf::new(vec![scan_page(), scan_page()]);
        let ocr = FakeOcr::new(vec![]);
        read_pdf(&pdf, Some(&ocr), &opts(), &CancelToken::new(), &mut |_| {}).unwrap();
        let rendered = pdf.rendered.lock().unwrap().clone();
        assert_eq!(rendered.len(), 2);
        for p in &rendered {
            assert!(!p.exists());
            assert!(!p.parent().unwrap().exists(), "thư mục tạm phải bị xóa");
        }

        let pdf = FakePdf::new(vec![scan_page(), scan_page()]);
        let cancel = CancelToken::new();
        let mut ocr = FakeOcr::new(vec![]);
        ocr.cancel_on_call = Some(cancel.clone());
        let e = read_pdf(&pdf, Some(&ocr), &opts(), &cancel, &mut |_| {}).unwrap_err();
        assert_eq!(e, Error::Cancelled);
        let rendered = pdf.rendered.lock().unwrap().clone();
        assert_eq!(rendered.len(), 1);
        assert!(!rendered[0].parent().unwrap().exists());
    }

    #[test]
    fn one_failed_page_does_not_lose_other_pages() {
        let pdf = FakePdf::new(vec![
            text_page("Trang đầu có chữ thật đầy đủ để đọc thẳng."),
            scan_page(),
            scan_page(),
        ]);
        let ocr = FakeOcr::new(vec![
            Err(Error::other("hỏng ảnh")),
            Ok(vec![word("Ổn", 10.0, 10.0, 1)]),
        ]);
        let r = read_pdf(&pdf, Some(&ocr), &opts(), &CancelToken::new(), &mut |_| {}).unwrap();
        assert!(r.pages[0].error.is_none());
        assert!(r.pages[1].error.as_deref().unwrap().contains("hỏng ảnh"));
        assert_eq!(r.pages[2].text, "Ổn");
        let all = r.text();
        assert!(all.contains("Trang đầu"));
        assert!(all.contains("[Không đọc được trang này"));
        assert!(r.summary().contains("Trang có lỗi: 2"), "{}", r.summary());
    }

    #[test]
    fn without_tesseract_text_pages_still_work() {
        let pdf = FakePdf::new(vec![
            text_page("Trang có chữ thật đầy đủ để đọc thẳng ra."),
            scan_page(),
        ]);
        let r = read_pdf(&pdf, None, &opts(), &CancelToken::new(), &mut |_| {}).unwrap();
        assert!(r.pages[0].error.is_none());
        assert!(r.pages[1].error.as_deref().unwrap().contains("Tesseract"));
    }

    #[test]
    fn mixed_page_ocrs_image_region_without_duplicates() {
        // Trang: đoạn chữ thật ở trên, một ảnh chụp tài liệu ở dưới (không có chữ đè).
        let mut cs = chars(
            "Đoạn chữ thật ở đầu trang dài đủ để không bị coi là scan.",
            50.0,
            780.0,
        );
        let img = Rect::new(50.0, 300.0, 545.0, 600.0);
        // Thêm một chú thích chữ thật nằm trong vùng ảnh (chỉ 3 ký tự, vẫn OCR ảnh).
        cs.extend(chars("Ảnh", 60.0, 310.0));
        let pdf = FakePdf::new(vec![page(cs, vec![img])]);
        // OCR cả trang: đọc lại cả dòng chữ thật (ngoài vùng ảnh), chữ trong ảnh, và chữ "Ảnh"
        // trùng chỗ với chú thích có sẵn.
        let top_of = |y_bottom: f32| 842.0 - y_bottom - 10.0;
        let ocr = FakeOcr::new(vec![Ok(vec![
            word("Đoạn", 50.0, top_of(780.0), 1),
            word("Hóa", 60.0, top_of(500.0), 2),
            word("đơn", 90.0, top_of(500.0), 2),
            word("số", 120.0, top_of(500.0), 2),
            word("12", 140.0, top_of(500.0), 2),
            word("Ảnh", 60.0, top_of(310.0), 3),
        ])]);
        let r = read_pdf(&pdf, Some(&ocr), &opts(), &CancelToken::new(), &mut |_| {}).unwrap();
        let p = &r.pages[0];
        assert_eq!(p.method, PageMethod::TextLayerPlusImageOcr);
        assert_eq!(p.ocr_words, 4, "{p:?}");
        assert_eq!(p.duplicates_dropped, 1);
        assert_eq!(p.text.matches("Đoạn").count(), 1, "{}", p.text);
        assert_eq!(p.text.matches("Ảnh").count(), 1, "{}", p.text);
        assert!(p.text.contains("Hóa đơn số 12"), "{}", p.text);
        // Thứ tự đọc: chữ thật ở trên trước, chữ trong ảnh sau, chú thích cuối.
        let a = p.text.find("Đoạn").unwrap();
        let b = p.text.find("Hóa").unwrap();
        let c = p.text.find("Ảnh").unwrap();
        assert!(a < b && b < c, "{}", p.text);
    }

    #[test]
    fn reocr_replaces_only_chosen_pages_with_chosen_options() {
        let pdf = FakePdf::new(vec![
            text_page("Trang một có chữ thật đầy đủ để đọc thẳng."),
            text_page("Trang hai có chữ thật đầy đủ để đọc thẳng."),
        ]);
        let mut r = read_pdf(&pdf, None, &opts(), &CancelToken::new(), &mut |_| {}).unwrap();
        let ocr = FakeOcr::new(vec![Ok(vec![word("Mới", 10.0, 10.0, 1)])]);
        let o = ReadOptions {
            spec: "vie".into(),
            layout: OcrLayout::Block,
            dpi: 400,
            temp_root: None,
            ..ReadOptions::default()
        };
        reocr_pages(
            &pdf,
            &ocr,
            &mut r,
            &[2, 2, 99],
            &o,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(r.pages[0].method, PageMethod::TextLayer);
        assert_eq!(r.pages[1].method, PageMethod::FullOcr);
        assert!(r.pages[1].forced_ocr);
        assert_eq!(r.pages[1].text, "Mới");
        let calls = ocr.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].1, "vie");
        assert_eq!(calls[0].2, OcrLayout::Block);
        assert!(
            reocr_pages(
                &pdf,
                &ocr,
                &mut r,
                &[0, 5],
                &o,
                &CancelToken::new(),
                &mut |_| {}
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_bad_spec_empty_and_too_many_pages() {
        let pdf = FakePdf::new(vec![text_page("abc")]);
        let bad = ReadOptions {
            spec: "vie; calc".into(),
            ..opts()
        };
        assert!(read_pdf(&pdf, None, &bad, &CancelToken::new(), &mut |_| {}).is_err());
        assert!(
            read_pdf(
                &FakePdf::new(vec![]),
                None,
                &opts(),
                &CancelToken::new(),
                &mut |_| {}
            )
            .is_err()
        );
        let many = FakePdf::new(vec![text_page("a"); MAX_PDF_PAGES + 1]);
        let e = read_pdf(&many, None, &opts(), &CancelToken::new(), &mut |_| {}).unwrap_err();
        assert!(e.to_string().contains("tách PDF"));
    }

    #[test]
    fn render_failure_is_reported_per_page() {
        let mut pdf = FakePdf::new(vec![scan_page()]);
        pdf.fail_render = true;
        let ocr = FakeOcr::new(vec![]);
        let r = read_pdf(&pdf, Some(&ocr), &opts(), &CancelToken::new(), &mut |_| {}).unwrap();
        assert_eq!(r.pages[0].error.as_deref(), Some("hỏng"));
    }

    #[test]
    fn blank_scan_page_says_no_text_found() {
        let pdf = FakePdf::new(vec![scan_page()]);
        let r = read_pdf(
            &pdf,
            Some(&FakeOcr::new(vec![])),
            &opts(),
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap();
        assert!(
            r.pages[0].reason.contains("không thấy chữ"),
            "{}",
            r.pages[0].reason
        );
        assert!(r.pages[0].error.is_none());
    }

    #[test]
    fn low_confidence_pages_are_listed() {
        let pdf = FakePdf::new(vec![scan_page()]);
        let mut w = word("mờ", 10.0, 10.0, 1);
        w.conf = 30.0;
        let r = read_pdf(
            &pdf,
            Some(&FakeOcr::new(vec![Ok(vec![w])])),
            &opts(),
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap();
        assert!(r.pages[0].low_confidence());
        assert!(
            r.summary().contains("đọc kém, nên xem lại: 1"),
            "{}",
            r.summary()
        );
    }

    #[test]
    fn keep_region_word_rules() {
        let region = [Rect::new(0.0, 0.0, 100.0, 100.0)];
        let w = Rect::new(10.0, 10.0, 30.0, 20.0);
        assert!(keep_region_word(&w, &region, &[]));
        assert!(!keep_region_word(
            &Rect::new(200.0, 10.0, 220.0, 20.0),
            &region,
            &[]
        ));
        assert!(!keep_region_word(
            &w,
            &region,
            &[Rect::new(10.0, 10.0, 25.0, 20.0)]
        ));
        assert!(keep_region_word(
            &w,
            &region,
            &[Rect::new(28.0, 10.0, 40.0, 20.0)]
        ));
    }

    #[test]
    fn read_image_uses_ocr() {
        let ocr = FakeOcr::new(vec![Ok(vec![
            word("Xin", 0.0, 0.0, 1),
            word("chào", 30.0, 0.0, 1),
        ])]);
        let r = read_image(Path::new("anh.png"), &ocr, &opts(), &CancelToken::new()).unwrap();
        assert_eq!(r.text(), "Xin chào");
        assert!(ocr.calls.lock().unwrap()[0].0.is_absolute());
    }
}
