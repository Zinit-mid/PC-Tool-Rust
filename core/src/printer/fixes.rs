//! Các nút sửa máy in. Mỗi cái là một `Fix`, chỉ chạy qua `FixExecutor`.
//! Tên máy in / thư mục đưa vào PowerShell dưới dạng Base64 (không ghép chuỗi vào câu lệnh).

use std::path::PathBuf;
use std::sync::Arc;

use crate::framework::{CancelToken, Error, Fix, FixResult};
use crate::system::{PowerShellRunner, ScriptRunner};

/// Tên máy in tối đa (Windows giới hạn 220 ký tự cho tên hàng đợi in).
pub const MAX_PRINTER_NAME: usize = 260;

/// Kiểm tra tên máy in trước khi đưa vào lệnh (tên lấy từ kết quả quét, nhưng vẫn kiểm tra ở nơi dùng).
pub fn check_printer_name(name: &str) -> Result<(), Error> {
    if name.trim().is_empty()
        || name.chars().count() > MAX_PRINTER_NAME
        || name.chars().any(char::is_control)
    {
        return Err(Error::other("Tên máy in không hợp lệ."));
    }
    Ok(())
}

/// Dòng PowerShell gán biến `$name` = giá trị (giải mã Base64 UTF-16LE, không bao giờ chạy như lệnh).
pub(super) fn ps_var(name: &str, value: &str) -> String {
    format!(
        "${name} = [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String('{}'))\n",
        PowerShellRunner::encode(value)
    )
}

pub(super) fn failed_from(r: &crate::system::PowerShellOutput, fallback: &str) -> FixResult {
    let out = r.output.trim();
    let msg = out
        .strip_prefix("FAILED:")
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .or_else(|| Some(r.error.trim()).filter(|e| !e.is_empty()))
        .unwrap_or(fallback);
    FixResult::failed(msg.to_string())
}

// ------------------------------------------------------------------ Khởi động lại Spooler

pub struct RestartSpoolerFix {
    run: Arc<dyn ScriptRunner>,
}

impl RestartSpoolerFix {
    pub const SCRIPT: &'static str = "$ErrorActionPreference = 'Stop'
Set-Service -Name Spooler -StartupType Automatic
Restart-Service -Name Spooler -Force
";
    pub const STATUS_SCRIPT: &'static str = "(Get-Service -Name Spooler).Status.ToString()";

    pub fn new(run: Arc<dyn ScriptRunner>) -> Self {
        Self { run }
    }
}

impl Fix for RestartSpoolerFix {
    fn title(&self) -> &str {
        "Khởi động lại dịch vụ in (Print Spooler)"
    }

    fn actions(&self) -> Vec<String> {
        vec![
            "Đặt Print Spooler tự khởi động cùng Windows".into(),
            "Khởi động lại Print Spooler (lệnh in đang chạy có thể bị gián đoạn)".into(),
        ]
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        true
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress("Đang khởi động lại Print Spooler...");
        let r = self.run.run(Self::SCRIPT, cancel)?;
        Ok(if r.exit_code == 0 {
            FixResult::succeeded("Đã khởi động lại Print Spooler.")
        } else {
            failed_from(&r, "Windows không cho khởi động lại Spooler.")
        })
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        let r = self.run.run(Self::STATUS_SCRIPT, cancel)?;
        Ok(r.output.trim().eq_ignore_ascii_case("Running"))
    }
}

// ------------------------------------------------------------------ Dọn hàng đợi in

/// Tắt Spooler, CHUYỂN file lệnh in kẹt vào thùng Tool PC (không xóa thẳng), bật lại Spooler.
pub struct ClearQueueFix {
    run: Arc<dyn ScriptRunner>,
    dest: PathBuf,
}

impl ClearQueueFix {
    const BODY: &'static str = "$ErrorActionPreference = 'Stop'
$n = 0
try {
  Stop-Service -Name Spooler -Force
  $dir = Join-Path $env:SystemRoot 'System32\\spool\\PRINTERS'
  $files = @(Get-ChildItem -LiteralPath $dir -File -Force)
  $n = $files.Count
  if ($n -gt 0) {
    New-Item -ItemType Directory -Path $dest -Force | Out-Null
    $files | Move-Item -Destination $dest -Force
  }
  Write-Output $n
} catch {
  Write-Output ('FAILED:' + $_.Exception.Message)
} finally {
  Start-Service -Name Spooler -ErrorAction SilentlyContinue
}
";
    pub const VERIFY_SCRIPT: &'static str =
        "$dir = Join-Path $env:SystemRoot 'System32\\spool\\PRINTERS'
$left = @(Get-ChildItem -LiteralPath $dir -File -Force -ErrorAction SilentlyContinue).Count
$st = (Get-Service -Name Spooler).Status.ToString()
Write-Output ($st + ':' + $left)
";

    /// `dest`: thư mục trong thùng Tool PC, ví dụ `%ProgramData%\PCTool\trash\hang-doi-in-<giờ>`.
    pub fn new(run: Arc<dyn ScriptRunner>, dest: PathBuf) -> Self {
        Self { run, dest }
    }

    pub fn script(&self) -> String {
        format!(
            "{}{}",
            ps_var("dest", &self.dest.to_string_lossy()),
            Self::BODY
        )
    }
}

impl Fix for ClearQueueFix {
    fn title(&self) -> &str {
        "Dọn hàng đợi in kẹt"
    }

    fn actions(&self) -> Vec<String> {
        vec![
            "Tắt Print Spooler".into(),
            "Chuyển TOÀN BỘ lệnh in đang chờ của mọi máy in vào thùng Tool PC (tài liệu đang chờ sẽ không in nữa, phải in lại)".into(),
            format!("Nơi chứa: {}", self.dest.display()),
            "Bật lại Print Spooler".into(),
        ]
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    /// Lệnh in đã chuyển đi không tự in lại được.
    fn is_undoable(&self) -> bool {
        false
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress("Đang dọn hàng đợi in...");
        let r = self.run.run(&self.script(), cancel)?;
        let out = r.output.trim();
        if r.exit_code != 0 || out.starts_with("FAILED:") {
            return Ok(failed_from(&r, "Không dọn được hàng đợi in."));
        }
        let count: usize = out
            .lines()
            .last()
            .and_then(|l| l.trim().parse().ok())
            .unwrap_or(0);
        Ok(FixResult::succeeded(format!(
            "Đã chuyển {count} file lệnh in kẹt vào thùng Tool PC và bật lại Print Spooler."
        )))
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        let r = self.run.run(Self::VERIFY_SCRIPT, cancel)?;
        let out = r.output.trim();
        Ok(match out.split_once(':') {
            Some((st, left)) => st.eq_ignore_ascii_case("Running") && left.trim() == "0",
            None => false,
        })
    }
}

// ------------------------------------------------------------------ Bỏ Offline / đặt mặc định

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrinterOp {
    SetOnline,
    SetDefault,
}

/// Thao tác trên MỘT máy in (tên lấy từ kết quả quét).
pub struct PrinterSettingFix {
    run: Arc<dyn ScriptRunner>,
    printer: String,
    op: PrinterOp,
    title: String,
}

impl PrinterSettingFix {
    const FIND: &'static str = "$ErrorActionPreference = 'Stop'
$p = @(Get-CimInstance -ClassName Win32_Printer | Where-Object { $_.Name -eq $name }) | Select-Object -First 1
if (-not $p) { Write-Output 'FAILED:Không thấy máy in này nữa, hãy quét lại.'; exit 0 }
";
    const ONLINE: &'static str = "try { Set-CimInstance -InputObject $p -Property @{ WorkOffline = $false }; Write-Output 'OK' } catch { Write-Output ('FAILED:' + $_.Exception.Message) }
";
    const DEFAULT: &'static str = "try { $r = Invoke-CimMethod -InputObject $p -MethodName SetDefaultPrinter; if ($r.ReturnValue -eq 0) { Write-Output 'OK' } else { Write-Output ('FAILED:Windows trả mã ' + $r.ReturnValue) } } catch { Write-Output ('FAILED:' + $_.Exception.Message) }
";
    const READ: &'static str = "if ($p.WorkOffline) { 'offline' } else { 'online' }
if ($p.Default) { 'default' } else { 'notdefault' }
";

    pub fn set_online(run: Arc<dyn ScriptRunner>, printer: &str) -> Result<Self, Error> {
        Self::new(run, printer, PrinterOp::SetOnline)
    }

    pub fn set_default(run: Arc<dyn ScriptRunner>, printer: &str) -> Result<Self, Error> {
        Self::new(run, printer, PrinterOp::SetDefault)
    }

    fn new(run: Arc<dyn ScriptRunner>, printer: &str, op: PrinterOp) -> Result<Self, Error> {
        check_printer_name(printer)?;
        let title = match op {
            PrinterOp::SetOnline => format!("Bỏ chế độ Offline cho máy in \"{printer}\""),
            PrinterOp::SetDefault => format!("Đặt \"{printer}\" làm máy in mặc định"),
        };
        Ok(Self {
            run,
            printer: printer.to_string(),
            op,
            title,
        })
    }

    pub fn script(&self) -> String {
        let action = match self.op {
            PrinterOp::SetOnline => Self::ONLINE,
            PrinterOp::SetDefault => Self::DEFAULT,
        };
        format!("{}{}{action}", ps_var("name", &self.printer), Self::FIND)
    }

    pub fn verify_script(&self) -> String {
        format!(
            "{}{}{}",
            ps_var("name", &self.printer),
            Self::FIND,
            Self::READ
        )
    }
}

impl Fix for PrinterSettingFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        match self.op {
            PrinterOp::SetOnline => vec![format!(
                "Bỏ tick \"Use Printer Offline\" của máy in \"{}\" để Windows gửi lệnh in tới máy in",
                self.printer
            )],
            PrinterOp::SetDefault => vec![
                format!("Đặt \"{}\" làm máy in mặc định cho tài khoản này", self.printer),
                "Nếu Windows đang bật \"Để Windows quản lý máy in mặc định\" thì Windows có thể đổi lại sau".into(),
            ],
        }
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        true
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress(&self.title);
        let r = self.run.run(&self.script(), cancel)?;
        Ok(if r.output.trim() == "OK" {
            FixResult::succeeded(match self.op {
                PrinterOp::SetOnline => "Đã bỏ chế độ Offline.",
                PrinterOp::SetDefault => "Đã đặt làm máy in mặc định.",
            })
        } else {
            failed_from(&r, "Windows không cho đổi cài đặt máy in.")
        })
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        let r = self.run.run(&self.verify_script(), cancel)?;
        let lines: Vec<&str> = r.output.lines().map(str::trim).collect();
        Ok(match self.op {
            PrinterOp::SetOnline => lines.contains(&"online"),
            PrinterOp::SetDefault => lines.contains(&"default"),
        })
    }
}
