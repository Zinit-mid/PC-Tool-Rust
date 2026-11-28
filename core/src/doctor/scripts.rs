//! Các đoạn PowerShell CỐ ĐỊNH dùng để quét. Chỉ ĐỌC, không thay đổi gì trên máy, không ghép
//! chữ người dùng nhập. Mỗi đoạn tự bắt lỗi từng phần và ghi `ok=false` + lý do, để phần này hỏng
//! không kéo phần khác.

/// Thông tin hệ thống: quyền Admin, tên (để che), CPU/RAM lúc quét, nhiệt độ, bộ đếm lỗi ổ,
/// thiết bị lỗi driver, app khởi động cùng Windows, dịch vụ tự chạy mà đang dừng.
pub const SYSTEM: &str = r#"$ErrorActionPreference = 'Stop'
function Try-Get([scriptblock]$b) { try { [ordered]@{ ok = $true; v = (& $b) } } catch { [ordered]@{ ok = $false; err = "$($_.Exception.Message)" } } }
$o = [ordered]@{}
$o.admin = Try-Get { ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator) }
$o.names = [ordered]@{ user = "$env:USERNAME"; machine = "$env:COMPUTERNAME" }
$o.cpuLoad = Try-Get { (Get-CimInstance Win32_Processor | Measure-Object -Property LoadPercentage -Average).Average }
$o.mem = Try-Get { $x = Get-CimInstance Win32_OperatingSystem; [ordered]@{ free = $x.FreePhysicalMemory; total = $x.TotalVisibleMemorySize } }
$o.temp = Try-Get { @(Get-CimInstance -Namespace root/wmi -ClassName MSAcpi_ThermalZoneTemperature | ForEach-Object { $_.CurrentTemperature }) }
$o.reliability = Try-Get { @(Get-PhysicalDisk | ForEach-Object { $r = $_ | Get-StorageReliabilityCounter; [ordered]@{ n = "$($_.FriendlyName)"; temp = $r.Temperature; wear = $r.Wear; readErr = $r.ReadErrorsUncorrected; writeErr = $r.WriteErrorsUncorrected } }) }
$o.devices = Try-Get { @(Get-CimInstance Win32_PnPEntity | Where-Object { $_.ConfigManagerErrorCode -ne 0 } | ForEach-Object { [ordered]@{ n = "$($_.Name)"; cls = "$($_.PNPClass)"; code = [int]$_.ConfigManagerErrorCode } }) }
$o.startup = Try-Get { @(Get-CimInstance Win32_StartupCommand | ForEach-Object { [ordered]@{ n = "$($_.Name)"; cmd = "$($_.Command)"; loc = "$($_.Location)" } }) }
$o.services = Try-Get { @(Get-CimInstance Win32_Service -Filter "StartMode='Auto' AND State<>'Running'" | ForEach-Object { [ordered]@{ n = "$($_.Name)"; dn = "$($_.DisplayName)"; exit = [int]$_.ExitCode; svcExit = [int]$_.ServiceSpecificExitCode } }) }
$o | ConvertTo-Json -Depth 6 -Compress
"#;

/// Phần dùng chung để đọc Event Viewer: cắt ngắn nội dung ngay trong PowerShell cho gọn.
const EVENT_HELPERS: &str = r#"$ErrorActionPreference = 'Stop'
function Conv($e) {
  $m = "$($e.Message)"
  if ($m.Length -gt 400) { $m = $m.Substring(0, 400) }
  $p = ''
  try { if ($e.Properties.Count -gt 0) { $p = "$($e.Properties[0].Value)" } } catch { }
  if ($p.Length -gt 200) { $p = $p.Substring(0, 200) }
  [ordered]@{ log = "$($e.LogName)"; p = "$($e.ProviderName)"; id = [int]$e.Id; lv = [int]$e.Level; t = $e.TimeCreated.ToUniversalTime().ToString('o'); x = $p; m = $m }
}
function Read-Events($filter, $max) {
  try {
    $list = @(Get-WinEvent -FilterHashtable $filter -MaxEvents $max -ErrorAction Stop)
    [ordered]@{ ok = $true; items = @($list | ForEach-Object { Conv $_ }) }
  } catch {
    if ("$($_.FullyQualifiedErrorId)" -like 'NoMatchingEventsFound*') { [ordered]@{ ok = $true; items = @() } }
    else { [ordered]@{ ok = $false; err = "$($_.Exception.Message)" } }
  }
}
"#;

/// Lỗi gần đây (7 ngày) trong log System (Nghiêm trọng/Lỗi/Cảnh báo) và Application (Nghiêm trọng/Lỗi).
pub fn events() -> String {
    format!(
        "{EVENT_HELPERS}{}",
        r#"$since = (Get-Date).AddDays(-7)
$o = [ordered]@{}
$o.system = Read-Events @{ LogName = 'System'; Level = 1,2,3; StartTime = $since } 400
$o.application = Read-Events @{ LogName = 'Application'; Level = 1,2; StartTime = $since } 300
$o | ConvertTo-Json -Depth 6 -Compress
"#
    )
}

/// App bị sập/treo, màn hình xanh, tắt máy bất thường (30 ngày) + số file minidump.
pub fn crashes() -> String {
    format!(
        "{EVENT_HELPERS}{}",
        r#"function Read-Dumps {
  try {
    $d = @(Get-ChildItem -LiteralPath (Join-Path $env:SystemRoot 'Minidump') -Filter '*.dmp' -ErrorAction Stop | Sort-Object LastWriteTimeUtc -Descending)
    $latest = ''
    if ($d.Count -gt 0) { $latest = $d[0].LastWriteTimeUtc.ToString('o') }
    [ordered]@{ ok = $true; count = $d.Count; latest = $latest }
  } catch [System.Management.Automation.ItemNotFoundException] {
    [ordered]@{ ok = $true; count = 0; latest = '' }
  } catch {
    [ordered]@{ ok = $false; err = "$($_.Exception.Message)" }
  }
}
$since = (Get-Date).AddDays(-30)
$o = [ordered]@{}
$o.kernelPower = Read-Events @{ LogName = 'System'; ProviderName = 'Microsoft-Windows-Kernel-Power'; Id = 41; StartTime = $since } 100
$o.unexpected = Read-Events @{ LogName = 'System'; ProviderName = 'EventLog'; Id = 6008; StartTime = $since } 100
$o.bugcheck = Read-Events @{ LogName = 'System'; ProviderName = 'Microsoft-Windows-WER-SystemErrorReporting'; Id = 1001; StartTime = $since } 100
$o.appCrash = Read-Events @{ LogName = 'Application'; ProviderName = 'Application Error'; Id = 1000; StartTime = $since } 200
$o.appHang = Read-Events @{ LogName = 'Application'; ProviderName = 'Application Hang'; Id = 1002; StartTime = $since } 200
$o.dumps = Read-Dumps
$o | ConvertTo-Json -Depth 6 -Compress
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::PowerShellRunner;

    #[test]
    fn scripts_fit_in_command_line() {
        for s in [SYSTEM.to_string(), events(), crashes()] {
            PowerShellRunner::build_args(&s).expect("đoạn lệnh vừa dòng lệnh Windows");
        }
    }

    #[test]
    fn scripts_are_read_only() {
        // Không được có lệnh thay đổi máy.
        let banned = [
            "Set-",
            "Remove-",
            "New-Item",
            "Stop-",
            "Start-",
            "Restart-",
            "Clear-",
            "Disable-",
            "Enable-",
            "Invoke-Expression",
            "iex ",
            "Uninstall",
            "Format-Volume",
            "reg ",
        ];
        for s in [SYSTEM.to_string(), events(), crashes()] {
            for b in banned {
                assert!(!s.contains(b), "đoạn quét chứa '{b}'");
            }
        }
    }
}
