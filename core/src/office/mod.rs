//! Xem file Word / Excel / PowerPoint trong app: nhờ chính Microsoft Office trên máy chuyển file
//! sang PDF TẠM (trong `%ProgramData%\PCTool\xem-tam`), rồi trình xem PDF hiện từng trang.
//!
//! Cùng luật với phần Word ↔ PDF (`crate::word`):
//! - Tắt macro TRƯỚC khi mở file (`AutomationSecurity = 3`), mở chỉ-đọc, không cập nhật liên kết
//!   ngoài, không thêm vào danh sách file gần đây, đóng file không lưu.
//! - Word / Excel: đưa mật khẩu giả để file có mật khẩu báo lỗi ngay thay vì hiện hộp hỏi ẩn.
//!   PowerPoint không có tham số mật khẩu: file có mật khẩu sẽ hiện hộp hỏi; bấm Hủy hoặc chờ
//!   quá giờ thì báo lỗi.
//! - Ghi lại đúng tiến trình Office do Tool PC mở; quá giờ / bấm Dừng chỉ đóng đúng tiến trình đó.
//!   Office người dùng đang mở (Windows ghép vào) thì không bao giờ đóng.
//! - Đường dẫn đưa vào dạng Base64, không ghép chữ người dùng vào đoạn lệnh.
//! - Không ghi gì cạnh file gốc; file gốc không bị sửa.
//!
//! CHƯA KIỂM CHỨNG với Office thật: CI không có Office.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::framework::{CancelToken, Error, logger};
use crate::ocr::input::check_input_with;
use crate::system::PowerShellRunner;
use crate::video::info::full_path;
use crate::word::WordRunner;
use crate::word::script::{KillOutcome, find_own_fn, kill_script_for, parse_marker};

/// File Office lớn hơn thì từ chối.
pub const MAX_OFFICE_BYTES: u64 = 200 * 1024 * 1024;
/// Chờ Office chuyển tối đa chừng này.
pub const CONVERT_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Chờ đoạn đóng Office bị treo.
pub const KILL_TIMEOUT: Duration = Duration::from_secs(60);
/// Mật khẩu giả (như phần Word).
pub use crate::word::script::DUMMY_PASSWORD;

/// Chương trình Office dùng để chuyển.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfficeApp {
    Word,
    Excel,
    PowerPoint,
}

pub const WORD_EXTENSIONS: &[&str] = &[".doc", ".docx", ".rtf", ".odt"];
pub const EXCEL_EXTENSIONS: &[&str] = &[".xls", ".xlsx", ".xlsm", ".csv", ".ods"];
pub const POWERPOINT_EXTENSIONS: &[&str] = &[".ppt", ".pptx", ".odp"];

fn extension_lower(p: &Path) -> String {
    p.extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

impl OfficeApp {
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            OfficeApp::Word => WORD_EXTENSIONS,
            OfficeApp::Excel => EXCEL_EXTENSIONS,
            OfficeApp::PowerPoint => POWERPOINT_EXTENSIONS,
        }
    }

    /// Chương trình nào mở được file này (theo đuôi). `None`: không phải file Office.
    pub fn for_path(p: &Path) -> Option<Self> {
        let ext = extension_lower(p);
        [OfficeApp::Word, OfficeApp::Excel, OfficeApp::PowerPoint]
            .into_iter()
            .find(|a| a.extensions().contains(&ext.as_str()))
    }

    pub fn name(self) -> &'static str {
        match self {
            OfficeApp::Word => "Microsoft Word",
            OfficeApp::Excel => "Microsoft Excel",
            OfficeApp::PowerPoint => "Microsoft PowerPoint",
        }
    }

    /// Tên tiến trình (hằng số, dùng trong đoạn lệnh).
    pub fn process(self) -> &'static str {
        match self {
            OfficeApp::Word => "WINWORD",
            OfficeApp::Excel => "EXCEL",
            OfficeApp::PowerPoint => "POWERPNT",
        }
    }

    fn prog_id(self) -> &'static str {
        match self {
            OfficeApp::Word => "Word.Application",
            OfficeApp::Excel => "Excel.Application",
            OfficeApp::PowerPoint => "PowerPoint.Application",
        }
    }
}

/// Mọi đuôi file Office xem được.
pub fn all_extensions() -> Vec<&'static str> {
    [WORD_EXTENSIONS, EXCEL_EXTENSIONS, POWERPOINT_EXTENSIONS].concat()
}

/// Kiểm tra file Office người dùng chọn. `None` = dùng được.
pub fn check_office(path: &Path) -> Option<String> {
    if let Some(e) = check_input_with(Some(path), &all_extensions()) {
        return Some(e);
    }
    match std::fs::metadata(path) {
        Ok(m) if m.len() > MAX_OFFICE_BYTES => Some("File quá lớn (tối đa 200 MB).".into()),
        _ => None,
    }
}

fn b64(p: &Path) -> String {
    PowerShellRunner::encode(&p.to_string_lossy())
}

/// Phần chung: ghi file đánh dấu, tạo chương trình Office, nhận ra Office riêng hay dùng chung.
const HEAD: &str = r#"
$ErrorActionPreference = 'Stop'
function D([string]$b) { [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String($b)) }
$in = D '@@IN@@'
$out = D '@@OUT@@'
$mark = D '@@MARK@@'
$pw = '@@PW@@'
$utf8 = New-Object Text.UTF8Encoding $false
@@FIND@@
$since = [DateTime]::UtcNow.AddSeconds(-2).Ticks
$before = @(Get-Process -Name @@PROC@@ -ErrorAction SilentlyContinue | ForEach-Object { [int]$_.Id })
[IO.File]::WriteAllText($mark, ('BEFORE|' + $since + '|' + ($before -join ',') + "`n"), $utf8)
$a = $null; $d = $null; $own = $null; $code = 0
$oldAlerts = $null; $oldSec = $null
$m = [Reflection.Missing]::Value
try {
  $a = New-Object -ComObject @@PROGID@@
  $own = Find-PcToolWord $before $since
  if ($own) {
    [IO.File]::AppendAllText($mark, ('OWN|' + $own.Id + '|' + $own.StartTime.ToUniversalTime().Ticks + "`n"), $utf8)
  } else {
    [IO.File]::AppendAllText($mark, "SHARED`n", $utf8)
    $oldAlerts = $a.DisplayAlerts
    $oldSec = $a.AutomationSecurity
  }
  $a.AutomationSecurity = 3
@@BODY@@
} catch {
  [Console]::Error.WriteLine($_.Exception.Message)
  $code = 1
} finally {
@@CLOSE@@
  if ($a) {
    if ($own) {
@@QUIT@@
    } else {
      try { if ($oldAlerts -ne $null) { $a.DisplayAlerts = $oldAlerts } } catch { }
      try { if ($oldSec -ne $null) { $a.AutomationSecurity = $oldSec } } catch { }
    }
    try { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($a) } catch { }
  }
}
if ($own) { 'PCTOOL_OFFICE=OWN' } elseif ($a) { 'PCTOOL_OFFICE=SHARED' }
exit $code
"#;

/// Word: mở chỉ-đọc (mật khẩu giả), xuất PDF (17 = wdExportFormatPDF).
const WORD_BODY: &str = r#"
  if ($own) { $a.Visible = $false }
  $a.DisplayAlerts = 0
  # Open(FileName, ConfirmConversions, ReadOnly, AddToRecentFiles, PasswordDocument, PasswordTemplate,
  #      Revert, WritePasswordDocument, WritePasswordTemplate, Format, Encoding, Visible, OpenAndRepair,
  #      DocumentDirection, NoEncodingDialog)
  $d = $a.Documents.Open($in, $false, $true, $false, $pw, $pw, $false, $pw, $pw, $m, $m, $false, $false, $m, $true)
  $d.ExportAsFixedFormat($out, 17)
"#;
const WORD_CLOSE: &str = "  if ($d) { try { $d.Close([ref]0) } catch { } }";
const WORD_QUIT: &str = "      try { $a.Quit([ref]0) } catch { }";

/// Excel: không cập nhật liên kết, không chạy sự kiện, mở chỉ-đọc (mật khẩu giả), xuất PDF (0 = xlTypePDF).
const EXCEL_BODY: &str = r#"
  if ($own) { $a.Visible = $false }
  $a.DisplayAlerts = $false
  try { $a.AskToUpdateLinks = $false } catch { }
  try { $a.EnableEvents = $false } catch { }
  # Open(FileName, UpdateLinks, ReadOnly, Format, Password, WriteResPassword, IgnoreReadOnlyRecommended,
  #      Origin, Delimiter, Editable, Notify, Converter, AddToMru)
  $d = $a.Workbooks.Open($in, 0, $true, $m, $pw, $pw, $true, $m, $m, $false, $false, $m, $false)
  # ExportAsFixedFormat(Type, Filename, Quality, IncludeDocProperties, IgnorePrintAreas)
  $d.ExportAsFixedFormat(0, $out, 0, $true, $false)
"#;
const EXCEL_CLOSE: &str = "  if ($d) { try { $d.Close($false) } catch { } }";
const EXCEL_QUIT: &str =
    "      try { $a.EnableEvents = $true } catch { }\n      try { $a.Quit() } catch { }";

/// PowerPoint: không ẩn được cả chương trình, nhưng mở file không có cửa sổ; chỉ-đọc; lưu PDF (32).
const POWERPOINT_BODY: &str = r#"
  $a.DisplayAlerts = 1
  # Open(FileName, ReadOnly, Untitled, WithWindow): -1 = có, 0 = không.
  $d = $a.Presentations.Open($in, -1, 0, 0)
  $d.SaveAs($out, 32)
"#;
const POWERPOINT_CLOSE: &str = "  if ($d) { try { $d.Close() } catch { } }";
const POWERPOINT_QUIT: &str =
    "      try { if ($a.Presentations.Count -eq 0) { $a.Quit() } } catch { }";

/// Đoạn lệnh chuyển `input` sang PDF `output` bằng `app`.
pub fn convert_script(app: OfficeApp, input: &Path, output: &Path, marker: &Path) -> String {
    let (body, close, quit) = match app {
        OfficeApp::Word => (WORD_BODY, WORD_CLOSE, WORD_QUIT),
        OfficeApp::Excel => (EXCEL_BODY, EXCEL_CLOSE, EXCEL_QUIT),
        OfficeApp::PowerPoint => (POWERPOINT_BODY, POWERPOINT_CLOSE, POWERPOINT_QUIT),
    };
    HEAD.replace("@@BODY@@", body.trim_matches('\n'))
        .replace("@@CLOSE@@", close)
        .replace("@@QUIT@@", quit)
        .replace("@@FIND@@", &find_own_fn(app.process()))
        .replace("@@PROC@@", app.process())
        .replace("@@PROGID@@", app.prog_id())
        .replace("@@IN@@", &b64(input))
        .replace("@@OUT@@", &b64(output))
        .replace("@@MARK@@", &b64(marker))
        .replace("@@PW@@", DUMMY_PASSWORD)
}

/// Đổi lỗi của Office thành câu dễ hiểu.
pub fn friendly_error(app: OfficeApp, stderr: &str) -> String {
    let msg = stderr.trim();
    let low = msg.to_lowercase();
    if low.contains(&app.prog_id().to_lowercase())
        || low.contains("80040154")
        || low.contains("class not registered")
        || low.contains("cannot load com type")
    {
        return format!(
            "Máy chưa cài {} nên không xem được file này trong app. Bấm \"Mở bằng ứng dụng khác\" để mở bằng chương trình khác.",
            app.name()
        );
    }
    if low.contains("password") || low.contains("mật khẩu") {
        return "File có mật khẩu. Tool PC không mở file có mật khẩu.".into();
    }
    if msg.is_empty() {
        format!("{} không chuyển được file này.", app.name())
    } else {
        format!("{} báo lỗi: {msg}", app.name())
    }
}

/// Đóng chương trình Office do Tool PC mở (nếu còn) sau khi quá giờ / bị dừng / lỗi.
fn stop_own(app: OfficeApp, marker: &Path, runner: &dyn WordRunner) -> String {
    let Ok(text) = std::fs::read_to_string(marker) else {
        return String::new();
    };
    let Some(owner) = parse_marker(&text) else {
        return format!(
            "Không xác định được {} do Tool PC mở nên không đóng gì.",
            app.name()
        );
    };
    let Some(script) = kill_script_for(&owner, app.process()) else {
        return format!(
            "Tool PC dùng chung {} đang mở trên máy nên không đóng nó.",
            app.name()
        );
    };
    let out = runner.run(&script, KILL_TIMEOUT, &CancelToken::new());
    let outcome = out
        .as_ref()
        .ok()
        .and_then(|o| KillOutcome::parse(&o.output));
    logger::info(&format!(
        "Xem file: đóng {} của Tool PC ({owner:?}): {outcome:?}",
        app.name()
    ));
    match outcome {
        Some(KillOutcome::Killed) => format!("Đã đóng {} chạy ẩn do Tool PC mở.", app.name()),
        Some(KillOutcome::StillRunning) => format!(
            "Đã ra lệnh đóng {} chạy ẩn nhưng nó vẫn chạy. Hãy khởi động lại máy.",
            app.name()
        ),
        Some(KillOutcome::Ambiguous) => format!(
            "Không chắc {} nào là của Tool PC nên không đóng gì.",
            app.name()
        ),
        _ => String::new(),
    }
}

fn join_note(msg: String, note: &str) -> String {
    if note.is_empty() {
        msg
    } else {
        format!("{msg} {note}")
    }
}

/// Thư mục gốc chứa PDF tạm của trình xem.
pub fn temp_root() -> PathBuf {
    crate::framework::paths::data_dir().join("xem-tam")
}

/// Xóa mọi PDF tạm cũ (lúc mở app). Chỉ xóa trong thư mục riêng của Tool PC.
pub fn clear_temp(root: &Path) {
    if root.is_dir() {
        if let Err(e) = std::fs::remove_dir_all(root) {
            logger::warn(&format!("Không dọn được thư mục xem tạm: {e}"));
        }
    }
}

/// Một lần chuyển để xem. Thư mục `dir` (mới, riêng lần này) chứa PDF tạm và file đánh dấu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converted {
    pub app: OfficeApp,
    pub dir: PathBuf,
    pub pdf: PathBuf,
}

impl Converted {
    /// Xóa PDF tạm (khi mở file khác).
    pub fn remove(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn new_dir(root: &Path) -> Result<PathBuf, Error> {
    std::fs::create_dir_all(root)
        .map_err(|e| Error::other(format!("Không tạo được thư mục tạm: {e}")))?;
    for i in 0..1000u32 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let p = root.join(format!("{}-{nanos}-{i}", std::process::id()));
        match std::fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Error::other(format!("Không tạo được thư mục tạm: {e}"))),
        }
    }
    Err(Error::other("Không tạo được thư mục tạm."))
}

/// Chuyển file Office `input` sang PDF tạm trong `root` để xem. Lỗi / Dừng: xóa thư mục tạm của
/// lần này và đóng chương trình Office do Tool PC mở.
pub fn convert_for_view(
    input: &Path,
    root: &Path,
    runner: &dyn WordRunner,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(&str),
) -> Result<Converted, Error> {
    if let Some(e) = check_office(input) {
        return Err(Error::Other(e));
    }
    let app = OfficeApp::for_path(input).ok_or_else(|| Error::other("Không phải file Office."))?;
    let input = full_path(input).unwrap_or_else(|| input.to_path_buf());
    cancel.check()?;
    let dir = new_dir(root)?;
    let pdf = dir.join("xem.pdf");
    let marker = dir.join("office.txt");
    let fail = |e: Error| {
        let _ = std::fs::remove_dir_all(&dir);
        e
    };
    progress(&format!(
        "Đang nhờ {} chuyển file sang PDF để xem (chạy ẩn, chờ tối đa {} phút)...",
        app.name(),
        CONVERT_TIMEOUT.as_secs() / 60
    ));
    logger::info(&format!("Xem file: {} {}", app.name(), input.display()));
    let script = convert_script(app, &input, &pdf, &marker);
    let o = match runner.run(&script, CONVERT_TIMEOUT, cancel) {
        Ok(o) => o,
        Err(e) => {
            let note = stop_own(app, &marker, runner);
            return Err(fail(match e {
                Error::Cancelled => Error::Cancelled,
                Error::Other(m) => {
                    let msg = if m.contains("chạy quá") {
                        format!("{} chạy quá lâu nên đã dừng.", app.name())
                    } else {
                        m
                    };
                    Error::Other(join_note(msg, &note))
                }
            }));
        }
    };
    if o.exit_code != 0 {
        let note = stop_own(app, &marker, runner);
        let msg = friendly_error(app, &o.error);
        logger::warn(&format!("Xem file: {msg} ({})", o.error.trim()));
        return Err(fail(Error::Other(join_note(msg, &note))));
    }
    let head: Vec<u8> = std::fs::read(&pdf)
        .map(|b| b.into_iter().take(5).collect())
        .unwrap_or_default();
    if !head.starts_with(b"%PDF") {
        return Err(fail(Error::other(format!(
            "{} báo xong nhưng không tạo được file PDF để xem.",
            app.name()
        ))));
    }
    Ok(Converted { app, dir, pdf })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::system::PowerShellOutput;
    use crate::word::script::test_support::script_path;

    #[test]
    fn picks_app_by_extension() {
        let p = |s: &str| OfficeApp::for_path(Path::new(s));
        assert_eq!(p("a.DOCX"), Some(OfficeApp::Word));
        assert_eq!(p("a.rtf"), Some(OfficeApp::Word));
        assert_eq!(p("Bảng lương.xlsx"), Some(OfficeApp::Excel));
        assert_eq!(p("a.csv"), Some(OfficeApp::Excel));
        assert_eq!(p("a.pptx"), Some(OfficeApp::PowerPoint));
        assert_eq!(p("a.pdf"), None);
        assert_eq!(p("a"), None);
        assert_eq!(all_extensions().len(), 12);
    }

    #[test]
    fn check_office_rules() {
        let dir = TestDir::new("office-check");
        let ok = dir.join("a.xlsx");
        std::fs::write(&ok, b"PK").unwrap();
        assert!(check_office(&ok).is_none());
        let pdf = dir.join("a.pdf");
        std::fs::write(&pdf, b"%PDF").unwrap();
        assert!(check_office(&pdf).is_some());
        assert!(check_office(&dir.join("khong.docx")).is_some());
        assert!(check_office(Path::new(r"\\may\chung\a.docx")).is_some());
    }

    /// Đoạn lệnh: tắt macro trước khi mở, mở chỉ-đọc, đường dẫn chỉ ở dạng Base64.
    #[test]
    fn scripts_are_safe_for_every_app() {
        let input = PathBuf::from(r"C:\Tài liệu\Báo cáo 'Q1' $(calc).xlsx");
        let out = PathBuf::from(r"C:\ProgramData\PCTool\xem-tam\1\xem.pdf");
        let mark = PathBuf::from(r"C:\ProgramData\PCTool\xem-tam\1\office.txt");
        for app in [OfficeApp::Word, OfficeApp::Excel, OfficeApp::PowerPoint] {
            let s = convert_script(app, &input, &out, &mark);
            assert!(!s.contains("Tài liệu") && !s.contains("$(calc)"), "{app:?}");
            assert_eq!(script_path(&s, "in"), input);
            assert_eq!(script_path(&s, "out"), out);
            assert_eq!(script_path(&s, "mark"), mark);
            let sec = s.find("$a.AutomationSecurity = 3").expect("tắt macro");
            let open = s.find(".Open(").expect("mở file");
            assert!(sec < open, "{app:?}: tắt macro TRƯỚC khi mở");
            assert!(s.contains(&format!("Get-Process -Name {}", app.process())));
            assert!(s.contains(app.prog_id()));
            assert!(!s.contains("@@"), "{app:?}: còn chỗ chưa thay");
            // Không bao giờ gọi Save (chỉ xuất ra file PDF tạm).
            assert!(!s.contains(".Save()"));
        }
        let w = convert_script(OfficeApp::Word, &input, &out, &mark);
        assert!(w.contains("$a.Documents.Open($in, $false, $true, $false, $pw"));
        assert!(w.contains("ExportAsFixedFormat($out, 17)"));
        let x = convert_script(OfficeApp::Excel, &input, &out, &mark);
        assert!(x.contains("$a.Workbooks.Open($in, 0, $true,"));
        assert!(x.contains("$d.Close($false)"));
        let p = convert_script(OfficeApp::PowerPoint, &input, &out, &mark);
        assert!(p.contains("$a.Presentations.Open($in, -1, 0, 0)"));
        assert!(p.contains("$d.SaveAs($out, 32)"));
    }

    #[test]
    fn kill_script_checks_the_right_process() {
        let owner = crate::word::script::WordOwner::Own {
            pid: 42,
            start_ticks: 7,
        };
        let s = kill_script_for(&owner, "EXCEL").unwrap();
        assert!(s.contains("-ne 'EXCEL'"));
        assert!(!s.contains("WINWORD"));
        let unknown = crate::word::script::WordOwner::Unknown {
            since: 5,
            before: vec![1, 2],
        };
        let s = kill_script_for(&unknown, "POWERPNT").unwrap();
        assert!(s.contains("Get-Process -Name POWERPNT"));
        assert!(kill_script_for(&crate::word::script::WordOwner::Shared, "EXCEL").is_none());
    }

    #[test]
    fn friendly_errors() {
        assert!(
            friendly_error(
                OfficeApp::Excel,
                "Retrieving the COM class factory ... 80040154"
            )
            .contains("chưa cài Microsoft Excel")
        );
        assert!(friendly_error(OfficeApp::Word, "The password is incorrect").contains("mật khẩu"));
        assert!(friendly_error(OfficeApp::PowerPoint, "").contains("PowerPoint"));
    }

    /// Office giả: ghi lần lượt các đoạn lệnh nhận được; `write` = nội dung ghi vào file PDF.
    struct FakeOffice {
        write: Option<&'static [u8]>,
        exit: i32,
        stderr: &'static str,
        cancel: bool,
        scripts: Mutex<Vec<String>>,
    }

    impl FakeOffice {
        fn new(write: Option<&'static [u8]>, exit: i32, stderr: &'static str) -> Self {
            Self {
                write,
                exit,
                stderr,
                cancel: false,
                scripts: Mutex::new(Vec::new()),
            }
        }
    }

    impl WordRunner for FakeOffice {
        fn run(
            &self,
            script: &str,
            _timeout: Duration,
            cancel: &CancelToken,
        ) -> Result<PowerShellOutput, Error> {
            self.scripts.lock().unwrap().push(script.to_string());
            if script.contains("New-Object -ComObject") {
                let mark = script_path(script, "mark");
                std::fs::write(&mark, "BEFORE|5|\nOWN|42|7\n").unwrap();
                if self.cancel {
                    cancel.cancel();
                    return Err(Error::Cancelled);
                }
                if let Some(b) = self.write {
                    std::fs::write(script_path(script, "out"), b).unwrap();
                }
                return Ok(PowerShellOutput {
                    exit_code: self.exit,
                    output: String::new(),
                    error: self.stderr.into(),
                    timed_out: false,
                });
            }
            Ok(PowerShellOutput {
                exit_code: 0,
                output: "KILLED\n".into(),
                error: String::new(),
                timed_out: false,
            })
        }
    }

    fn setup(name: &str) -> (TestDir, PathBuf, PathBuf) {
        let dir = TestDir::new(name);
        let input = dir.join("Báo cáo.pptx");
        std::fs::write(&input, b"PK goc").unwrap();
        let root = dir.join("xem-tam");
        (dir, input, root)
    }

    fn entries(root: &Path) -> usize {
        std::fs::read_dir(root).map(|r| r.count()).unwrap_or(0)
    }

    #[test]
    fn converts_into_temp_and_keeps_original() {
        let (_d, input, root) = setup("office-ok");
        let f = FakeOffice::new(Some(b"%PDF-1.7 ..."), 0, "");
        let c = convert_for_view(&input, &root, &f, &CancelToken::new(), &mut |_| {}).unwrap();
        assert_eq!(c.app, OfficeApp::PowerPoint);
        assert!(c.pdf.starts_with(&root) && c.pdf.is_file());
        assert_eq!(std::fs::read(&input).unwrap(), b"PK goc");
        assert_eq!(f.scripts.lock().unwrap().len(), 1, "không cần đóng gì");
        c.remove();
        assert_eq!(entries(&root), 0);
        clear_temp(&root);
        assert!(!root.exists());
    }

    #[test]
    fn errors_and_stop_clean_up_and_close_own_office() {
        let (_d, input, root) = setup("office-bad");
        let none = &mut |_: &str| {};
        // Office báo lỗi (chưa cài): báo dễ hiểu, đóng Office của mình, xóa thư mục tạm.
        let f = FakeOffice::new(None, 1, "Cannot load COM type PowerPoint.Application");
        let e = convert_for_view(&input, &root, &f, &CancelToken::new(), none)
            .unwrap_err()
            .to_string();
        assert!(e.contains("chưa cài Microsoft PowerPoint"), "{e}");
        assert_eq!(f.scripts.lock().unwrap().len(), 2, "có chạy đoạn đóng");
        assert_eq!(entries(&root), 0);

        // Báo xong mà file không phải PDF.
        let f = FakeOffice::new(Some(b"rac"), 0, "");
        let e = convert_for_view(&input, &root, &f, &CancelToken::new(), none)
            .unwrap_err()
            .to_string();
        assert!(e.contains("không tạo được file PDF"), "{e}");
        assert_eq!(entries(&root), 0);

        // Bấm Dừng.
        let mut f = FakeOffice::new(None, 0, "");
        f.cancel = true;
        let r = convert_for_view(&input, &root, &f, &CancelToken::new(), none);
        assert!(matches!(r, Err(Error::Cancelled)));
        assert!(f.scripts.lock().unwrap()[1].contains("-ne 'POWERPNT'"));
        assert_eq!(entries(&root), 0);

        // File không phải Office: không chạy gì.
        let f = FakeOffice::new(None, 0, "");
        let pdf = input.with_extension("pdf");
        std::fs::write(&pdf, b"%PDF").unwrap();
        assert!(convert_for_view(&pdf, &root, &f, &CancelToken::new(), none).is_err());
        assert!(f.scripts.lock().unwrap().is_empty());
    }
}

#[cfg(all(test, windows))]
mod real_tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::word::PowerShellWordRunner;

    /// Chạy thật trên Windows. Máy CI không có Office: phải báo "chưa cài" và không để lại rác.
    #[test]
    fn real_run_without_office_reports_and_cleans_up() {
        for (name, app) in [
            ("Thử.xlsx", OfficeApp::Excel),
            ("Thử.pptx", OfficeApp::PowerPoint),
            ("Thử.docx", OfficeApp::Word),
        ] {
            let dir = TestDir::new("office-real");
            let input = dir.join(name);
            std::fs::write(&input, b"khong phai file office").unwrap();
            let root = dir.join("xem-tam");
            let r = convert_for_view(
                &input,
                &root,
                &PowerShellWordRunner,
                &CancelToken::new(),
                &mut |_| {},
            );
            eprintln!("{app:?}: {r:?}");
            if std::env::var_os("GITHUB_ACTIONS").is_some() {
                let e = r.unwrap_err().to_string();
                assert!(e.contains(&format!("chưa cài {}", app.name())), "{e}");
            } else if let Ok(c) = &r {
                c.remove();
            }
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
            assert_eq!(std::fs::read(&input).unwrap(), b"khong phai file office");
        }
    }
}
