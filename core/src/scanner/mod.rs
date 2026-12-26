//! Scan tài liệu từ máy in đa năng / máy scan trên Windows qua chuẩn WIA 2.0.
//!
//! Thiết kế đặc biệt chú ý đến **Brother MFC-L2701D / MFC-L2701DW**:
//! - Hỗ trợ cả **Mặt kính (Flatbed)** và **Khay nạp giấy tự động 35 tờ (ADF)**, cũng như chế độ
//!   **Tự động** (ưu tiên khay ADF nếu phát hiện có giấy nạp sẵn).
//! - Đặt `WIA_DPS_PAGES = 1` cho mỗi vòng `Transfer()` và lặp tới khi hết giấy (`0x80210003`)
//!   để tránh lỗi treo khay ADF của driver Brother.
//! - Thử `Transfer()` định dạng JPEG trước, tự rơi về BMP + chuyển JPEG bằng `WIA.ImageProcess`
//!   (vì nhiều driver WIA của Brother MFC-L2701 chỉ xuất BMP gốc).
//! - Tham số người dùng truyền vào PowerShell qua JSON mã hóa Base64 (không ghép chuỗi lệnh).

pub mod jpeg_pdf;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::connect::sanitize_filename;
use crate::framework::{CancelToken, Error};
use crate::sha256;
use crate::system::ScriptRunner;

pub const ALLOWED_DPIS: &[u32] = &[150, 200, 300, 600];
pub const MAX_SCAN_PAGES: u32 = 100;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScannerDevice {
    pub id: String,
    pub name: String,
    pub manufacturer: String,
    pub description: String,
    pub is_brother: bool,
    pub supports_adf: bool,
    pub supports_flatbed: bool,
    pub adf_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryResult {
    pub wia_service_running: bool,
    pub devices: Vec<ScannerDevice>,
    pub hint: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ScanSource {
    Auto,
    Flatbed,
    Feeder,
}

impl ScanSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Flatbed => "flatbed",
            Self::Feeder => "feeder",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ColorMode {
    Color,
    Grayscale,
    BlackWhite,
}

impl ColorMode {
    pub fn wia_intent(self) -> u32 {
        match self {
            Self::Color => 1,
            Self::Grayscale => 2,
            Self::BlackWhite => 4,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanOptions {
    pub device_id: String,
    pub source: ScanSource,
    pub color: ColorMode,
    pub dpi: u32,
    pub max_pages: u32,
    pub out_dir: PathBuf,
    pub name_prefix: String,
    pub export_pdf: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannedPage {
    pub page_num: u32,
    pub path: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub device_name: String,
    pub source_used: String,
    pub pages: Vec<ScannedPage>,
    pub pdf_path: Option<String>,
    pub warnings: Vec<String>,
}

/// Script chỉ ĐỌC: liệt kê thiết bị scan WIA 2.0 và kiểm tra khả năng Mặt kính / Khay ADF.
pub const DISCOVER_SCRIPT: &str = r#"$ErrorActionPreference = 'SilentlyContinue'
$svc = Get-Service -Name stisvc
$wiaRunning = ($null -ne $svc -and $svc.Status -eq 'Running')
$devices = @()
try {
  $mgr = New-Object -ComObject WIA.DeviceManager
  foreach ($info in $mgr.DeviceInfos) {
    if ($info.Type -ne 1) { continue }
    $name = ''
    $mfg = ''
    $desc = ''
    try { $name = [string]$info.Properties.Item('Name').Value } catch {}
    try { $mfg = [string]$info.Properties.Item('Manufacturer').Value } catch {}
    try { $desc = [string]$info.Properties.Item('Description').Value } catch {}
    $adf = $false
    $flatbed = $true
    $adfReady = $false
    try {
      $dev = $info.Connect()
      $caps = 0
      try { $caps = [int]$dev.Properties.Item('3086').Value } catch {}
      if ($caps -gt 0) {
        $adf = (($caps -band 1) -ne 0)
        $flatbed = (($caps -band 2) -ne 0)
      }
      $st = 0
      try { $st = [int]$dev.Properties.Item('3087').Value } catch {}
      $adfReady = (($st -band 1) -ne 0)
    } catch {}
    $devices += [ordered]@{
      id = [string]$info.DeviceID
      name = $name
      manufacturer = $mfg
      description = $desc
      isBrother = (($name + ' ' + $mfg) -match 'brother')
      supportsAdf = $adf
      supportsFlatbed = $flatbed
      adfReady = $adfReady
    }
  }
} catch {}
[ordered]@{
  wiaServiceRunning = $wiaRunning
  devices = @($devices)
} | ConvertTo-Json -Depth 4 -Compress
"#;

pub fn discover(runner: &dyn ScriptRunner, cancel: &CancelToken) -> Result<DiscoveryResult, Error> {
    let out = runner.run(DISCOVER_SCRIPT, cancel)?;
    parse_discovery(&out.output)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDiscovery {
    wia_service_running: bool,
    #[serde(default)]
    devices: Vec<ScannerDevice>,
}

pub fn parse_discovery(stdout: &str) -> Result<DiscoveryResult, Error> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Ok(DiscoveryResult {
            wia_service_running: false,
            devices: Vec::new(),
            hint: "Không nhận được danh sách máy scan từ Windows WIA.".into(),
        });
    }
    let raw: RawDiscovery = serde_json::from_str(trimmed)
        .map_err(|e| Error::Other(format!("Không đọc được danh sách máy scan: {e}")))?;
    let hint = if !raw.wia_service_running {
        "Dịch vụ Windows Image Acquisition (stisvc) đang tắt. Hãy bật lại dịch vụ này trong Services hoặc khởi động lại máy."
            .into()
    } else if raw.devices.is_empty() {
        "Chưa thấy máy scan WIA nào. Với Brother MFC-L2701D/DW: kiểm tra đã bật máy, cắm cáp USB (hoặc cùng Wi-Fi) và cài gói 'Full Driver & Software Package' của Brother."
            .into()
    } else {
        format!("Tìm thấy {} máy scan sẵn sàng.", raw.devices.len())
    };
    Ok(DiscoveryResult {
        wia_service_running: raw.wia_service_running,
        devices: raw.devices,
        hint,
    })
}

pub fn validate_options(opts: &ScanOptions) -> Result<String, Error> {
    if opts.device_id.trim().is_empty() || opts.device_id.len() > 200 {
        return Err(Error::Other("Chưa chọn máy scan hợp lệ.".into()));
    }
    if !ALLOWED_DPIS.contains(&opts.dpi) {
        return Err(Error::Other(
            "Độ phân giải DPI chỉ hỗ trợ 150, 200, 300 hoặc 600.".into(),
        ));
    }
    if opts.max_pages == 0 || opts.max_pages > MAX_SCAN_PAGES {
        return Err(Error::Other(format!(
            "Số trang tối đa mỗi lần quét phải từ 1 đến {MAX_SCAN_PAGES}."
        )));
    }
    if opts.out_dir.as_os_str().is_empty() {
        return Err(Error::Other("Chưa chọn thư mục lưu bản scan.".into()));
    }
    let stem = if opts.name_prefix.trim().is_empty() {
        "Scan".to_string()
    } else {
        sanitize_filename(opts.name_prefix.trim())?
    };
    Ok(stem)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PsScanPayload {
    device_id: String,
    source: String,
    intent: u32,
    dpi: u32,
    max_pages: u32,
    out_dir: String,
    prefix: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PsScanResponse {
    device_name: String,
    source_used: String,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    warnings: Vec<String>,
    error: Option<String>,
}

/// Dựng script PowerShell nhận tham số dạng Base64 JSON (tuyệt đối không ghép trực tiếp tên/đường dẫn).
pub fn build_scan_script(opts: &ScanOptions, clean_prefix: &str) -> Result<String, Error> {
    let payload = PsScanPayload {
        device_id: opts.device_id.trim().to_string(),
        source: opts.source.as_str().to_string(),
        intent: opts.color.wia_intent(),
        dpi: opts.dpi,
        max_pages: opts.max_pages,
        out_dir: opts.out_dir.display().to_string(),
        prefix: clean_prefix.to_string(),
    };
    let json = serde_json::to_string(&payload)
        .map_err(|e| Error::Other(format!("Không đóng gói được thông số scan: {e}")))?;
    let b64 = base64_encode(json.as_bytes());

    Ok(format!(
        r#"$ErrorActionPreference = 'Stop'
$cfg = [System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String('{b64}')) | ConvertFrom-Json
$warnings = New-Object System.Collections.Generic.List[string]
$files = New-Object System.Collections.Generic.List[string]
New-Item -ItemType Directory -Force -Path $cfg.outDir | Out-Null

$mgr = New-Object -ComObject WIA.DeviceManager
$target = $null
foreach ($info in $mgr.DeviceInfos) {{
  if ([string]$info.DeviceID -eq [string]$cfg.deviceId) {{ $target = $info; break }}
}}
if ($null -eq $target) {{
  [ordered]@{{ deviceName = ''; sourceUsed = ''; files = @(); warnings = @(); error = 'Không tìm thấy máy scan đã chọn. Hãy kiểm tra kết nối máy in.' }} | ConvertTo-Json -Compress
  exit 0
}}

$devName = ''
try {{ $devName = [string]$target.Properties.Item('Name').Value }} catch {{ $devName = 'Máy scan WIA' }}
$dev = $target.Connect()

$caps = 0
$status = 0
try {{ $caps = [int]$dev.Properties.Item('3086').Value }} catch {{}}
try {{ $status = [int]$dev.Properties.Item('3087').Value }} catch {{}}
$hasAdf = (($caps -band 1) -ne 0)
$adfReady = (($status -band 1) -ne 0)

$useFeeder = $false
if ($cfg.source -eq 'feeder') {{
  $useFeeder = $true
}} elseif ($cfg.source -eq 'auto') {{
  $useFeeder = ($hasAdf -and $adfReady)
}}
$sourceUsed = if ($useFeeder) {{ 'feeder' }} else {{ 'flatbed' }}

try {{
  $dev.Properties.Item('3088').Value = if ($useFeeder) {{ 1 }} else {{ 2 }}
}} catch {{
  $warnings.Add('Máy scan không cho đổi nguồn giấy qua WIA; dùng cấu hình mặc định của máy.')
}}
if ($useFeeder) {{
  try {{ $dev.Properties.Item('3096').Value = 1 }} catch {{}}
}}

$item = $dev.Items.Item(1)
try {{ $item.Properties.Item('6146').Value = [int]$cfg.intent }} catch {{ $warnings.Add('Không chỉnh được chế độ màu; dùng mặc định.') }}
try {{ $item.Properties.Item('6147').Value = [int]$cfg.dpi }} catch {{ $warnings.Add('Không chỉnh được DPI ngang; dùng mặc định.') }}
try {{ $item.Properties.Item('6148').Value = [int]$cfg.dpi }} catch {{}}

$jpgGuid = '{{B96B3CAE-0728-11D3-9D7B-0000F81EF32E}}'
$bmpGuid = '{{B96B3CAB-0728-11D3-9D7B-0000F81EF32E}}'
$limit = if ($useFeeder) {{ [int]$cfg.maxPages }} else {{ 1 }}

for ($page = 1; $page -le $limit; $page++) {{
  $img = $null
  try {{
    try {{
      $img = $item.Transfer($jpgGuid)
    }} catch {{
      # Brother MFC-L2701 WIA thường chỉ hỗ trợ Transfer BMP gốc rồi chuyển sang JPEG
      $img = $item.Transfer($bmpGuid)
    }}
  }} catch {{
    $hr = $_.Exception.HResult
    # 0x80210003 = WIA_ERROR_PAPER_EMPTY (hết giấy trên khay ADF)
    if ($useFeeder -and $page -gt 1 -and ($hr -eq -2145320957 -or $_.Exception.Message -match 'paper|empty|feeder|0x80210003')) {{
      break
    }}
    if ($files.Count -gt 0) {{
      $warnings.Add('Dừng quét khay ADF ở trang ' + $page + ': ' + $_.Exception.Message)
      break
    }}
    [ordered]@{{ deviceName = $devName; sourceUsed = $sourceUsed; files = @(); warnings = @($warnings); error = 'Không quét được từ máy scan: ' + $_.Exception.Message }} | ConvertTo-Json -Compress
    exit 0
  }}

  if ($null -eq $img) {{ break }}

  # Chuyển về JPEG chuẩn chất lượng 92 nếu ảnh trả về là BMP/PNG
  if ([string]$img.FormatID -ne $jpgGuid) {{
    $proc = New-Object -ComObject WIA.ImageProcess
    $proc.Filters.Add($proc.FilterInfos.Item('Convert').FilterID)
    $proc.Filters.Item(1).Properties.Item('FormatID').Value = $jpgGuid
    $proc.Filters.Item(1).Properties.Item('Quality').Value = 92
    $img = $proc.Apply($img)
  }}

  $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
  $fileName = ('{{0}}-{{1}}-{{2:D3}}.jpg' -f $cfg.prefix, $stamp, $page)
  $dest = Join-Path $cfg.outDir $fileName
  $tmp = $dest + '.tmp'
  if (Test-Path $tmp) {{ Remove-Item -Force $tmp }}
  $img.SaveFile($tmp)
  if (Test-Path $dest) {{
    $dest = Join-Path $cfg.outDir ('{{0}}-{{1}}-{{2:D3}}-{{3}}.jpg' -f $cfg.prefix, $stamp, $page, [System.Guid]::NewGuid().ToString('N').Substring(0,6))
  }}
  Move-Item -Force $tmp $dest
  $files.Add($dest)

  if (-not $useFeeder) {{ break }}
}}

[ordered]@{{
  deviceName = $devName
  sourceUsed = $sourceUsed
  files = @($files)
  warnings = @($warnings)
  error = $null
}} | ConvertTo-Json -Depth 4 -Compress
"#
    ))
}

pub fn scan_document(
    runner: &dyn ScriptRunner,
    opts: &ScanOptions,
    cancel: &CancelToken,
) -> Result<ScanResult, Error> {
    let prefix = validate_options(opts)?;
    let script = build_scan_script(opts, &prefix)?;
    let out = runner.run(&script, cancel)?;
    parse_scan_output(&out.output, opts, &prefix)
}

pub fn parse_scan_output(
    stdout: &str,
    opts: &ScanOptions,
    clean_prefix: &str,
) -> Result<ScanResult, Error> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Err(Error::Other("Máy scan không trả về kết quả.".into()));
    }
    let resp: PsScanResponse = serde_json::from_str(trimmed)
        .map_err(|e| Error::Other(format!("Không đọc được kết quả scan: {e}")))?;
    if let Some(err) = resp.error {
        if !err.trim().is_empty() {
            return Err(Error::Other(err));
        }
    }
    if resp.files.is_empty() {
        return Err(Error::Other(
            "Không nhận được trang ảnh nào. Hãy kiểm tra giấy trên mặt kính hoặc khay nạp giấy (ADF)."
                .into(),
        ));
    }

    let mut pages = Vec::with_capacity(resp.files.len());
    let mut jpeg_paths = Vec::with_capacity(resp.files.len());
    for (idx, file_str) in resp.files.iter().enumerate() {
        let p = PathBuf::from(file_str);
        let meta = std::fs::metadata(&p)
            .map_err(|e| Error::Other(format!("Không đọc được tệp trang {}: {e}", idx + 1)))?;
        let digest = sha256::hex_of_file(&p)
            .map_err(|e| Error::Other(format!("Không tính được SHA-256 trang {}: {e}", idx + 1)))?;
        pages.push(ScannedPage {
            page_num: (idx + 1) as u32,
            path: p.display().to_string(),
            size_bytes: meta.len(),
            sha256: digest,
        });
        jpeg_paths.push(p);
    }

    let mut warnings = resp.warnings;
    let pdf_path = if opts.export_pdf {
        match jpeg_pdf::pack_jpegs_to_pdf(&jpeg_paths, &opts.out_dir, clean_prefix) {
            Ok(p) => Some(p.display().to_string()),
            Err(e) => {
                warnings.push(format!(
                    "Đã lưu ảnh scan nhưng chưa ghép được PDF: {e}"
                ));
                None
            }
        }
    } else {
        None
    };

    Ok(ScanResult {
        device_name: resp.device_name,
        source_used: resp.source_used,
        pages,
        pdf_path,
        warnings,
    })
}

pub fn default_scan_dir() -> PathBuf {
    crate::connect::default_receive_dir().join("MayScan")
}

/// Mã hóa Base64 chuẩn RFC 4648 (thuần Rust, không cần crate ngoài).
fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Kiểm tra đường dẫn có tồn tại trên đĩa không (tiện cho cầu nối UI).
pub fn is_existing_file(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::random_hex;
    use crate::system::ProcessOutput;

    struct FakeRunner(String);
    impl ScriptRunner for FakeRunner {
        fn run(&self, _script: &str, _cancel: &CancelToken) -> Result<ProcessOutput, Error> {
            Ok(ProcessOutput {
                exit_code: 0,
                output: self.0.clone(),
                error: String::new(),
                timed_out: false,
            })
        }
    }

    #[test]
    fn discovers_brother_2701_adf_and_flatbed() {
        let json = r#"{"wiaServiceRunning":true,"devices":[{"id":"{6BDD1FC6-810F-11D0-BEC7-08002BE2092F}\\0001","name":"Brother MFC-L2701DW LAN","manufacturer":"Brother","description":"Brother MFC-L2701DW","isBrother":true,"supportsAdf":true,"supportsFlatbed":true,"adfReady":true}]}"#;
        let res = discover(&FakeRunner(json.into()), &CancelToken::new()).unwrap();
        assert!(res.wia_service_running);
        assert_eq!(res.devices.len(), 1);
        assert!(res.devices[0].is_brother);
        assert!(res.devices[0].supports_adf);
        assert!(res.devices[0].adf_ready);
    }

    #[test]
    fn validates_dpi_and_page_bounds() {
        let mut opts = ScanOptions {
            device_id: "dev-brother".into(),
            source: ScanSource::Auto,
            color: ColorMode::Color,
            dpi: 999,
            max_pages: 35,
            out_dir: PathBuf::from("/tmp"),
            name_prefix: "HopDong".into(),
            export_pdf: true,
        };
        assert!(validate_options(&opts).is_err());
        opts.dpi = 300;
        assert_eq!(validate_options(&opts).unwrap(), "HopDong");
    }

    #[test]
    fn scans_multipage_brother_adf_and_exports_pdf() {
        let dir = std::env::temp_dir().join(format!("pctool-scan-test-{}", random_hex(6).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08];
        jpg.extend_from_slice(&1700u16.to_be_bytes());
        jpg.extend_from_slice(&1200u16.to_be_bytes());
        jpg.extend_from_slice(&[0x03, 0x01, 0x11, 0x00, 0xFF, 0xD9]);
        let p1 = dir.join("scan-001.jpg");
        let p2 = dir.join("scan-002.jpg");
        std::fs::write(&p1, &jpg).unwrap();
        std::fs::write(&p2, &jpg).unwrap();

        let fake_out = serde_json::json!({
            "deviceName": "Brother MFC-L2701D",
            "sourceUsed": "feeder",
            "files": [p1.display().to_string(), p2.display().to_string()],
            "warnings": [],
            "error": null
        })
        .to_string();
        let opts = ScanOptions {
            device_id: "dev-brother".into(),
            source: ScanSource::Feeder,
            color: ColorMode::Color,
            dpi: 300,
            max_pages: 35,
            out_dir: dir.clone(),
            name_prefix: "TaiLieuBrother".into(),
            export_pdf: true,
        };
        let res = scan_document(&FakeRunner(fake_out), &opts, &CancelToken::new()).unwrap();
        assert_eq!(res.device_name, "Brother MFC-L2701D");
        assert_eq!(res.source_used, "feeder");
        assert_eq!(res.pages.len(), 2);
        let pdf = PathBuf::from(res.pdf_path.unwrap());
        assert!(pdf.is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
