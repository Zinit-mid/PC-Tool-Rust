//! Đọc thông số bằng WMI/CIM (có sẵn trong Windows) qua PowerShell. Chỉ ĐỌC, không thay đổi gì.
//! Nhiệt độ cảm biến chưa có trong bản này (cần thư viện ngoài, sẽ cân nhắc sau).

use std::time::Duration;

use super::analyzer::analyze;
use super::parser::parse;
use super::report::HardwareReport;
use super::time::unix_now;
use crate::framework::{CancelToken, Check, Error, Finding, logger};
use crate::system::{PowerShellRunner, ScriptRunner};

/// Cách đọc thông số máy. Bản thật là [`WmiHardwareReader`].
pub trait HardwareReader: Send + Sync {
    fn read(&self, cancel: &CancelToken) -> Result<HardwareReport, Error>;
}

/// Đoạn PowerShell cố định, không chứa dữ liệu người dùng nhập.
pub const SCRIPT: &str = r#"$ErrorActionPreference = 'SilentlyContinue'
$o = [ordered]@{}
$o.cpu = @(Get-CimInstance Win32_Processor | Select-Object Name,NumberOfCores,NumberOfLogicalProcessors,MaxClockSpeed)
$o.totalRam = (Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory
$o.ram = @(Get-CimInstance Win32_PhysicalMemory | Select-Object Capacity,Speed)
$o.gpu = @(Get-CimInstance Win32_VideoController | Select-Object Name,DriverVersion,AdapterRAM)
$o.board = @(Get-CimInstance Win32_BaseBoard | Select-Object Manufacturer,Product)
$o.os = @(Get-CimInstance Win32_OperatingSystem | Select-Object Caption,Version,BuildNumber,OSArchitecture,@{n='LastBoot';e={$_.LastBootUpTime.ToString('o')}})
$o.disks = @(Get-PhysicalDisk | Select-Object FriendlyName,@{n='MediaType';e={"$($_.MediaType)"}},Size,@{n='HealthStatus';e={"$($_.HealthStatus)"}},@{n='OperationalStatus';e={"$($_.OperationalStatus)"}})
$o.volumes = @(Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=3' | Select-Object DeviceID,VolumeName,Size,FreeSpace)
$o.batteryCharge = @(Get-CimInstance Win32_Battery | Select-Object EstimatedChargeRemaining)
$o.batteryDesign = @(Get-CimInstance -Namespace root\wmi -ClassName BatteryStaticData | Select-Object DesignedCapacity)
$o.batteryFull = @(Get-CimInstance -Namespace root\wmi -ClassName BatteryFullChargedCapacity | Select-Object FullChargedCapacity)
$o | ConvertTo-Json -Depth 5 -Compress
"#;

pub struct WmiHardwareReader {
    run: Box<dyn ScriptRunner>,
}

impl Default for WmiHardwareReader {
    fn default() -> Self {
        Self::new()
    }
}

impl WmiHardwareReader {
    pub const SCRIPT: &str = SCRIPT;
    pub const TIMEOUT: Duration = Duration::from_secs(60);

    /// Bộ đọc thật: chạy PowerShell, tối đa 60 giây.
    pub fn new() -> Self {
        Self::with_runner(PowerShellRunner::new(Self::TIMEOUT))
    }

    /// Dùng cho kiểm thử: truyền bộ chạy PowerShell giả.
    pub fn with_runner(run: impl ScriptRunner + 'static) -> Self {
        Self { run: Box::new(run) }
    }
}

impl HardwareReader for WmiHardwareReader {
    fn read(&self, cancel: &CancelToken) -> Result<HardwareReport, Error> {
        let result = self.run.run(SCRIPT, cancel)?;
        if result.output.trim().is_empty() {
            let reason = match result.error.trim() {
                "" => "PowerShell không trả về dữ liệu.",
                e => e,
            };
            return Err(Error::other(format!(
                "Không đọc được thông số máy: {reason}"
            )));
        }
        parse(&result.output).map_err(|e| {
            logger::warn(&format!("Dữ liệu phần cứng không đọc được: {e}"));
            Error::other("Dữ liệu thông số máy không đúng định dạng.")
        })
    }
}

/// Cho phép màn hình Tổng quan quét sức khỏe phần cứng cùng các Check khác.
pub struct HardwareHealthCheck {
    reader: Box<dyn HardwareReader>,
    now: Box<dyn Fn() -> i64 + Send + Sync>,
}

impl HardwareHealthCheck {
    /// Dùng giờ thật của máy.
    pub fn new(reader: impl HardwareReader + 'static) -> Self {
        Self::with_clock(reader, unix_now)
    }

    /// Dùng cho kiểm thử: `now` trả giây Unix hiện tại.
    pub fn with_clock(
        reader: impl HardwareReader + 'static,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            reader: Box::new(reader),
            now: Box::new(now),
        }
    }
}

impl Check for HardwareHealthCheck {
    fn id(&self) -> &str {
        "hardware.health"
    }

    fn name(&self) -> &str {
        "Kiểm tra sức khỏe phần cứng"
    }

    fn run(&self, cancel: &CancelToken) -> Result<Vec<Finding>, Error> {
        let report = self.reader.read(cancel)?;
        Ok(analyze(&report, (self.now)()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::PowerShellOutput;

    fn reader_returning(exit_code: i32, output: &str, error: &str) -> WmiHardwareReader {
        let (output, error) = (output.to_string(), error.to_string());
        WmiHardwareReader::with_runner(move |_: &str, _: &CancelToken| {
            Ok(PowerShellOutput {
                exit_code,
                output: output.clone(),
                error: error.clone(),
                timed_out: false,
            })
        })
    }

    #[test]
    fn read_parses_runner_output() {
        let reader = reader_returning(0, r#"{"totalRam":8589934592}"#, "");

        let report = reader.read(&CancelToken::new()).unwrap();

        assert_eq!(report.total_ram_bytes, 8_589_934_592);
    }

    #[test]
    fn read_empty_output_fails_with_reason() {
        let reader = reader_returning(1, "", "Access denied");

        let err = reader.read(&CancelToken::new()).unwrap_err();

        assert!(err.to_string().contains("Access denied"));
    }

    #[test]
    fn read_garbage_output_fails() {
        let reader = reader_returning(0, "{ hỏng", "");

        let err = reader.read(&CancelToken::new()).unwrap_err();

        assert_eq!(
            err,
            Error::other("Dữ liệu thông số máy không đúng định dạng.")
        );
    }

    #[test]
    fn script_is_read_only_no_modifying_commands() {
        for bad in [
            "Set-", "Remove-", "Stop-", "Start-", "Restart-", "New-Item", "Invoke-", "Out-File",
        ] {
            assert!(!SCRIPT.contains(bad), "đoạn lệnh có '{bad}'");
        }
    }

    #[test]
    fn health_check_returns_findings_from_reader() {
        let reader = reader_returning(0, r#"{"totalRam":2147483648}"#, "");
        let check = HardwareHealthCheck::with_clock(reader, || 0);

        let findings = check.run(&CancelToken::new()).unwrap();

        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].id, "ram.low");
    }

    // Thêm so với bản C#.

    #[test]
    fn read_empty_output_without_error_text_has_default_reason() {
        let err = reader_returning(0, "  \n", "")
            .read(&CancelToken::new())
            .unwrap_err();

        assert!(err.to_string().contains("PowerShell không trả về dữ liệu"));
    }

    #[test]
    fn read_passes_the_fixed_script_and_propagates_cancel() {
        let reader = WmiHardwareReader::with_runner(|script: &str, _: &CancelToken| {
            assert_eq!(script, SCRIPT);
            Err(Error::Cancelled)
        });

        assert_eq!(
            reader.read(&CancelToken::new()).unwrap_err(),
            Error::Cancelled
        );
    }

    #[test]
    fn script_fits_command_line_limit() {
        assert!(PowerShellRunner::build_args(SCRIPT).is_ok());
    }

    /// Chạy PowerShell thật (chỉ trên Windows, ví dụ máy CI). Máy ảo CI có thể không có pin
    /// hay ổ vật lý, nên chỉ kiểm tra những thứ máy nào cũng có.
    #[cfg(windows)]
    #[test]
    fn real_windows_reads_cpu_ram_and_os() {
        let report = WmiHardwareReader::new().read(&CancelToken::new()).unwrap();

        assert!(!report.cpus.is_empty(), "không đọc được CPU");
        assert!(report.total_ram_bytes > 0, "không đọc được RAM");
        let os = report.os.as_ref().expect("không đọc được Windows");
        assert!(!os.caption.is_empty());
        assert!(os.last_boot.is_some(), "không đọc được giờ khởi động");
        assert!(
            report.volumes.iter().any(|v| v.size_bytes > 0),
            "không đọc được ổ đĩa"
        );
        println!("{}", report.to_text());
    }
}
