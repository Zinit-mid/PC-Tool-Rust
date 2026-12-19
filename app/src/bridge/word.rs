//! Màn hình Chuyển Word <-> PDF (dùng Microsoft Word trên máy, chạy ẩn).
//!
//! Đường dẫn đến từ hộp chọn của Windows; Rust kiểm tra lại (lõi `check_input`,
//! `check_output_dir`). Chuyển là một cách sửa đi qua hộp xác nhận + FixExecutor (Chạy thử,
//! Chế độ an toàn, nhật ký). Luôn tạo file MỚI. Kết quả chi tiết và đường dẫn file mới giữ
//! trong Rust; nút Mở file / Mở thư mục không gửi đường dẫn.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use pctool_core::framework::{CancelToken, Error, Fix, FixResult};
use pctool_core::word::input::{BASE_TIMEOUT, MAX_TIMEOUT, check_input, check_output_dir};
use pctool_core::word::{
    ConvertRequest, ConvertResult, Direction, PdfiumOpener, PowerShellWordRunner, PreCheck,
    Verdict, WarningKind, convert, precheck_pdf,
};
use serde::Serialize;

use super::findings::read_output;
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind};
use super::video::{MAX_TEXT, MakesFile, recorded};
use super::{AppState, lock};

pub const NEED_WORD: &str = "Cần cài Microsoft Word trên máy. Tool PC mở Word chạy ẩn để chuyển.";
pub const NEW_FILE_NOTE: &str = "Luôn tạo file MỚI, không sửa file gốc.";

/// Những gì màn hình cần từ máy. Bản thật: [`RealWord`]; test dùng bản giả.
pub trait WordServices: Send + Sync {
    /// Xem trước PDF (chỉ đọc). `Ok(None)`: chưa có thư viện đọc PDF.
    fn precheck(&self, input: &Path, cancel: &CancelToken) -> Result<Option<PreCheck>, Error>;
    fn convert(
        &self,
        req: &ConvertRequest<'_>,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(&str),
    ) -> Result<ConvertResult, Error>;
}

pub struct RealWord;

impl WordServices for RealWord {
    fn precheck(&self, input: &Path, cancel: &CancelToken) -> Result<Option<PreCheck>, Error> {
        precheck_pdf(input, &PdfiumOpener, cancel)
    }
    fn convert(
        &self,
        req: &ConvertRequest<'_>,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(&str),
    ) -> Result<ConvertResult, Error> {
        convert(req, &PowerShellWordRunner, &PdfiumOpener, cancel, progress)
    }
}

pub fn direction(code: &str) -> Result<Direction, String> {
    match code {
        "wordToPdf" => Ok(Direction::WordToPdf),
        "pdfToWord" => Ok(Direction::PdfToWord),
        "pdfLayout" => Ok(Direction::PdfLayout),
        "pdfMath" => Ok(Direction::PdfMath),
        _ => Err("Chiều chuyển không hợp lệ.".into()),
    }
}

fn input_path(dir: Direction, path: &str) -> Result<PathBuf, String> {
    if path.len() > MAX_TEXT {
        return Err("Đường dẫn quá dài.".into());
    }
    let p = PathBuf::from(path);
    if let Some(e) = check_input(dir, Some(&p)) {
        return Err(e);
    }
    Ok(p)
}

/// Thư mục lưu: để trống = cạnh file gốc.
pub(super) fn output_dir(input: &Path, out_dir: &str) -> Result<PathBuf, String> {
    if out_dir.len() > MAX_TEXT {
        return Err("Đường dẫn thư mục lưu quá dài.".into());
    }
    let d = if out_dir.trim().is_empty() {
        input
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| "Không biết thư mục của file gốc.".to_string())?
    } else {
        PathBuf::from(out_dir)
    };
    if let Some(e) = check_output_dir(Some(&d)) {
        return Err(e);
    }
    Ok(d)
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

// ---------------------------------------------------------------- Xem trước PDF

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WarningView {
    pub page: usize,
    pub text: String,
    /// Trang scan: gợi ý dùng thẻ Đọc chữ.
    pub scanned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrecheckView {
    /// `false`: chưa có thư viện đọc PDF, không xem trước được (vẫn chuyển được).
    pub available: bool,
    pub summary: String,
    pub warnings: Vec<WarningView>,
    pub general: Vec<String>,
    pub has_scanned: bool,
}

fn precheck_view(pre: Option<PreCheck>) -> PrecheckView {
    let Some(pre) = pre else {
        return PrecheckView {
            available: false,
            summary: "Chưa có thư viện đọc PDF nên không xem trước được. Vẫn chuyển được; bấm \"Tải thư viện đọc PDF\" ở thẻ Đọc chữ để có xem trước và kiểm tra kết quả.".into(),
            warnings: Vec::new(),
            general: Vec::new(),
            has_scanned: false,
        };
    };
    let warnings: Vec<WarningView> = pre
        .warnings
        .iter()
        .map(|w| WarningView {
            page: w.page,
            text: w.text.clone(),
            scanned: matches!(w.kind, WarningKind::Scanned | WarningKind::HiddenOcrLayer),
        })
        .collect();
    PrecheckView {
        available: true,
        summary: pre.summary(),
        has_scanned: warnings.iter().any(|w| w.scanned),
        warnings,
        general: pre.general.clone(),
    }
}

/// PDF sang Word: xem trước (chỉ đọc). File có mật khẩu / hỏng: việc báo lỗi, không cho chuyển.
pub fn start_precheck(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn WordServices>,
    path: &str,
) -> Result<u64, String> {
    let p = input_path(Direction::PdfToWord, path)?;
    state
        .jobs
        .start(sink, JobKind::ReadOnly, move |progress, cancel| {
            progress("Đang xem trước file PDF...");
            read_output(svc.precheck(&p, cancel).map(precheck_view), "Đã xem trước.")
        })
}

// ---------------------------------------------------------------- Chuyển

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultLine {
    pub text: String,
    /// Chỗ lệch quan trọng: in đậm.
    pub bold: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WordResultView {
    pub file_name: String,
    /// Có chỗ nghi lệch (tô vàng); `false` = không thấy chỗ lệch trong những gì kiểm tra được.
    pub suspect: bool,
    pub lines: Vec<ResultLine>,
    pub shared_word: bool,
}

fn result_view(r: &ConvertResult) -> WordResultView {
    let important: Vec<&str> = r
        .verify
        .issues
        .iter()
        .filter(|i| i.important)
        .map(|i| i.text.as_str())
        .collect();
    WordResultView {
        file_name: file_name(&r.output),
        suspect: r.verify.verdict == Verdict::Suspect,
        lines: r
            .summary()
            .lines()
            .map(|l| ResultLine {
                text: l.to_string(),
                bold: l
                    .strip_prefix("- ")
                    .is_some_and(|rest| important.contains(&rest)),
            })
            .collect(),
        shared_word: r.shared_word,
    }
}

/// Chuyển một file bằng Word. Xong thì nhớ file mới + kết quả chi tiết.
pub struct WordConvertFix {
    svc: Arc<dyn WordServices>,
    direction: Direction,
    input: PathBuf,
    out_dir: PathBuf,
    created: Mutex<Option<PathBuf>>,
    result_slot: Arc<Mutex<Option<WordResultView>>>,
}

impl MakesFile for WordConvertFix {
    fn created(&self) -> Option<PathBuf> {
        lock(&self.created).clone()
    }
}

impl Fix for WordConvertFix {
    fn title(&self) -> &str {
        self.direction.title()
    }
    fn actions(&self) -> Vec<String> {
        vec![
            format!(
                "Chuyển {} bằng Microsoft Word chạy ẩn: {}",
                self.direction.title(),
                file_name(&self.input)
            ),
            format!(
                "Lưu thành file MỚI (đuôi {}) trong thư mục: {}. File gốc giữ nguyên; không ghi đè file nào",
                self.direction.output_extension(),
                self.out_dir.display()
            ),
            format!(
                "Chờ tối đa {} đến {} phút tùy số trang. Quá giờ hoặc bấm Dừng thì chỉ đóng Word do Tool PC mở và xóa file làm dở",
                BASE_TIMEOUT.as_secs() / 60,
                MAX_TIMEOUT.as_secs() / 60
            ),
            "Làm xong so số trang và chữ (nếu có thư viện đọc PDF). Bố cục, hình ảnh, phông chữ chưa kiểm tra được".into(),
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
        *lock(&self.result_slot) = None;
        let req = ConvertRequest {
            direction: self.direction,
            input: &self.input,
            out_dir: &self.out_dir,
            temp_root: None,
        };
        let r = self.svc.convert(&req, cancel, progress)?;
        *lock(&self.created) = Some(r.output.clone());
        *lock(&self.result_slot) = Some(result_view(&r));
        Ok(FixResult::succeeded(r.summary()))
    }
    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(lock(&self.created).as_ref().is_some_and(|p| p.is_file()))
    }
}

/// Nút "Chuyển". `direction` = `wordToPdf` / `pdfToWord`; `out_dir` trống = cạnh file gốc.
pub fn preview_convert(
    state: &AppState,
    svc: Arc<dyn WordServices>,
    direction_code: &str,
    path: &str,
    out_dir: &str,
) -> Result<FixPreview, String> {
    let dir = direction(direction_code)?;
    let input = input_path(dir, path)?;
    let out_dir = output_dir(&input, out_dir)?;
    let fix = WordConvertFix {
        svc,
        direction: dir,
        input,
        out_dir,
        created: Mutex::new(None),
        result_slot: Arc::clone(&state.word_result),
    };
    Ok(fixes::preview(state, recorded(state, fix)))
}

/// Kết quả chi tiết của lần chuyển gần nhất (sau khi việc báo xong).
pub fn last_result(state: &AppState) -> Option<WordResultView> {
    lock(&state.word_result).clone()
}

/// Nút "Mở file": file vừa tạo gần nhất (Rust nhớ, không nhận từ giao diện).
pub fn last_output_file(state: &AppState) -> Result<PathBuf, String> {
    lock(&state.last_output)
        .clone()
        .filter(|p| p.is_file())
        .ok_or_else(|| "Chưa có file kết quả nào.".to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use pctool_core::framework::SettingsService;
    use pctool_core::word::{Issue, PageWarning, VerifyReport};

    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::test_support::{FakeRestorePoints, RecordingSink, TempDir};

    /// Word giả: ghi file kết quả rồi báo một chỗ lệch quan trọng.
    /// File tên có "mat-khau" thì xem trước báo lỗi; "khong-thu-vien" thì không xem trước được.
    struct FakeWord {
        runs: AtomicUsize,
        stop: bool,
    }

    impl FakeWord {
        fn new(stop: bool) -> Arc<Self> {
            Arc::new(Self {
                runs: AtomicUsize::new(0),
                stop,
            })
        }
    }

    impl WordServices for FakeWord {
        fn precheck(&self, input: &Path, _c: &CancelToken) -> Result<Option<PreCheck>, Error> {
            let name = file_name(input);
            if name.contains("mat-khau") {
                return Err(Error::other("File có mật khẩu."));
            }
            if name.contains("khong-thu-vien") {
                return Ok(None);
            }
            Ok(Some(PreCheck {
                page_count: 2,
                warnings: vec![PageWarning {
                    page: 2,
                    kind: WarningKind::Scanned,
                    text: "Trang scan".into(),
                }],
                general: Vec::new(),
            }))
        }
        fn convert(
            &self,
            req: &ConvertRequest<'_>,
            cancel: &CancelToken,
            progress: &mut dyn FnMut(&str),
        ) -> Result<ConvertResult, Error> {
            self.runs.fetch_add(1, Ordering::SeqCst);
            progress("Đang chuyển...");
            if self.stop {
                cancel.cancel();
                return Err(Error::Cancelled);
            }
            let stem = req.input.file_stem().unwrap().to_string_lossy();
            let out = req
                .out_dir
                .join(format!("{stem}{}", req.direction.output_extension()));
            std::fs::write(&out, b"ket qua").unwrap();
            Ok(ConvertResult {
                direction: req.direction,
                output: out,
                verify: VerifyReport {
                    verdict: Verdict::Suspect,
                    word_pages: Some(3),
                    pdf_pages: Some(2),
                    checked_words: 10,
                    found_words: 9,
                    issues: vec![Issue {
                        page: None,
                        text: "Số trang khác nhau".into(),
                        important: true,
                    }],
                    not_checked: Vec::new(),
                },
                precheck: None,
                shared_word: true,
            })
        }
    }

    fn state(dir: &TempDir) -> AppState {
        AppState::new(
            Arc::new(SettingsService::open(dir.0.join("s.json"))),
            Arc::new(FakeRestorePoints::default()),
        )
    }

    fn file(dir: &Path, name: &str) -> String {
        let p = dir.join(name);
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

    fn files_in(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n != "s.json" && n != "ra")
            .collect();
        v.sort();
        v
    }

    #[test]
    fn refuses_bad_input() {
        let dir = TempDir::new("word-bad");
        let st = state(&dir);
        let svc = FakeWord::new(false);
        let doc = file(&dir.0, "a.docx");
        let pdf = file(&dir.0, "a.pdf");
        let p = |d: &str, f: &str, o: &str| preview_convert(&st, svc.clone(), d, f, o);
        assert!(p("lung-tung", &doc, "").is_err());
        assert!(p("pdfToWord", &doc, "").is_err(), "sai đuôi theo chiều");
        assert!(p("wordToPdf", &pdf, "").is_err());
        let missing = dir.0.join("khong-co.docx");
        assert!(p("wordToPdf", missing.to_str().unwrap(), "").is_err());
        let not_dir = dir.0.join("khong-co-thu-muc");
        assert!(p("wordToPdf", &doc, not_dir.to_str().unwrap()).is_err());
        assert!(p("wordToPdf", &doc, &"a".repeat(3000)).is_err());
        assert!(st.pending.is_empty());
        let sink = RecordingSink::new();
        assert!(start_precheck(&st, sink, svc.clone(), &doc).is_err());
        assert_eq!(svc.runs.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn precheck_shows_warnings_and_blocks_bad_pdf() {
        let dir = TempDir::new("word-pre");
        let st = state(&dir);
        let svc = FakeWord::new(false);
        let sink = RecordingSink::new();

        let id = start_precheck(&st, sink.clone(), svc.clone(), &file(&dir.0, "scan.pdf")).unwrap();
        let d = last(&sink, id).2.unwrap();
        assert_eq!(d["available"], true);
        assert_eq!(d["hasScanned"], true);
        assert_eq!(d["warnings"][0]["page"], 2);

        let id = start_precheck(
            &st,
            sink.clone(),
            svc.clone(),
            &file(&dir.0, "khong-thu-vien.pdf"),
        )
        .unwrap();
        let d = last(&sink, id).2.unwrap();
        assert_eq!(d["available"], false);

        let id = start_precheck(
            &st,
            sink.clone(),
            svc.clone(),
            &file(&dir.0, "mat-khau.pdf"),
        )
        .unwrap();
        let (o, m, d) = last(&sink, id);
        assert_eq!(o, "failed");
        assert!(m.contains("mật khẩu"));
        assert!(d.is_none());
    }

    #[test]
    fn convert_dry_run_then_real_run_into_chosen_folder() {
        let dir = TempDir::new("word-conv");
        let st = state(&dir);
        let svc = FakeWord::new(false);
        let sink = RecordingSink::new();
        let doc = file(&dir.0, "bao-cao.docx");
        let out = dir.0.join("ra");
        std::fs::create_dir(&out).unwrap();

        let p =
            preview_convert(&st, svc.clone(), "wordToPdf", &doc, out.to_str().unwrap()).unwrap();
        assert_eq!(p.title, "Word sang PDF");
        assert!(p.actions.iter().any(|a| a.contains("file MỚI")));
        let id = fixes::confirm(&st, sink.clone(), p.token, true).unwrap();
        assert_eq!(last(&sink, id).0, "simulated");
        assert_eq!(
            svc.runs.load(Ordering::SeqCst),
            0,
            "chạy thử không gọi Word"
        );
        assert!(last_result(&st).is_none());

        let p =
            preview_convert(&st, svc.clone(), "wordToPdf", &doc, out.to_str().unwrap()).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        let (o, m, _) = last(&sink, id);
        assert_eq!(o, "succeeded", "{m}");
        assert!(!m.contains("100%") && !m.to_lowercase().contains("hoàn hảo"));
        assert_eq!(files_in(&out), ["bao-cao.pdf"]);
        assert_eq!(files_in(&dir.0), ["bao-cao.docx"], "file gốc giữ nguyên");
        let r = last_result(&st).unwrap();
        assert!(r.suspect && r.shared_word);
        assert_eq!(r.file_name, "bao-cao.pdf");
        assert!(
            r.lines
                .iter()
                .any(|l| l.bold && l.text.contains("Số trang khác nhau")),
            "{:?}",
            r.lines
        );
        assert_eq!(last_output_file(&st).unwrap(), out.join("bao-cao.pdf"));

        // Thư mục lưu để trống: cạnh file gốc.
        let pdf = file(&dir.0, "don.pdf");
        let p = preview_convert(&st, svc.clone(), "pdfToWord", &pdf, "").unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        assert_eq!(last(&sink, id).0, "succeeded");
        assert!(files_in(&dir.0).contains(&"don.docx".to_string()));
    }

    #[test]
    fn stop_and_safe_mode() {
        let dir = TempDir::new("word-stop");
        let st = state(&dir);
        let sink = RecordingSink::new();
        let doc = file(&dir.0, "a.docx");

        let stop = FakeWord::new(true);
        let p = preview_convert(&st, stop.clone(), "wordToPdf", &doc, "").unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        assert_eq!(last(&sink, id).0, "cancelled");
        assert_eq!(files_in(&dir.0), ["a.docx"]);
        assert!(last_result(&st).is_none());
        assert!(last_output_file(&st).is_err());

        st.settings.set_safe_mode(true);
        let svc = FakeWord::new(false);
        let p = preview_convert(&st, svc.clone(), "wordToPdf", &doc, "").unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        assert_eq!(last(&sink, id).0, "blocked");
        assert_eq!(svc.runs.load(Ordering::SeqCst), 0);
    }
}
