//! Scan tài liệu đa hãng từ máy in đa năng / máy scan trên Windows.
//!
//! Hỗ trợ nhiều loại máy scan (HP, Canon, Epson, Brother, Ricoh, Xerox, Kyocera, Fujitsu,
//! Samsung, Pantum, Lexmark, Kodak...) qua 2 cơ chế chuẩn:
//! 1. **Windows WIA 2.0** (USB & máy mạng đã cài driver Windows):
//!    - Tự động nhận diện mặt kính (Flatbed), khay nạp giấy (ADF) và quét 2 mặt (Duplex).
//!    - Tự tìm đúng mục con WIA 2.0 theo `WIA_IPA_ITEM_CATEGORY` (rất quan trọng cho HP/Canon/Epson).
//!    - Hỗ trợ quét lặp từng trang ADF (`WIA_DPS_PAGES = 1`, cần cho Brother/Canon/HP) và chuyển
//!      BMP/PNG/TIFF sang JPEG chuẩn qua `WIA.ImageProcess` hoặc `System.Drawing`.
//!    - Có chế độ dự phòng **Hộp thoại chuẩn Windows** cho các máy scan đời cũ/khó tính.
//! 2. **Mạng LAN/Wi-Fi chuẩn eSCL / AirScan** (`escl.rs`) — không cần cài driver hãng.

pub mod escl;
pub mod jpeg_pdf;

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::connect::{random_hex, sanitize_filename};
use crate::framework::{CancelToken, Error, local_time};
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
    #[serde(default)]
    pub vendor: String,
    pub description: String,
    #[serde(default = "default_wia_backend")]
    pub backend: String,
    #[serde(default = "default_usb_connection")]
    pub connection: String,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    pub is_brother: bool,
    pub supports_adf: bool,
    pub supports_flatbed: bool,
    #[serde(default)]
    pub supports_duplex: bool,
    pub adf_ready: bool,
}

fn default_wia_backend() -> String {
    "wia".to_string()
}

fn default_usb_connection() -> String {
    "USB / Driver Windows (WIA)".to_string()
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
    Duplex,
}

impl ScanSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Flatbed => "flatbed",
            Self::Feeder => "feeder",
            Self::Duplex => "duplex",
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

    pub fn label(self) -> &'static str {
        match self {
            Self::Color => "Màu",
            Self::Grayscale => "Xám",
            Self::BlackWhite => "Đen trắng",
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
    #[serde(default)]
    pub use_native_dialog: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannedPage {
    pub id: String,
    pub page_num: u32,
    pub file_name: String,
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub size_bytes: u64,
    pub sha256: String,
    pub source_used: String,
    pub dpi: u32,
    pub color_mode: String,
    /// `"pending"` (Chưa kiểm tra), `"ok"` (Đạt), `"rescan"` (Cần scan lại).
    pub review_status: String,
    pub scanned_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub device_name: String,
    pub source_used: String,
    pub out_dir: String,
    pub name_prefix: String,
    pub pages: Vec<ScannedPage>,
    pub pdf_path: Option<String>,
    pub warnings: Vec<String>,
}

pub fn detect_vendor(name: &str, manufacturer: &str) -> String {
    let text = format!("{name} {manufacturer}").to_ascii_lowercase();
    for (needle, label) in [
        ("brother", "Brother"),
        ("hewlett", "HP"),
        ("hp ", "HP"),
        ("hp-", "HP"),
        ("canon", "Canon"),
        ("epson", "Epson"),
        ("ricoh", "Ricoh"),
        ("xerox", "Xerox"),
        ("fuji", "Fujitsu / Fuji"),
        ("kyocera", "Kyocera"),
        ("samsung", "Samsung"),
        ("pantum", "Pantum"),
        ("lexmark", "Lexmark"),
        ("kodak", "Kodak"),
        ("sharp", "Sharp"),
        ("konica", "Konica Minolta"),
        ("toshiba", "Toshiba"),
        ("plustek", "Plustek"),
    ] {
        if text.contains(needle) {
            return label.to_string();
        }
    }
    if text.starts_with("hp") {
        return "HP".to_string();
    }
    let clean_mfg = manufacturer.trim();
    if !clean_mfg.is_empty() {
        return clean_mfg.to_string();
    }
    "Khác".to_string()
}

/// Script chỉ ĐỌC: liệt kê toàn bộ thiết bị scan WIA 2.0 của mọi hãng trên Windows.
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
    $port = ''
    try { $name = [string]$info.Properties.Item('Name').Value } catch {}
    try { $mfg = [string]$info.Properties.Item('Manufacturer').Value } catch {}
    try { $desc = [string]$info.Properties.Item('Description').Value } catch {}
    try { $port = [string]$info.Properties.Item('Port').Value } catch {}
    $adf = $false
    $flatbed = $true
    $duplex = $false
    $adfReady = $false
    try {
      $dev = $info.Connect()
      $caps = 0
      try { $caps = [int]$dev.Properties.Item('3086').Value } catch {}
      if ($caps -gt 0) {
        $adf = (($caps -band 1) -ne 0)
        $flatbed = (($caps -band 2) -ne 0)
        $duplex = (($caps -band 4) -ne 0)
      }
      # Một số máy HP / Canon / Epson tách Flatbed và Feeder thành các mục con riêng trong Items
      foreach ($it in $dev.Items) {
        $cat = ''
        try { $cat = [string]$it.Properties.Item('4125').Value } catch {}
        if ($cat -match 'FE131934') { $adf = $true }
        if ($cat -match 'FB607B1F') { $flatbed = $true }
      }
      $st = 0
      try { $st = [int]$dev.Properties.Item('3087').Value } catch {}
      $adfReady = (($st -band 1) -ne 0)
    } catch {}
    $conn = if ($port -match 'http|wsd|tcp|ip|escl|network|\\\\') { 'Mạng LAN / Wi-Fi (WIA)' } else { 'USB / Driver Windows (WIA)' }
    $devices += [ordered]@{
      id = [string]$info.DeviceID
      name = $name
      manufacturer = $mfg
      description = $desc
      backend = 'wia'
      connection = $conn
      isBrother = (($name + ' ' + $mfg) -match 'brother')
      supportsAdf = $adf
      supportsFlatbed = $flatbed
      supportsDuplex = $duplex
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
    let mut raw: RawDiscovery = serde_json::from_str(trimmed)
        .map_err(|e| Error::Other(format!("Không đọc được danh sách máy scan: {e}")))?;
    for dev in &mut raw.devices {
        if dev.vendor.trim().is_empty() {
            dev.vendor = detect_vendor(&dev.name, &dev.manufacturer);
        }
    }
    let hint = if !raw.wia_service_running {
        "Dịch vụ Windows Image Acquisition (stisvc) đang tắt. Hãy bật lại dịch vụ này hoặc dùng mục 'Thêm máy scan mạng (eSCL)' nếu máy hỗ trợ Wi-Fi/LAN."
            .into()
    } else if raw.devices.is_empty() {
        "Chưa thấy máy scan WIA nào trên Windows. Hãy kiểm tra cáp USB/driver hãng (HP, Canon, Epson, Brother, Ricoh...), hoặc nhập IP máy in Wi-Fi ở mục 'Thêm máy scan mạng (eSCL)' để scan không cần cài driver."
            .into()
    } else {
        format!("Tìm thấy {} máy scan sẵn sàng trên Windows (WIA).", raw.devices.len())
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
    use_native_dialog: bool,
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

/// Dựng script PowerShell WIA 2.0 tương thích đa hãng (tham số truyền qua Base64 JSON an toàn).
pub fn build_scan_script(opts: &ScanOptions, clean_prefix: &str) -> Result<String, Error> {
    let payload = PsScanPayload {
        device_id: opts.device_id.trim().to_string(),
        source: opts.source.as_str().to_string(),
        intent: opts.color.wia_intent(),
        dpi: opts.dpi,
        max_pages: opts.max_pages,
        out_dir: opts.out_dir.display().to_string(),
        prefix: clean_prefix.to_string(),
        use_native_dialog: opts.use_native_dialog,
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

$jpgGuid = '{{B96B3CAE-0728-11D3-9D7B-0000F81EF32E}}'
$pngGuid = '{{B96B3CAF-0728-11D3-9D7B-0000F81EF32E}}'
$bmpGuid = '{{B96B3CAB-0728-11D3-9D7B-0000F81EF32E}}'

function Save-WiaAsJpeg($img, [string]$outDir, [string]$prefix, [int]$page) {{
  $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
  $fileName = ('{{0}}-{{1}}-{{2:D3}}.jpg' -f $prefix, $stamp, $page)
  $dest = Join-Path $outDir $fileName
  $tmp = $dest + '.tmp'
  if (Test-Path $tmp) {{ Remove-Item -Force $tmp }}
  try {{
    if ([string]$img.FormatID -ne $jpgGuid) {{
      $proc = New-Object -ComObject WIA.ImageProcess
      $proc.Filters.Add($proc.FilterInfos.Item('Convert').FilterID)
      $proc.Filters.Item(1).Properties.Item('FormatID').Value = $jpgGuid
      $proc.Filters.Item(1).Properties.Item('Quality').Value = 92
      $img = $proc.Apply($img)
    }}
    $img.SaveFile($tmp)
  }} catch {{
    # Fallback cho driver Canon/HP/Epson trả định dạng TIFF/PNG lạ: chuyển bằng System.Drawing
    $rawTmp = $dest + '.raw.tmp'
    if (Test-Path $rawTmp) {{ Remove-Item -Force $rawTmp }}
    $img.SaveFile($rawTmp)
    Add-Type -AssemblyName System.Drawing
    $bmp = [System.Drawing.Image]::FromFile($rawTmp)
    try {{
      $bmp.Save($tmp, [System.Drawing.Imaging.ImageFormat]::Jpeg)
    }} finally {{
      $bmp.Dispose()
      if (Test-Path $rawTmp) {{ Remove-Item -Force $rawTmp }}
    }}
  }}
  if (Test-Path $dest) {{
    $dest = Join-Path $outDir ('{{0}}-{{1}}-{{2:D3}}-{{3}}.jpg' -f $prefix, $stamp, $page, [System.Guid]::NewGuid().ToString('N').Substring(0,6))
  }}
  Move-Item -Force $tmp $dest
  return $dest
}}

if ($cfg.useNativeDialog) {{
  try {{
    $dlg = New-Object -ComObject WIA.CommonDialog
    $img = $dlg.ShowAcquireImage(1, [int]$cfg.intent, 65536, $jpgGuid, $false, $true, $false)
    if ($null -eq $img) {{
      [ordered]@{{ deviceName = 'Hộp thoại Windows'; sourceUsed = 'dialog'; files = @(); warnings = @(); error = 'Đã hủy quét trong hộp thoại Windows.' }} | ConvertTo-Json -Compress
      exit 0
    }}
    $saved = Save-WiaAsJpeg $img $cfg.outDir $cfg.prefix 1
    $files.Add($saved)
    [ordered]@{{ deviceName = 'Hộp thoại Windows WIA'; sourceUsed = 'dialog'; files = @($files); warnings = @($warnings); error = $null }} | ConvertTo-Json -Depth 4 -Compress
    exit 0
  }} catch {{
    [ordered]@{{ deviceName = 'Hộp thoại Windows WIA'; sourceUsed = 'dialog'; files = @(); warnings = @(); error = 'Lỗi hộp thoại scan Windows: ' + $_.Exception.Message }} | ConvertTo-Json -Compress
    exit 0
  }}
}}

$mgr = New-Object -ComObject WIA.DeviceManager
$target = $null
foreach ($info in $mgr.DeviceInfos) {{
  if ([string]$info.DeviceID -eq [string]$cfg.deviceId) {{ $target = $info; break }}
}}
if ($null -eq $target) {{
  [ordered]@{{ deviceName = ''; sourceUsed = ''; files = @(); warnings = @(); error = 'Không tìm thấy máy scan đã chọn. Hãy bấm Tìm máy scan lại.' }} | ConvertTo-Json -Compress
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
$hasDuplex = (($caps -band 4) -ne 0)
$adfReady = (($status -band 1) -ne 0)

# Tìm mục con Flatbed và Feeder riêng (chuẩn WIA 2.0 của HP, Canon, Epson...)
$flatbedItem = $null
$feederItem = $null
foreach ($it in $dev.Items) {{
  $cat = ''
  try {{ $cat = [string]$it.Properties.Item('4125').Value }} catch {{}}
  if ($cat -match 'FE131934') {{ $feederItem = $it; $hasAdf = $true }}
  if ($cat -match 'FB607B1F') {{ $flatbedItem = $it }}
}}

function Select-WiaScanItem($dev, [bool]$wantFeeder, [bool]$wantDuplex, $flatbedItem, $feederItem, $cfg, $warnings) {{
  $selectVal = if ($wantDuplex) {{ 5 }} elseif ($wantFeeder) {{ 1 }} else {{ 2 }}
  $srcUsed = if ($wantDuplex) {{ 'duplex' }} elseif ($wantFeeder) {{ 'feeder' }} else {{ 'flatbed' }}
  try {{
    $dev.Properties.Item('3088').Value = $selectVal
  }} catch {{
    if ($wantDuplex) {{
      try {{
        $dev.Properties.Item('3088').Value = 1
        $srcUsed = 'feeder'
        $warnings.Add('Máy scan không hỗ trợ quét 2 mặt tự động (Duplex) qua WIA; đã chuyển sang quét 1 mặt trên khay ADF.')
      }} catch {{
        $warnings.Add('Máy scan không cho đổi nguồn giấy qua thuộc tính 3088; dùng cấu hình mặc định/mục con của máy.')
      }}
    }} else {{
      $warnings.Add('Máy scan không cho đổi nguồn giấy qua thuộc tính 3088; dùng cấu hình mặc định/mục con của máy.')
    }}
  }}
  if ($wantFeeder) {{
    try {{ $dev.Properties.Item('3096').Value = 1 }} catch {{}}
  }}
  $chosen = if ($wantFeeder -and $null -ne $feederItem) {{
    $feederItem
  }} elseif ((-not $wantFeeder) -and $null -ne $flatbedItem) {{
    $flatbedItem
  }} else {{
    $dev.Items.Item(1)
  }}
  try {{ $chosen.Properties.Item('6146').Value = [int]$cfg.intent }} catch {{}}
  try {{ $chosen.Properties.Item('6147').Value = [int]$cfg.dpi }} catch {{}}
  try {{ $chosen.Properties.Item('6148').Value = [int]$cfg.dpi }} catch {{}}
  return [PSCustomObject]@{{ item = $chosen; sourceUsed = $srcUsed }}
}}

function Invoke-WiaTransfer($scanItem, [string]$jpgGuid, [string]$pngGuid, [string]$bmpGuid) {{
  try {{ return $scanItem.Transfer($jpgGuid) }} catch {{
    try {{ return $scanItem.Transfer($pngGuid) }} catch {{
      try {{ return $scanItem.Transfer($bmpGuid) }} catch {{
        return $scanItem.Transfer()
      }}
    }}
  }}
}}

$useFeeder = $false
$useDuplex = $false
if ($cfg.source -eq 'duplex') {{
  $useFeeder = $true
  $useDuplex = $true
}} elseif ($cfg.source -eq 'feeder') {{
  $useFeeder = $true
}} elseif ($cfg.source -eq 'auto') {{
  $useFeeder = ($hasAdf -and $adfReady)
}}

$sel = Select-WiaScanItem $dev $useFeeder $useDuplex $flatbedItem $feederItem $cfg $warnings
$item = $sel.item
$sourceUsed = $sel.sourceUsed
$limit = if ($useFeeder) {{ [int]$cfg.maxPages }} else {{ 1 }}

for ($page = 1; $page -le $limit; $page++) {{
  $img = $null
  try {{
    $img = Invoke-WiaTransfer $item $jpgGuid $pngGuid $bmpGuid
  }} catch {{
    $hr = $_.Exception.HResult
    $isPaperEmpty = ($hr -eq -2145320957 -or $hr -eq -2145320939 -or $_.Exception.Message -match 'paper|empty|feeder|0x80210003|0x80210015')
    # Driver Brother/HP/Canon thường báo FEED_READY=1 dù khay ADF trống: ở chế độ Tự động, lập tức chuyển sang Mặt kính!
    if ($cfg.source -eq 'auto' -and $useFeeder -and $files.Count -eq 0 -and $isPaperEmpty) {{
      $useFeeder = $false
      $useDuplex = $false
      $limit = 1
      $selFb = Select-WiaScanItem $dev $false $false $flatbedItem $feederItem $cfg $warnings
      $item = $selFb.item
      $sourceUsed = 'flatbed'
      try {{
        $img = Invoke-WiaTransfer $item $jpgGuid $pngGuid $bmpGuid
      }} catch {{
        [ordered]@{{ deviceName = $devName; sourceUsed = 'flatbed'; files = @(); warnings = @($warnings); error = 'Không quét được từ Mặt kính: ' + $_.Exception.Message }} | ConvertTo-Json -Compress
        exit 0
      }}
    }} elseif ($useFeeder -and $page -gt 1 -and $isPaperEmpty) {{
      break
    }} else {{
      $friendly = $_.Exception.Message
      if ($hr -eq -2145320958) {{ $friendly = 'Máy scan báo kẹt giấy (WIA_ERROR_PAPER_JAM). Hãy gỡ giấy và thử lại.' }}
      elseif ($hr -eq -2145320957) {{ $friendly = 'Khay nạp giấy (ADF) đang trống. Hãy đặt giấy lên khay hoặc chuyển Nguồn giấy sang Mặt kính.' }}
      elseif ($hr -eq -2145320954) {{ $friendly = 'Máy scan đang bận hoặc đang làm nóng. Chờ vài giây rồi bấm Scan lại.' }}
      elseif ($hr -eq -2145320955) {{ $friendly = 'Máy scan đang tắt hoặc mất kết nối (Offline).' }}
      if ($files.Count -gt 0) {{
        $warnings.Add('Dừng quét khay ADF ở trang ' + $page + ': ' + $friendly)
        break
      }}
      [ordered]@{{ deviceName = $devName; sourceUsed = $sourceUsed; files = @(); warnings = @($warnings); error = 'Không quét được: ' + $friendly }} | ConvertTo-Json -Compress
      exit 0
    }}
  }}

  if ($null -eq $img) {{ break }}
  $saved = Save-WiaAsJpeg $img $cfg.outDir $cfg.prefix $page
  $files.Add($saved)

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
    device: &ScannerDevice,
    opts: &ScanOptions,
    cancel: &CancelToken,
) -> Result<ScanResult, Error> {
    let prefix = validate_options(opts)?;
    if device.backend == "escl" {
        let host = device
            .host
            .as_deref()
            .ok_or_else(|| Error::Other("Thiếu địa chỉ IP máy scan mạng eSCL.".into()))?;
        let port = device.port.unwrap_or(80);
        let (source_used, files, warnings) =
            escl::scan_escl(host, port, opts, &prefix, cancel)?;
        return finalize_scan_result(&device.name, &source_used, &files, warnings, opts, &prefix);
    }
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
    let paths: Vec<PathBuf> = resp.files.iter().map(PathBuf::from).collect();
    finalize_scan_result(
        &resp.device_name,
        &resp.source_used,
        &paths,
        resp.warnings,
        opts,
        clean_prefix,
    )
}

fn finalize_scan_result(
    device_name: &str,
    source_used: &str,
    jpeg_paths: &[PathBuf],
    mut warnings: Vec<String>,
    opts: &ScanOptions,
    clean_prefix: &str,
) -> Result<ScanResult, Error> {
    let clock = local_time::now().clock();
    let mut pages = Vec::with_capacity(jpeg_paths.len());
    for (idx, p) in jpeg_paths.iter().enumerate() {
        let meta = fs::metadata(p)
            .map_err(|e| Error::Other(format!("Không đọc được tệp trang {}: {e}", idx + 1)))?;
        let digest = sha256::hex_of_file(p)
            .map_err(|e| Error::Other(format!("Không tính được SHA-256 trang {}: {e}", idx + 1)))?;
        let bytes = fs::read(p).unwrap_or_default();
        let (width, height) = jpeg_pdf::jpeg_dimensions(&bytes).unwrap_or((0, 0));
        let file_name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("trang-{}.jpg", idx + 1));
        pages.push(ScannedPage {
            id: random_hex(6).unwrap_or_else(|_| format!("p{}", idx + 1)),
            page_num: (idx + 1) as u32,
            file_name,
            path: p.display().to_string(),
            width,
            height,
            size_bytes: meta.len(),
            sha256: digest,
            source_used: source_used.to_string(),
            dpi: opts.dpi,
            color_mode: opts.color.label().to_string(),
            review_status: "pending".to_string(),
            scanned_at: clock.clone(),
        });
    }

    let pdf_path = if opts.export_pdf {
        match jpeg_pdf::pack_jpegs_to_pdf(jpeg_paths, &opts.out_dir, clean_prefix) {
            Ok(p) => Some(p.display().to_string()),
            Err(e) => {
                warnings.push(format!("Đã lưu ảnh scan nhưng chưa ghép được PDF: {e}"));
                None
            }
        }
    } else {
        None
    };

    Ok(ScanResult {
        device_name: device_name.to_string(),
        source_used: source_used.to_string(),
        out_dir: opts.out_dir.display().to_string(),
        name_prefix: clean_prefix.to_string(),
        pages,
        pdf_path,
        warnings,
    })
}

/// Đọc ảnh JPEG của một trang scan sang dạng `data:image/jpeg;base64,...` để hiển thị xem trước.
pub fn encode_jpeg_data_url(path: &Path) -> Result<String, Error> {
    let meta = fs::metadata(path)
        .map_err(|e| Error::Other(format!("Không đọc được tệp ảnh xem trước: {e}")))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(Error::Other("Tệp ảnh xem trước không tồn tại.".into()));
    }
    if meta.len() > 25 * 1024 * 1024 {
        return Err(Error::Other("Ảnh quá lớn (>25 MB) để xem trước trực tiếp.".into()));
    }
    let bytes = fs::read(path)
        .map_err(|e| Error::Other(format!("Lỗi đọc ảnh xem trước: {e}")))?;
    Ok(format!("data:image/jpeg;base64,{}", base64_encode(&bytes)))
}

pub fn default_scan_dir() -> PathBuf {
    crate::connect::default_receive_dir().join("MayScan")
}

/// Mã hóa Base64 chuẩn RFC 4648 (thuần Rust, không cần crate ngoài).
pub(crate) fn base64_encode(input: &[u8]) -> String {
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

pub fn is_existing_file(path: &Path) -> bool {
    path.is_file()
}

/// Xen kẽ 2 mặt giống NAPS2:
/// - `reverse_second_half = false`: [1,3,5,2,4,6] -> [1,2,3,4,5,6] (Interleave)
/// - `reverse_second_half = true`:  [1,3,5,6,4,2] -> [1,2,3,4,5,6] (Alt Interleave — đúng cho khay ADF 1 mặt)
pub fn interleave_pages<T: Clone>(items: &[T], reverse_second_half: bool) -> Vec<T> {
    if items.len() <= 2 {
        return items.to_vec();
    }
    let mid = items.len().div_ceil(2);
    let front = &items[..mid];
    let mut back: Vec<T> = items[mid..].to_vec();
    if reverse_second_half {
        back.reverse();
    }
    let mut out = Vec::with_capacity(items.len());
    for i in 0..front.len() {
        out.push(front[i].clone());
        if i < back.len() {
            out.push(back[i].clone());
        }
    }
    out
}

const ALLOWED_IMAGE_OPS: &[&str] = &[
    "rotate_left",
    "rotate_right",
    "rotate_180",
    "flip_h",
    "enhance",
    "gray",
    "bw",
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PsEditImagePayload {
    path: String,
    op: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PsImportImagePayload {
    src: String,
    dest: String,
}

/// Dựng script PowerShell `.NET System.Drawing` xử lý ảnh thật (xoay, lật, làm rõ chữ, xám, đen trắng) — tham số Base64 JSON.
pub fn build_edit_image_script(path: &Path, op: &str) -> Result<String, Error> {
    let clean_op = op.trim();
    if !ALLOWED_IMAGE_OPS.contains(&clean_op) {
        return Err(Error::Other(format!(
            "Thao tác sửa ảnh không được hỗ trợ: {clean_op}."
        )));
    }
    let payload = PsEditImagePayload {
        path: path.display().to_string(),
        op: clean_op.to_string(),
    };
    let json = serde_json::to_string(&payload)
        .map_err(|e| Error::Other(format!("Không đóng gói được lệnh sửa ảnh: {e}")))?;
    let b64 = base64_encode(json.as_bytes());
    Ok(format!(
        r#"$ErrorActionPreference = 'Stop'
$cfg = [System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String('{b64}')) | ConvertFrom-Json
Add-Type -AssemblyName System.Drawing
$srcPath = [string]$cfg.path
$op = [string]$cfg.op
$tmp = $srcPath + '.edit.tmp'
if (Test-Path $tmp) {{ Remove-Item -Force $tmp }}

$rawBytes = [System.IO.File]::ReadAllBytes($srcPath)
$ms = New-Object System.IO.MemoryStream(,$rawBytes)
$bmp = [System.Drawing.Bitmap]::FromStream($ms)
$outBmp = $null
try {{
  if ($op -eq 'rotate_left') {{
    $bmp.RotateFlip([System.Drawing.RotateFlipType]::Rotate270FlipNone)
    $outBmp = $bmp
  }} elseif ($op -eq 'rotate_right') {{
    $bmp.RotateFlip([System.Drawing.RotateFlipType]::Rotate90FlipNone)
    $outBmp = $bmp
  }} elseif ($op -eq 'rotate_180') {{
    $bmp.RotateFlip([System.Drawing.RotateFlipType]::Rotate180FlipNone)
    $outBmp = $bmp
  }} elseif ($op -eq 'flip_h') {{
    $bmp.RotateFlip([System.Drawing.RotateFlipType]::RotateNoneFlipX)
    $outBmp = $bmp
  }} else {{
    $outBmp = New-Object System.Drawing.Bitmap($bmp.Width, $bmp.Height, [System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $g = [System.Drawing.Graphics]::FromImage($outBmp)
    try {{
      $ia = New-Object System.Drawing.Imaging.ImageAttributes
      if ($op -eq 'gray') {{
        $m = [float[][]]@(
          [float[]]@(0.299, 0.299, 0.299, 0, 0),
          [float[]]@(0.587, 0.587, 0.587, 0, 0),
          [float[]]@(0.114, 0.114, 0.114, 0, 0),
          [float[]]@(0, 0, 0, 1, 0),
          [float[]]@(0, 0, 0, 0, 1)
        )
      }} elseif ($op -eq 'bw') {{
        # Trắng đen độ tương phản cao cho văn bản giống NAPS2
        $c = 2.6
        $t = 0.5 * (1.0 - $c) + 0.10
        $m = [float[][]]@(
          [float[]]@(0.299*$c, 0.299*$c, 0.299*$c, 0, 0),
          [float[]]@(0.587*$c, 0.587*$c, 0.587*$c, 0, 0),
          [float[]]@(0.114*$c, 0.114*$c, 0.114*$c, 0, 0),
          [float[]]@(0, 0, 0, 1, 0),
          [float[]]@($t, $t, $t, 0, 1)
        )
      }} else {{
        # Làm rõ văn bản: tăng tương phản + sáng nhẹ nền giấy
        $c = 1.28
        $t = 0.5 * (1.0 - $c) + 0.05
        $m = [float[][]]@(
          [float[]]@($c, 0, 0, 0, 0),
          [float[]]@(0, $c, 0, 0, 0),
          [float[]]@(0, 0, $c, 0, 0),
          [float[]]@(0, 0, 0, 1, 0),
          [float[]]@($t, $t, $t, 0, 1)
        )
      }}
      $cm = New-Object System.Drawing.Imaging.ColorMatrix(,$m)
      $ia.SetColorMatrix($cm)
      $rect = New-Object System.Drawing.Rectangle(0, 0, $bmp.Width, $bmp.Height)
      $g.DrawImage($bmp, $rect, 0, 0, $bmp.Width, $bmp.Height, [System.Drawing.GraphicsUnit]::Pixel, $ia)
    }} finally {{
      $g.Dispose()
    }}
  }}

  $enc = [System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object {{ $_.MimeType -eq 'image/jpeg' }} | Select-Object -First 1
  $ep = New-Object System.Drawing.Imaging.EncoderParameters(1)
  $ep.Param[0] = New-Object System.Drawing.Imaging.EncoderParameter([System.Drawing.Imaging.Encoder]::Quality, [long]92)
  if ($null -ne $enc) {{
    $outBmp.Save($tmp, $enc, $ep)
  }} else {{
    $outBmp.Save($tmp, [System.Drawing.Imaging.ImageFormat]::Jpeg)
  }}
}} finally {{
  if ($null -ne $outBmp -and -not [object]::ReferenceEquals($outBmp, $bmp)) {{ $outBmp.Dispose() }}
  $bmp.Dispose()
  $ms.Dispose()
}}
Move-Item -Force $tmp $srcPath
'OK'
"#
    ))
}

/// Áp dụng thao tác sửa ảnh thật lên trang scan (xoay, làm rõ văn bản, xám, trắng đen) và trả `(w, h, size)`.
pub fn edit_page_image(
    runner: &dyn ScriptRunner,
    path: &Path,
    op: &str,
    cancel: &CancelToken,
) -> Result<(u32, u32, u64), Error> {
    if !path.is_file() {
        return Err(Error::Other("Không tìm thấy tệp ảnh trang scan trên đĩa.".into()));
    }
    let script = build_edit_image_script(path, op)?;
    let out = runner.run(&script, cancel)?;
    if out.exit_code != 0 {
        let msg = if !out.error.trim().is_empty() {
            out.error.trim()
        } else {
            out.output.trim()
        };
        return Err(Error::Other(format!("Không sửa được ảnh trang scan: {msg}")));
    }
    let bytes = fs::read(path)
        .map_err(|e| Error::Other(format!("Không đọc lại được ảnh sau khi sửa: {e}")))?;
    let (w, h) = jpeg_pdf::jpeg_dimensions(&bytes).unwrap_or((0, 0));
    Ok((w, h, bytes.len() as u64))
}

/// Nhập ảnh có sẵn trên máy tính (JPG/PNG/BMP/TIFF) vào thư mục scan dưới dạng JPEG để ghép chung PDF.
pub fn import_image_to_scan_dir(
    runner: &dyn ScriptRunner,
    src: &Path,
    out_dir: &Path,
    prefix: &str,
    cancel: &CancelToken,
) -> Result<PathBuf, Error> {
    let meta = fs::metadata(src)
        .map_err(|e| Error::Other(format!("Không đọc được tệp ảnh đã chọn: {e}")))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(Error::Other("Tệp ảnh không hợp lệ hoặc bị rỗng.".into()));
    }
    if meta.len() > 50 * 1024 * 1024 {
        return Err(Error::Other("Tệp ảnh vượt quá giới hạn 50 MB.".into()));
    }
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "bmp" | "tif" | "tiff") {
        return Err(Error::Other(
            "Chỉ hỗ trợ nhập tệp ảnh JPG, PNG, BMP hoặc TIFF vào bảng scan.".into(),
        ));
    }

    fs::create_dir_all(out_dir)
        .map_err(|e| Error::Other(format!("Không tạo được thư mục lưu scan: {e}")))?;
    let clean_prefix = sanitize_filename(prefix.trim()).unwrap_or_else(|_| "Scan".to_string());
    let dest = crate::connect::unique_receive_path(out_dir, &format!("{clean_prefix}-nhap.jpg"));

    let raw = fs::read(src)
        .map_err(|e| Error::Other(format!("Không đọc được dữ liệu ảnh: {e}")))?;
    if jpeg_pdf::jpeg_dimensions(&raw).is_some() {
        let tmp = dest.with_extension("jpg.tmp");
        fs::write(&tmp, &raw)
            .map_err(|e| Error::Other(format!("Không sao chép được ảnh JPEG: {e}")))?;
        fs::rename(&tmp, &dest)
            .map_err(|e| Error::Other(format!("Không lưu được ảnh nhập: {e}")))?;
        return Ok(dest);
    }

    // PNG / BMP / TIFF -> chuyển sang JPEG chuẩn bằng System.Drawing trên Windows
    let payload = PsImportImagePayload {
        src: src.display().to_string(),
        dest: dest.display().to_string(),
    };
    let json = serde_json::to_string(&payload)
        .map_err(|e| Error::Other(format!("Không đóng gói được tham số nhập ảnh: {e}")))?;
    let b64 = base64_encode(json.as_bytes());
    let script = format!(
        r#"$ErrorActionPreference = 'Stop'
$cfg = [System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String('{b64}')) | ConvertFrom-Json
Add-Type -AssemblyName System.Drawing
$tmp = [string]$cfg.dest + '.tmp'
if (Test-Path $tmp) {{ Remove-Item -Force $tmp }}
$img = [System.Drawing.Image]::FromFile([string]$cfg.src)
try {{
  $enc = [System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object {{ $_.MimeType -eq 'image/jpeg' }} | Select-Object -First 1
  $ep = New-Object System.Drawing.Imaging.EncoderParameters(1)
  $ep.Param[0] = New-Object System.Drawing.Imaging.EncoderParameter([System.Drawing.Imaging.Encoder]::Quality, [long]92)
  if ($null -ne $enc) {{ $img.Save($tmp, $enc, $ep) }} else {{ $img.Save($tmp, [System.Drawing.Imaging.ImageFormat]::Jpeg) }}
}} finally {{
  $img.Dispose()
}}
Move-Item -Force $tmp ([string]$cfg.dest)
'OK'
"#
    );
    let out = runner.run(&script, cancel)?;
    if out.exit_code != 0 || !dest.is_file() {
        return Err(Error::Other(format!(
            "Không chuyển đổi được ảnh sang JPEG: {}",
            out.error.trim()
        )));
    }
    Ok(dest)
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
    fn discovers_multiple_brands_and_detects_vendors() {
        let json = r#"{"wiaServiceRunning":true,"devices":[
            {"id":"dev-1","name":"Brother MFC-L2701DW LAN","manufacturer":"Brother","description":"Brother","isBrother":true,"supportsAdf":true,"supportsFlatbed":true,"supportsDuplex":false,"adfReady":true},
            {"id":"dev-2","name":"HP LaserJet Pro MFP M428fdw","manufacturer":"Hewlett-Packard","description":"HP","isBrother":false,"supportsAdf":true,"supportsFlatbed":true,"supportsDuplex":true,"adfReady":false},
            {"id":"dev-3","name":"Canon CanoScan LiDE 400","manufacturer":"Canon Inc.","description":"Canon","isBrother":false,"supportsAdf":false,"supportsFlatbed":true,"supportsDuplex":false,"adfReady":false}
        ]}"#;
        let res = discover(&FakeRunner(json.into()), &CancelToken::new()).unwrap();
        assert_eq!(res.devices.len(), 3);
        assert_eq!(res.devices[0].vendor, "Brother");
        assert_eq!(res.devices[1].vendor, "HP");
        assert!(res.devices[1].supports_duplex);
        assert_eq!(res.devices[2].vendor, "Canon");
        assert!(!res.devices[2].supports_adf);
    }

    #[test]
    fn validates_dpi_and_page_bounds() {
        let mut opts = ScanOptions {
            device_id: "dev-any".into(),
            source: ScanSource::Auto,
            color: ColorMode::Color,
            dpi: 999,
            max_pages: 35,
            out_dir: PathBuf::from("/tmp"),
            name_prefix: "HopDong".into(),
            export_pdf: true,
            use_native_dialog: false,
        };
        assert!(validate_options(&opts).is_err());
        opts.dpi = 300;
        assert_eq!(validate_options(&opts).unwrap(), "HopDong");
    }

    #[test]
    fn auto_scan_script_contains_adf_to_flatbed_fallback() {
        let opts = ScanOptions {
            device_id: "dev-brother".into(),
            source: ScanSource::Auto,
            color: ColorMode::Color,
            dpi: 300,
            max_pages: 35,
            out_dir: PathBuf::from(r"C:\Temp"),
            name_prefix: "HopDong".into(),
            export_pdf: true,
            use_native_dialog: false,
        };
        let script = build_scan_script(&opts, "HopDong").unwrap();
        assert!(script.contains("Select-WiaScanItem"));
        assert!(script.contains("$sourceUsed = 'flatbed'"));
        assert!(script.contains("$isPaperEmpty"));
    }

    #[test]
    fn interleave_pages_handles_normal_and_alt_duplex() {
        assert_eq!(interleave_pages(&[1, 3, 5, 2, 4, 6], false), vec![1, 2, 3, 4, 5, 6]);
        assert_eq!(interleave_pages(&[1, 3, 5, 6, 4, 2], true), vec![1, 2, 3, 4, 5, 6]);
        assert_eq!(interleave_pages(&[1, 3, 5, 4, 2], true), vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn edit_image_script_validates_allowlist_and_import_copies_jpeg() {
        assert!(build_edit_image_script(Path::new("a.jpg"), "evil; rm -rf").is_err());
        let ok_script = build_edit_image_script(Path::new("a.jpg"), "rotate_right").unwrap();
        assert!(ok_script.contains("Rotate90FlipNone"));

        let dir = std::env::temp_dir().join(format!("pctool-import-test-{}", random_hex(6).unwrap()));
        fs::create_dir_all(&dir).unwrap();
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08];
        jpg.extend_from_slice(&800u16.to_be_bytes());
        jpg.extend_from_slice(&600u16.to_be_bytes());
        jpg.extend_from_slice(&[0x03, 0x01, 0x11, 0x00, 0xFF, 0xD9]);
        let src = dir.join("sample.jpg");
        fs::write(&src, &jpg).unwrap();
        let imported = import_image_to_scan_dir(&FakeRunner("OK".into()), &src, &dir, "HopDong", &CancelToken::new()).unwrap();
        assert!(imported.is_file());
        assert_ne!(imported, src);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scans_multipage_populates_dimensions_and_review_metadata() {
        let dir = std::env::temp_dir().join(format!("pctool-scan-test-{}", random_hex(6).unwrap()));
        fs::create_dir_all(&dir).unwrap();
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08];
        jpg.extend_from_slice(&1700u16.to_be_bytes());
        jpg.extend_from_slice(&1200u16.to_be_bytes());
        jpg.extend_from_slice(&[0x03, 0x01, 0x11, 0x00, 0xFF, 0xD9]);
        let p1 = dir.join("scan-001.jpg");
        let p2 = dir.join("scan-002.jpg");
        fs::write(&p1, &jpg).unwrap();
        fs::write(&p2, &jpg).unwrap();

        let fake_out = serde_json::json!({
            "deviceName": "Canon imageFORMULA DR-C225",
            "sourceUsed": "duplex",
            "files": [p1.display().to_string(), p2.display().to_string()],
            "warnings": [],
            "error": null
        })
        .to_string();
        let dev = ScannerDevice {
            id: "dev-canon".into(),
            name: "Canon imageFORMULA DR-C225".into(),
            manufacturer: "Canon".into(),
            vendor: "Canon".into(),
            description: "Canon".into(),
            backend: "wia".into(),
            connection: "USB".into(),
            host: None,
            port: None,
            is_brother: false,
            supports_adf: true,
            supports_flatbed: false,
            supports_duplex: true,
            adf_ready: true,
        };
        let opts = ScanOptions {
            device_id: dev.id.clone(),
            source: ScanSource::Duplex,
            color: ColorMode::Color,
            dpi: 300,
            max_pages: 50,
            out_dir: dir.clone(),
            name_prefix: "HoSo".into(),
            export_pdf: true,
            use_native_dialog: false,
        };
        let res = scan_document(&FakeRunner(fake_out), &dev, &opts, &CancelToken::new()).unwrap();
        assert_eq!(res.pages.len(), 2);
        assert_eq!(res.pages[0].width, 1200);
        assert_eq!(res.pages[0].height, 1700);
        assert_eq!(res.pages[0].review_status, "pending");
        assert!(encode_jpeg_data_url(&p1).unwrap().starts_with("data:image/jpeg;base64,"));
        let pdf = PathBuf::from(res.pdf_path.unwrap());
        assert!(pdf.is_file());

        let _ = fs::remove_dir_all(&dir);
    }
}
