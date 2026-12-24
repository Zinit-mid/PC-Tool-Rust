//! Disk management through Windows Storage; all mutations are confirmed through FixExecutor.
use pctool_core::framework::{CancelToken, Error, Fix, FixResult};
use pctool_core::system::{PowerShellRunner, ScriptRunner};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const SCRIPT: &str = include_str!("disks.ps1");
const MIB: u64 = 1024 * 1024;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskReport {
    pub admin: bool,
    pub disks: Vec<Disk>,
    pub used_letters: Vec<String>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Disk {
    pub number: u32,
    pub id: String,
    pub token: String,
    pub name: String,
    pub bus: String,
    pub style: String,
    pub size: u64,
    pub health: String,
    pub writable: bool,
    pub partitions: Vec<Partition>,
    pub gaps: Vec<Gap>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Partition {
    #[serde(default)] pub reason: String,
    pub number: u32,
    pub offset: u64,
    pub size: u64,
    pub letter: String,
    pub kind: String,
    pub fs: String,
    pub label: String,
    pub free: u64,
    pub encryption: String,
    pub protected: bool,
    pub os: bool,
    pub min: u64,
    pub max: u64,
    pub edit: bool,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Gap {
    pub offset: u64,
    pub size: u64,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub disk: u32,
    pub token: String,
    pub op: Operation,
    #[serde(default)]
    pub partition: u32,
    #[serde(default)]
    pub offset: u64,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub letter: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub fs: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Operation {
    Resize,
    Create,
    Letter,
    Label,
}

fn run(script: &str, timeout: Duration, cancel: &CancelToken) -> Result<String, Error> {
    let result = PowerShellRunner::new(timeout).run(script, cancel)?;
    if result.exit_code != 0 {
        return Err(Error::other(format!("Windows Storage: {}. Hãy quét lại ổ đĩa trước khi thử tiếp.", result.error.trim())));
    }
    Ok(result.output.trim().to_string())
}

pub fn scan(cancel: &CancelToken) -> Result<DiskReport, Error> {
    inspect(cancel, None, false)
}

pub fn inspect(cancel: &CancelToken, target: Option<(u32,u32)>, quick: bool) -> Result<DiskReport, Error> {
    let mode = if quick {"quick"} else {"scan"};
    let selection = target.map(|(d,p)|format!("$diskNo={d}\n$target={p}\n")).unwrap_or_default();
    let out = run(&format!("{selection}$mode = '{mode}'\n{SCRIPT}"), Duration::from_secs(if quick {45} else {180}), cancel)?;
    serde_json::from_str(&out).map_err(|e| Error::other(format!("Không đọc được kết quả Windows Storage: {e}")))
}

fn readable(bytes: u64) -> String {
    format!("{:.2} GiB ({} MiB)", bytes as f64 / (1024.0 * MIB as f64), bytes / MIB)
}
fn validate_letter(report: &DiskReport, letter: &str) -> Result<(), String> {
    if letter.len() != 1 || !matches!(letter.as_bytes()[0], b'D'..=b'Z') ||
        report.used_letters.iter().any(|l| l.eq_ignore_ascii_case(letter)) {
        return Err("Ký tự ổ phải từ D đến Z và chưa được sử dụng.".into());
    }
    Ok(())
}
fn validate_label(label: &str) -> Result<(), String> {
    if label.is_empty() || label.trim() != label || label.encode_utf16().count() > 15 ||
        !label.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')) {
        return Err("Tên ổ: 1–15 ký tự, chỉ dùng chữ, số, khoảng trắng, dấu - hoặc _.".into());
    }
    Ok(())
}

pub struct DiskFix {
    request: Request,
    disk_id: String,
    offset: u64,
    old_size: u64,
    actions: Vec<String>,
    title: String,
}

/// Rebuild preview from the actual Windows inventory. The UI cannot supply arbitrary commands.
pub fn prepare(report: &DiskReport, r: Request) -> Result<DiskFix, String> {
    if r.token.len() != 64 || !r.token.bytes().all(|b| b.is_ascii_hexdigit()) ||
        r.label.len() > 120 || r.letter.len() > 1 || r.fs.len() > 8 {
        return Err("Thông tin ổ đĩa không hợp lệ. Hãy quét lại.".into());
    }
    let d = report.disks.iter().find(|d| d.number == r.disk && d.token == r.token)
        .ok_or("Bố cục ổ đĩa đã thay đổi. Hãy quét lại.")?;
    if !d.writable || d.id.trim().is_empty() ||
        report.disks.iter().filter(|other| other.id.eq_ignore_ascii_case(&d.id)).count() != 1 {
        return Err("Ổ đĩa không sẵn sàng, chỉ đọc hoặc không xác định được danh tính duy nhất.".into());
    }
    let mut actions = vec![format!("Đĩa {}: {} ({} · {})", d.number, d.name, d.style, readable(d.size))];
    let title;
    let offset;
    let old_size;
    if r.op == Operation::Create {
        let gap = d.gaps.iter().find(|g| g.offset == r.offset).ok_or("Không còn vùng chưa cấp phát này.")?;
        if r.size < 64*MIB || r.size % MIB != 0 || r.size > gap.size {
            return Err("Dung lượng tạo mới vượt vùng chưa cấp phát hoặc không hợp lệ.".into());
        }
        validate_letter(report, &r.letter)?;
        validate_label(&r.label)?;
        if !matches!(r.fs.as_str(), "NTFS" | "exFAT") {
            return Err("Chỉ hỗ trợ NTFS hoặc exFAT khi tạo phân vùng mới.".into());
        }
        if r.fs == "exFAT" && r.label.encode_utf16().count() > 11 {
            return Err("Tên ổ exFAT tối đa 11 ký tự.".into());
        }
        title = "Tạo phân vùng mới".into();
        offset = r.offset;
        old_size = 0;
        actions.push(format!("Vùng trống {} → tạo {} tại offset {} MiB; định dạng riêng phân vùng mới thành {}: ({}, {}).",
            readable(gap.size), readable(r.size), offset / MIB, r.letter, r.fs, r.label));
    } else {
        let p = d.partitions.iter().find(|p| p.number == r.partition)
            .ok_or("Phân vùng không còn tồn tại.")?;
        if p.protected || p.encryption != "Clear" {
            return Err("Phân vùng được bảo vệ, đang mã hóa hoặc chưa xác minh được BitLocker.".into());
        }
        offset = p.offset;
        old_size = p.size;
        actions.push(format!("Phân vùng {} · {}: {} · {} · {}", p.number, p.letter, p.label, p.fs, readable(p.size)));
        match r.op {
            Operation::Resize => {
                if p.fs != "NTFS" || r.size < MIB || r.size % MIB != 0 || r.size < p.min ||
                    r.size > p.max || r.size == p.size {
                    return Err("Dung lượng nằm ngoài giới hạn Windows cho phép. Hãy quét lại.".into());
                }
                title = if r.size < p.size { "Thu nhỏ / chia phân vùng" } else { "Mở rộng / gộp vùng trống" }.into();
                actions.push(format!("{}: {} → {} ({} {} vùng chưa cấp phát).", p.letter,
                    readable(p.size), readable(r.size),
                    if r.size < p.size {"tạo"} else {"sử dụng"}, readable(r.size.abs_diff(p.size))));
            }
            Operation::Letter => {
                if !p.edit { return Err("Không được đổi ký tự phân vùng này.".into()); }
                validate_letter(report, &r.letter)?;
                title = "Đổi ký tự ổ đĩa".into();
                actions.push(format!("{}: → {}:. Các ứng dụng/lối tắt cũ có thể mất đường dẫn.", p.letter, r.letter));
            }
            Operation::Label => {
                if !p.edit { return Err("Không được đổi tên phân vùng này.".into()); }
                validate_label(&r.label)?;
                if p.fs != "NTFS" && r.label.encode_utf16().count() > 11 {
                    return Err("Tên ổ FAT32/exFAT tối đa 11 ký tự.".into());
                }
                title = "Đổi tên ổ đĩa".into();
                actions.push(format!("{}: {} → {}", p.letter, p.label, r.label));
            }
            Operation::Create => unreachable!(),
        }
    }
    actions.push("Sao lưu dữ liệu quan trọng sang ổ khác trước khi tiếp tục. Điểm khôi phục Windows KHÔNG thay thế bản sao lưu phân vùng.".into());
    actions.push("Không tắt máy, tháo ổ hoặc dừng app trong lúc thay đổi. Windows sẽ kiểm tra lại danh tính và giới hạn ngay trước khi thực hiện.".into());
    Ok(DiskFix { request: r, disk_id: d.id.clone(), offset, old_size, actions, title })
}

impl DiskFix {
    fn script(&self) -> Result<String, Error> {
        // Serialize fixed typed fields, then encode as hex. No user-provided text is PowerShell code.
        let json = serde_json::to_vec(&self.request).map_err(|e| Error::other(e.to_string()))?;
        let hex: String = json.iter().map(|b| format!("{b:02x}")).collect();
        Ok(format!("$mode = 'apply'\n$hex = '{hex}'\n\
            $bytes = for ($i=0; $i -lt $hex.Length; $i+=2) {{ [Convert]::ToByte($hex.Substring($i,2),16) }}\n\
            $request = ConvertFrom-Json ([Text.Encoding]::UTF8.GetString([byte[]]$bytes))\n{SCRIPT}"))
    }

    fn verified(&self, report: &DiskReport) -> bool {
        let Some(d) = report.disks.iter().find(|d| d.id == self.disk_id) else { return false; };
        let Some(p) = d.partitions.iter().find(|p| p.offset == self.offset) else { return false; };
        match self.request.op {
            Operation::Create => p.size == self.request.size && p.letter == self.request.letter &&
                p.fs.eq_ignore_ascii_case(&self.request.fs) && p.label == self.request.label,
            Operation::Resize => p.size == self.request.size && p.number == self.request.partition,
            Operation::Letter => p.size == self.old_size && p.letter == self.request.letter,
            Operation::Label => p.size == self.old_size && p.label == self.request.label,
        }
    }
}
impl Fix for DiskFix {
    fn title(&self) -> &str { &self.title }
    fn actions(&self) -> Vec<String> { self.actions.clone() }
    fn requires_restore_point(&self) -> bool { true }
    fn is_undoable(&self) -> bool { false }
    fn execute(&self, progress: &mut dyn FnMut(&str), cancel: &CancelToken) -> Result<FixResult, Error> {
        cancel.check()?;
        progress("Đang kiểm tra lại và thay đổi phân vùng. Không tắt máy hoặc tháo ổ. Không thể ngắt thao tác đang ghi.");
        // Never kill a partition operation in response to the common Cancel button.
        // No process timeout for mutations: a resize may legitimately take hours. Windows
        // must be allowed to complete rather than being forcibly killed with an in-flight write.
        let mut command = std::process::Command::new(PowerShellRunner::executable());
        command.args(PowerShellRunner::build_args(&self.script()?)?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        let output = command.output().map_err(|e| Error::other(format!("Không chạy được Windows Storage: {e}")))?;
        if !output.status.success() {
            return Err(Error::other(format!("Windows Storage: {}. Hãy quét lại; có thể Windows đã thực hiện một phần thao tác.",
                String::from_utf8_lossy(&output.stderr).trim())));
        }
        let out = String::from_utf8_lossy(&output.stdout);
        if out.trim().lines().last() != Some("OK") {
            return Err(Error::other("Windows chưa xác nhận hoàn tất. Hãy quét lại trước khi thử tiếp."));
        }
        Ok(FixResult::succeeded("Windows đã thực hiện thao tác phân vùng."))
    }
    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(self.verified(&scan(&CancelToken::new())?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn report() -> DiskReport {
        DiskReport { admin: true, used_letters: vec!["C".into(), "D".into()], disks: vec![Disk {
            number: 0, id: "disk1".into(), token: "a".repeat(64), name: "SSD".into(),
            bus: "NVMe".into(), style: "GPT".into(), size: 300 * MIB, health: "Healthy".into(), writable: true,
            partitions: vec![Partition { reason:String::new(), number: 2, offset: MIB, size: 100*MIB, letter: "C".into(),
                kind: "Basic".into(), fs: "NTFS".into(), label: "Windows".into(), free: 50*MIB,
                encryption: "Clear".into(), protected: false, os: true, min: 60*MIB, max: 200*MIB, edit: false }],
            gaps: vec![Gap {offset: 101*MIB, size: 100*MIB}],
        }] }
    }
    fn req(op: Operation) -> Request {
        Request { disk: 0, token: "a".repeat(64), op, partition: 2, offset: 101*MIB,
            size: 80*MIB, letter: "E".into(), label: "Du lieu".into(), fs: "NTFS".into() }
    }
    #[test]
    fn resize_checks_windows_bounds_and_stale_layout() {
        let mut r = req(Operation::Resize);
        assert!(prepare(&report(), r.clone()).is_ok());
        r.size = 50*MIB;
        assert!(prepare(&report(), r.clone()).is_err());
        r.size = 201*MIB;
        assert!(prepare(&report(), r.clone()).is_err());
        r.size = 80*MIB;
        r.token = "b".repeat(64);
        assert!(prepare(&report(), r).is_err());
    }
    #[test]
    fn protected_encrypted_and_unknown_are_blocked() {
        for enc in ["Encrypted", "Unknown"] {
            let mut d = report();
            d.disks[0].partitions[0].encryption = enc.into();
            assert!(prepare(&d, req(Operation::Resize)).is_err());
        }
        let mut d = report();
        d.disks[0].partitions[0].protected = true;
        assert!(prepare(&d, req(Operation::Resize)).is_err());
        assert!(prepare(&report(), req(Operation::Letter)).is_err());
    }
    #[test]
    fn create_requires_free_region_and_unused_letter() {
        let r = req(Operation::Create);
        assert!(prepare(&report(), r.clone()).is_ok());
        for invalid in [Request { letter: "D".into(), ..r.clone() }, Request { size: 101*MIB, ..r.clone() },
            Request {offset: 0, ..r.clone()}, Request {label: "';Get-Disk".into(), ..r.clone()}] {
            assert!(prepare(&report(), invalid).is_err());
        }
    }
    #[test]
    fn verify_requires_the_expected_geometry() {
        let fix = prepare(&report(), req(Operation::Resize)).unwrap();
        assert!(!fix.verified(&report()));
        let mut d = report();
        d.disks[0].partitions[0].size = 80*MIB;
        assert!(fix.verified(&d));
        d.disks[0].id = "other".into();
        assert!(!fix.verified(&d));
    }
    #[test]
    fn script_fits_windows_encoded_command_and_does_not_embed_user_text() {
        let fix = prepare(&report(), req(Operation::Create)).unwrap();
        let script = fix.script().unwrap();
        assert!(!script.contains("Du lieu"));
        assert!(PowerShellRunner::build_args(&script).is_ok());
    }
    #[cfg(windows)]
    #[test]
    fn real_storage_scan_is_read_only() {
        let quick = inspect(&CancelToken::new(), None, true).unwrap();
        assert!(!quick.disks.is_empty());
        assert!(quick.disks.iter().flat_map(|d| &d.partitions).all(|p| p.min == p.size && p.max == p.size && !p.edit));
        let report = scan(&CancelToken::new()).expect("Windows Storage phải đọc được ổ trên runner Windows");
        assert!(!report.disks.is_empty(), "Không có ổ vật lý");
        for disk in report.disks {
            assert_eq!(disk.token.len(), 64);
            assert!(disk.token.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(disk.partitions.iter().all(|p| p.offset.checked_add(p.size).is_some_and(|end| end <= disk.size)));
            assert!(disk.gaps.iter().all(|g| g.offset.checked_add(g.size).is_some_and(|end| end <= disk.size)));
        }
    }
    #[cfg(windows)]
    #[test]
    fn powershell_script_parses_without_executing() {
        let fix = prepare(&report(), req(Operation::Create)).unwrap();
        let script = fix.script().unwrap();
        // Parse as data; no disk mutation is executed in tests.
        let coded = PowerShellRunner::encode(&script);
        let wrapper = format!("$s=[Text.Encoding]::Unicode.GetString([Convert]::FromBase64String('{coded}')); $e=$null; $t=$null; [System.Management.Automation.Language.Parser]::ParseInput($s,[ref]$t,[ref]$e) | Out-Null; if ($e.Count) {{ $e | Out-String | Write-Output; exit 1 }}");
        // Wrapper is longer than normal EncodedCommand limits; pass the script via a temporary file
        // instead of executing the partition script or embedding a second encoded command.
        let path = std::env::temp_dir().join(format!("pctool-disk-parse-{}.ps1", std::process::id()));
        std::fs::write(&path, wrapper).unwrap();
        let output = std::process::Command::new(PowerShellRunner::executable())
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&path).output().unwrap();
        let _ = std::fs::remove_file(path);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    }
}
