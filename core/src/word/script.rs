//! Đoạn PowerShell điều khiển Microsoft Word (qua COM) và đoạn đóng Word bị treo.
//! Viết lại từ `WordConvert.BuildScript` (C#), kèm sửa lỗi:
//! - Tắt macro trước khi mở file (`AutomationSecurity = 3`). C# để mặc định: Word mở bằng lệnh
//!   tự động CHO PHÉP macro, file .doc có macro tự chạy sẽ chạy với quyền Administrator.
//! - Đóng Word kèm "không lưu" (`Quit(0)`), tránh hộp thoại ẩn hỏi lưu Normal.dotm làm treo.
//! - Mở file kèm mật khẩu giả: file có mật khẩu thì Word báo lỗi ngay thay vì hiện hộp hỏi ẩn.
//! - Ghi lại đúng tiến trình WINWORD do PC Tool mở (số PID + giờ khởi động) vào file đánh dấu,
//!   để khi quá giờ / bấm Dừng chỉ đóng đúng tiến trình đó. Windows khởi động Word qua COM nên
//!   Word KHÔNG phải tiến trình con của PowerShell: dừng PowerShell không dừng được Word.
//! - Nếu không thấy Word mới (Windows ghép vào Word đang mở của người dùng): không ẩn, không
//!   Quit, không đóng tiến trình; chỉ đóng tài liệu của mình và trả lại cài đặt cũ.
//!
//! Đường dẫn đưa vào dạng Base64 (UTF-16LE), không ghép chuỗi người dùng nhập vào đoạn lệnh.
//! Đoạn đóng Word chỉ nhận CON SỐ do PC Tool tự tạo ra.

use std::path::Path;

use super::input::Direction;
use crate::system::PowerShellRunner;

/// Mật khẩu giả đưa cho Word khi mở file: file có mật khẩu thì Word báo sai mật khẩu ngay.
pub const DUMMY_PASSWORD: &str = "pctool-khong-co-mat-khau";

/// Dòng ra trên stdout khi xong: `PCTOOL_WORD=OWN` hoặc `PCTOOL_WORD=SHARED`.
pub const MODE_PREFIX: &str = "PCTOOL_WORD=";

/// Các file đoạn lệnh dùng.
pub struct ScriptPaths<'a> {
    pub input: &'a Path,
    pub output: &'a Path,
    /// File JSON: số trang, chữ, số thứ tự danh sách theo Word.
    pub info: &'a Path,
    /// File đánh dấu: Word nào là của PC Tool.
    pub marker: &'a Path,
}

fn b64(p: &Path) -> String {
    PowerShellRunner::encode(&p.to_string_lossy())
}

/// Hàm tìm WINWORD mới do lệnh tự động mở (dùng chung cho đoạn chuyển và test thật).
/// `$before`: các PID WINWORD có trước. Trả về tiến trình nếu có ĐÚNG MỘT ứng viên.
pub const FIND_OWN_WORD_FN: &str = r#"
function Find-PcToolWord([int[]]$before, [long]$since) {
  $cands = @()
  $uncertain = $false
  $snapshot = @(Get-Process -Name WINWORD -ErrorAction SilentlyContinue)
  foreach ($p in $snapshot) {
    if ($before -contains $p.Id) { continue }
    $st = 0L
    try { $st = $p.StartTime.ToUniversalTime().Ticks } catch { $uncertain = $true; continue }
    if ($st -lt $since) { continue }
    $cl = ''
    try { $cl = [string](Get-CimInstance Win32_Process -Filter ('ProcessId=' + [int]$p.Id)).CommandLine } catch { }
    if ([string]::IsNullOrWhiteSpace($cl)) { $uncertain = $true; continue }
    if ($cl -match '(?i)[/-]automation') { $cands += $p }
  }
  if ($uncertain) { $script:pctoolCands = 2; return $null }
  if ($cands.Count -eq 1) {
    $ids = @($snapshot | ForEach-Object { $_.Id })
    $current = @(Get-Process -Name WINWORD -ErrorAction SilentlyContinue)
    if ($current.Count -ne $ids.Count -or @($current | Where-Object { $ids -notcontains $_.Id }).Count -gt 0) {
      $script:pctoolCands = 2
      return $null
    }
  }
  $script:pctoolCands = $cands.Count
  if ($cands.Count -eq 1) { return $cands[0] }
  return $null
}
"#;

const CONVERT_TEMPLATE: &str = r#"
$ErrorActionPreference = 'Stop'
function D([string]$b) { [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String($b)) }
$in = D '@@IN@@'
$out = D '@@OUT@@'
$info = D '@@INFO@@'
$mark = D '@@MARK@@'
$fmt = @@FMT@@
$utf8 = New-Object Text.UTF8Encoding $false
@@FIND@@
$since = [DateTime]::UtcNow.AddSeconds(-2).Ticks
$before = @(Get-Process -Name WINWORD -ErrorAction SilentlyContinue | ForEach-Object { [int]$_.Id })
[IO.File]::WriteAllText($mark, ('BEFORE|' + $since + '|' + ($before -join ',') + "`n"), $utf8)
$w = $null; $d = $null; $own = $null; $code = 0
$oldAlerts = $null; $oldSec = $null
try {
  $w = New-Object -ComObject Word.Application
  $own = Find-PcToolWord $before $since
  if ($own) {
    [IO.File]::AppendAllText($mark, ('OWN|' + $own.Id + '|' + $own.StartTime.ToUniversalTime().Ticks + "`n"), $utf8)
    $w.Visible = $false
  } else {
    [IO.File]::AppendAllText($mark, "SHARED`n", $utf8)
    $oldAlerts = $w.DisplayAlerts
    $oldSec = $w.AutomationSecurity
  }
  $w.DisplayAlerts = 0
  $w.AutomationSecurity = 3
  $m = [Reflection.Missing]::Value
  $pw = '@@PW@@'
  # Open(FileName, ConfirmConversions, ReadOnly, AddToRecentFiles, PasswordDocument, PasswordTemplate,
  #      Revert, WritePasswordDocument, WritePasswordTemplate, Format, Encoding, Visible, OpenAndRepair,
  #      DocumentDirection, NoEncodingDialog)
@@BODY@@
@@SAVE@@
"#;

const SAVE_CONVERTED: &str = r#"  $d.SaveAs([ref]$out, [ref]$fmt)
  try {
    $pages = $d.ComputeStatistics(2)
    $sb = New-Object Text.StringBuilder
    foreach ($s in $d.StoryRanges) {
      $r = $s
      while ($r -ne $null) { [void]$sb.Append($r.Text); [void]$sb.Append("`r"); $r = $r.NextStoryRange }
    }
    $lists = New-Object Collections.ArrayList
    foreach ($lp in $d.ListParagraphs) {
      if ($lists.Count -ge 5000) { break }
      $t = [string]$lp.Range.Text
      if ($t.Length -gt 40) { $t = $t.Substring(0, 40) }
      [void]$lists.Add(@{ start = [int]$lp.Range.Start; s = [string]$lp.Range.ListFormat.ListString; t = $t })
    }
    $sorted = @($lists | Sort-Object { $_.start })
    $json = ConvertTo-Json -Compress -Depth 4 @{ pages = $pages; text = $sb.ToString(); lists = $sorted }
  } catch {
    $json = ConvertTo-Json -Compress @{ error = [string]$_.Exception.Message }
  }
  [IO.File]::WriteAllText($info, $json, $utf8)
"#;

const FINISH: &str = r#"
} catch {
  [Console]::Error.WriteLine($_.Exception.Message)
  $code = 1
} finally {
  if ($d) { try { $d.Close([ref]0) } catch { } }
  if ($w) {
    if ($own) {
      try { $w.Quit([ref]0) } catch { }
    } else {
      try { if ($oldAlerts -ne $null) { $w.DisplayAlerts = $oldAlerts } } catch { }
      try { if ($oldSec -ne $null) { $w.AutomationSecurity = $oldSec } } catch { }
    }
    try { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($w) } catch { }
  }
}
if ($own) { 'PCTOOL_WORD=OWN' } elseif ($w) { 'PCTOOL_WORD=SHARED' }
exit $code
"#;

/// Đoạn lệnh chuyển một file bằng Word.
pub fn convert_script(dir: Direction, paths: &ScriptPaths<'_>) -> String {
    let open = "  $d = $w.Documents.Open($in, $false, $true, $false, $pw, $pw, $false, $pw, $pw, $m, $m, $false, $false, $m, $true)";
    let body = match dir {
        Direction::PdfLayout => include_str!("layout.ps1").to_owned(),
        Direction::PdfMath => format!("{open}\n{}", include_str!("equations.ps1")),
        _ => open.to_owned(),
    };
    render_script(paths, &body, SAVE_CONVERTED, dir.word_format())
}

pub(super) fn split_script(paths: &ScriptPaths<'_>) -> String {
    render_script(paths, include_str!("split.ps1"), "", 12)
}

fn render_script(paths: &ScriptPaths<'_>, body: &str, save: &str, format: u32) -> String {
    format!("{CONVERT_TEMPLATE}{FINISH}")
        .replace("@@SAVE@@", save)
        .replace("@@BODY@@", body)
        .replace("@@FIND@@", FIND_OWN_WORD_FN)
        .replace("@@IN@@", &b64(paths.input))
        .replace("@@OUT@@", &b64(paths.output))
        .replace("@@INFO@@", &b64(paths.info))
        .replace("@@MARK@@", &b64(paths.marker))
        .replace("@@FMT@@", &format.to_string())
        .replace("@@PW@@", DUMMY_PASSWORD)
}

/// Tạo tài liệu MỚI trong Word từ một file chữ UTF-8 rồi lưu thành .docx / .pdf
/// (nút "Lưu thành Word / PDF" ở thẻ Đọc chữ). Cùng cách đánh dấu / đóng Word như đoạn chuyển.
const TEXT_TEMPLATE: &str = r#"
$ErrorActionPreference = 'Stop'
function D([string]$b) { [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String($b)) }
$txt = D '@@TXT@@'
$out = D '@@OUT@@'
$mark = D '@@MARK@@'
$fmt = @@FMT@@
$utf8 = New-Object Text.UTF8Encoding $false
@@FIND@@
$since = [DateTime]::UtcNow.AddSeconds(-2).Ticks
$before = @(Get-Process -Name WINWORD -ErrorAction SilentlyContinue | ForEach-Object { [int]$_.Id })
[IO.File]::WriteAllText($mark, ('BEFORE|' + $since + '|' + ($before -join ',') + "`n"), $utf8)
$w = $null; $d = $null; $own = $null; $code = 0
$oldAlerts = $null; $oldSec = $null
try {
  $w = New-Object -ComObject Word.Application
  $own = Find-PcToolWord $before $since
  if ($own) {
    [IO.File]::AppendAllText($mark, ('OWN|' + $own.Id + '|' + $own.StartTime.ToUniversalTime().Ticks + "`n"), $utf8)
    $w.Visible = $false
  } else {
    [IO.File]::AppendAllText($mark, "SHARED`n", $utf8)
    $oldAlerts = $w.DisplayAlerts
    $oldSec = $w.AutomationSecurity
  }
  $w.DisplayAlerts = 0
  $w.AutomationSecurity = 3
  $t = [IO.File]::ReadAllText($txt, $utf8)
  $t = $t.Replace("`r`n", "`r").Replace("`n", "`r")
  $d = $w.Documents.Add()
  $d.Content.Text = $t
  $d.SaveAs([ref]$out, [ref]$fmt)
} catch {
  [Console]::Error.WriteLine($_.Exception.Message)
  $code = 1
} finally {
  if ($d) { try { $d.Close([ref]0) } catch { } }
  if ($w) {
    if ($own) {
      try { $w.Quit([ref]0) } catch { }
    } else {
      try { if ($oldAlerts -ne $null) { $w.DisplayAlerts = $oldAlerts } } catch { }
      try { if ($oldSec -ne $null) { $w.AutomationSecurity = $oldSec } } catch { }
    }
    try { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($w) } catch { }
  }
}
if ($own) { 'PCTOOL_WORD=OWN' } elseif ($w) { 'PCTOOL_WORD=SHARED' }
exit $code
"#;

/// Đoạn lệnh lưu chữ (file UTF-8 `text`) thành tài liệu `output` (mã định dạng Word `format`:
/// 16 = .docx, 17 = .pdf). Đường dẫn đưa vào dạng Base64.
pub fn text_script(text: &Path, output: &Path, marker: &Path, format: u32) -> String {
    TEXT_TEMPLATE
        .replace("@@FIND@@", FIND_OWN_WORD_FN)
        .replace("@@TXT@@", &b64(text))
        .replace("@@OUT@@", &b64(output))
        .replace("@@MARK@@", &b64(marker))
        .replace("@@FMT@@", &format.to_string())
}

/// Chỉ dùng mẫu cục bộ của MathType. Văn bản được đọc từ file UTF-8, không ghép vào mã.
pub fn mathtype_script(text: &Path, output: &Path, marker: &Path) -> String {
    let script = text_script(text, output, marker, 16);
    let save = "  $d.SaveAs([ref]$out, [ref]$fmt)";
    assert_eq!(script.matches(save).count(), 1);
    let convert = include_str!("mathtype.ps1");
    let check = include_str!("verify-ole.ps1");
    script.replace(save, &format!("{convert}\n{save}\n{check}"))
}

#[cfg(test)]
#[test]
fn mathtype_is_opt_in_and_checked_after_saving() {
    let p = Path::new("private-input.txt");
    let normal = text_script(p, p, p, 16);
    assert!(!normal.contains("MTInitAPI"));
    let s = mathtype_script(p, p, p);
    assert!(!s.contains("private-input.txt"));
    assert!(s.contains("Equation.DSMT4"));
    assert!(s.find("MTSetEqnFromLangStr").unwrap() < s.find("$d.SaveAs").unwrap());
    assert!(s.find("$d.SaveAs").unwrap() < s.find("OpenRead($out)").unwrap());
    assert!(s.encode_utf16().count() < 11500);
}

/// Word nào là của PC Tool, đọc từ file đánh dấu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WordOwner {
    /// Chưa tạo xong Word: chỉ biết các WINWORD có trước và lúc bắt đầu.
    Unknown { since: i64, before: Vec<u32> },
    /// Word riêng do PC Tool mở.
    Own { pid: u32, start_ticks: i64 },
    /// Windows ghép vào Word đang mở (của người dùng): không được đóng.
    Shared,
}

/// Số PID tối đa nhận trong danh sách "có trước" (chống file đánh dấu lạ).
const MAX_BEFORE: usize = 256;

/// Đọc file đánh dấu. Chỉ nhận chữ số; dòng lạ thì bỏ qua. `None` khi không có dòng nào hợp lệ.
pub fn parse_marker(text: &str) -> Option<WordOwner> {
    let mut owner = None;
    for line in text.lines().map(str::trim) {
        let parts: Vec<&str> = line.split('|').collect();
        match parts.as_slice() {
            ["BEFORE", since, list] => {
                let Ok(since) = since.parse::<i64>() else {
                    continue;
                };
                let before: Option<Vec<u32>> = list
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(|s| s.parse::<u32>().ok())
                    .collect();
                if let Some(before) = before.filter(|b| b.len() <= MAX_BEFORE) {
                    owner.get_or_insert(WordOwner::Unknown { since, before });
                }
            }
            ["OWN", pid, ticks] => {
                if let (Ok(pid), Ok(start_ticks)) = (pid.parse::<u32>(), ticks.parse::<i64>()) {
                    if pid > 0 && start_ticks > 0 {
                        owner = Some(WordOwner::Own { pid, start_ticks });
                    }
                }
            }
            ["SHARED"] => owner = Some(WordOwner::Shared),
            _ => {}
        }
    }
    owner
}

/// Kết quả đoạn đóng Word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillOutcome {
    /// Đã đóng Word của PC Tool.
    Killed,
    /// Word đã tự thoát.
    Gone,
    /// Tiến trình mang số đó không còn là Word của PC Tool (Windows dùng lại số): không đụng.
    NotOurs,
    /// Không thấy Word nào do PC Tool mở còn chạy.
    NoneFound,
    /// Có nhiều Word có thể là của PC Tool, không chắc cái nào: không đóng gì.
    Ambiguous,
    /// Đã ra lệnh đóng mà Word vẫn còn chạy.
    StillRunning,
}

impl KillOutcome {
    pub fn parse(stdout: &str) -> Option<Self> {
        match stdout.lines().map(str::trim).rfind(|l| !l.is_empty())? {
            "KILLED" => Some(Self::Killed),
            "GONE" => Some(Self::Gone),
            "OTHER" => Some(Self::NotOurs),
            "NONE" => Some(Self::NoneFound),
            "MANY" => Some(Self::Ambiguous),
            "ALIVE" => Some(Self::StillRunning),
            _ => None,
        }
    }
}

const KILL_TAIL: &str = r#"
if (-not $p) { if ($script:pctoolCands -gt 1) { 'MANY' } else { 'NONE' }; exit 0 }
$id = [int]$p.Id
# Word vừa được lệnh Quit có thể đang tự thoát: chờ một chút trước khi buộc đóng.
try { if ($p.WaitForExit(3000)) { 'GONE'; exit 0 } } catch { }
Stop-Process -Id $id -Force -ErrorAction SilentlyContinue
for ($i = 0; $i -lt 20; $i++) {
  if (-not (Get-Process -Id $id -ErrorAction SilentlyContinue)) { 'KILLED'; exit 0 }
  Start-Sleep -Milliseconds 250
}
'ALIVE'
"#;

/// Hàm tìm tiến trình Office mới do lệnh tự động mở, cho chương trình `process`
/// (`WINWORD`, `EXCEL`, `POWERPNT`: hằng số trong mã, không phải chữ người dùng nhập).
pub fn find_own_fn(process: &str) -> String {
    FIND_OWN_WORD_FN.replace("-Name WINWORD", &format!("-Name {process}"))
}

/// Đoạn lệnh đóng Word của PC Tool. `None` khi là Word dùng chung (không bao giờ đóng).
/// Chỉ đóng khi tiến trình vẫn đúng là WINWORD.EXE, đúng giờ khởi động đã ghi, có `/Automation`.
pub fn kill_script(owner: &WordOwner) -> Option<String> {
    kill_script_for(owner, "WINWORD")
}

/// Như [`kill_script`] cho chương trình Office `process` (hằng số trong mã).
pub fn kill_script_for(owner: &WordOwner, process: &str) -> Option<String> {
    debug_assert!(process.chars().all(|c| c.is_ascii_uppercase()));
    let head = "$ErrorActionPreference = 'SilentlyContinue'\n";
    match owner {
        WordOwner::Shared => None,
        WordOwner::Own { pid, start_ticks } => Some(format!(
            r#"{head}$p = Get-Process -Id {pid}
if (-not $p) {{ 'GONE'; exit 0 }}
if ($p.ProcessName -ne '{process}') {{ 'OTHER'; exit 0 }}
$st = 0L
try {{ $st = $p.StartTime.ToUniversalTime().Ticks }} catch {{ }}
if ($st -ne {start_ticks}) {{ 'OTHER'; exit 0 }}
$cl = [string](Get-CimInstance Win32_Process -Filter 'ProcessId={pid}').CommandLine
if ($cl -notmatch '(?i)[/-]automation') {{ 'OTHER'; exit 0 }}
{KILL_TAIL}"#
        )),
        WordOwner::Unknown { since, before } => {
            let list = before
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            Some(format!(
                "{head}{}\n$p = Find-PcToolWord @({list}) {since}\n{KILL_TAIL}",
                find_own_fn(process)
            ))
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    /// Giải mã Base64 (UTF-16LE) mà đoạn lệnh dùng, để test lấy lại đường dẫn.
    pub fn decode_b64_utf16(s: &str) -> String {
        const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut bits = 0u32;
        let mut n = 0;
        let mut bytes = Vec::new();
        for c in s.bytes().filter(|&c| c != b'=') {
            let v = T.iter().position(|&t| t == c).unwrap() as u32;
            bits = (bits << 6) | v;
            n += 6;
            if n >= 8 {
                n -= 8;
                bytes.push((bits >> n) as u8);
                bits &= (1 << n) - 1;
            }
        }
        let units: Vec<u16> = bytes
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16(&units).unwrap()
    }

    /// Lấy giá trị của dòng `$name = D '...'` trong đoạn lệnh.
    pub fn script_path(script: &str, name: &str) -> std::path::PathBuf {
        let prefix = format!("${name} = D '");
        let line = script
            .lines()
            .find(|l| l.starts_with(&prefix))
            .unwrap_or_else(|| panic!("thiếu ${name}"));
        let b = line.trim_start_matches(&prefix).trim_end_matches('\'');
        decode_b64_utf16(b).into()
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use std::path::PathBuf;

    fn sample() -> (PathBuf, PathBuf, PathBuf, PathBuf) {
        (
            PathBuf::from(r"C:\Tài liệu\Hợp đồng 'số 1' $(calc).docx"),
            PathBuf::from(r"C:\Tài liệu\Hợp đồng.pdf"),
            PathBuf::from(r"C:\Temp\pc\info.json"),
            PathBuf::from(r"C:\Temp\pc\word.txt"),
        )
    }

    fn script(dir: Direction) -> String {
        let (i, o, n, m) = sample();
        convert_script(
            dir,
            &ScriptPaths {
                input: &i,
                output: &o,
                info: &n,
                marker: &m,
            },
        )
    }

    // Tương đương C#: đoạn lệnh không chứa đường dẫn thô và không có lệnh xóa.
    #[test]
    fn pdf_modes_are_isolated() {
        let layout = script(Direction::PdfLayout);
        assert!(layout.contains("RenderToStreamAsync"));
        assert!(!layout.contains("Documents.Open("));
        assert!(layout.contains("$fmt = 16"));
        let math = script(Direction::PdfMath);
        assert!(math.contains("OMaths.Add"));
        assert!(math.contains("Documents.Open("));
        assert!(!script(Direction::PdfToWord).contains("OMaths.Add"));
        for s in [layout, math] {
            assert!(!s.contains("@@"));
            assert!(!s.contains("$(calc)"));
            assert!(s.contains("AutomationSecurity = 3"));
            assert!(s.encode_utf16().count() < 11500);
        }
    }

    #[test]
    fn paths_are_encoded_never_raw() {
        let s = script(Direction::WordToPdf);
        assert!(!s.contains("Hợp đồng"));
        assert!(!s.contains("$(calc)"));
        assert!(!s.contains("Remove-Item"));
        assert!(!s.contains("Stop-Process"));
        let (i, o, n, m) = sample();
        assert_eq!(script_path(&s, "in"), i);
        assert_eq!(script_path(&s, "out"), o);
        assert_eq!(script_path(&s, "info"), n);
        assert_eq!(script_path(&s, "mark"), m);
    }

    #[test]
    fn script_has_the_safety_settings() {
        let s = script(Direction::PdfToWord);
        assert!(s.contains("$w.AutomationSecurity = 3"));
        assert!(s.contains("$w.DisplayAlerts = 0"));
        assert!(s.contains("$w.Quit([ref]0)"));
        assert!(s.contains("$d.Close([ref]0)"));
        assert!(s.contains(DUMMY_PASSWORD));
        assert!(s.contains("$fmt = 16"));
        assert!(script(Direction::WordToPdf).contains("$fmt = 17"));
        // Ghi file đánh dấu TRƯỚC khi tạo Word.
        let mark = s.find("WriteAllText($mark").unwrap();
        let create = s.find("New-Object -ComObject Word.Application").unwrap();
        assert!(mark < create);
        // Chỉ ẩn Word và Quit khi là Word riêng của PC Tool.
        assert!(s.contains("if ($own) {\n    [IO.File]::AppendAllText($mark, ('OWN|'"));
        assert!(s.contains("if ($own) {\n      try { $w.Quit([ref]0) }"));
        // Không sửa cài đặt Word hay registry.
        assert!(!s.contains("HKCU:"));
        assert!(!s.contains("Set-ItemProperty"));
        assert!(!s.contains("Options."));
    }

    #[test]
    fn marker_parsing_accepts_only_numbers() {
        assert_eq!(
            parse_marker("BEFORE|638000000000000000|12,34\n"),
            Some(WordOwner::Unknown {
                since: 638000000000000000,
                before: vec![12, 34]
            })
        );
        assert_eq!(
            parse_marker("BEFORE|5|\n"),
            Some(WordOwner::Unknown {
                since: 5,
                before: vec![]
            })
        );
        assert_eq!(
            parse_marker("BEFORE|5|\nOWN|4321|638000000000000001\n"),
            Some(WordOwner::Own {
                pid: 4321,
                start_ticks: 638000000000000001
            })
        );
        assert_eq!(
            parse_marker("BEFORE|5|1\nSHARED\n"),
            Some(WordOwner::Shared)
        );
        assert_eq!(parse_marker(""), None);
        assert_eq!(parse_marker("OWN|12; Stop-Process|1"), None);
        assert_eq!(parse_marker("OWN|0|1"), None);
        assert_eq!(parse_marker("BEFORE|x|1"), None);
        assert_eq!(parse_marker("BEFORE|1|1,a"), None);
    }

    #[test]
    fn kill_script_checks_name_start_time_and_automation() {
        let s = kill_script(&WordOwner::Own {
            pid: 4321,
            start_ticks: 99,
        })
        .unwrap();
        assert!(s.contains("Get-Process -Id 4321"));
        assert!(s.contains("$p.ProcessName -ne 'WINWORD'"));
        assert!(s.contains("$st -ne 99"));
        assert!(s.contains("automation"));
        assert!(s.contains("Stop-Process -Id $id -Force"));
        // Không có lệnh đóng theo tên (sẽ đóng cả Word người dùng).
        assert!(!s.contains("-Name WINWORD | Stop-Process"));
        assert!(!s.contains("taskkill"));
        // Word dùng chung: không bao giờ có đoạn đóng.
        assert_eq!(kill_script(&WordOwner::Shared), None);
        let u = kill_script(&WordOwner::Unknown {
            since: 7,
            before: vec![1, 2],
        })
        .unwrap();
        assert!(u.contains("Find-PcToolWord @(1,2) 7"));
        assert!(u.contains("if ($cands.Count -eq 1)"));
    }

    #[test]
    fn kill_outcome_reads_last_line() {
        assert_eq!(KillOutcome::parse("KILLED\r\n"), Some(KillOutcome::Killed));
        assert_eq!(KillOutcome::parse("x\nGONE"), Some(KillOutcome::Gone));
        assert_eq!(KillOutcome::parse("OTHER"), Some(KillOutcome::NotOurs));
        assert_eq!(KillOutcome::parse("NONE"), Some(KillOutcome::NoneFound));
        assert_eq!(KillOutcome::parse("MANY"), Some(KillOutcome::Ambiguous));
        assert_eq!(KillOutcome::parse("ALIVE"), Some(KillOutcome::StillRunning));
        assert_eq!(KillOutcome::parse(""), None);
    }
}
