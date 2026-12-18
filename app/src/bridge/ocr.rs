//! Màn hình Đọc chữ từ ảnh / PDF.
//!
//! Đọc chữ là việc CHỈ ĐỌC (ảnh trang dựng ra thư mục tạm, lõi tự xóa). Kết quả giữ trong Rust
//! theo mã; giao diện chỉ gửi lại mã + số trang để OCR lại hoặc Lưu. Lưu luôn tạo file .txt MỚI
//! cạnh file gốc và đi qua hộp xác nhận + FixExecutor như các việc tạo file khác.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use pctool_core::framework::{CancelToken, Error, Fix, FixResult};
use pctool_core::installer::InstallAppFix;
use pctool_core::ocr::input::{MAX_PDF_PAGES, check_input, is_pdf, output_path, save_text};
use pctool_core::ocr::job::{find_tesseract, read_image};
use pctool_core::ocr::pdfium::{LibraryStatus, PdfiumDocument, library_status};
use pctool_core::ocr::tesseract::{self, MODES, OcrEngine, Tesseract};
use pctool_core::ocr::{
    OcrLayout, OcrReport, PdfiumFix, ReadOptions, TesseractDataFix, read_file, reocr_pages,
};
use pctool_core::system::SystemProcessRunner;
use pctool_core::word::{TextDoc, WordRunner, save_text_as, text_doc_path};
use serde::Serialize;

use super::findings::read_output;
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind};
use super::scans::{SCAN_EXPIRED, ScanData};
use super::video::{MAX_TEXT, MakesFile, recorded};
use super::{AppState, lock};

/// Câu nhắc cố định dưới kết quả.
pub const REVIEW_NOTE: &str = "Hãy đọc lại, đặc biệt dấu tiếng Việt, số và tên riêng vì OCR có thể sai. Thứ tự đọc ở trang nhiều cột hoặc bảng phức tạp có thể sai.";

/// Những gì màn hình Đọc chữ cần từ máy. Bản thật: [`RealOcr`]; test dùng bản giả.
pub trait OcrServices: Send + Sync {
    /// Đường dẫn tesseract.exe nếu đã cài.
    fn tesseract(&self) -> Option<PathBuf>;
    /// Có file dữ liệu ngôn ngữ `code` (vie / eng) chưa.
    fn has_data(&self, exe: &Path, code: &str) -> bool;
    fn pdfium(&self) -> LibraryStatus;
    fn install_tesseract_fix(&self) -> Result<Box<dyn Fix>, String>;
    fn data_fix(&self, exe: &Path) -> Result<Box<dyn Fix>, String>;
    fn pdfium_fix(&self) -> Box<dyn Fix>;
    /// Đọc cả file (PDF theo từng trang, hoặc ảnh).
    fn read(
        &self,
        path: &Path,
        opts: &ReadOptions,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(&str),
    ) -> Result<OcrReport, Error>;
    /// OCR lại các trang `numbers` (đếm từ 1) của `report`; trang khác giữ nguyên.
    fn reocr(
        &self,
        path: &Path,
        report: &mut OcrReport,
        numbers: &[usize],
        opts: &ReadOptions,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(&str),
    ) -> Result<(), Error>;
}

pub struct RealOcr;

impl OcrServices for RealOcr {
    fn tesseract(&self) -> Option<PathBuf> {
        tesseract::find_exe()
    }
    fn has_data(&self, exe: &Path, code: &str) -> bool {
        tesseract::has_data(exe, code, &|p| p.is_file())
    }
    fn pdfium(&self) -> LibraryStatus {
        library_status()
    }
    fn install_tesseract_fix(&self) -> Result<Box<dyn Fix>, String> {
        Ok(Box::new(InstallAppFix::for_this_pc(
            &tesseract::install_entry(),
        )?))
    }
    fn data_fix(&self, exe: &Path) -> Result<Box<dyn Fix>, String> {
        Ok(Box::new(TesseractDataFix::for_this_pc(exe)?))
    }
    fn pdfium_fix(&self) -> Box<dyn Fix> {
        Box::new(PdfiumFix::for_this_pc())
    }
    fn read(
        &self,
        path: &Path,
        opts: &ReadOptions,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(&str),
    ) -> Result<OcrReport, Error> {
        read_file(path, opts, cancel, progress)
    }
    fn reocr(
        &self,
        path: &Path,
        report: &mut OcrReport,
        numbers: &[usize],
        opts: &ReadOptions,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(&str),
    ) -> Result<(), Error> {
        let exe = find_tesseract(&opts.spec).map_err(Error::Other)?;
        let runner = SystemProcessRunner;
        let engine = Tesseract::new(&runner, &exe);
        if is_pdf(path) {
            let doc = PdfiumDocument::open(path).map_err(Error::Other)?;
            reocr_pages(&doc, &engine, report, numbers, opts, cancel, progress)
        } else {
            progress("Đang OCR lại ảnh...");
            *report = read_image(path, &engine as &dyn OcrEngine, opts, cancel)?;
            Ok(())
        }
    }
}

// ---------------------------------------------------------------- Chuẩn bị

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrStatus {
    pub tesseract: bool,
    pub tesseract_path: String,
    pub vie: bool,
    pub eng: bool,
    /// `ready`, `wrongHash` (có file nhưng sai mã, không nạp), `missing`.
    pub pdfium: &'static str,
    /// Tên các kiểu đọc (ngôn ngữ), giao diện gửi lại số thứ tự.
    pub modes: Vec<&'static str>,
    /// Tên các kiểu bố cục khi OCR lại.
    pub layouts: Vec<&'static str>,
    pub review_note: &'static str,
}

pub fn status(svc: &dyn OcrServices) -> OcrStatus {
    let exe = svc.tesseract();
    let has = |code| exe.as_deref().is_some_and(|e| svc.has_data(e, code));
    OcrStatus {
        tesseract: exe.is_some(),
        tesseract_path: exe
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        vie: has("vie"),
        eng: has("eng"),
        pdfium: match svc.pdfium() {
            LibraryStatus::Ready(_) => "ready",
            LibraryStatus::WrongHash(_) => "wrongHash",
            LibraryStatus::Missing => "missing",
        },
        modes: MODES.iter().map(|(t, _)| *t).collect(),
        layouts: OcrLayout::ALL.iter().map(|l| l.title()).collect(),
        review_note: REVIEW_NOTE,
    }
}

/// Nút "Cài Tesseract" (winget, qua hộp xác nhận).
pub fn preview_install_tesseract(
    state: &AppState,
    svc: &dyn OcrServices,
) -> Result<FixPreview, String> {
    Ok(fixes::preview(state, svc.install_tesseract_fix()?))
}

/// Nút "Tải dữ liệu Việt + Anh" (cần cài Tesseract trước).
pub fn preview_download_data(
    state: &AppState,
    svc: &dyn OcrServices,
) -> Result<FixPreview, String> {
    let exe = svc
        .tesseract()
        .ok_or_else(|| "Chưa cài Tesseract. Bấm \"Cài Tesseract\" trước.".to_string())?;
    Ok(fixes::preview(state, svc.data_fix(&exe)?))
}

/// Nút "Tải thư viện đọc PDF".
pub fn preview_download_pdfium(state: &AppState, svc: &dyn OcrServices) -> FixPreview {
    fixes::preview(state, svc.pdfium_fix())
}

// ---------------------------------------------------------------- Đọc

fn options(mode: usize, layout: usize) -> Result<ReadOptions, String> {
    let (_, spec) = MODES
        .get(mode)
        .ok_or_else(|| "Kiểu đọc không có trong danh sách.".to_string())?;
    let layout = *OcrLayout::ALL
        .get(layout)
        .ok_or_else(|| "Bố cục không có trong danh sách.".to_string())?;
    Ok(ReadOptions {
        spec: (*spec).to_string(),
        layout,
        ..ReadOptions::default()
    })
}

/// Đường dẫn từ hộp chọn file: lõi kiểm tra lại (có thật, đúng đuôi, không quá 500 MB, không UNC).
fn input_path(path: &str) -> Result<PathBuf, String> {
    if path.len() > MAX_TEXT {
        return Err("Đường dẫn quá dài.".into());
    }
    let p = PathBuf::from(path);
    if let Some(e) = check_input(Some(&p)) {
        return Err(e);
    }
    Ok(p)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageRow {
    pub number: usize,
    pub method: &'static str,
    pub reason: String,
    pub layer_chars: usize,
    pub ocr_words: usize,
    pub duplicates: usize,
    /// Độ tin cậy OCR (%), nếu trang có OCR.
    pub confidence: Option<u8>,
    pub low: bool,
    pub forced: bool,
    pub error: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrView {
    /// Mã kết quả: gửi lại để OCR lại / Lưu.
    pub token: u64,
    pub name: String,
    pub is_pdf: bool,
    pub summary: String,
    pub pages: Vec<PageRow>,
    pub text: String,
}

fn view(token: u64, path: &Path, r: &OcrReport) -> OcrView {
    OcrView {
        token,
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        is_pdf: is_pdf(path),
        summary: r.summary(),
        pages: r
            .pages
            .iter()
            .map(|p| PageRow {
                number: p.number,
                method: p.method.title(),
                reason: p.reason.clone(),
                layer_chars: p.layer_chars,
                ocr_words: p.ocr_words,
                duplicates: p.duplicates_dropped,
                confidence: p.ocr_confidence.map(|c| c.clamp(0.0, 100.0).round() as u8),
                low: p.low_confidence(),
                forced: p.forced_ocr,
                error: p.error.clone(),
                text: p.text.clone(),
            })
            .collect(),
        text: r.text(),
    }
}

/// Nút "Đọc chữ" (chỉ đọc). `mode` = số thứ tự kiểu đọc.
pub fn start_read(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn OcrServices>,
    path: &str,
    mode: usize,
) -> Result<u64, String> {
    start_read_with_vision(state, sink, svc, path, mode, None)
}

/// Giống [`start_read`] nhưng cho phép chọn thêm model AI cục bộ (Ollama Vision).
pub fn start_read_with_vision(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn OcrServices>,
    path: &str,
    mode: usize,
    vision_model: Option<String>,
) -> Result<u64, String> {
    let p = input_path(path)?;
    let mut opts = options(mode, 0)?;
    opts.vision_model = vision_model
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let scans = Arc::clone(&state.scans);
    let token = scans.reserve();
    let label = if opts.vision_model.is_some() {
        "Đọc chữ bằng AI (Ollama Vision)"
    } else {
        "Đọc chữ (OCR)"
    };
    state
        .jobs
        .start_timed(sink, JobKind::ReadOnly, label, move |progress, cancel| {
            let result = svc.read(&p, &opts, cancel, progress).map(|r| {
                let v = view(token, &p, &r);
                scans.put(
                    token,
                    ScanData::Ocr {
                        path: p.clone(),
                        report: r,
                    },
                );
                v
            });
            read_output(result, "Đã đọc xong.")
        })
}

fn stored(state: &AppState, token: u64) -> Result<(PathBuf, OcrReport), String> {
    match state.scans.get(token) {
        Some(ScanData::Ocr { path, report }) => Ok((path, report)),
        _ => Err(SCAN_EXPIRED.into()),
    }
}

/// Nút "OCR lại" cho các trang đã tick. Kết quả mới thay kết quả cũ (cùng mã).
pub fn start_reocr(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn OcrServices>,
    token: u64,
    pages: &[usize],
    mode: usize,
    layout: usize,
) -> Result<u64, String> {
    let (path, mut report) = stored(state, token)?;
    let opts = options(mode, layout)?;
    if pages.is_empty() {
        return Err("Chưa chọn trang nào để OCR lại.".into());
    }
    if pages.len() > MAX_PDF_PAGES {
        return Err(format!("Tối đa {MAX_PDF_PAGES} trang mỗi lần."));
    }
    if let Some(bad) = pages
        .iter()
        .find(|n| !report.pages.iter().any(|p| p.number == **n))
    {
        return Err(format!("Không có trang {bad} trong kết quả."));
    }
    let pages = pages.to_vec();
    let scans = Arc::clone(&state.scans);
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "OCR lại trang",
        move |progress, cancel| {
            let r = svc.reocr(&path, &mut report, &pages, &opts, cancel, progress);
            let result = r.map(|()| {
                let v = view(token, &path, &report);
                scans.put(token, ScanData::Ocr { path, report });
                v
            });
            read_output(result, "Đã OCR lại.")
        },
    )
}

// ---------------------------------------------------------------- Lưu

/// Lưu chữ ra file .txt MỚI cạnh file gốc (không ghi đè).
pub struct SaveTextFix {
    input: PathBuf,
    text: String,
    created: Mutex<Option<PathBuf>>,
}

impl MakesFile for SaveTextFix {
    fn created(&self) -> Option<PathBuf> {
        lock(&self.created).clone()
    }
}

impl Fix for SaveTextFix {
    fn title(&self) -> &str {
        "Lưu chữ đã đọc"
    }
    fn actions(&self) -> Vec<String> {
        vec![
            format!(
                "Tạo file chữ MỚI: {} ({} ký tự)",
                output_path(&self.input).display(),
                self.text.chars().count()
            ),
            "File gốc giữ nguyên; không ghi đè file nào (trùng tên thì thêm số (2), (3)...)".into(),
        ]
    }
    fn requires_restore_point(&self) -> bool {
        false
    }
    fn is_undoable(&self) -> bool {
        false
    }
    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        cancel.check()?;
        progress("Đang lưu file chữ...");
        let p = save_text(&self.input, &self.text)
            .map_err(|e| Error::other(format!("Không lưu được file chữ: {e}")))?;
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        *lock(&self.created) = Some(p);
        Ok(FixResult::succeeded(format!("Đã lưu file mới: {name}")))
    }
    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(lock(&self.created).as_ref().is_some_and(|p| p.is_file()))
    }
}

/// Nút "Lưu": chữ lấy từ kết quả giữ trong Rust, không nhận chữ từ giao diện.
pub fn preview_save(state: &AppState, token: u64) -> Result<FixPreview, String> {
    let (input, report) = stored(state, token)?;
    let fix = SaveTextFix {
        input,
        text: report.text(),
        created: Mutex::new(None),
    };
    Ok(fixes::preview(state, recorded(state, fix)))
}

/// Lưu chữ thành file Word (.docx) / PDF MỚI cạnh file gốc bằng Microsoft Word trên máy.
pub struct SaveDocFix {
    input: PathBuf,
    text: String,
    kind: TextDoc,
    runner: Arc<dyn WordRunner>,
    created: Mutex<Option<PathBuf>>,
}

impl MakesFile for SaveDocFix {
    fn created(&self) -> Option<PathBuf> {
        lock(&self.created).clone()
    }
}

impl Fix for SaveDocFix {
    fn title(&self) -> &str {
        match self.kind {
            TextDoc::Docx => "Lưu chữ thành file Word",
            TextDoc::MathType => "Xuất Word với công thức MathType 7 OLE",
            TextDoc::Pdf => "Lưu chữ thành file PDF",
        }
    }
    fn actions(&self) -> Vec<String> {
        vec![
            format!(
                "Tạo file {} MỚI: {} ({} ký tự)",
                self.kind.label(),
                text_doc_path(&self.input, self.kind).display(),
                self.text.chars().count()
            ),
            "Mở Microsoft Word chạy ẩn để tạo file (cần có Word trên máy); xong thì đóng Word đó"
                .into(),
            "File gốc giữ nguyên; không ghi đè file nào (trùng tên thì thêm số (2), (3)...)".into(),
            if self.kind == TextDoc::MathType {
                "Mở MathType 7 để nhúng công thức riêng dòng. Không kèm hình cắt. Hãy kiểm tra lại từng công thức.".into()
            } else {
                "Chỉ có chữ đã đọc, không giữ ảnh / bố cục gốc".into()
            },
        ]
    }
    fn requires_restore_point(&self) -> bool {
        false
    }
    fn is_undoable(&self) -> bool {
        false
    }
    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        let p = save_text_as(
            &self.text,
            &self.input,
            self.kind,
            self.runner.as_ref(),
            None,
            cancel,
            progress,
        )?;
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        *lock(&self.created) = Some(p);
        Ok(FixResult::succeeded(format!("Đã lưu file mới: {name}")))
    }
    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(lock(&self.created).as_ref().is_some_and(|p| p.is_file()))
    }
}

/// Nút "Lưu thành Word (.docx)" / "Lưu thành PDF": `format` là `docx` hoặc `pdf`.
/// Chữ lấy từ kết quả giữ trong Rust, không nhận chữ từ giao diện.
pub fn preview_save_doc(
    state: &AppState,
    token: u64,
    format: &str,
    runner: Arc<dyn WordRunner>,
) -> Result<FixPreview, String> {
    preview_edited_doc(state, token, format, runner, None)
}

pub fn preview_edited_doc(
    state: &AppState,
    token: u64,
    format: &str,
    runner: Arc<dyn WordRunner>,
    edited: Option<String>,
) -> Result<FixPreview, String> {
    if format == "txt" && edited.is_none() {
        return preview_save(state, token);
    }
    let (input, report) = stored(state, token)?;
    let text = edited.unwrap_or_else(|| report.text());
    if text.len() > 16 * 1024 * 1024 || text.contains('\0') {
        return Err("Nội dung quá 16 MB hoặc có ký tự không hợp lệ.".into());
    }
    if text.trim().is_empty() {
        return Err("Không có chữ nào để lưu.".into());
    }
    if format == "txt" {
        return Ok(fixes::preview(
            state,
            recorded(
                state,
                SaveTextFix {
                    input,
                    text,
                    created: Mutex::new(None),
                },
            ),
        ));
    }
    let kind = match format {
        "docx" => TextDoc::Docx,
        "mathtype" => TextDoc::MathType,
        "pdf" => TextDoc::Pdf,
        _ => return Err("Định dạng không hợp lệ.".into()),
    };
    let fix = SaveDocFix {
        input,
        text,
        kind,
        runner,
        created: Mutex::new(None),
    };
    Ok(fixes::preview(state, recorded(state, fix)))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use pctool_core::framework::SettingsService;
    use pctool_core::ocr::PageMethod;
    use pctool_core::ocr::PageReport;

    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::test_support::{FakeFix, FakeRestorePoints, RecordingSink, TempDir};
    use crate::bridge::video::last_output_folder;

    /// Đọc giả: PDF có 3 trang, ảnh có 1 trang. Trang 2 đọc kém.
    struct FakeOcr {
        installed: bool,
        reads: AtomicUsize,
        reocr_pages: Mutex<Vec<usize>>,
        stop: bool,
    }

    impl FakeOcr {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                installed: true,
                reads: AtomicUsize::new(0),
                reocr_pages: Mutex::new(Vec::new()),
                stop: false,
            })
        }
    }

    fn page(number: usize, text: &str, conf: Option<f32>) -> PageReport {
        PageReport {
            number,
            method: if conf.is_some() {
                PageMethod::FullOcr
            } else {
                PageMethod::TextLayer
            },
            reason: "giả".into(),
            text: text.into(),
            layer_chars: text.len(),
            ocr_words: 0,
            duplicates_dropped: 0,
            ocr_confidence: conf,
            forced_ocr: false,
            error: None,
        }
    }

    impl OcrServices for FakeOcr {
        fn tesseract(&self) -> Option<PathBuf> {
            self.installed.then(|| PathBuf::from("/gia/tesseract.exe"))
        }
        fn has_data(&self, _exe: &Path, code: &str) -> bool {
            code == "eng"
        }
        fn pdfium(&self) -> LibraryStatus {
            LibraryStatus::Missing
        }
        fn install_tesseract_fix(&self) -> Result<Box<dyn Fix>, String> {
            Ok(Box::new(FakeFix::new().0))
        }
        fn data_fix(&self, _exe: &Path) -> Result<Box<dyn Fix>, String> {
            Ok(Box::new(FakeFix::new().0))
        }
        fn pdfium_fix(&self) -> Box<dyn Fix> {
            Box::new(FakeFix::new().0)
        }
        fn read(
            &self,
            path: &Path,
            opts: &ReadOptions,
            cancel: &CancelToken,
            progress: &mut dyn FnMut(&str),
        ) -> Result<OcrReport, Error> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            assert_eq!(opts.spec, "vie");
            if self.stop {
                cancel.cancel();
                return Err(Error::Cancelled);
            }
            progress("Đang đọc trang 1/3...");
            let pages = if is_pdf(path) {
                vec![
                    page(1, "Trang một", None),
                    page(2, "Trang hai", Some(40.0)),
                    page(3, "Trang ba", None),
                ]
            } else {
                vec![page(1, "Ảnh", Some(90.0))]
            };
            Ok(OcrReport { pages })
        }
        fn reocr(
            &self,
            _path: &Path,
            report: &mut OcrReport,
            numbers: &[usize],
            opts: &ReadOptions,
            _cancel: &CancelToken,
            _progress: &mut dyn FnMut(&str),
        ) -> Result<(), Error> {
            assert_eq!(opts.layout, OcrLayout::Block);
            self.reocr_pages.lock().unwrap().extend_from_slice(numbers);
            for p in report.pages.iter_mut() {
                if numbers.contains(&p.number) {
                    p.text = format!("Đọc lại {}", p.number);
                    p.ocr_confidence = Some(95.0);
                    p.forced_ocr = true;
                }
            }
            Ok(())
        }
    }

    fn state(dir: &TempDir) -> AppState {
        AppState::new(
            Arc::new(SettingsService::open(dir.0.join("s.json"))),
            Arc::new(FakeRestorePoints::default()),
        )
    }

    fn file(dir: &TempDir, name: &str) -> String {
        let p = dir.0.join(name);
        std::fs::write(&p, b"goc").unwrap();
        p.to_string_lossy().into_owned()
    }

    fn last(sink: &RecordingSink, id: u64) -> (&'static str, String, Option<serde_json::Value>) {
        match sink.wait_done(id).pop() {
            Some(JobEvent::Done {
                outcome,
                message,
                data,
                ..
            }) => (outcome, message, data),
            other => panic!("{other:?}"),
        }
    }

    fn files_in(dir: &TempDir) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&dir.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n != "s.json")
            .collect();
        v.sort();
        v
    }

    #[test]
    fn status_and_setup_buttons() {
        let dir = TempDir::new("ocr-status");
        let st = state(&dir);
        let svc = FakeOcr::new();
        let s = status(svc.as_ref());
        assert!(s.tesseract);
        assert!(!s.vie && s.eng);
        assert_eq!(s.pdfium, "missing");
        assert_eq!(s.modes.len(), 3);
        assert_eq!(s.layouts.len(), 3);
        assert!(preview_install_tesseract(&st, svc.as_ref()).is_ok());
        assert!(preview_download_data(&st, svc.as_ref()).is_ok());
        let _ = preview_download_pdfium(&st, svc.as_ref());

        let none = FakeOcr {
            installed: false,
            reads: AtomicUsize::new(0),
            reocr_pages: Mutex::new(Vec::new()),
            stop: false,
        };
        let s = status(&none);
        assert!(!s.tesseract && !s.vie && !s.eng);
        assert!(
            preview_download_data(&st, &none).is_err(),
            "chưa cài Tesseract thì chưa tải dữ liệu"
        );
    }

    #[test]
    fn read_refuses_bad_input() {
        let dir = TempDir::new("ocr-bad");
        let st = state(&dir);
        let svc = FakeOcr::new();
        let sink = RecordingSink::new();
        let txt = file(&dir, "a.txt");
        assert!(start_read(&st, sink.clone(), svc.clone(), &txt, 1).is_err());
        let missing = dir.0.join("khong-co.pdf");
        assert!(start_read(&st, sink.clone(), svc.clone(), missing.to_str().unwrap(), 1).is_err());
        let pdf = file(&dir, "a.pdf");
        assert!(
            start_read(&st, sink.clone(), svc.clone(), &pdf, 3).is_err(),
            "kiểu đọc lạ"
        );
        assert!(start_read(&st, sink.clone(), svc.clone(), &"a".repeat(3000), 1).is_err());
        assert_eq!(svc.reads.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn save_as_word_or_pdf_goes_through_word_and_makes_new_file() {
        use pctool_core::system::PowerShellOutput;
        let dir = TempDir::new("ocr-doc");
        let st = state(&dir);
        let svc = FakeOcr::new();
        let sink = RecordingSink::new();
        let pdf = file(&dir, "hop-dong.pdf");
        let id = start_read(&st, sink.clone(), svc.clone(), &pdf, 1).unwrap();
        let token = last(&sink, id).2.unwrap()["token"].as_u64().unwrap();

        // Word giả: ghi vào file rỗng Rust đã giữ chỗ trước khi gọi Word.
        let folder = dir.0.clone();
        let word = move |script: &str, _t: std::time::Duration, _c: &CancelToken| {
            let (ext, data): (&str, &[u8]) = if script.contains("$fmt = 17") {
                (".pdf", b"%PDF-1.7")
            } else {
                (".docx", b"PK\x03\x04")
            };
            for e in std::fs::read_dir(&folder).unwrap() {
                let p = e.unwrap().path();
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                if name.ends_with(ext) && std::fs::metadata(&p).unwrap().len() == 0 {
                    std::fs::write(&p, data).unwrap();
                }
            }
            Ok::<_, Error>(PowerShellOutput {
                exit_code: 0,
                output: "PCTOOL_WORD=OWN".into(),
                error: String::new(),
                timed_out: false,
            })
        };
        let runner: Arc<dyn WordRunner> = Arc::new(word);
        assert!(preview_save_doc(&st, token, "exe", runner.clone()).is_err());
        assert!(preview_save_doc(&st, token + 50, "pdf", runner.clone()).is_err());
        let p = preview_save_doc(&st, token, "docx", runner.clone()).unwrap();
        assert!(
            p.actions[0].contains("hop-dong-chu.docx"),
            "{:?}",
            p.actions
        );
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        let (o, m, _) = last(&sink, id);
        assert_eq!(o, "succeeded", "{m}");
        let p = preview_save_doc(&st, token, "pdf", runner.clone()).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        assert_eq!(last(&sink, id).0, "succeeded");
        assert_eq!(
            files_in(&dir),
            ["hop-dong-chu.docx", "hop-dong-chu.pdf", "hop-dong.pdf"]
        );
        let edited = "Chỉ trang đã chọn";
        let p = preview_edited_doc(&st, token, "txt", runner, Some(edited.into())).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        assert_eq!(last(&sink, id).0, "succeeded");
        let saved = std::fs::read_to_string(dir.0.join("hop-dong-chu.txt")).unwrap();
        assert_eq!(saved.trim_start_matches('\u{feff}').trim(), edited);
    }

    #[test]
    fn read_reocr_and_save_new_file() {
        let dir = TempDir::new("ocr-read");
        let st = state(&dir);
        let svc = FakeOcr::new();
        let sink = RecordingSink::new();
        let pdf = file(&dir, "hop-dong.pdf");

        let id = start_read(&st, sink.clone(), svc.clone(), &pdf, 1).unwrap();
        let (o, _, d) = last(&sink, id);
        assert_eq!(o, "succeeded");
        let d = d.unwrap();
        assert_eq!(d["name"], "hop-dong.pdf");
        assert_eq!(d["isPdf"], true);
        assert_eq!(d["pages"].as_array().unwrap().len(), 3);
        assert_eq!(d["pages"][1]["low"], true);
        assert_eq!(d["pages"][1]["confidence"], 40);
        assert!(d["text"].as_str().unwrap().contains("Trang hai"));
        assert_eq!(files_in(&dir), ["hop-dong.pdf"], "đọc chữ không tạo file");
        let token = d["token"].as_u64().unwrap();

        // OCR lại: số trang lạ, bố cục lạ, mã cũ bị từ chối.
        assert!(start_reocr(&st, sink.clone(), svc.clone(), token, &[4], 1, 2).is_err());
        assert!(start_reocr(&st, sink.clone(), svc.clone(), token, &[], 1, 2).is_err());
        assert!(start_reocr(&st, sink.clone(), svc.clone(), token, &[2], 1, 9).is_err());
        assert_eq!(
            start_reocr(&st, sink.clone(), svc.clone(), token + 50, &[2], 1, 2).unwrap_err(),
            SCAN_EXPIRED
        );
        let id = start_reocr(&st, sink.clone(), svc.clone(), token, &[2], 1, 2).unwrap();
        let d = last(&sink, id).2.unwrap();
        assert_eq!(*svc.reocr_pages.lock().unwrap(), [2]);
        assert_eq!(d["token"].as_u64().unwrap(), token);
        assert_eq!(d["pages"][1]["text"], "Đọc lại 2");
        assert_eq!(d["pages"][0]["text"], "Trang một", "trang khác giữ nguyên");

        // Lưu: chạy thử không tạo file; chạy thật tạo file MỚI, lần hai không ghi đè.
        assert!(preview_save(&st, token + 50).is_err());
        let p = preview_save(&st, token).unwrap();
        assert!(p.actions[0].contains("hop-dong-chu.txt"), "{:?}", p.actions);
        let id = fixes::confirm(&st, sink.clone(), p.token, true).unwrap();
        assert_eq!(last(&sink, id).0, "simulated");
        assert_eq!(files_in(&dir), ["hop-dong.pdf"]);

        for _ in 0..2 {
            let p = preview_save(&st, token).unwrap();
            let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
            let (o, m, _) = last(&sink, id);
            assert_eq!(o, "succeeded", "{m}");
        }
        assert_eq!(
            files_in(&dir),
            ["hop-dong-chu (2).txt", "hop-dong-chu.txt", "hop-dong.pdf"]
        );
        let saved = std::fs::read_to_string(dir.0.join("hop-dong-chu.txt")).unwrap();
        assert!(saved.contains("Đọc lại 2"), "lưu bản đã OCR lại");
        assert_eq!(last_output_folder(&st).unwrap(), dir.0);
    }

    #[test]
    fn stop_and_safe_mode() {
        let dir = TempDir::new("ocr-stop");
        let st = state(&dir);
        let svc = Arc::new(FakeOcr {
            installed: true,
            reads: AtomicUsize::new(0),
            reocr_pages: Mutex::new(Vec::new()),
            stop: true,
        });
        let sink = RecordingSink::new();
        let img = file(&dir, "anh.png");
        let id = start_read(&st, sink.clone(), svc.clone(), &img, 1).unwrap();
        assert_eq!(last(&sink, id).0, "cancelled");
        assert!(st.scans.is_empty(), "dừng thì không giữ kết quả");

        let ok = FakeOcr::new();
        let id = start_read(&st, sink.clone(), ok, &img, 1).unwrap();
        let token = last(&sink, id).2.unwrap()["token"].as_u64().unwrap();
        st.settings.set_safe_mode(true);
        let p = preview_save(&st, token).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        assert_eq!(last(&sink, id).0, "blocked");
        assert_eq!(files_in(&dir), ["anh.png"]);
    }
}
