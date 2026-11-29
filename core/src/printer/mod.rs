//! Máy in: quét lỗi (chỉ đọc), gợi ý, hướng dẫn từng bước, và vài nút sửa an toàn.
//! Chuyển từ PCTool.Core/Printer (C#).
//!
//! Quy tắc an toàn:
//! - Quét chỉ ĐỌC. Mọi nút sửa là một `Fix`, chỉ chạy qua `FixExecutor`.
//! - Dọn hàng đợi: file lệnh in kẹt được CHUYỂN vào thùng Tool PC, không xóa thẳng.
//! - Không sửa registry, không tắt bản vá bảo mật (ví dụ cách "sửa" lỗi 0x0000011b trên mạng).
//! - Tên máy in đưa vào PowerShell dạng Base64, không ghép vào câu lệnh.

pub mod driver;
mod fixes;
pub mod guides;
mod report;

use std::path::PathBuf;
use std::sync::Arc;

pub use driver::{
    BackupRecord, BackupStore, ChangeDriverFix, InstallInfFix, ReinstallFix, RemovePrinterFix,
    VENDORS, Vendor,
};
pub use fixes::{
    ClearQueueFix, MAX_PRINTER_NAME, PrinterSettingFix, RestartSpoolerFix, check_printer_name,
};
pub use guides::{COMMON_ERRORS, CommonError};
pub use report::{
    Level, PrinterFinding, PrinterReport, PrinterRow, Suggestion, codes, is_virtual, parse,
};

use crate::framework::{CancelToken, Check, Error, Finding, Fix, Severity, paths};
use crate::system::ScriptRunner;

/// Trang "Máy in & máy quét" trong Cài đặt Windows (giá trị cố định).
pub const PRINTERS_SETTINGS_URI: &str = "ms-settings:printers";

/// Đoạn quét (chỉ đọc). Tự thử kết nối mạng tới máy in (ping + cổng TCP, mỗi máy tối đa ~4 giây).
pub const COLLECT_SCRIPT: &str = r#"$ErrorActionPreference = 'SilentlyContinue'
$sp = Get-Service -Name Spooler
$cim = @{}
Get-CimInstance Win32_Printer | ForEach-Object { $cim[$_.Name] = $_ }
$printers = @(Get-Printer | ForEach-Object {
  $c = $cim[$_.Name]
  [ordered]@{ name = $_.Name; driver = $_.DriverName; port = $_.PortName; status = [string]$_.PrinterStatus; workOffline = [bool]($c -and $c.WorkOffline); isDefault = [bool]($c -and $c.Default) }
})
$ports = @(Get-PrinterPort | ForEach-Object { [ordered]@{ name = $_.Name; host = $_.PrinterHostAddress; portNumber = [int]$_.PortNumber } })
$drivers = @(Get-PrinterDriver | ForEach-Object { $_.Name })
$jobs = @()
foreach ($p in $printers) {
  $jobs += @(Get-PrintJob -PrinterName $p.name | ForEach-Object { [ordered]@{ printer = $p.name; id = $_.Id; doc = $_.DocumentName; status = [string]$_.JobStatus } })
}
$targets = @{}
foreach ($p in $printers) {
  if ($p.port -like '\\*') { $h = ($p.port.TrimStart('\') -split '\\')[0]; if ($h) { $targets["$h|445"] = @($h, 445) } }
  else {
    $pt = $ports | Where-Object { $_.name -eq $p.port } | Select-Object -First 1
    if ($pt -and $pt.host) { $n = if ($pt.portNumber -gt 0) { $pt.portNumber } else { 9100 }; $targets["$($pt.host)|$n"] = @($pt.host, $n) }
  }
}
$probes = @(foreach ($t in $targets.Values) {
  $ping = $false; $tcp = $false
  try { $ping = ((New-Object Net.NetworkInformation.Ping).Send($t[0], 1500).Status -eq 'Success') } catch { }
  try { $cl = New-Object Net.Sockets.TcpClient; $tcp = $cl.ConnectAsync($t[0], [int]$t[1]).Wait(2500) -and $cl.Connected; $cl.Close() } catch { }
  [ordered]@{ host = $t[0]; port = [int]$t[1]; ping = $ping; tcp = $tcp }
})
$pnp = @(Get-PnpDevice -Class Printer, PrintQueue | ForEach-Object { [ordered]@{ name = $_.FriendlyName; status = [string]$_.Status; problem = [string]$_.Problem } })
$events = @(Get-WinEvent -FilterHashtable @{ LogName = 'Microsoft-Windows-PrintService/Admin'; Level = 2; StartTime = (Get-Date).AddDays(-7) } -MaxEvents 10 | ForEach-Object { [ordered]@{ time = $_.TimeCreated.ToString('dd/MM HH:mm'); id = $_.Id; msg = (($_.Message -split '\r?\n')[0]) } })
$result = [ordered]@{ spooler = [ordered]@{ status = [string]$sp.Status; startType = [string]$sp.StartType }; printers = $printers; ports = $ports; drivers = $drivers; jobs = $jobs; probes = $probes; pnp = $pnp; events = $events }
ConvertTo-Json -InputObject $result -Depth 5 -Compress
"#;

/// Quét máy in (chỉ đọc).
pub fn scan(run: &dyn ScriptRunner, cancel: &CancelToken) -> Result<PrinterReport, Error> {
    let r = run.run(COLLECT_SCRIPT, cancel)?;
    let out = r.output.trim();
    if out.is_empty() {
        let err = r.error.trim();
        return Err(Error::other(if err.is_empty() {
            "PowerShell không trả về dữ liệu máy in.".to_string()
        } else {
            format!(
                "PowerShell không trả về dữ liệu máy in: {}",
                report::clip(err, 200)
            )
        }));
    }
    report::parse(out).map_err(Error::other)
}

/// Thư mục trong thùng Tool PC để chứa lệnh in kẹt. `stamp`: yyyyMMddHHmmss.
pub fn queue_trash_dir(stamp: &str) -> PathBuf {
    paths::data_dir()
        .join("trash")
        .join(format!("hang-doi-in-{stamp}"))
}

fn severity(level: Level) -> Severity {
    match level {
        Level::Error => Severity::Critical,
        Level::Warn => Severity::Warning,
        Level::Info | Level::Ok => Severity::Info,
    }
}

/// Đổi kết quả quét sang `Finding` của khung chung, gắn cách sửa theo mã. Bỏ qua dòng "Ổn".
pub fn to_findings(
    report: &PrinterReport,
    restart: &dyn Fn() -> Box<dyn Fix>,
    clear_queue: &dyn Fn() -> Box<dyn Fix>,
) -> Vec<Finding> {
    let mut n = 0;
    report
        .findings
        .iter()
        .filter(|f| f.level != Level::Ok)
        .map(|f| {
            n += 1;
            let mut out = Finding::new(
                format!("{}-{n}", f.code),
                if f.printer.is_empty() {
                    f.problem.clone()
                } else {
                    format!("{}: {}", f.printer, f.problem)
                },
                f.advice.clone(),
                severity(f.level),
            );
            out.fixes = match f.code.as_str() {
                codes::SPOOLER_STOPPED => vec![restart()],
                codes::QUEUE_STUCK => vec![clear_queue()],
                _ => Vec::new(),
            };
            out
        })
        .collect()
}

type Diagnose = Box<dyn Fn(&CancelToken) -> Result<PrinterReport, Error> + Send + Sync>;

/// Phép kiểm tra máy in theo khung chung (Check → Finding → Fix).
pub struct PrinterCheck {
    run: Arc<dyn ScriptRunner>,
    diagnose: Diagnose,
    stamp: Box<dyn Fn() -> String + Send + Sync>,
}

impl PrinterCheck {
    pub fn new(
        run: Arc<dyn ScriptRunner>,
        stamp: impl Fn() -> String + Send + Sync + 'static,
    ) -> Self {
        let r = run.clone();
        Self::with_diagnose(run, stamp, move |c| scan(r.as_ref(), c))
    }

    pub fn with_diagnose(
        run: Arc<dyn ScriptRunner>,
        stamp: impl Fn() -> String + Send + Sync + 'static,
        diagnose: impl Fn(&CancelToken) -> Result<PrinterReport, Error> + Send + Sync + 'static,
    ) -> Self {
        Self {
            run,
            diagnose: Box::new(diagnose),
            stamp: Box::new(stamp),
        }
    }
}

impl Check for PrinterCheck {
    fn id(&self) -> &str {
        "printer.diagnose"
    }

    fn name(&self) -> &str {
        "Chẩn đoán máy in"
    }

    fn run(&self, cancel: &CancelToken) -> Result<Vec<Finding>, Error> {
        let report = (self.diagnose)(cancel)?;
        let run = self.run.clone();
        let run2 = self.run.clone();
        let dest = queue_trash_dir(&(self.stamp)());
        Ok(to_findings(
            &report,
            &move || Box::new(RestartSpoolerFix::new(run.clone())),
            &move || Box::new(ClearQueueFix::new(run2.clone(), dest.clone())),
        ))
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod driver_tests;
