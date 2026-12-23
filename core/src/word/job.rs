//! Chuyển Word → PDF và PDF → Word bằng Microsoft Word trên máy. Viết lại từ
//! `WordConvert.RunAsync` (C#), kèm cải tiến:
//! - PDF → Word: xem trước PDF và cảnh báo (trang scan, nhiều cột, bảng, lỗi font) — [`precheck_pdf`].
//! - Sau khi chuyển: so số trang, chữ, con số, số thứ tự — [`super::verify`]. Không khẳng định 100%.
//! - Quá giờ / bấm Dừng: chỉ đóng đúng Word do PC Tool mở, không đụng Word người dùng đang mở;
//!   xóa file dở do lần chạy này tạo và thư mục tạm. File gốc không bao giờ bị sửa.
//! - Thời gian chờ theo số trang: 5 phút + 2 giây/trang, tối đa 20 phút.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::input::{Direction, check_input, check_output_dir, reserve_output, timeout_for};
use super::precheck::{PageInfo, PreCheck, analyze};
use super::script::{
    KillOutcome, MODE_PREFIX, ScriptPaths, WordOwner, convert_script, kill_script, parse_marker,
    text_script,
};
use super::verify::{MAX_INFO_BYTES, VerifyReport, WordInfo, verify};
use crate::framework::{CancelToken, Error, logger};
use crate::ocr::pdfium::{PdfSource, PdfiumDocument, load_verified};
use crate::system::{PowerShellOutput, PowerShellRunner, ScriptRunner};
use crate::video::info::full_path;
use crate::video::job::{remove_own_file, temp_file};

/// Cách chạy đoạn PowerShell điều khiển Word, với thời gian chờ cho từng lần.
/// Bản thật là [`PowerShellWordRunner`]; kiểm thử dùng hàm giả `|script, timeout, cancel| ...`.
pub trait WordRunner: Send + Sync {
    fn run(
        &self,
        script: &str,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> Result<PowerShellOutput, Error>;
}

impl<F> WordRunner for F
where
    F: Fn(&str, Duration, &CancelToken) -> Result<PowerShellOutput, Error> + Send + Sync,
{
    fn run(
        &self,
        script: &str,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> Result<PowerShellOutput, Error> {
        self(script, timeout, cancel)
    }
}

/// Chạy bằng Windows PowerShell thật.
pub struct PowerShellWordRunner;

impl WordRunner for PowerShellWordRunner {
    fn run(
        &self,
        script: &str,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> Result<PowerShellOutput, Error> {
        PowerShellRunner::new(timeout).run(script, cancel)
    }
}

/// Lỗi khi mở PDF để xem trước / kiểm tra.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PdfOpenError {
    /// Chưa có thư viện đọc PDF: vẫn chuyển được nhưng không xem trước / kiểm tra được.
    LibraryMissing(String),
    /// File hỏng, có mật khẩu...: từ chối.
    Bad(String),
}

/// Cách mở PDF. Bản thật là [`PdfiumOpener`].
pub trait PdfOpener {
    fn open(&self, path: &Path) -> Result<Box<dyn PdfSource>, PdfOpenError>;
}

impl<F> PdfOpener for F
where
    F: Fn(&Path) -> Result<Box<dyn PdfSource>, PdfOpenError>,
{
    fn open(&self, path: &Path) -> Result<Box<dyn PdfSource>, PdfOpenError> {
        self(path)
    }
}

/// Mở PDF bằng PDFium đã cài (kiểm SHA256 trước khi nạp).
pub struct PdfiumOpener;

impl PdfOpener for PdfiumOpener {
    fn open(&self, path: &Path) -> Result<Box<dyn PdfSource>, PdfOpenError> {
        let lib = load_verified().map_err(PdfOpenError::LibraryMissing)?;
        PdfiumDocument::open_with(lib, path)
            .map(|d| Box::new(d) as Box<dyn PdfSource>)
            .map_err(PdfOpenError::Bad)
    }
}

/// Thời gian chờ cho đoạn đóng Word bị treo.
pub const KILL_TIMEOUT: Duration = Duration::from_secs(60);

/// Kết quả một lần chuyển.
#[derive(Debug, Clone, PartialEq)]
pub struct ConvertResult {
    pub direction: Direction,
    /// File MỚI vừa tạo.
    pub output: PathBuf,
    pub verify: VerifyReport,
    /// Cảnh báo xem trước (chỉ PDF → Word, khi đọc được PDF).
    pub precheck: Option<PreCheck>,
    /// Windows ghép vào Word đang mở của người dùng (PC Tool không đóng Word đó).
    pub shared_word: bool,
}

impl ConvertResult {
    pub fn summary(&self) -> String {
        let name = self
            .output
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut s = format!("Đã tạo file mới: {name}.\n{}", self.verify.summary());
        if self.shared_word {
            s.push('\n');
            s.push_str(SHARED_NOTE);
        }
        s
    }
}

const SHARED_NOTE: &str = "Tool PC đã dùng chung Word đang mở trên máy nên không đóng Word đó.";

/// Thư mục tạm riêng cho một lần chạy; tự xóa khi xong, khi dừng hay khi lỗi.
struct TempDir(PathBuf);

impl TempDir {
    fn new(root: Option<&Path>) -> Result<Self, Error> {
        let p = temp_file("PCTool-word", "");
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

/// File kết quả do lần chạy này tạo: tự xóa nếu không được giữ lại.
struct OwnOutput {
    path: PathBuf,
    keep: bool,
}

impl OwnOutput {
    fn discard(&mut self) -> bool {
        self.keep = true;
        remove_own_file(&self.path)
    }
}

impl Drop for OwnOutput {
    fn drop(&mut self) {
        if !self.keep {
            remove_own_file(&self.path);
        }
    }
}

fn open_pdf(
    pdf: &dyn PdfOpener,
    path: &Path,
    cancel: &CancelToken,
) -> Result<Option<Vec<PageInfo>>, Error> {
    match pdf.open(path) {
        Ok(src) => {
            if src.page_count() == 0 {
                return Err(Error::other("File PDF không có trang nào."));
            }
            analyze(src.as_ref(), cancel).map(Some)
        }
        Err(PdfOpenError::LibraryMissing(e)) => {
            logger::warn(&format!("Word/PDF: không xem trước được PDF: {e}"));
            Ok(None)
        }
        Err(PdfOpenError::Bad(e)) => Err(Error::Other(e)),
    }
}

/// Xem trước file PDF trước khi chuyển sang Word (CHỈ ĐỌC). `Ok(None)` khi chưa có thư viện
/// đọc PDF (vẫn chuyển được nhưng không cảnh báo được). File có mật khẩu / hỏng: `Err`.
pub fn precheck_pdf(
    input: &Path,
    pdf: &dyn PdfOpener,
    cancel: &CancelToken,
) -> Result<Option<PreCheck>, Error> {
    if let Some(e) = check_input(Direction::PdfToWord, Some(input)) {
        return Err(Error::Other(e));
    }
    let full = full_path(input).unwrap_or_else(|| input.to_path_buf());
    Ok(open_pdf(pdf, &full, cancel)?.map(|p| PreCheck::from_pages(&p)))
}

/// Đổi lỗi của Word thành câu dễ hiểu (giống C#, thêm trường hợp mật khẩu).
pub fn friendly_error(stderr: &str) -> String {
    let msg = stderr.trim();
    let low = msg.to_lowercase();
    if low.contains("word.application")
        || low.contains("80040154")
        || low.contains("class not registered")
        || low.contains("cannot load com type")
    {
        return "Máy chưa cài Microsoft Word nên không chuyển được.".into();
    }
    if low.contains("password") || low.contains("mật khẩu") {
        return "File có mật khẩu. Tool PC không mở file có mật khẩu; hãy bỏ mật khẩu rồi thử lại."
            .into();
    }
    if msg.is_empty() {
        "Không chuyển được.".into()
    } else {
        format!("Word báo lỗi: {msg}")
    }
}

/// Đóng Word do PC Tool mở (nếu còn) sau khi quá giờ / bị dừng / lỗi. Trả về câu báo người dùng
/// (rỗng nếu không có gì cần báo).
fn stop_own_word(marker: &Path, runner: &dyn WordRunner) -> String {
    let Ok(text) = std::fs::read_to_string(marker) else {
        // Chưa kịp chạy tới bước tạo Word.
        return String::new();
    };
    let Some(owner) = parse_marker(&text) else {
        logger::warn("Word/PDF: file đánh dấu Word không đọc được, không đóng Word nào.");
        return "Không xác định được Word do Tool PC mở nên không đóng Word nào. Nếu thấy WINWORD.EXE chạy ẩn trong Task Manager, hãy khởi động lại máy.".into();
    };
    let Some(script) = kill_script(&owner) else {
        logger::info("Word/PDF: Word dùng chung với người dùng, không đóng.");
        return format!("{SHARED_NOTE} Nếu Word bị treo, hãy tự lưu bài và đóng Word.");
    };
    let out = runner.run(&script, KILL_TIMEOUT, &CancelToken::new());
    let outcome = out
        .as_ref()
        .ok()
        .and_then(|o| KillOutcome::parse(&o.output));
    logger::info(&format!(
        "Word/PDF: đóng Word của Tool PC ({owner:?}): {outcome:?}"
    ));
    match (outcome, out) {
        (Some(KillOutcome::Killed), _) => "Đã đóng Word chạy ẩn do Tool PC mở.".into(),
        (Some(KillOutcome::Gone | KillOutcome::NotOurs | KillOutcome::NoneFound), _) => {
            String::new()
        }
        (Some(KillOutcome::Ambiguous), _) => {
            "Không chắc Word nào là của Tool PC nên không đóng Word nào. Nếu thấy WINWORD.EXE chạy ẩn trong Task Manager, hãy khởi động lại máy.".into()
        }
        (Some(KillOutcome::StillRunning), _) => {
            "Đã ra lệnh đóng Word chạy ẩn do Tool PC mở nhưng Word vẫn chạy. Hãy khởi động lại máy.".into()
        }
        (None, Err(e)) => format!("Không chạy được lệnh đóng Word chạy ẩn: {e}"),
        (None, Ok(o)) => format!(
            "Lệnh đóng Word chạy ẩn trả kết quả lạ: {}",
            o.error.trim()
        ),
    }
}

fn join_note(msg: String, note: &str) -> String {
    if note.is_empty() {
        msg
    } else {
        format!("{msg} {note}")
    }
}

fn read_info(path: &Path) -> WordInfo {
    let bad = |e: String| WordInfo {
        error: Some(e),
        ..Default::default()
    };
    match std::fs::metadata(path) {
        Ok(m) if m.len() > MAX_INFO_BYTES => {
            return bad("thông tin quá lớn".into());
        }
        Ok(_) => {}
        Err(_) => return bad("không thấy file thông tin".into()),
    }
    match std::fs::read(path) {
        Ok(b) => WordInfo::parse(&String::from_utf8_lossy(&b)).unwrap_or_else(bad),
        Err(e) => bad(e.to_string()),
    }
}

/// Lưu chữ đã đọc (thẻ Đọc chữ) thành tài liệu Word hoặc PDF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextDoc {
    Docx,
    MathType,
    Pdf,
}

impl TextDoc {
    pub fn extension(self) -> &'static str {
        match self {
            TextDoc::Docx | TextDoc::MathType => ".docx",
            TextDoc::Pdf => ".pdf",
        }
    }

    /// Mã định dạng của Word khi lưu (wdFormatXMLDocument = 16, wdFormatPDF = 17).
    fn word_format(self) -> u32 {
        match self {
            TextDoc::Docx | TextDoc::MathType => 16,
            TextDoc::Pdf => 17,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TextDoc::Docx => "Word (.docx)",
            TextDoc::MathType => "Word với công thức MathType OLE (.docx)",
            TextDoc::Pdf => "PDF",
        }
    }

    /// Mấy byte đầu của file đúng loại: .docx là file zip (`PK`), PDF bắt đầu bằng `%PDF`.
    fn magic(self) -> &'static [u8] {
        match self {
            TextDoc::Docx | TextDoc::MathType => b"PK",
            TextDoc::Pdf => b"%PDF",
        }
    }
}

/// Tên file kết quả dự kiến: `<tên gốc>-chu.docx` / `-chu.pdf` cạnh file gốc (trùng thì thêm số).
pub fn text_doc_path(input: &Path, kind: TextDoc) -> PathBuf {
    let full = full_path(input).unwrap_or_else(|| input.to_path_buf());
    let dir = full.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = full
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    crate::video::info::unique_path(&dir, &format!("{stem}-chu"), kind.extension())
}

fn reserve_text_doc(input: &Path, kind: TextDoc) -> std::io::Result<PathBuf> {
    for _ in 0..50 {
        let target = text_doc_path(input, kind);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(_) => return Ok(target),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("không tìm được tên file trống"))
}

/// Lưu `text` thành file Word / PDF MỚI cạnh `input` bằng Microsoft Word trên máy.
/// Không ghi đè file nào; lỗi / bấm Dừng thì xóa file dở và đóng Word do Tool PC mở.
pub fn save_text_as(
    text: &str,
    input: &Path,
    kind: TextDoc,
    runner: &dyn WordRunner,
    temp_root: Option<&Path>,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(&str),
) -> Result<PathBuf, Error> {
    if text.trim().is_empty() {
        return Err(Error::other("Không có chữ nào để lưu."));
    }
    let dir = full_path(input)
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    if let Some(e) = check_output_dir(Some(&dir)) {
        return Err(Error::Other(e));
    }
    cancel.check()?;
    let temp = TempDir::new(temp_root)?;
    let txt = temp.0.join("chu.txt");
    std::fs::write(&txt, text.as_bytes())
        .map_err(|e| Error::other(format!("Không ghi được file tạm: {e}")))?;
    let marker = temp.0.join("word.txt");
    let output = reserve_text_doc(input, kind)
        .map_err(|e| Error::other(format!("Không tạo được file kết quả: {e}")))?;
    let mut own = OwnOutput {
        path: output.clone(),
        keep: false,
    };
    let timeout = timeout_for(None);
    progress(&format!(
        "Đang lưu thành {} bằng Microsoft Word (chạy ẩn, chờ tối đa {} phút)...",
        kind.label(),
        timeout.as_secs().div_ceil(60)
    ));
    logger::info(&format!(
        "Đọc chữ: lưu thành {} -> {}",
        kind.label(),
        output.display()
    ));
    let script = if kind == TextDoc::MathType {
        super::script::mathtype_script(&txt, &output, &marker)
    } else {
        text_script(&txt, &output, &marker, kind.word_format())
    };
    let o = match runner.run(&script, timeout, cancel) {
        Ok(o) => o,
        Err(e) => {
            let note = stop_own_word(&marker, runner);
            own.discard();
            return Err(match e {
                Error::Cancelled => Error::Cancelled,
                Error::Other(m) => {
                    let msg = if m.contains("chạy quá") {
                        "Word chạy quá lâu nên đã dừng. Đã bỏ file dở.".to_string()
                    } else {
                        m
                    };
                    Error::Other(join_note(msg, &note))
                }
            });
        }
    };
    if o.exit_code != 0 {
        let note = stop_own_word(&marker, runner);
        own.discard();
        let msg = friendly_error(&o.error);
        logger::warn(&format!("Đọc chữ: {msg} ({})", o.error.trim()));
        return Err(Error::Other(join_note(msg, &note)));
    }
    let head = std::fs::read(&output)
        .map(|b| b.into_iter().take(8).collect::<Vec<u8>>())
        .unwrap_or_default();
    if !head.starts_with(kind.magic()) {
        own.discard();
        return Err(Error::other(format!(
            "Word báo xong nhưng file {} tạo ra không đúng dạng. Đã bỏ file lỗi.",
            kind.label()
        )));
    }
    own.keep = true;
    Ok(output)
}

/// Yêu cầu chuyển.
pub struct ConvertRequest<'a> {
    pub direction: Direction,
    pub input: &'a Path,
    pub out_dir: &'a Path,
    /// Nơi đặt thư mục tạm (mặc định thư mục tạm của Windows). Dùng cho kiểm thử.
    pub temp_root: Option<&'a Path>,
}

/// Chuyển một file. Luôn tạo file MỚI, không sửa file gốc. `Err(Error::Cancelled)` khi bấm Dừng.
pub fn convert(
    req: &ConvertRequest<'_>,
    runner: &dyn WordRunner,
    pdf: &dyn PdfOpener,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(&str),
) -> Result<ConvertResult, Error> {
    let dir = req.direction;
    if let Some(e) = check_input(dir, Some(req.input)) {
        return Err(Error::Other(e));
    }
    if let Some(e) = check_output_dir(Some(req.out_dir)) {
        return Err(Error::Other(e));
    }
    let input = full_path(req.input).unwrap_or_else(|| req.input.to_path_buf());
    let out_dir = full_path(req.out_dir).unwrap_or_else(|| req.out_dir.to_path_buf());
    cancel.check()?;

    let mut source_pages = None;
    let mut precheck = None;
    if dir != Direction::WordToPdf {
        progress("Đang xem trước file PDF...");
        source_pages = open_pdf(pdf, &input, cancel)?;
        precheck = source_pages.as_deref().map(PreCheck::from_pages);
    }
    let timeout = timeout_for(source_pages.as_ref().map(Vec::len));

    let temp = TempDir::new(req.temp_root)?;
    let info_path = temp.0.join("thong-tin.json");
    let marker = temp.0.join("word.txt");
    let output = reserve_output(&out_dir, &input, dir)
        .map_err(|e| Error::other(format!("Không tạo được file kết quả: {e}")))?;
    let mut own = OwnOutput {
        path: output.clone(),
        keep: false,
    };
    let script = convert_script(
        dir,
        &ScriptPaths {
            input: &input,
            output: &output,
            info: &info_path,
            marker: &marker,
        },
    );
    progress(&format!(
        "Đang chuyển {} bằng Microsoft Word (chạy ẩn, chờ tối đa {} phút)...",
        dir.title(),
        timeout.as_secs().div_ceil(60)
    ));
    logger::info(&format!(
        "Word/PDF: {} {} -> {}",
        dir.title(),
        input.display(),
        output.display()
    ));

    let run = runner.run(&script, timeout, cancel);
    let o = match run {
        Ok(o) => o,
        Err(e) => {
            // Quá giờ, bị dừng, hoặc không chạy được PowerShell: đóng Word của PC Tool TRƯỚC
            // (Word còn giữ khóa file), rồi mới xóa file dở.
            let note = stop_own_word(&marker, runner);
            own.discard();
            return Err(match e {
                Error::Cancelled => {
                    if !note.is_empty() {
                        logger::info(&format!("Word/PDF: đã dừng. {note}"));
                    }
                    Error::Cancelled
                }
                Error::Other(m) => {
                    let msg = if m.contains("chạy quá") {
                        format!(
                            "Word chạy quá lâu (hơn {} phút) nên đã dừng. Đã bỏ file dở.",
                            timeout.as_secs().div_ceil(60)
                        )
                    } else {
                        m
                    };
                    logger::warn(&format!("Word/PDF: {msg} {note}"));
                    Error::Other(join_note(msg, &note))
                }
            });
        }
    };
    if o.exit_code != 0 {
        let note = stop_own_word(&marker, runner);
        own.discard();
        let msg = friendly_error(&o.error);
        logger::warn(&format!("Word/PDF: {msg} ({})", o.error.trim()));
        return Err(Error::Other(join_note(msg, &note)));
    }
    let shared_word = o
        .output
        .lines()
        .any(|l| l.trim() == format!("{MODE_PREFIX}SHARED"))
        || matches!(
            std::fs::read_to_string(&marker)
                .ok()
                .as_deref()
                .and_then(parse_marker),
            Some(WordOwner::Shared)
        );
    let size = std::fs::metadata(&output).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        own.discard();
        return Err(Error::other(
            "Word báo xong nhưng không thấy file kết quả. Đã bỏ qua.",
        ));
    }

    progress("Đang kiểm tra kết quả...");
    let info = read_info(&info_path);
    let pdf_pages = match dir {
        Direction::PdfToWord | Direction::PdfLayout | Direction::PdfMath => source_pages,
        Direction::WordToPdf => match open_pdf(pdf, &output, cancel) {
            Ok(p) => p,
            Err(Error::Cancelled) => {
                own.discard();
                return Err(Error::Cancelled);
            }
            Err(Error::Other(e)) => {
                own.discard();
                return Err(Error::other(format!(
                    "File PDF Word vừa tạo không mở được ({e}). Đã bỏ file lỗi."
                )));
            }
        },
    };
    let mut report = verify(dir, &info, pdf_pages.as_deref());
    if dir == Direction::PdfMath {
        let count = o.output.lines().find_map(|line| {
            line.trim()
                .strip_prefix("PCTOOL_EQUATIONS=")?
                .parse::<u32>()
                .ok()
        });
        report.not_checked.push(match count {
            Some(0) => "Không tìm thấy phương trình Word. Hãy kiểm tra lại tài liệu.".into(),
            Some(n) => format!("Có {n} phương trình Word (OMML). Hãy kiểm tra dấu, số mũ và phân số trước khi chuyển bằng MathType 7 → Convert Equations."),
            None => "Chưa xác định được số phương trình Word.".into(),
        });
    }
    own.keep = true;
    logger::info(&format!(
        "Word/PDF: xong {} ({:?}, {} chỗ nghi lệch)",
        output.display(),
        report.verdict,
        report.issues.len()
    ));
    Ok(ConvertResult {
        direction: dir,
        output,
        verify: report,
        precheck,
        shared_word,
    })
}

/// Tách theo thứ tự trang của bản xem. Chỉ công bố kết quả sau khi Word đóng file.
pub struct SplitWord {
    pub input: PathBuf,
    pub dir: PathBuf,
    pub total: usize,
    pub spec: String,
    pub each: bool,
}

impl SplitWord {
    fn plan(&self) -> Result<Vec<usize>, String> {
        if let Some(msg) = check_input(Direction::WordToPdf, Some(&self.input))
            .or_else(|| check_output_dir(Some(&self.dir)))
        {
            return Err(msg);
        }
        let pages = crate::pdftools::pages::parse(&self.spec, self.total)?;
        if self.each && pages.len() > 500 {
            return Err("Chỉ tách tối đa 500 file mỗi lần.".into());
        }
        Ok(pages.into_iter().map(|p| p + 1).collect())
    }

    pub fn validate(&self) -> Result<(), String> {
        self.plan().map(|_| ())
    }

    pub fn run(
        &self,
        runner: &dyn WordRunner,
        cancel: &CancelToken,
    ) -> Result<Vec<PathBuf>, Error> {
        cancel.check()?;
        let pages = self.plan().map_err(Error::Other)?;
        let temp = TempDir::new(None)?;
        let marker = temp.0.join("word.txt");
        let info = temp.0.join("pages.txt");
        let list = pages.iter().map(usize::to_string).collect::<Vec<_>>();
        let rows = list.join(if self.each { "\n" } else { "," });
        let io_error = |e: std::io::Error| Error::other(format!("Không xuất được Word: {e}"));
        std::fs::write(&info, format!("{}\n{rows}", self.total)).map_err(io_error)?;
        let script = super::script::split_script(&ScriptPaths {
            input: &self.input,
            output: &temp.0,
            info: &info,
            marker: &marker,
        });
        match runner.run(&script, timeout_for(Some(pages.len())), cancel) {
            Ok(o) if o.exit_code == 0 => {}
            Ok(o) => {
                stop_own_word(&marker, runner);
                if o.error.contains("PCTOOL_PAGE_MISMATCH") {
                    return Err(Error::other(
                        "Số trang Word khác bản xem. Mở lại tài liệu hoặc chọn xuất PDF.",
                    ));
                }
                return Err(Error::Other(friendly_error(&o.error)));
            }
            Err(e) => {
                stop_own_word(&marker, runner);
                return Err(e);
            }
        }
        let stem = self.input.file_stem().unwrap_or_default().to_string_lossy();
        let mut files = Vec::new();
        for (i, page) in pages.iter().enumerate() {
            cancel.check()?;
            let mut src =
                std::fs::File::open(temp.0.join(format!("{}.docx", i + 1))).map_err(io_error)?;
            use std::io::{Read, Seek};
            let mut header = [0; 4];
            src.read_exact(&mut header).map_err(io_error)?;
            if &header != b"PK\x03\x04" {
                return Err(Error::other("Word tạo file DOCX không hợp lệ."));
            }
            src.rewind().map_err(io_error)?;
            let name = if self.each {
                format!("{stem}-trang-{page}")
            } else {
                format!("{stem}-trang-chon")
            };
            for n in 1..=10000 {
                let suffix = if n == 1 {
                    String::new()
                } else {
                    format!(" ({n})")
                };
                let path = self.dir.join(format!("{name}{suffix}.docx"));
                let mut dst = match std::fs::File::create_new(&path) {
                    Ok(f) => f,
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 10000 => {
                        continue;
                    }
                    Err(e) => return Err(io_error(e)),
                };
                files.push(OwnOutput { path, keep: false });
                std::io::copy(&mut src, &mut dst).map_err(io_error)?;
                dst.sync_all().map_err(io_error)?;
                break;
            }
            if !self.each {
                break;
            }
        }
        cancel.check()?;
        Ok(files
            .iter_mut()
            .map(|f| {
                f.keep = true;
                f.path.clone()
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::ocr::model::{PageData, TextChar};
    use crate::ocr::pdfium::Rendered;
    use crate::word::script::test_support::script_path;
    use crate::word::verify::Verdict;
    use std::sync::Mutex;

    fn ok(output: &str) -> PowerShellOutput {
        PowerShellOutput {
            exit_code: 0,
            output: output.into(),
            error: String::new(),
            timed_out: false,
        }
    }

    fn fail(error: &str) -> PowerShellOutput {
        PowerShellOutput {
            exit_code: 1,
            output: String::new(),
            error: error.into(),
            timed_out: false,
        }
    }

    fn is_convert(s: &str) -> bool {
        s.contains("New-Object -ComObject Word.Application")
    }

    /// Word giả: ghi file đánh dấu, file kết quả, file thông tin như đoạn lệnh thật sẽ ghi.
    struct FakeWord {
        marker: String,
        output: Option<Vec<u8>>,
        info: Option<String>,
        result: Result<PowerShellOutput, Error>,
        kill_answer: String,
        calls: Mutex<Vec<(String, Duration)>>,
    }

    impl FakeWord {
        fn success(output: &[u8], info: &str) -> Self {
            Self {
                marker: "BEFORE|5|\nOWN|4321|99\n".into(),
                output: Some(output.to_vec()),
                info: Some(info.into()),
                result: Ok(ok("PCTOOL_WORD=OWN")),
                kill_answer: "KILLED".into(),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn failing(marker: &str, partial: bool, result: Result<PowerShellOutput, Error>) -> Self {
            Self {
                marker: marker.into(),
                output: partial.then(|| b"do dang".to_vec()),
                info: None,
                result,
                kill_answer: "KILLED".into(),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn kill_calls(&self) -> Vec<String> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(s, _)| !is_convert(s))
                .map(|(s, _)| s.clone())
                .collect()
        }

        fn convert_calls(&self) -> Vec<(String, Duration)> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(s, _)| is_convert(s))
                .cloned()
                .collect()
        }
    }

    impl WordRunner for FakeWord {
        fn run(
            &self,
            script: &str,
            timeout: Duration,
            _cancel: &CancelToken,
        ) -> Result<PowerShellOutput, Error> {
            self.calls
                .lock()
                .unwrap()
                .push((script.to_string(), timeout));
            if !is_convert(script) {
                return Ok(ok(&self.kill_answer));
            }
            if !self.marker.is_empty() {
                std::fs::write(script_path(script, "mark"), &self.marker).unwrap();
            }
            if let Some(o) = &self.output {
                std::fs::write(script_path(script, "out"), o).unwrap();
            }
            if let Some(i) = &self.info {
                std::fs::write(script_path(script, "info"), i).unwrap();
            }
            self.result.clone()
        }
    }

    fn chars(text: &str, y: f32) -> Vec<TextChar> {
        crate::ocr::layout::test_support::line_items(text, 50.0, y)
            .into_iter()
            .map(|i| TextChar::plain(i.text.chars().next().unwrap(), i.rect))
            .collect()
    }

    struct FakePdf(Vec<PageData>);
    impl PdfSource for FakePdf {
        fn page_count(&self) -> usize {
            self.0.len()
        }
        fn page(&self, i: usize) -> Result<PageData, String> {
            Ok(self.0[i].clone())
        }
        fn render(&self, _: usize, _: u32, _: &Path) -> Result<Rendered, String> {
            Err("không dùng".into())
        }
    }

    fn text_pdf(lines: &[&str]) -> FakePdf {
        let mut c = Vec::new();
        for (i, l) in lines.iter().enumerate() {
            c.extend(chars(l, 700.0 - i as f32 * 14.0));
        }
        FakePdf(vec![PageData {
            width: 595.0,
            height: 842.0,
            rotation: 0,
            chars: c,
            images: vec![],
        }])
    }

    fn no_library(_: &Path) -> Result<Box<dyn PdfSource>, PdfOpenError> {
        Err(PdfOpenError::LibraryMissing("chưa có".into()))
    }

    const LINES: [&str; 2] = ["Hà Nội ngày 28/11/2026", "Giá 12.500.000 đồng"];
    const INFO: &str =
        r#"{"pages":1,"text":"Hà Nội ngày 28/11/2026\rGiá 12.500.000 đồng\r","lists":[]}"#;

    fn setup(name: &str, ext: &str) -> (TestDir, PathBuf, PathBuf) {
        let d = TestDir::new(name);
        let input = d.join(&format!("Hợp đồng số 1{ext}"));
        std::fs::write(&input, "goc").unwrap();
        let out = d.join("ket-qua");
        std::fs::create_dir(&out).unwrap();
        std::fs::create_dir(d.join("tam")).unwrap();
        (d, input, out)
    }

    #[test]
    fn split_word_preserves_order_and_existing_files() {
        let (_d, input, dir) = setup("word-split", ".docx");
        let existing = dir.join("Hợp đồng số 1-trang-3.docx");
        std::fs::write(&existing, "old").unwrap();
        let job = SplitWord {
            input,
            dir,
            total: 4,
            spec: "3,1".into(),
            each: true,
        };
        let runner = |script: &str, _: Duration, _: &CancelToken| {
            assert!(script.contains("$w.AutomationSecurity = 3"));
            assert!(!script.contains("@@"));
            let plan = std::fs::read_to_string(script_path(script, "info")).unwrap();
            assert_eq!(plan, "4\n3\n1");
            let tmp = script_path(script, "out");
            std::fs::write(tmp.join("1.docx"), b"PK\x03\x04a").unwrap();
            std::fs::write(tmp.join("2.docx"), b"PK\x03\x04b").unwrap();
            Ok(ok(""))
        };
        let files = job.run(&runner, &CancelToken::new()).unwrap();
        assert_eq!(files[0], job.dir.join("Hợp đồng số 1-trang-3 (2).docx"));
        assert_eq!(files[1], job.dir.join("Hợp đồng số 1-trang-1.docx"));
        assert_eq!(std::fs::read_to_string(existing).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(job.input).unwrap(), "goc");
    }

    fn req<'a>(
        dir: Direction,
        input: &'a Path,
        out: &'a Path,
        tmp: &'a Path,
    ) -> ConvertRequest<'a> {
        ConvertRequest {
            direction: dir,
            input,
            out_dir: out,
            temp_root: Some(tmp),
        }
    }

    fn files_in(p: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(p)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    // Tương đương C# WordConvert_Success_Failure_BadInput (phần thành công).
    #[test]
    fn word_to_pdf_success_creates_new_file_and_keeps_original() {
        let (d, input, out) = setup("word-job-ok", ".docx");
        let tmp = d.join("tam");
        std::fs::write(out.join("Hợp đồng số 1.pdf"), "cu").unwrap();
        let word = FakeWord::success(b"%PDF-gia", INFO);
        let pdf = |_: &Path| Ok(Box::new(text_pdf(&LINES)) as Box<dyn PdfSource>);
        let mut steps = Vec::new();
        let r = convert(
            &req(Direction::WordToPdf, &input, &out, &tmp),
            &word,
            &pdf,
            &CancelToken::new(),
            &mut |s| steps.push(s.to_string()),
        )
        .unwrap();
        assert_eq!(r.output, out.join("Hợp đồng số 1 (2).pdf"));
        assert_eq!(std::fs::read(&r.output).unwrap(), b"%PDF-gia");
        assert_eq!(std::fs::read(out.join("Hợp đồng số 1.pdf")).unwrap(), b"cu");
        assert_eq!(std::fs::read(&input).unwrap(), b"goc");
        assert_eq!(r.verify.verdict, Verdict::NoIssueFound, "{}", r.summary());
        assert!(!r.shared_word);
        assert!(
            r.summary()
                .starts_with("Đã tạo file mới: Hợp đồng số 1 (2).pdf.")
        );
        assert!(!r.summary().contains("100%"));
        // Đoạn lệnh không chứa đường dẫn thô, không có lệnh xóa; Word chạy xong thì không cần đóng.
        let calls = word.convert_calls();
        assert_eq!(calls.len(), 1);
        assert!(!calls[0].0.contains("Hợp đồng"));
        assert!(!calls[0].0.contains("Remove-Item"));
        assert_eq!(calls[0].1, Duration::from_secs(600));
        assert!(word.kill_calls().is_empty());
        // Thư mục tạm đã xóa.
        assert!(files_in(&tmp).is_empty());
        assert!(steps.iter().any(|s| s.contains("Microsoft Word")));
    }

    #[test]
    fn ocr_text_saved_as_docx_and_pdf_new_files() {
        let (d, input, _) = setup("word-text-ok", ".pdf");
        let tmp = d.join("tam");
        std::fs::write(d.join("Hợp đồng số 1-chu.docx"), "cu").unwrap();
        let mut word = FakeWord::success(b"PK\x03\x04gia", INFO);
        word.info = None;
        let mut steps = Vec::new();
        let out = save_text_as(
            "Hà Nội\nGiá 12.500.000",
            &input,
            TextDoc::Docx,
            &word,
            Some(&tmp),
            &CancelToken::new(),
            &mut |s| steps.push(s.to_string()),
        )
        .unwrap();
        assert_eq!(out, d.join("Hợp đồng số 1-chu (2).docx"));
        assert_eq!(
            std::fs::read(d.join("Hợp đồng số 1-chu.docx")).unwrap(),
            b"cu"
        );
        assert_eq!(std::fs::read(&input).unwrap(), b"goc");
        let calls = word.convert_calls();
        assert_eq!(calls.len(), 1);
        assert!(!calls[0].0.contains("Hợp đồng"), "không có đường dẫn thô");
        assert!(calls[0].0.contains("$fmt = 16"));
        assert!(calls[0].0.contains("Documents.Add()"));
        assert!(files_in(&tmp).is_empty(), "thư mục tạm đã xóa");
        assert!(steps.iter().any(|s| s.contains("Microsoft Word")));

        let mut word = FakeWord::success(b"%PDF-1.7", INFO);
        word.info = None;
        let out = save_text_as(
            "abc",
            &input,
            TextDoc::Pdf,
            &word,
            Some(&tmp),
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(out, d.join("Hợp đồng số 1-chu.pdf"));
        assert!(word.convert_calls()[0].0.contains("$fmt = 17"));
    }

    #[test]
    fn ocr_text_save_failures_leave_no_file() {
        let (d, input, _) = setup("word-text-bad", ".png");
        let tmp = d.join("tam");
        let before = files_in(&d.path);
        // Word báo xong nhưng file không phải .docx thật.
        let mut word = FakeWord::success(b"rac", INFO);
        word.info = None;
        let e = save_text_as(
            "abc",
            &input,
            TextDoc::Docx,
            &word,
            Some(&tmp),
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(e.to_string().contains("không đúng dạng"), "{e}");
        assert_eq!(files_in(&d.path), before);
        // Máy chưa cài Word.
        let word = FakeWord::failing(
            "BEFORE|5|\n",
            true,
            Ok(fail(
                "Retrieving the COM class factory ... 80040154 Class not registered",
            )),
        );
        let e = save_text_as(
            "abc",
            &input,
            TextDoc::Pdf,
            &word,
            Some(&tmp),
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(e.to_string().contains("chưa cài Microsoft Word"), "{e}");
        assert_eq!(files_in(&d.path), before);
        // Không có chữ.
        assert!(
            save_text_as(
                "  ",
                &input,
                TextDoc::Pdf,
                &word,
                Some(&tmp),
                &CancelToken::new(),
                &mut |_| {}
            )
            .is_err()
        );
    }

    // Tương đương C#: Word báo xong mà không có file kết quả.
    #[test]
    fn word_reports_success_but_no_output() {
        let (d, input, out) = setup("word-job-empty", ".docx");
        let tmp = d.join("tam");
        let mut word = FakeWord::success(b"", INFO);
        word.output = None;
        let e = convert(
            &req(Direction::WordToPdf, &input, &out, &tmp),
            &word,
            &no_library,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(e.to_string().contains("không thấy file kết quả"), "{e}");
        assert!(files_in(&out).is_empty(), "{:?}", files_in(&out));
    }

    // Tương đương C#: máy chưa cài Word.
    #[test]
    fn no_word_installed_is_explained() {
        let (d, input, out) = setup("word-job-noword", ".docx");
        let tmp = d.join("tam");
        let word = FakeWord::failing(
            "BEFORE|5|\n",
            false,
            Ok(fail(
                "Retrieving the COM class factory for Word.Application failed",
            )),
        );
        word.calls.lock().unwrap().clear();
        let mut w = word;
        w.kill_answer = "NONE".into();
        let e = convert(
            &req(Direction::WordToPdf, &input, &out, &tmp),
            &w,
            &no_library,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("chưa cài Microsoft Word"), "{e}");
        assert!(!e.contains("Task Manager"), "{e}");
        assert!(files_in(&out).is_empty());
        assert!(files_in(&tmp).is_empty());
    }

    // Tương đương C#: sai đuôi, file không tồn tại — không chạy Word.
    #[test]
    fn bad_input_never_runs_word() {
        let (d, input, out) = setup("word-job-bad", ".docx");
        let tmp = d.join("tam");
        let word = FakeWord::success(b"x", INFO);
        let r = convert(
            &req(Direction::PdfToWord, &input, &out, &tmp),
            &word,
            &no_library,
            &CancelToken::new(),
            &mut |_| {},
        );
        assert!(r.is_err());
        let missing = d.join("none.docx");
        assert!(
            convert(
                &req(Direction::WordToPdf, &missing, &out, &tmp),
                &word,
                &no_library,
                &CancelToken::new(),
                &mut |_| {},
            )
            .is_err()
        );
        let no_dir = d.join("khong-co");
        assert!(
            convert(
                &req(Direction::WordToPdf, &input, &no_dir, &tmp),
                &word,
                &no_library,
                &CancelToken::new(),
                &mut |_| {},
            )
            .is_err()
        );
        assert!(word.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn timeout_closes_only_our_word_and_cleans_partial_file() {
        let (d, input, out) = setup("word-job-timeout", ".docx");
        let tmp = d.join("tam");
        std::fs::write(out.join("file-khac.txt"), "giu").unwrap();
        let word = FakeWord::failing(
            "BEFORE|5|77\nOWN|4321|99\n",
            true,
            Err(Error::other("PowerShell chạy quá 600 giây nên đã bị dừng.")),
        );
        let e = convert(
            &req(Direction::WordToPdf, &input, &out, &tmp),
            &word,
            &no_library,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("Word chạy quá lâu (hơn 10 phút)"), "{e}");
        assert!(e.contains("Đã đóng Word chạy ẩn do Tool PC mở"), "{e}");
        let kills = word.kill_calls();
        assert_eq!(kills.len(), 1);
        assert!(kills[0].contains("Get-Process -Id 4321"));
        assert!(kills[0].contains("$st -ne 99"));
        assert!(!kills[0].contains("77"), "không đụng Word có trước");
        assert_eq!(files_in(&out), ["file-khac.txt"]);
        assert_eq!(std::fs::read(&input).unwrap(), b"goc");
        assert!(files_in(&tmp).is_empty());
    }

    #[test]
    fn stop_button_closes_our_word_and_returns_cancelled() {
        let (d, input, out) = setup("word-job-cancel", ".pdf");
        let tmp = d.join("tam");
        let word = FakeWord::failing("BEFORE|5|\nOWN|4321|99\n", true, Err(Error::Cancelled));
        let pdf = |_: &Path| Ok(Box::new(text_pdf(&LINES)) as Box<dyn PdfSource>);
        let e = convert(
            &req(Direction::PdfToWord, &input, &out, &tmp),
            &word,
            &pdf,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(matches!(e, Error::Cancelled));
        assert_eq!(word.kill_calls().len(), 1);
        assert!(files_in(&out).is_empty());
        assert!(files_in(&tmp).is_empty());
        assert_eq!(std::fs::read(&input).unwrap(), b"goc");
    }

    #[test]
    fn shared_word_is_never_closed() {
        let (d, input, out) = setup("word-job-shared", ".docx");
        let tmp = d.join("tam");
        let word = FakeWord::failing(
            "BEFORE|5|77\nSHARED\n",
            true,
            Err(Error::other("PowerShell chạy quá 600 giây nên đã bị dừng.")),
        );
        let e = convert(
            &req(Direction::WordToPdf, &input, &out, &tmp),
            &word,
            &no_library,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err()
        .to_string();
        assert!(word.kill_calls().is_empty());
        assert!(e.contains("không đóng Word đó"), "{e}");
        assert!(e.contains("tự lưu bài"), "{e}");
        // Thành công với Word dùng chung: báo rõ.
        let ok_word = FakeWord {
            marker: "BEFORE|5|77\nSHARED\n".into(),
            result: Ok(ok("PCTOOL_WORD=SHARED")),
            ..FakeWord::success(b"%PDF", INFO)
        };
        let r = convert(
            &req(Direction::WordToPdf, &input, &out, &tmp),
            &ok_word,
            &no_library,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap();
        assert!(r.shared_word);
        assert!(r.summary().contains("dùng chung Word"));
    }

    #[test]
    fn hang_before_word_identified_searches_new_automation_word() {
        let (d, input, out) = setup("word-job-unknown", ".docx");
        let tmp = d.join("tam");
        let mut word = FakeWord::failing(
            "BEFORE|638000|77,78\n",
            false,
            Err(Error::other("PowerShell chạy quá 600 giây nên đã bị dừng.")),
        );
        word.kill_answer = "MANY".into();
        let e = convert(
            &req(Direction::WordToPdf, &input, &out, &tmp),
            &word,
            &no_library,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err()
        .to_string();
        let kills = word.kill_calls();
        assert_eq!(kills.len(), 1);
        assert!(kills[0].contains("Find-PcToolWord @(77,78) 638000"));
        assert!(e.contains("Không chắc Word nào"), "{e}");
    }

    #[test]
    fn password_or_corrupt_pdf_is_refused_before_word() {
        let (d, input, out) = setup("word-job-pass", ".pdf");
        let tmp = d.join("tam");
        let word = FakeWord::success(b"x", INFO);
        let bad = |_: &Path| -> Result<Box<dyn PdfSource>, PdfOpenError> {
            Err(PdfOpenError::Bad("File PDF có mật khẩu.".into()))
        };
        let e = convert(
            &req(Direction::PdfToWord, &input, &out, &tmp),
            &word,
            &bad,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(e.to_string().contains("mật khẩu"));
        assert!(word.calls.lock().unwrap().is_empty());
        assert!(files_in(&out).is_empty());
        let pre = precheck_pdf(&input, &bad, &CancelToken::new());
        assert!(pre.is_err());
        // Word báo sai mật khẩu (file .docx có mật khẩu).
        assert!(
            friendly_error("The password is incorrect. Word cannot open the document.")
                .contains("mật khẩu")
        );
    }

    #[test]
    fn pdf_to_word_full_flow_with_check_and_timeout_by_pages() {
        let (d, input, out) = setup("word-job-p2w", ".pdf");
        let tmp = d.join("tam");
        let word = FakeWord::success(b"PK-docx", INFO);
        let pdf = |_: &Path| Ok(Box::new(text_pdf(&LINES)) as Box<dyn PdfSource>);
        let pre = precheck_pdf(&input, &pdf, &CancelToken::new())
            .unwrap()
            .unwrap();
        assert!(!pre.has_warnings());
        let r = convert(
            &req(Direction::PdfToWord, &input, &out, &tmp),
            &word,
            &pdf,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(r.output, out.join("Hợp đồng số 1.docx"));
        assert_eq!(r.verify.verdict, Verdict::NoIssueFound, "{}", r.summary());
        assert!(r.precheck.is_some());
        assert_eq!(word.convert_calls()[0].1, Duration::from_secs(302));
        // Không có thư viện đọc PDF: vẫn chuyển, nhưng nói rõ chưa kiểm tra.
        let r2 = convert(
            &req(Direction::PdfToWord, &input, &out, &tmp),
            &word,
            &no_library,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(r2.output, out.join("Hợp đồng số 1 (2).docx"));
        assert!(r2.precheck.is_none());
        assert!(r2.summary().contains("chưa so được số trang và chữ"));
        assert_eq!(
            precheck_pdf(&input, &no_library, &CancelToken::new()).unwrap(),
            None
        );
    }

    #[test]
    fn changed_number_after_conversion_is_reported() {
        let (d, input, out) = setup("word-job-diff", ".pdf");
        let tmp = d.join("tam");
        let word = FakeWord::success(
            b"PK",
            r#"{"pages":1,"text":"Hà Nội ngày 28/11/2026\rGiá 12.000.000 đồng\r","lists":[]}"#,
        );
        let pdf = |_: &Path| Ok(Box::new(text_pdf(&LINES)) as Box<dyn PdfSource>);
        let r = convert(
            &req(Direction::PdfToWord, &input, &out, &tmp),
            &word,
            &pdf,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(r.verify.verdict, Verdict::Suspect);
        assert!(r.summary().contains("12.500.000"), "{}", r.summary());
        // File nghi lệch vẫn được giữ để người dùng xem.
        assert!(r.output.is_file());
    }

    #[test]
    fn unreadable_output_pdf_is_discarded() {
        let (d, input, out) = setup("word-job-badout", ".docx");
        let tmp = d.join("tam");
        let word = FakeWord::success(b"rac", INFO);
        let bad = |_: &Path| -> Result<Box<dyn PdfSource>, PdfOpenError> {
            Err(PdfOpenError::Bad(
                "File PDF hỏng hoặc không phải PDF.".into(),
            ))
        };
        let e = convert(
            &req(Direction::WordToPdf, &input, &out, &tmp),
            &word,
            &bad,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(e.to_string().contains("Đã bỏ file lỗi"));
        assert!(files_in(&out).is_empty());
    }

    #[test]
    fn friendly_errors() {
        assert!(friendly_error("Cannot load COM type Word.Application.").contains("chưa cài"));
        assert!(friendly_error("80040154 Class not registered").contains("chưa cài"));
        assert_eq!(friendly_error("  "), "Không chuyển được.");
        assert_eq!(friendly_error("hỏng"), "Word báo lỗi: hỏng");
    }
}
