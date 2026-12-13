//! Danh sách chương trình đã cài (đọc Registry, CHỈ ĐỌC), chính sách chặn gỡ, icon, ngày cài,
//! bỏ trùng. Viết lại từ PCTool.Core/Uninstall/Uninstall.cs và ProgramDisplay.cs (C#).

use super::text::{
    JsonObject, bool_of, cmp_ci, expand_env, find_ci, has_word, i64_of, is_drive_path, is_word,
    json_items, starts_with_ci, str_of, utf16_len, win_extension,
};
use crate::framework::{CancelToken, Error};
use crate::system::ScriptRunner;
use crate::system::registry::{Hive, RegKey};

/// Một mục trong "Programs and Features" (khóa Uninstall của Registry).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstalledProgram {
    /// `HKLM` hoặc `HKCU`.
    pub hive: String,
    /// Nằm trong nhánh WOW6432Node (chương trình 32-bit).
    pub wow64: bool,
    /// Tên khóa con trong Registry.
    pub key: String,
    pub name: String,
    pub version: String,
    pub publisher: String,
    pub uninstall_string: String,
    pub quiet_uninstall_string: String,
    pub install_location: String,
    pub size_kb: i64,
    pub is_system_component: bool,
    pub parent_key: String,
    pub is_msi: bool,
    pub display_icon: String,
    pub install_date: String,
}

impl InstalledProgram {
    pub(super) fn still_registered(&self) -> Result<bool, Error> {
        let (hive, root, _) = UNINSTALL_ROOTS
            .into_iter()
            .find(|(h, _, wow)| h.short() == self.hive && *wow == self.wow64)
            .ok_or_else(|| Error::other("Không xác định được nhánh Registry."))?;
        if self.key.is_empty() || self.key.contains(['\\', '\0']) {
            return Err(Error::other("Tên khóa gỡ không hợp lệ."));
        }
        RegKey::exists_checked(hive, &format!(r"{root}\{}", self.key))
            .map_err(|e| Error::other(format!("Không đọc được khóa gỡ của {}: {e}", self.name)))
    }

    /// Cùng một mục Registry (cùng nhánh, cùng khóa).
    pub fn same_entry(&self, o: &InstalledProgram) -> bool {
        self.hive == o.hive && self.wow64 == o.wow64 && self.key == o.key
    }

    /// Dung lượng ước tính, ví dụ `2 MB`; không biết thì rỗng.
    pub fn size_text(&self) -> String {
        if self.size_kb <= 0 {
            String::new()
        } else {
            crate::cleanup::size_text((self.size_kb as u64).saturating_mul(1024))
        }
    }
}

/// Đoạn PowerShell cố định (CHỈ ĐỌC Registry), giữ nguyên như bản C#.
pub const INSTALLED_PROGRAMS_SCRIPT: &str = r#"$ErrorActionPreference = 'SilentlyContinue'
$paths = @('HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall','HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall','HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall')
$out = @()
foreach ($p in $paths) {
  Get-ChildItem $p | ForEach-Object {
    $v = Get-ItemProperty $_.PSPath
    if ($v.DisplayName) {
      $out += [pscustomobject]@{
        hive = $p.Substring(0, 4); wow = [bool]($p -like '*WOW6432Node*'); key = $_.PSChildName
        name = [string]$v.DisplayName; version = [string]$v.DisplayVersion; publisher = [string]$v.Publisher
        uninstall = [string]$v.UninstallString; quiet = [string]$v.QuietUninstallString; location = [string]$v.InstallLocation
        sizeKb = [long]$v.EstimatedSize; system = [bool]($v.SystemComponent -eq 1); parent = [string]$v.ParentKeyName
        msi = [bool]($v.WindowsInstaller -eq 1); icon = [string]$v.DisplayIcon; date = [string]$v.InstallDate
      }
    }
  }
}
@($out) | ConvertTo-Json -Compress -Depth 3
"#;

/// Đọc danh sách chương trình đã cài. Bản thật truyền `PowerShellRunner`.
pub fn scan_installed_programs(
    run: &dyn ScriptRunner,
    cancel: &CancelToken,
) -> Result<Vec<InstalledProgram>, Error> {
    let r = run.run(INSTALLED_PROGRAMS_SCRIPT, cancel)?;
    if r.exit_code != 0 {
        return Err(Error::other(format!(
            "Không đọc được danh sách chương trình: {}",
            r.error.trim()
        )));
    }
    parse_installed_programs(&r.output)
}

/// Ba nhánh Registry giống [`INSTALLED_PROGRAMS_SCRIPT`]: (nhánh, đường dẫn, 32-bit).
const UNINSTALL_ROOTS: [(Hive, &str, bool); 3] = [
    (
        Hive::LocalMachine,
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        false,
    ),
    (
        Hive::LocalMachine,
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        true,
    ),
    (
        Hive::CurrentUser,
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        false,
    ),
];

/// Đọc THẲNG Registry bằng API Windows (nhanh hơn nhiều so với PowerShell, nhất là máy yếu).
/// Cùng dữ liệu, cùng quy tắc như [`INSTALLED_PROGRAMS_SCRIPT`]. `None` nếu không mở được nhánh
/// nào (máy lạ, không phải Windows): khi đó dùng PowerShell như cũ.
pub fn read_installed_programs_registry() -> Option<Vec<InstalledProgram>> {
    let mut list = Vec::new();
    let mut opened = false;
    for (hive, path, wow64) in UNINSTALL_ROOTS {
        let Some(root) = RegKey::open(hive, path) else {
            continue;
        };
        opened = true;
        for key in root.subkeys() {
            let Some(k) = root.open_sub(&key) else {
                continue;
            };
            let name = k.text("DisplayName").trim().to_string();
            if name.is_empty() || key.is_empty() {
                continue;
            }
            let num = |n: &str| k.value(n).and_then(|v| v.number()).unwrap_or(0);
            list.push(InstalledProgram {
                hive: hive.short().into(),
                wow64,
                key,
                name,
                version: k.text("DisplayVersion"),
                publisher: k.text("Publisher"),
                uninstall_string: k.text("UninstallString").trim().to_string(),
                quiet_uninstall_string: k.text("QuietUninstallString").trim().to_string(),
                install_location: k
                    .text("InstallLocation")
                    .trim()
                    .trim_matches('"')
                    .to_string(),
                size_kb: num("EstimatedSize"),
                is_system_component: num("SystemComponent") == 1,
                parent_key: k.text("ParentKeyName"),
                is_msi: num("WindowsInstaller") == 1,
                display_icon: k.text("DisplayIcon").trim().to_string(),
                install_date: k.text("InstallDate").trim().to_string(),
            });
        }
    }
    if !opened {
        return None;
    }
    list.sort_by(|a, b| cmp_ci(&a.name, &b.name));
    Some(list)
}

/// Đọc JSON do [`INSTALLED_PROGRAMS_SCRIPT`] in ra. Bỏ mục không tên/không khóa, xếp theo tên.
pub fn parse_installed_programs(json: &str) -> Result<Vec<InstalledProgram>, Error> {
    let items = json_items(json)
        .map_err(|_| Error::other("Không đọc được danh sách chương trình (kết quả lạ)."))?;
    let mut list: Vec<InstalledProgram> = items.iter().filter_map(program_from).collect();
    list.sort_by(|a, b| cmp_ci(&a.name, &b.name));
    Ok(list)
}

fn program_from(e: &JsonObject) -> Option<InstalledProgram> {
    let name = str_of(e, "name").trim().to_string();
    let key = str_of(e, "key");
    if name.is_empty() || key.is_empty() {
        return None;
    }
    Some(InstalledProgram {
        hive: str_of(e, "hive"),
        wow64: bool_of(e, "wow"),
        key,
        name,
        version: str_of(e, "version"),
        publisher: str_of(e, "publisher"),
        uninstall_string: str_of(e, "uninstall").trim().to_string(),
        quiet_uninstall_string: str_of(e, "quiet").trim().to_string(),
        install_location: str_of(e, "location").trim().trim_matches('"').to_string(),
        size_kb: i64_of(e, "sizeKb"),
        is_system_component: bool_of(e, "system"),
        parent_key: str_of(e, "parent"),
        is_msi: bool_of(e, "msi"),
        display_icon: str_of(e, "icon").trim().to_string(),
        install_date: str_of(e, "date").trim().to_string(),
    })
}

/// Có cho gỡ không, vì sao, và cảnh báo (nếu có).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallVerdict {
    pub allowed: bool,
    pub reason: String,
    pub warning: Option<String>,
}

impl UninstallVerdict {
    pub(crate) fn blocked(reason: &str) -> Self {
        Self {
            allowed: false,
            reason: reason.into(),
            warning: None,
        }
    }

    pub(crate) fn allowed(warning: Option<&str>) -> Self {
        Self {
            allowed: true,
            reason: String::new(),
            warning: warning.map(String::from),
        }
    }
}

/// Quyết định chương trình nào KHÔNG cho gỡ từ PCTool (thành phần hệ thống, bản cập nhật,
/// của Microsoft...) và khi nào cần cảnh báo.
pub struct UninstallPolicy;

const MICROSOFT_KEEP: &[&str] = &["office", "teams", "skype", "onedrive"];
const DRIVER_WORDS: &[&str] = &[
    "driver",
    "graphics",
    "audio",
    "chipset",
    "firmware",
    "bluetooth",
    "wifi",
    "wi-fi",
    "wireless",
];
const SECURITY_WORDS: &[&str] = &[
    "antivirus",
    "anti-virus",
    "defender",
    "norton",
    "kaspersky",
    "bitdefender",
    "avast",
    "eset",
    "mcafee",
    "malwarebytes",
    "security",
];

impl UninstallPolicy {
    pub fn evaluate(p: &InstalledProgram) -> UninstallVerdict {
        if p.is_system_component {
            return UninstallVerdict::blocked("Thành phần hệ thống, không cho gỡ.");
        }
        if !p.parent_key.is_empty() || is_update(&p.name) {
            return UninstallVerdict::blocked(
                "Đây là bản cập nhật/gói con của chương trình khác, không cho gỡ riêng.",
            );
        }
        let name = p.name.to_lowercase();
        if find_ci(&p.publisher, "microsoft").is_some()
            && !MICROSOFT_KEEP.iter().any(|w| name.contains(w))
        {
            return UninstallVerdict::blocked(
                "Thành phần của Microsoft/Windows (VC++, .NET, WebView2, Edge...), gỡ có thể làm hỏng chương trình khác. Hãy gỡ bằng Settings của Windows nếu thật sự cần.",
            );
        }
        if p.uninstall_string.is_empty() {
            return UninstallVerdict::blocked("Chương trình không có trình gỡ riêng.");
        }

        let publisher = p.publisher.to_lowercase();
        let warning = if is_driver(&name) || is_driver(&publisher) {
            Some(
                "Có vẻ là driver/phần mềm thiết bị: gỡ có thể làm mất hình, âm thanh, Wi-Fi hoặc Bluetooth. Nên có điểm khôi phục.",
            )
        } else if is_security(&name) {
            Some(
                "Phần mềm bảo mật thường tự bảo vệ và cần công cụ gỡ riêng của hãng; trình gỡ thường có thể không gỡ sạch.",
            )
        } else {
            None
        };
        UninstallVerdict::allowed(warning)
    }
}

/// Giống regex C# `^(Update for|Security Update|Hotfix)|\bKB\d{6,}\b` (không phân biệt hoa thường).
fn is_update(name: &str) -> bool {
    if ["update for", "security update", "hotfix"]
        .iter()
        .any(|p| starts_with_ci(name, p))
    {
        return true;
    }
    let lower = name.to_lowercase();
    lower.match_indices("kb").any(|(i, _)| {
        if lower[..i].chars().next_back().is_some_and(is_word) {
            return false;
        }
        let rest = &lower[i + 2..];
        let digits = rest.chars().take_while(|c| c.is_numeric()).count();
        digits >= 6 && !rest.chars().nth(digits).is_some_and(is_word)
    })
}

/// `name` đã viết thường.
fn is_driver(lower: &str) -> bool {
    DRIVER_WORDS.iter().any(|w| lower.contains(w))
}

/// `name` đã viết thường. Có thêm `avg\b` và `\b360\b` như bản C#.
fn is_security(lower: &str) -> bool {
    SECURITY_WORDS.iter().any(|w| lower.contains(w))
        || has_word(lower, "avg", false, true)
        || has_word(lower, "360", true, true)
}

/// Tìm file chứa biểu tượng (icon) của chương trình, giống cách Programs and Features lấy icon.
pub struct ProgramIcon;

const ICON_EXTENSIONS: &[&str] = &[".exe", ".ico", ".dll"];

impl ProgramIcon {
    /// Như [`ProgramIcon::path_from`], kiểm tra file có thật trên máy.
    pub fn path_on_this_pc(display_icon: &str, uninstall_string: &str) -> Option<String> {
        Self::path_from(display_icon, uninstall_string, &|p| {
            std::path::Path::new(p).is_file()
        })
    }

    /// Lấy đường dẫn file icon từ DisplayIcon (dạng `"C:\a\b.exe",0` hoặc `C:\a\b.ico`);
    /// không có thì thử file .exe của trình gỡ. Chỉ trả đường dẫn đầy đủ trên ổ đĩa (không phải
    /// đường dẫn mạng), đuôi .exe/.ico/.dll. Không tìm được thì `None`.
    pub fn path_from(
        display_icon: &str,
        uninstall_string: &str,
        file_exists: &dyn Fn(&str) -> bool,
    ) -> Option<String> {
        if let Some(p) = clean_icon_path(display_icon).filter(|p| file_exists(p)) {
            return Some(p);
        }

        let u = uninstall_string.trim();
        if u.is_empty() || find_ci(u, "msiexec").is_some() {
            return None;
        }
        let exe = if let Some(inner) = u.strip_prefix('"') {
            let close = inner.find('"')?;
            if close == 0 {
                return None;
            }
            &inner[..close]
        } else {
            let i = find_ci(u, ".exe")?;
            &u[..i + 4]
        };
        clean_icon_path(exe).filter(|c| file_exists(c))
    }
}

fn clean_icon_path(s: &str) -> Option<String> {
    let mut s = s.trim();
    if s.is_empty() || utf16_len(s) > 520 {
        return None;
    }
    if let Some(inner) = s.strip_prefix('"') {
        let close = inner.find('"')?;
        if close == 0 {
            return None;
        }
        s = &inner[..close];
    } else if let Some(comma) = s
        .rfind(',')
        .filter(|&c| c > 0 && s[c + 1..].trim().parse::<i32>().is_ok())
    {
        s = &s[..comma];
    }

    let s = expand_env(s.trim());
    if s.chars().any(|c| (c as u32) < 0x20) || s.contains("..") {
        return None;
    }
    if !is_drive_path(&s) {
        return None;
    }
    let ext = win_extension(&s);
    ICON_EXTENSIONS
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e))
        .then_some(s)
}

/// Ngày (không có giờ).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Date {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

pub struct ProgramDates;

impl ProgramDates {
    /// InstallDate trong Registry có dạng `yyyyMMdd`. `None` nếu không hiểu.
    pub fn parse(s: &str) -> Option<Date> {
        let s = s.trim();
        if s.len() != 8 || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let year: u16 = s[..4].parse().ok()?;
        let month: u8 = s[4..6].parse().ok()?;
        let day: u8 = s[6..].parse().ok()?;
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let max_day = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return None,
        };
        (year >= 1 && (1..=max_day).contains(&day)).then_some(Date { year, month, day })
    }

    /// Dạng `dd/MM/yyyy`; không hiểu thì rỗng.
    pub fn text(s: &str) -> String {
        Self::parse(s)
            .map(|d| format!("{:02}/{:02}/{:04}", d.day, d.month, d.year))
            .unwrap_or_default()
    }
}

/// Chọn các chương trình sẽ hiện trong danh sách: bỏ trùng, và (mặc định) chỉ giữ cái gỡ được.
pub struct ProgramList;

impl ProgramList {
    /// Không ẩn hai bản cài có khóa gỡ khác nhau, kể cả khi trùng tên và phiên bản.
    pub fn dedupe(list: &[InstalledProgram]) -> Vec<InstalledProgram> {
        let mut seen = std::collections::BTreeMap::new();
        for p in list {
            let key = (
                p.name.trim().to_lowercase(),
                p.version.trim(),
                p.hive.as_str(),
                p.wow64,
                p.key.to_lowercase(),
            );
            let best = seen.entry(key).or_insert(p);
            let rank = |v: &InstalledProgram| (UninstallPolicy::evaluate(v).allowed, v.size_kb);
            if rank(p) > rank(best) {
                *best = p;
            }
        }
        let mut out: Vec<_> = seen.into_values().cloned().collect();
        out.sort_by(|a, b| cmp_ci(&a.name, &b.name));
        out
    }

    pub fn visible(list: &[InstalledProgram], show_all: bool) -> Vec<InstalledProgram> {
        let d = Self::dedupe(list);
        if show_all {
            d
        } else {
            d.into_iter()
                .filter(|p| UninstallPolicy::evaluate(p).allowed)
                .collect()
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Đọc Registry trực tiếp phải ra đúng danh sách như đoạn PowerShell cũ (chạy thật trên CI).
    #[cfg(windows)]
    #[test]
    fn registry_reader_matches_powershell() {
        let ps = crate::system::PowerShellRunner::default();
        let old = scan_installed_programs(&ps, &CancelToken::new()).unwrap();
        let new = read_installed_programs_registry().expect("phải đọc được Registry");
        let keys = |l: &[InstalledProgram]| {
            let mut k: Vec<String> = l
                .iter()
                .map(|p| format!("{}|{}|{}|{}", p.hive, p.wow64, p.key, p.name))
                .collect();
            k.sort();
            k
        };
        assert_eq!(keys(&new), keys(&old));
        let differ: Vec<&str> = new
            .iter()
            .filter(|n| old.iter().find(|o| o.same_entry(n)) != Some(*n))
            .map(|n| n.name.as_str())
            .collect();
        // Giá trị kiểu lạ (REG_MULTI_SZ...) PowerShell đổi chữ khác một chút: cho lệch tối đa 2 mục.
        assert!(differ.len() <= 2, "khác nhau: {differ:?}");
    }

    #[cfg(not(windows))]
    #[test]
    fn registry_reader_is_none_off_windows() {
        assert!(read_installed_programs_registry().is_none());
    }
    use crate::system::PowerShellOutput;

    /// Chương trình mẫu (giống hàm `P(...)` của UninstallTests.cs).
    pub(crate) fn prog(name: &str) -> InstalledProgram {
        InstalledProgram {
            hive: "HKLM".into(),
            key: "CoolApp".into(),
            name: name.into(),
            version: "1.0".into(),
            publisher: "Cool Inc".into(),
            uninstall_string: r#""C:\Program Files\Cool\unins000.exe""#.into(),
            install_location: r"C:\Program Files\Cool".into(),
            size_kb: 2048,
            ..Default::default()
        }
    }

    fn with(name: &str, f: impl FnOnce(&mut InstalledProgram)) -> InstalledProgram {
        let mut p = prog(name);
        f(&mut p);
        p
    }

    fn allowed(p: &InstalledProgram) -> bool {
        UninstallPolicy::evaluate(p).allowed
    }

    // ------------------------------------------------ Đọc danh sách (UninstallTests.cs)

    #[test]
    fn parse_array_and_single_object_and_garbage() {
        let arr = r#"[{"hive":"HKLM","wow":false,"key":"b","name":"Beta","version":"1","publisher":"P","uninstall":"x","quiet":"","location":"C:\\B\\","sizeKb":100,"system":false,"parent":"","msi":true},{"hive":"HKCU","wow":false,"key":"a","name":"alpha","version":"","publisher":"","uninstall":"","quiet":"","location":"","sizeKb":0,"system":false,"parent":"","msi":false},{"key":"c","name":""}]"#;
        let list = parse_installed_programs(arr).unwrap();
        let names: Vec<&str> = list.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Beta"]); // bỏ mục không tên, xếp theo tên
        assert_eq!(list[1].install_location.trim_end_matches('\\'), r"C:\B");
        assert!(list[1].is_msi);
        assert_eq!(list[1].size_kb, 100);
        assert_eq!(
            parse_installed_programs(r#"{"key":"k","name":"One","hive":"HKLM"}"#)
                .unwrap()
                .len(),
            1
        );
        assert!(parse_installed_programs("").unwrap().is_empty());
        assert!(parse_installed_programs("không phải json").is_err());
    }

    #[test]
    fn parse_trims_quotes_from_location() {
        let j = r#"{"key":"k","name":"N","location":" \"C:\\Program Files\\N\" "}"#;
        assert_eq!(
            parse_installed_programs(j).unwrap()[0].install_location,
            r"C:\Program Files\N"
        );
    }

    #[test]
    fn scan_script_is_read_only() {
        for bad in [
            "Remove-",
            "Set-",
            "New-Item",
            "Stop-",
            "Start-Process",
            "uninstall /",
            "reg delete",
        ] {
            assert!(!INSTALLED_PROGRAMS_SCRIPT.contains(bad), "{bad}");
        }
    }

    #[test]
    fn scan_reports_script_failure() {
        let run = |_: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> {
            Ok(PowerShellOutput {
                exit_code: 1,
                output: String::new(),
                error: "lỗi".into(),
                timed_out: false,
            })
        };
        let e = scan_installed_programs(&run, &CancelToken::new()).unwrap_err();
        assert!(e.to_string().contains("lỗi"));
    }

    // ------------------------------------------------ Chính sách

    #[test]
    fn policy_blocks_system_updates_microsoft_and_no_uninstaller() {
        assert!(!allowed(&with("Cool App", |p| p.is_system_component = true)));
        assert!(!allowed(&with("Cool App", |p| p.parent_key = "KB1".into())));
        assert!(!allowed(&prog("Update for Windows 10 (KB5001234)")));
        assert!(!allowed(&with(
            "Microsoft Visual C++ 2015 Redistributable",
            |p| p.publisher = "Microsoft Corporation".into()
        )));
        assert!(!allowed(&with("Cool App", |p| p.uninstall_string.clear())));
        assert!(allowed(&with("Microsoft Office Professional", |p| p
            .publisher =
            "Microsoft Corporation".into())));
        assert!(allowed(&prog("Cool App")));
        assert_eq!(UninstallPolicy::evaluate(&prog("Cool App")).warning, None);
    }

    #[test]
    fn policy_update_detection_matches_csharp_regex() {
        for name in [
            "Security Update for X",
            "HOTFIX 12",
            "Gói kb1234567",
            "x (KB123456)",
        ] {
            assert!(is_update(name), "{name}");
        }
        for name in ["My KB12345 tool", "XKB1234567", "KB1234567x", "Keyboard"] {
            assert!(!is_update(name), "{name}");
        }
    }

    #[test]
    fn policy_warns_for_drivers_and_security() {
        let audio = with("Realtek High Definition Audio Driver", |p| {
            p.publisher = "Realtek".into()
        });
        assert!(UninstallPolicy::evaluate(&audio).warning.is_some());
        assert!(
            UninstallPolicy::evaluate(&prog("Kaspersky Antivirus"))
                .warning
                .is_some()
        );
        assert!(
            UninstallPolicy::evaluate(&prog("360 Total Security"))
                .warning
                .is_some()
        );
        assert!(
            UninstallPolicy::evaluate(&prog("AVG Free"))
                .warning
                .is_some()
        );
        assert!(UninstallPolicy::evaluate(&prog("Avgx")).warning.is_none());
    }

    // ------------------------------------------------ Icon, ngày, danh sách (ProgramDisplayTests.cs)

    fn exists(p: &str) -> bool {
        p.to_lowercase().starts_with(r"c:\program files\")
    }

    #[test]
    fn icon_from_display_icon_with_quotes_and_index() {
        let x = r"C:\Program Files\X\x.exe";
        assert_eq!(
            ProgramIcon::path_from(r#""C:\Program Files\X\x.exe",0"#, "", &exists).as_deref(),
            Some(x)
        );
        assert_eq!(
            ProgramIcon::path_from(r"C:\Program Files\X\x.exe,-3", "", &exists).as_deref(),
            Some(x)
        );
        assert_eq!(
            ProgramIcon::path_from(r"C:\Program Files\X\x.ico", "", &exists).as_deref(),
            Some(r"C:\Program Files\X\x.ico")
        );
    }

    #[test]
    fn icon_falls_back_to_uninstaller_exe_but_not_msiexec() {
        assert_eq!(
            ProgramIcon::path_from("", r#""C:\Program Files\X\unins000.exe" /S"#, &exists)
                .as_deref(),
            Some(r"C:\Program Files\X\unins000.exe")
        );
        assert_eq!(
            ProgramIcon::path_from(
                "",
                "MsiExec.exe /X{11111111-1111-1111-1111-111111111111}",
                &exists
            ),
            None
        );
        assert_eq!(ProgramIcon::path_from("", "", &exists), None);
    }

    #[test]
    fn icon_rejects_bad_paths() {
        let yes = |_: &str| true;
        assert_eq!(
            ProgramIcon::path_from(r"\\server\share\x.exe", "", &yes),
            None
        );
        assert_eq!(
            ProgramIcon::path_from("//server/share/x.exe", "", &yes),
            None
        );
        assert_eq!(ProgramIcon::path_from("x.exe", "", &yes), None); // không đầy đủ
        assert_eq!(ProgramIcon::path_from(r"C:\a\..\b\x.exe", "", &yes), None); // có ..
        assert_eq!(ProgramIcon::path_from(r"C:\a\x.bat", "", &yes), None); // đuôi lạ
        assert_eq!(
            ProgramIcon::path_from(r"C:\Program Files\X\missing.exe", "", &|_| false),
            None
        );
        assert_eq!(ProgramIcon::path_from(r#""C:\a\x.exe"#, "", &yes), None); // dấu nháy sai
    }

    #[test]
    fn dates_parse_and_format() {
        assert_eq!(
            ProgramDates::parse("20261115"),
            Some(Date {
                year: 2026,
                month: 11,
                day: 15
            })
        );
        assert_eq!(ProgramDates::text("20261115"), "15/11/2026");
        assert_eq!(ProgramDates::parse("15/11/2026"), None);
        assert_eq!(ProgramDates::parse(""), None);
        assert_eq!(ProgramDates::parse("20230229"), None);
        assert!(ProgramDates::parse("20240229").is_some());
        assert_eq!(ProgramDates::text("abc"), "");
    }

    fn disp(name: &str, version: &str, key: &str) -> InstalledProgram {
        InstalledProgram {
            hive: "HKLM".into(),
            key: key.into(),
            name: name.into(),
            version: version.into(),
            publisher: "X Inc".into(),
            uninstall_string: r#""C:\Program Files\X\unins000.exe""#.into(),
            install_location: r"C:\Program Files\X".into(),
            size_kb: 1000,
            ..Default::default()
        }
    }

    #[test]
    fn dedupe_keeps_removable_copy_of_same_name_and_version() {
        let mut good = disp("GameThuanViet", "3.3.2", "a");
        good.size_kb = 199_000;
        let mut dup = disp("GameThuanViet", "3.3.2", "a");
        dup.is_system_component = true;
        dup.size_kb = 198_900;
        let list = ProgramList::dedupe(&[dup.clone(), good.clone()]);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].key, "a");
        // đảo thứ tự vẫn giữ bản gỡ được
        assert_eq!(ProgramList::dedupe(&[good, dup])[0].key, "a");
    }

    #[test]
    fn distinct_installations_survive_same_display_name() {
        let a = disp("Suite", "1", "one");
        let b = disp("Suite", "1", "two");
        let mut c = a.clone();
        c.wow64 = !a.wow64;
        assert_eq!(ProgramList::dedupe(&[a, b, c]).len(), 3);
    }

    #[test]
    fn dedupe_keeps_different_versions_and_names_sorted() {
        let list = ProgramList::dedupe(&[
            disp("b app", "1", "k"),
            disp("A app", "1", "k"),
            disp("b app", "2", "z"),
        ]);
        let names: Vec<&str> = list.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["A app", "b app", "b app"]);
    }

    #[test]
    fn visible_hides_system_microsoft_updates_and_no_uninstaller_unless_show_all() {
        let ms = |name: &str, key: &str| {
            let mut p = disp(name, "1.0", key);
            p.publisher = "Microsoft Corporation".into();
            p
        };
        let mut hidden = disp("Hidden helper", "1.0", "4");
        hidden.is_system_component = true;
        let mut no_uninst = disp("No uninstaller app", "1.0", "6");
        no_uninst.uninstall_string.clear();
        let all = [
            disp("Epic Games Launcher", "1.0", "1"),
            ms("Microsoft Visual C++ 2015-2022 Redistributable (x64)", "2"),
            ms("Microsoft .NET Runtime - 8.0.21 (x64)", "3"),
            hidden,
            disp("Update for Windows (KB5001234)", "1.0", "5"),
            no_uninst,
        ];
        let names: Vec<String> = ProgramList::visible(&all, false)
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["Epic Games Launcher"]);
        assert_eq!(ProgramList::visible(&all, true).len(), 6);
    }

    #[test]
    fn scanner_parses_icon_and_date() {
        let json = r#"{"hive":"HKLM","wow":false,"key":"k","name":"N","version":"1","publisher":"P","uninstall":"u","quiet":"","location":"","sizeKb":0,"system":false,"parent":"","msi":false,"icon":" C:\\x.exe,0 ","date":"20261115"}"#;
        let list = parse_installed_programs(json).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].display_icon, r"C:\x.exe,0");
        assert_eq!(list[0].install_date, "20261115");
    }

    #[test]
    fn size_text_and_same_entry() {
        assert_eq!(prog("A").size_text(), "2.0 MB");
        assert_eq!(with("A", |p| p.size_kb = 0).size_text(), "");
        assert!(prog("A").same_entry(&prog("B")));
        assert!(!prog("A").same_entry(&with("A", |p| p.wow64 = true)));
    }
}
