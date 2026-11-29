//! Gỡ / cài driver máy in. Mỗi việc là một `Fix` (có điểm khôi phục), chỉ chạy qua `FixExecutor`.
//!
//! An toàn:
//! - Trước khi gỡ: lưu thông tin máy in + SAO LƯU gói driver vào `%ProgramData%\PCTool\printers\`.
//!   Không sao lưu được thì KHÔNG gỡ. Có nút "Cài lại từ bản sao lưu".
//! - Không gỡ driver có sẵn của Microsoft, máy in ảo; máy in chia sẻ chỉ xóa kết nối.
//! - Không gỡ driver còn máy in khác dùng.
//! - Cài driver: chỉ file `.inf`, qua `pnputil` của Windows (Windows tự từ chối driver không có
//!   chữ ký; app không bao giờ tắt kiểm tra chữ ký). Gọi pnputil bằng danh sách tham số.
//! - Tên máy in / driver / đường dẫn đưa vào PowerShell dạng Base64.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::fixes::{check_printer_name, failed_from, ps_var};
use super::report::PrinterRow;
use crate::framework::atomic_file::write_atomic;
use crate::framework::{CancelToken, Error, Fix, FixResult};
use crate::system::process::windows_path;
use crate::system::{ProcessRunner, ScriptRunner};

/// File `.inf` tối đa (driver máy in lớn nhất thường vài MB).
pub const MAX_INF_BYTES: u64 = 20_000_000;
/// Giữ tối đa bấy nhiêu bản sao lưu trong danh sách.
pub const MAX_BACKUPS: usize = 50;
/// File danh sách sao lưu tối đa (quy tắc 3).
pub const MAX_STORE_BYTES: u64 = 1_000_000;
const PNPUTIL_TIMEOUT: Duration = Duration::from_secs(300);

pub fn pnputil() -> String {
    windows_path(r"System32\pnputil.exe")
        .to_string_lossy()
        .into_owned()
}

fn bad(msg: &str) -> Error {
    Error::other(msg)
}

/// Driver có sẵn của Windows: không gỡ (gỡ sẽ làm hỏng máy in ảo / máy in khác).
pub fn is_inbox_driver(driver: &str) -> bool {
    let d = driver.trim().to_lowercase();
    d.starts_with("microsoft") || d.starts_with("remote desktop easy print")
}

/// Máy in chia sẻ từ máy khác (cổng dạng `\\máy\tên`): chỉ xóa kết nối, không đụng driver.
pub fn is_shared_connection(port: &str) -> bool {
    port.starts_with("\\\\")
}

// ------------------------------------------------------------------ Danh sách sao lưu

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupRecord {
    /// Mã = giờ gỡ yyyyMMddHHmmss.
    pub id: String,
    pub printer: String,
    pub driver: String,
    pub port: String,
    pub was_default: bool,
    pub shared: bool,
    /// Đường dẫn file .inf trong bản sao lưu (rỗng: máy in chia sẻ, không sao lưu driver).
    pub inf: String,
    /// Đã gỡ xong (false: lần gỡ bị lỗi giữa chừng).
    pub done: bool,
}

/// `%ProgramData%\PCTool\printers\backups.json`, ghi nguyên tử, giữ 3 bản .bak.
pub struct BackupStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl BackupStore {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    pub fn dir(&self) -> PathBuf {
        self.path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default()
    }

    /// Thư mục chứa gói driver sao lưu của một lần gỡ.
    pub fn backup_dir(&self, id: &str) -> PathBuf {
        self.dir().join(format!("driver-{id}"))
    }

    pub fn load(&self) -> Vec<BackupRecord> {
        let Ok(meta) = std::fs::metadata(&self.path) else {
            return Vec::new();
        };
        if meta.len() > MAX_STORE_BYTES {
            return Vec::new();
        }
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<BackupRecord>>(&t).ok())
            .unwrap_or_default()
            .into_iter()
            .take(MAX_BACKUPS)
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<BackupRecord> {
        self.load().into_iter().find(|r| r.id == id)
    }

    /// Thêm hoặc thay bản ghi cùng mã (mới nhất lên đầu).
    pub fn put(&self, rec: BackupRecord) -> Result<(), Error> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut list: Vec<BackupRecord> =
            self.load().into_iter().filter(|r| r.id != rec.id).collect();
        list.insert(0, rec);
        list.truncate(MAX_BACKUPS);
        let json = serde_json::to_vec_pretty(&list).map_err(|e| Error::other(e.to_string()))?;
        write_atomic(&self.path, &json)
            .map_err(|e| Error::other(format!("Không ghi được danh sách sao lưu driver: {e}")))
    }

    pub fn remove(&self, id: &str) -> Result<(), Error> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let list: Vec<BackupRecord> = self.load().into_iter().filter(|r| r.id != id).collect();
        let json = serde_json::to_vec_pretty(&list).map_err(|e| Error::other(e.to_string()))?;
        write_atomic(&self.path, &json).map_err(|e| Error::other(e.to_string()))
    }
}

// ------------------------------------------------------------------ Gỡ máy in + driver

pub struct RemovePrinterFix {
    run: Arc<dyn ScriptRunner>,
    store: Arc<BackupStore>,
    row: PrinterRow,
    id: String,
    title: String,
}

impl RemovePrinterFix {
    const BODY: &'static str = "$ErrorActionPreference = 'Stop'
try {
  $inf = ''
  if (-not $shared) {
    $d = Get-PrinterDriver -Name $drv
    if (-not $d.InfPath -or -not (Test-Path -LiteralPath $d.InfPath)) {
      Write-Output 'FAILED:Không tìm thấy gói driver để sao lưu nên KHÔNG gỡ (máy chưa thay đổi gì).'
      exit 0
    }
    $src = Split-Path -Parent $d.InfPath
    New-Item -ItemType Directory -Path $dest -Force | Out-Null
    Copy-Item -LiteralPath $src -Destination $dest -Recurse -Force
    $inf = Join-Path (Join-Path $dest (Split-Path -Leaf $src)) (Split-Path -Leaf $d.InfPath)
    if (-not (Test-Path -LiteralPath $inf)) {
      Write-Output 'FAILED:Sao lưu driver không thành công nên KHÔNG gỡ (máy chưa thay đổi gì).'
      exit 0
    }
  }
  Remove-Printer -Name $name
  $note = 'printer'
  if (-not $shared) {
    $others = @(Get-Printer | Where-Object { $_.DriverName -eq $drv })
    if ($others.Count -gt 0) { $note = 'in-use' }
    else {
      try { Remove-PrinterDriver -Name $drv -RemoveFromDriverStore; $note = 'store' }
      catch {
        try { Remove-PrinterDriver -Name $drv; $note = 'driver' }
        catch { $note = 'kept' }
      }
    }
  }
  Write-Output ('OK|' + $note + '|' + $inf)
} catch { Write-Output ('FAILED:' + $_.Exception.Message) }
";

    /// `id`: giờ yyyyMMddHHmmss (mã bản sao lưu).
    pub fn new(
        run: Arc<dyn ScriptRunner>,
        store: Arc<BackupStore>,
        row: &PrinterRow,
        id: &str,
    ) -> Result<Self, Error> {
        check_printer_name(&row.name)?;
        if row.is_virtual {
            return Err(bad("Đây là máy in ảo của Windows, không cần gỡ."));
        }
        let shared = is_shared_connection(&row.port);
        if !shared {
            if row.driver.trim().is_empty() {
                return Err(bad(
                    "Máy in này không có driver để gỡ. Hãy dùng trang Máy in của Windows để xóa máy in.",
                ));
            }
            check_printer_name(&row.driver)?;
            if is_inbox_driver(&row.driver) {
                return Err(bad(
                    "Đây là driver có sẵn của Windows (Microsoft), Tool PC không gỡ.",
                ));
            }
        }
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad("Mã sao lưu không hợp lệ."));
        }
        let title = if shared {
            format!("Xóa kết nối máy in chia sẻ \"{}\"", row.name)
        } else {
            format!("Gỡ máy in \"{}\" và driver", row.name)
        };
        Ok(Self {
            run,
            store,
            row: row.clone(),
            id: id.into(),
            title,
        })
    }

    fn shared(&self) -> bool {
        is_shared_connection(&self.row.port)
    }

    pub fn dest(&self) -> PathBuf {
        self.store.backup_dir(&self.id)
    }

    pub fn script(&self) -> String {
        format!(
            "{}{}{}$shared = ${}\n{}",
            ps_var("name", &self.row.name),
            ps_var("drv", &self.row.driver),
            ps_var("dest", &self.dest().to_string_lossy()),
            if self.shared() { "true" } else { "false" },
            Self::BODY
        )
    }

    pub fn verify_script(&self) -> String {
        format!(
            "{}if (Get-Printer -Name $name -ErrorAction SilentlyContinue) {{ 'still' }} else {{ 'gone' }}\n",
            ps_var("name", &self.row.name)
        )
    }
}

impl Fix for RemovePrinterFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        if self.shared() {
            return vec![
                format!(
                    "Lưu thông tin máy in \"{}\" (kết nối {}) để thêm lại được",
                    self.row.name, self.row.port
                ),
                "Xóa kết nối tới máy in chia sẻ này (không đụng driver, không đụng máy chia sẻ)"
                    .into(),
            ];
        }
        vec![
            format!(
                "Lưu thông tin máy in \"{}\" (driver {}, cổng {}{})",
                self.row.name,
                self.row.driver,
                self.row.port,
                if self.row.is_default { ", đang là máy mặc định" } else { "" }
            ),
            format!("Sao lưu gói driver vào {} (không sao lưu được thì dừng, không gỡ)", self.dest().display()),
            format!("Xóa máy in \"{}\" khỏi Windows (lệnh in đang chờ của máy này bị hủy)", self.row.name),
            format!(
                "Gỡ driver \"{}\" nếu không còn máy in nào khác dùng",
                self.row.driver
            ),
            "Cài đặt riêng của máy in (khổ giấy, khay...) có thể mất; cài lại bằng nút \"Cài lại từ bản sao lưu\"".into(),
        ]
    }

    fn requires_restore_point(&self) -> bool {
        true
    }

    fn is_undoable(&self) -> bool {
        true
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress("Đang lưu thông tin máy in...");
        let mut rec = BackupRecord {
            id: self.id.clone(),
            printer: self.row.name.clone(),
            driver: self.row.driver.clone(),
            port: self.row.port.clone(),
            was_default: self.row.is_default,
            shared: self.shared(),
            inf: String::new(),
            done: false,
        };
        self.store.put(rec.clone())?;
        progress(if self.shared() {
            "Đang xóa kết nối máy in..."
        } else {
            "Đang sao lưu driver và gỡ máy in..."
        });
        let r = self.run.run(&self.script(), cancel)?;
        let out = r.output.trim();
        let Some(rest) = out
            .lines()
            .last()
            .and_then(|l| l.trim().strip_prefix("OK|"))
        else {
            let _ = self.store.remove(&self.id);
            return Ok(failed_from(&r, "Không gỡ được máy in."));
        };
        let mut parts = rest.splitn(2, '|');
        let note = parts.next().unwrap_or_default().to_string();
        rec.inf = parts.next().unwrap_or_default().trim().to_string();
        rec.done = true;
        self.store.put(rec)?;
        let msg = match note.as_str() {
            "store" | "driver" => {
                "Đã gỡ máy in và driver. Bản sao lưu driver giữ trong thùng Tool PC (Cài lại từ bản sao lưu nếu cần)."
            }
            "in-use" => "Đã gỡ máy in. Driver vẫn giữ vì còn máy in khác dùng.",
            "kept" => {
                "Đã gỡ máy in. Windows không cho gỡ driver (có thể đang bị khóa); khởi động lại máy rồi thử lại."
            }
            _ if self.shared() => "Đã xóa kết nối máy in chia sẻ.",
            _ => "Đã gỡ máy in.",
        };
        Ok(FixResult::succeeded(msg))
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        Ok(self.run.run(&self.verify_script(), cancel)?.output.trim() == "gone")
    }
}

// ------------------------------------------------------------------ Cài lại từ bản sao lưu

pub struct ReinstallFix {
    run: Arc<dyn ScriptRunner>,
    process: Arc<dyn ProcessRunner>,
    rec: BackupRecord,
    title: String,
}

impl ReinstallFix {
    const BODY: &'static str = "$ErrorActionPreference = 'Stop'
try {
  if ($shared) { Add-Printer -ConnectionName $port }
  else {
    if (-not (Get-PrinterDriver -Name $drv -ErrorAction SilentlyContinue)) { Add-PrinterDriver -Name $drv }
    if (-not (Get-PrinterPort -Name $port -ErrorAction SilentlyContinue)) {
      Write-Output 'FAILED:Cổng máy in cũ không còn. Driver đã cài lại; hãy thêm máy in ở trang Máy in của Windows.'
      exit 0
    }
    if (-not (Get-Printer -Name $name -ErrorAction SilentlyContinue)) { Add-Printer -Name $name -DriverName $drv -PortName $port }
  }
  if ($wasDefault) {
    $p = @(Get-CimInstance -ClassName Win32_Printer | Where-Object { $_.Name -eq $name }) | Select-Object -First 1
    if ($p) { [void](Invoke-CimMethod -InputObject $p -MethodName SetDefaultPrinter) }
  }
  Write-Output 'OK'
} catch { Write-Output ('FAILED:' + $_.Exception.Message) }
";

    pub fn new(
        run: Arc<dyn ScriptRunner>,
        process: Arc<dyn ProcessRunner>,
        rec: BackupRecord,
    ) -> Result<Self, Error> {
        check_printer_name(&rec.printer)?;
        if !rec.shared {
            check_printer_name(&rec.driver)?;
            check_printer_name(&rec.port)?;
        }
        if !rec.done {
            return Err(bad("Lần gỡ này chưa xong nên không có gì để cài lại."));
        }
        if !rec.shared && !rec.inf.is_empty() && !Path::new(&rec.inf).is_file() {
            return Err(bad("Không còn file driver trong bản sao lưu."));
        }
        let title = format!("Cài lại máy in \"{}\" từ bản sao lưu", rec.printer);
        Ok(Self {
            run,
            process,
            rec,
            title,
        })
    }

    pub fn script(&self) -> String {
        format!(
            "{}{}{}$shared = ${}\n$wasDefault = ${}\n{}",
            ps_var("name", &self.rec.printer),
            ps_var("drv", &self.rec.driver),
            ps_var("port", &self.rec.port),
            self.rec.shared,
            self.rec.was_default,
            Self::BODY
        )
    }
}

impl Fix for ReinstallFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        let mut a = Vec::new();
        if self.rec.shared {
            a.push(format!("Kết nối lại máy in chia sẻ {}", self.rec.port));
        } else {
            if !self.rec.inf.is_empty() {
                a.push(format!(
                    "Thêm gói driver từ bản sao lưu vào Windows: {}",
                    self.rec.inf
                ));
            }
            a.push(format!(
                "Cài driver \"{}\" cho hệ thống in",
                self.rec.driver
            ));
            a.push(format!(
                "Tạo lại máy in \"{}\" ở cổng {}",
                self.rec.printer, self.rec.port
            ));
        }
        if self.rec.was_default {
            a.push("Đặt lại làm máy in mặc định".into());
        }
        a
    }

    fn requires_restore_point(&self) -> bool {
        true
    }

    fn is_undoable(&self) -> bool {
        true
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        if !self.rec.shared && !self.rec.inf.is_empty() {
            progress("Đang thêm gói driver vào Windows (pnputil)...");
            let r = self.process.run(
                &pnputil(),
                &["/add-driver", &self.rec.inf, "/install"],
                PNPUTIL_TIMEOUT,
                cancel,
            )?;
            if !pnputil_ok(r.exit_code) {
                return Ok(FixResult::failed(pnputil_error(
                    &r.output,
                    &r.error,
                    r.exit_code,
                )));
            }
        }
        progress("Đang tạo lại máy in...");
        let r = self.run.run(&self.script(), cancel)?;
        Ok(if r.output.trim().lines().last() == Some("OK") {
            FixResult::succeeded(format!("Đã cài lại máy in \"{}\".", self.rec.printer))
        } else {
            failed_from(&r, "Không cài lại được máy in.")
        })
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        let s = format!(
            "{}if (Get-Printer -Name $name -ErrorAction SilentlyContinue) {{ 'ok' }} else {{ 'missing' }}\n",
            ps_var("name", &self.rec.printer)
        );
        // Máy in chia sẻ có tên dạng \\máy\tên.
        let s = if self.rec.shared {
            format!(
                "{}if (Get-Printer | Where-Object {{ $_.Name -eq $port }}) {{ 'ok' }} else {{ 'missing' }}\n",
                ps_var("port", &self.rec.port)
            )
        } else {
            s
        };
        Ok(self.run.run(&s, cancel)?.output.trim() == "ok")
    }
}

/// pnputil: 0 = xong, 3010 = xong nhưng cần khởi động lại.
pub fn pnputil_ok(code: i32) -> bool {
    code == 0 || code == 3010
}

fn pnputil_error(out: &str, err: &str, code: i32) -> String {
    let text = format!("{} {}", out.trim(), err.trim());
    let short: String = text
        .trim()
        .chars()
        .filter(|c| !c.is_control() || *c == ' ')
        .take(300)
        .collect();
    format!(
        "Windows không cài được driver (pnputil mã {code}). Driver không có chữ ký số hoặc không hợp máy này sẽ bị Windows từ chối. {short}"
    )
}

// ------------------------------------------------------------------ Cài driver từ file .inf

/// Kiểm tra file .inf người dùng chọn (ở nơi dùng): đúng đuôi, là file thường, không quá lớn.
pub fn check_inf(path: &Path) -> Result<(), Error> {
    let text = path.to_string_lossy();
    if text.chars().count() > 1000 || text.chars().any(char::is_control) {
        return Err(bad("Đường dẫn file không hợp lệ."));
    }
    if !path.is_absolute() {
        return Err(bad("Cần đường dẫn đầy đủ tới file .inf."));
    }
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("inf"))
    {
        return Err(bad(
            "Chỉ nhận file driver .inf (trong thư mục đã giải nén của hãng). File .exe của hãng thì hãy tự chạy.",
        ));
    }
    let meta = std::fs::symlink_metadata(path).map_err(|_| bad("Không thấy file .inf này."))?;
    if !meta.is_file() {
        return Err(bad("Đây không phải file thường."));
    }
    if meta.len() == 0 || meta.len() > MAX_INF_BYTES {
        return Err(bad("File .inf rỗng hoặc quá lớn."));
    }
    Ok(())
}

pub struct InstallInfFix {
    run: Arc<dyn ScriptRunner>,
    process: Arc<dyn ProcessRunner>,
    inf: PathBuf,
    title: String,
}

impl InstallInfFix {
    pub fn new(
        run: Arc<dyn ScriptRunner>,
        process: Arc<dyn ProcessRunner>,
        inf: &Path,
    ) -> Result<Self, Error> {
        check_inf(inf)?;
        let name = inf
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(Self {
            run,
            process,
            inf: inf.to_path_buf(),
            title: format!("Cài driver máy in từ file {name}"),
        })
    }

    pub fn verify_script(&self) -> String {
        let leaf = self
            .inf
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        format!(
            "{}$repo = Join-Path $env:SystemRoot 'System32\\DriverStore\\FileRepository'\nif (@(Get-ChildItem -LiteralPath $repo -Directory | Where-Object {{ $_.Name.ToLower().StartsWith($leaf + '_') }}).Count -gt 0) {{ 'ok' }} else {{ 'missing' }}\n",
            ps_var("leaf", &leaf)
        )
    }
}

impl Fix for InstallInfFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        vec![
            format!("Thêm driver vào Windows bằng pnputil: {}", self.inf.display()),
            "Windows tự kiểm tra chữ ký số; driver không có chữ ký sẽ bị từ chối (Tool PC không tắt kiểm tra này)".into(),
            "Sau đó chọn driver mới cho máy in bằng nút \"Đổi driver\" (quét lại trước), hoặc thêm máy in ở trang Máy in của Windows".into(),
        ]
    }

    fn requires_restore_point(&self) -> bool {
        true
    }

    /// Gỡ driver vừa thêm cần làm tay (hoặc dùng điểm khôi phục).
    fn is_undoable(&self) -> bool {
        false
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        check_inf(&self.inf)?;
        progress("Đang thêm driver vào Windows (pnputil)...");
        let inf = self.inf.to_string_lossy();
        let r = self.process.run(
            &pnputil(),
            &["/add-driver", &inf, "/install"],
            PNPUTIL_TIMEOUT,
            cancel,
        )?;
        Ok(if pnputil_ok(r.exit_code) {
            FixResult::succeeded(if r.exit_code == 3010 {
                "Đã thêm driver. Cần khởi động lại máy để hoàn tất."
            } else {
                "Đã thêm driver. Bấm Quét máy in rồi dùng \"Đổi driver\" để gắn cho máy in."
            })
        } else {
            FixResult::failed(pnputil_error(&r.output, &r.error, r.exit_code))
        })
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        Ok(self.run.run(&self.verify_script(), cancel)?.output.trim() == "ok")
    }
}

// ------------------------------------------------------------------ Đổi driver cho máy in

pub struct ChangeDriverFix {
    run: Arc<dyn ScriptRunner>,
    printer: String,
    old: String,
    new_driver: String,
    title: String,
}

impl ChangeDriverFix {
    const BODY: &'static str = "try { Set-Printer -Name $name -DriverName $drv -ErrorAction Stop; Write-Output 'OK' } catch { Write-Output ('FAILED:' + $_.Exception.Message) }\n";

    pub fn new(
        run: Arc<dyn ScriptRunner>,
        row: &PrinterRow,
        new_driver: &str,
    ) -> Result<Self, Error> {
        check_printer_name(&row.name)?;
        check_printer_name(new_driver)?;
        if row.driver.eq_ignore_ascii_case(new_driver) {
            return Err(bad("Máy in đang dùng đúng driver này rồi."));
        }
        Ok(Self {
            run,
            printer: row.name.clone(),
            old: row.driver.clone(),
            new_driver: new_driver.into(),
            title: format!("Đổi driver của máy in \"{}\"", row.name),
        })
    }

    pub fn script(&self) -> String {
        format!(
            "{}{}{}",
            ps_var("name", &self.printer),
            ps_var("drv", &self.new_driver),
            Self::BODY
        )
    }

    pub fn verify_script(&self) -> String {
        format!(
            "{}(Get-Printer -Name $name).DriverName\n",
            ps_var("name", &self.printer)
        )
    }
}

impl Fix for ChangeDriverFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        vec![
            format!(
                "Đổi driver của \"{}\" từ \"{}\" sang \"{}\"",
                self.printer, self.old, self.new_driver
            ),
            format!("Muốn quay lại: chọn lại driver \"{}\"", self.old),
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
        progress(&self.title);
        let r = self.run.run(&self.script(), cancel)?;
        Ok(if r.output.trim() == "OK" {
            FixResult::succeeded("Đã đổi driver. Hãy in thử một trang.")
        } else {
            failed_from(&r, "Windows không cho đổi driver.")
        })
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        let r = self.run.run(&self.verify_script(), cancel)?;
        Ok(r.output.trim().eq_ignore_ascii_case(&self.new_driver))
    }
}

// ------------------------------------------------------------------ Trang tải driver chính hãng

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Vendor {
    pub name: &'static str,
    pub url: &'static str,
}

/// Trang hỗ trợ / tải driver chính hãng (cố định, chỉ https). App chỉ mở trang, không tự tải file.
pub const VENDORS: &[Vendor] = &[
    Vendor {
        name: "HP (cả máy in Samsung cũ)",
        url: "https://support.hp.com/us-en/drivers",
    },
    Vendor {
        name: "Canon",
        url: "https://global.canon/en/support/",
    },
    Vendor {
        name: "Epson",
        url: "https://epson.com/Support/sl/s",
    },
    Vendor {
        name: "Brother",
        url: "https://support.brother.com/",
    },
    Vendor {
        name: "Xerox",
        url: "https://www.support.xerox.com/",
    },
    Vendor {
        name: "Ricoh",
        url: "https://support.ricoh.com/",
    },
    Vendor {
        name: "Kyocera",
        url: "https://www.kyoceradocumentsolutions.com/",
    },
    Vendor {
        name: "Pantum",
        url: "https://global.pantum.com/",
    },
];
