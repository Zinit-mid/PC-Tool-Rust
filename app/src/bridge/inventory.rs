//! Bản kê cài lại chỉ chứa dữ liệu. Không mở hoặc thực thi EXE tìm thấy trên ổ đĩa.
use super::{
    AppState,
    batch::BatchFix,
    findings::read_output,
    fixes::{self, FixPreview},
    installer::{InstallerServices, MAX_INSTALL},
    jobs::{EventSink, JobKind},
    lock,
};
use pctool_core::{
    framework::{CancelToken, Error},
    installer::{AppEntry, entry::is_valid_winget_id},
    system::{PowerShellRunner, ProcessRunner, ScriptRunner, SystemProcessRunner},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const LIMIT: u64 = 32 * 1024 * 1024;
const FORMAT: &str = "PC-Tool-Apps/2";
const LEGACY_FORMAT: &str = "PC-Tool-Apps/1";
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
struct Item {
    name: String,
    version: String,
    path: String,
    kind: String,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Inventory {
    format: String,
    created: u64,
    apps: Vec<Item>,
    notes: Vec<String>,
    skipped: usize,
}
#[derive(Deserialize)]
struct Installed {
    apps: Vec<Item>,
    notes: Vec<String>,
    #[serde(default)]
    skipped: usize,
}
#[derive(Default)]
pub struct Slot(Mutex<(u64, Option<Arc<Inventory>>)>);
#[derive(Serialize)]
pub struct View {
    token: u64,
    report: Inventory,
}
impl Slot {
    fn put(&self, report: Inventory) -> View {
        let mut s = lock(&self.0);
        s.0 += 1;
        s.1 = Some(Arc::new(report.clone()));
        View { token: s.0, report }
    }
    fn get(&self, token: u64) -> Result<Arc<Inventory>, String> {
        let s = lock(&self.0);
        s.1.clone()
            .filter(|_| s.0 == token)
            .ok_or_else(|| "Danh sách đã thay đổi. Hãy mở lại.".into())
    }
}

fn read_small(path: &Path) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Hãy chọn một tệp JSON.".into());
    }
    let mut buf = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.len() as u64 > LIMIT {
        return Err("Danh sách vượt quá 32 MB.".into());
    }
    Ok(buf)
}
fn packages(bytes: &[u8]) -> Result<Vec<Item>, String> {
    let doc: serde_json::Value =
        serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(bytes))
            .map_err(|e| e.to_string())?;
    let mut result = Vec::new();
    for source in doc["Sources"].as_array().ok_or("Thiếu nguồn WinGet")? {
        if source["SourceDetails"]["Name"].as_str() != Some("winget") {
            continue;
        }
        for p in source["Packages"].as_array().ok_or("Thiếu danh sách gói")? {
            let id = p["PackageIdentifier"].as_str().unwrap_or_default();
            if is_valid_winget_id(id) {
                result.push(Item {
                    name: id.into(),
                    version: p["Version"].as_str().unwrap_or_default().into(),
                    path: String::new(),
                    kind: "winget".into(),
                });
            }
        }
    }
    Ok(result)
}
fn export_packages(cancel: &CancelToken) -> Result<Vec<Item>, String> {
    let dir = std::env::temp_dir().join(format!(
        "pctool-apps-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("packages.json");
    let result = (|| {
        let exe = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("Thiếu LocalAppData")?)
            .join("Microsoft/WindowsApps/winget.exe");
        let out = SystemProcessRunner
            .run(
                &exe.to_string_lossy(),
                &[
                    "export",
                    "--output",
                    &path.to_string_lossy(),
                    "--source",
                    "winget",
                    "--include-versions",
                    "--accept-source-agreements",
                    "--disable-interactivity",
                ],
                Duration::from_secs(180),
                cancel,
            )
            .map_err(|_| "Lỗi WinGet")?;
        if out.exit_code != 0 || out.timed_out {
            return Err("WinGet không xuất được danh sách.".into());
        }
        packages(&read_small(&path)?)
    })();
    let _ = fs::remove_file(&path);
    let _ = fs::remove_dir(&dir);
    result
}

/// Chỉ liệt kê ứng dụng độc lập. Không đồng nhất "Microsoft" với "hệ thống":
/// Office, VS Code, PowerToys, Visual Studio, PowerShell 7... vẫn được giữ.
fn compact(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn system_name(name: &str) -> bool {
    let key = compact(name);
    let lower = name.to_lowercase();
    // Cả DisplayName trong Registry và PackageIdentifier của WinGet.
    const PREFIXES: &[&str] = &[
        "microsoftwindows", "microsoftedge", "microsoftmicrosoftedge",
        "microsoftwebview", "microsoftwin32webviewhost", "microsoftdesktopappinstaller",
        "microsoftstorepurchaseapp", "microsoftservicesstore", "microsoftappinstaller",
        "microsoftvcredist", "microsoftvclibs", "microsoftvisualc",
        "microsoftdotnetruntime", "microsoftdotnetdesktopruntime", "microsoftdotnetaspnetcore", "microsoftdotnethost", "microsoftnethost", "microsoftdotnetframework",
        "microsoftnetruntime", "microsoftnetframework", "microsoftdesktopruntime",
        "microsoftaspnetcore", "microsoftuixaml", "microsoftdirectx",
        "microsoftupdatehealthtools", "microsoftupdateassistant", "microsoftonedrive",
        "microsoftsechealthui", "microsoftaad", "microsoftaccountscontrol",
        "microsoftlockapp", "microsoftcreddialoghost", "microsoftbioenrollment",
        "microsoftasynctextservice", "microsoftxbox", "microsoftgamingservices",
        "microsoftgethelp", "microsoftgetstarted", "microsoftbing",
        "microsoftzune", "microsoftpeople", "microsoftyourphone",
        "microsoftscreensketch", "microsoftmicrosoftofficehub",
        "microsoftwindowscommunicationsapps", "microsoftwindowsphotos", "microsoftwindowsnotepad",
        "microsoftsolitairecollection", "microsoftmicrosoftsolitairecollection",
        "microsoftoutlookforwindows", "microsofttodo", "microsoftpaint",
        "windowsupdate", "windowssecurity", "windowsdefender", "windowsdesktopruntime",
        "windowsappruntime", "windowsdriverpackage", "windowssoftwareupdate",
        "internetexplorer", "securityupdatefor", "updatefor",
        "hotfix", "nvidiaphysx", "nvidiagraphicsdriver", "amdchipsetsoftware",
        "intelchipsetdevice", "intelmanagementengine", "intelrapidstoragetechnology",
    ];
    if PREFIXES.iter().any(|p| key.starts_with(*p)) {
        return true;
    }
    if ["webview2runtime", "visualcplusplusredistributable", "visualcredistributable",
        "microsoftvisualstudioinstaller", "steamworkscommonredistributables"]
        .iter().any(|p| key.contains(*p)) {
        return true;
    }
    if matches!(key.as_str(), "windows" | "microsoftstore" | "windowsstore" |
        "windowscalculator" | "windowsnotepad" | "windowscamera" | "snippingtool" |
        "windowsclock" | "windowsterminal" | "microsoftdefender" |
        "microsoftonedrive" | "onedrive" | "paint" | "notepad" | "calculator") {
        return true;
    }
    if lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| {
        w.strip_prefix("kb").is_some_and(|n| n.len() >= 5 && n.bytes().all(|b| b.is_ascii_digit()))
    }) {
        return true;
    }
    // Driver/phần mềm đi kèm thiết bị; không chặn ứng dụng độc lập chỉ vì hãng
    // mang tên NVIDIA/AMD/Intel, hoặc công cụ như Driver Booster.
    let driver = lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "driver" || w == "drivers");
    driver && ["windows", "nvidia", "amd", "intel", "realtek", "qualcomm", "broadcom",
        "audio", "graphics", "chipset", "bluetooth", "wireless", "printer", "firmware", "display"]
        .iter().any(|p| lower.contains(*p))
}

fn system_path(path: &str) -> bool {
    let p = path.trim().replace('/', "\\").to_ascii_lowercase();
    p == "c:\\windows" || p.starts_with("c:\\windows\\") ||
        p.starts_with("%windir%") || p.starts_with("%systemroot%") ||
        p.starts_with("c:\\program files\\windows defender\\") ||
        p.starts_with("c:\\program files\\windows mail\\") ||
        p.starts_with("c:\\program files\\internet explorer\\") ||
        p.starts_with("c:\\program files\\common files\\microsoft shared\\") ||
        p.starts_with("c:\\program files (x86)\\common files\\microsoft shared\\")
}

fn user_app(a: &Item) -> bool {
    matches!(a.kind.as_str(), "registry" | "store" | "winget") &&
        !a.name.trim().is_empty() && !system_name(&a.name) && !system_path(&a.path)
}

/// WinGet export quét toàn máy, vì vậy chỉ giữ mã gói đối chiếu được với
/// ứng dụng độc lập đã tìm thấy ở Registry/Store. Không ghép lệnh từ tên app.
fn package_matches(id: &str, app_name: &str) -> bool {
    let full = compact(id);
    let display = compact(app_name);
    if display.is_empty() { return false; }
    if full.len() >= 4 && (display == full || display.starts_with(full.as_str())) {
        return true;
    }
    let product = id.split_once('.').map_or(id, |(_, s)| s);
    let product = compact(product);
    if product.len() >= 5 && (display.contains(product.as_str()) || display == product) {
        return true;
    }
    // Tên ngắn như Git, VLC; chỉ so với từ nguyên vẹn để không nhận nhầm.
    let leaf = id.rsplit('.').next().unwrap_or_default();
    let leaf = compact(leaf);
    if (3..=4).contains(&leaf.len()) && !matches!(leaf.as_str(), "app" | "pro" | "sdk" | "x64" | "x86" | "arm") &&
        app_name.split(|c: char| !c.is_alphanumeric()).any(|w| compact(w) == leaf) {
        return true;
    }
    // Một số tên hiển thị khác tên sản phẩm trong kho WinGet.
    matches!(full.as_str(), "microsoftoffice" | "microsoftoffice365") &&
        (display.starts_with("microsoft365") || display.starts_with("microsoftoffice"))
}

fn filter_inventory(r: &mut Inventory, check_package_evidence: bool) {
    let names: Vec<String> = r.apps.iter()
        .filter(|a| matches!(a.kind.as_str(), "registry" | "store") && user_app(a))
        .take(2048).map(|a| a.name.clone()).collect();
    let before = r.apps.len();
    let mut unmatched = 0usize;
    let mut checked_packages = 0usize;
    r.apps.retain(|a| {
        if !user_app(a) { return false; }
        if a.kind == "winget" && check_package_evidence {
            checked_packages += 1;
            if checked_packages > 2048 || !names.iter().any(|name| package_matches(&a.name, name)) {
                unmatched += 1;
                return false;
            }
        }
        true
    });
    r.skipped = r.skipped.saturating_add(before - r.apps.len());
    if unmatched > 0 && r.notes.len() < 48 {
        r.notes.push(format!("Bỏ qua {unmatched} mã WinGet chưa đối chiếu được với ứng dụng cài thêm; các tên ứng dụng đã ghi nhận vẫn nằm trong danh sách."));
    }
}

fn scan(progress: &mut dyn FnMut(&str), cancel: &CancelToken) -> Result<Inventory, Error> {
    let mut r = Inventory {
        format: FORMAT.into(),
        created: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        apps: vec![],
        notes: vec![],
        skipped: 0,
    };
    progress("Đang tìm ứng dụng cài thêm; loại bỏ thành phần Windows…");
    let result =
        PowerShellRunner::new(Duration::from_secs(180)).run(include_str!("inventory.ps1"), cancel);
    cancel.check()?;
    if let Some(list) = result
        .ok()
        .filter(|o| o.exit_code == 0)
        .and_then(|o| serde_json::from_str::<Installed>(o.output.trim()).ok())
    {
        r.apps = list.apps;
        r.skipped = list.skipped;
        for n in list.notes {
            r.notes.push(match n.as_str() {
                "store" => "Không đọc đủ ứng dụng Store.",
                "provisioned" => "Không xác định được ứng dụng Store cài sẵn; đã bỏ qua Store để không lưu nhầm ứng dụng hệ thống.",
                _ => "Một số mục Registry không đọc được.",
            }.into());
        }
    } else {
        r.notes
            .push("Không đọc được danh sách ứng dụng Windows.".into());
    }
    progress("Đang kiểm tra gói có thể cài lại bằng WinGet…");
    match export_packages(cancel){
 Ok(packages) if !packages.is_empty()=>r.apps.extend(packages),
 _=>r.notes.push("Không lấy được gói WinGet. Kiểm tra mạng và App Installer trong Microsoft Store rồi quét lại trước khi cài Windows.".into())
 }
    cancel.check()?;
    progress("Đang lọc ứng dụng hệ thống, driver, thư viện và gói WinGet không đối chiếu được…");
    filter_inventory(&mut r, true);
    let mut seen = BTreeSet::new();
    r.apps.retain(|a| {
        seen.insert((
            a.kind.clone(),
            a.name.to_lowercase(),
            a.path.to_lowercase(),
            if a.kind == "winget" {
                String::new()
            } else {
                a.version.clone()
            },
        ))
    });
    r.apps.sort_by_cached_key(|a| a.name.to_lowercase());
    Ok(r)
}
pub fn start(state: &AppState, sink: Arc<dyn EventSink>) -> Result<u64, String> {
    let slot = state.inventory.clone();
    state
        .jobs
        .start(sink, JobKind::ReadOnly, move |progress, cancel| {
            let result = scan(progress, cancel).map(|r| slot.put(r));
            read_output(
                result,
                "Đã quét xong. Hãy lưu danh sách ra ổ khác trước khi cài lại Windows.",
            )
        })
}
fn decode(bytes: &[u8]) -> Result<Inventory, String> {
    let mut report: Inventory = serde_json::from_slice(bytes)
        .map_err(|_| "Tệp không phải bản sao lưu ứng dụng của PC Tool.")?;
    if (report.format != FORMAT && report.format != LEGACY_FORMAT)
        || report.apps.len() > 100000
        || report.created > 253402300799
        || report.notes.len() > 50
    {
        return Err("Bản sao lưu không hợp lệ hoặc không tương thích.".into());
    }
    for a in &report.apps {
        if !matches!(a.kind.as_str(), "winget" | "exe" | "store" | "registry")
            || a.name.len() > 4096
            || a.path.len() > 131072
            || a.version.len() > 4096
            || (a.kind == "winget" && (!is_valid_winget_id(&a.name) || !a.path.is_empty()))
        {
            return Err("Dữ liệu ứng dụng không hợp lệ.".into());
        }
    }
    let legacy = report.format == LEGACY_FORMAT;
    filter_inventory(&mut report, legacy);
    if legacy {
        report.format = FORMAT.into();
        if report.notes.len() < 49 {
            report.notes.push("Đã lọc bản sao cũ: bỏ EXE rời, thành phần hệ thống và mã WinGet không xác minh được. Tệp gốc không bị thay đổi; nếu còn Windows cũ, nên quét lại.".into());
        }
    }
    Ok(report)
}
pub fn open(state: &AppState, path: &Path) -> Result<View, String> {
    Ok(state.inventory.put(decode(&read_small(path)?)?))
}
fn write_new(path: &Path, mut src: impl Read) -> Result<(), String> {
    let mut f = fs::File::create_new(path).map_err(|e| e.to_string())?;
    let res = std::io::copy(&mut src, &mut f)
        .and_then(|_| f.flush())
        .and_then(|_| f.sync_all());
    drop(f);
    if let Err(e) = res {
        let _ = fs::remove_file(path);
        return Err(e.to_string());
    }
    Ok(())
}
pub fn save(
    state: &AppState,
    token: u64,
    folder: &Path,
    copy_tool: bool,
    excluded: &[usize],
) -> Result<String, String> {
    let report = state.inventory.get(token)?;
    let report = selected_backup(&report, excluded)?;
    let bytes = serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err("Danh sách quá lớn để mở lại.".into());
    }
    decode(&bytes)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let dir = folder.join(format!("PC-Tool-Apps-{now}"));
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let json = dir.join("Ung-dung.json");
    write_new(&json, bytes.as_slice())?;
    if read_small(&json)? != bytes {
        return Err("Dữ liệu đọc lại khác bản gốc. Hãy lưu vào ổ khác.".into());
    }
    if copy_tool {
        let copy = std::env::current_exe()
            .and_then(fs::File::open)
            .map_err(|e| e.to_string())
            .and_then(|src| write_new(&dir.join("Tool-PC.exe"), src));
        if let Err(e) = copy {
            return Err(format!(
                "Đã lưu {}, nhưng chưa chép được PC Tool: {e}",
                json.display()
            ));
        }
    }
    Ok(json.display().to_string())
}
fn selected_backup(r: &Inventory, excluded: &[usize]) -> Result<Inventory, String> {
    if excluded.len() > r.apps.len() || excluded.iter().any(|i| *i >= r.apps.len()) {
        return Err("Danh sách bỏ chọn không hợp lệ. Hãy mở lại.".into());
    }
    let excluded: BTreeSet<usize> = excluded.iter().copied().collect();
    let mut result = r.clone();
    result.apps = r.apps.iter().enumerate()
        .filter(|(i, a)| !excluded.contains(i) && user_app(a))
        .map(|(_, a)| a.clone()).collect();
    if result.apps.is_empty() {
        return Err("Không có ứng dụng nào được chọn để lưu.".into());
    }
    Ok(result)
}

fn selection(r: &Inventory, ids: &[usize]) -> Result<Vec<AppEntry>, String> {
    if ids.is_empty() || ids.len() > MAX_INSTALL {
        return Err(format!("Chọn từ 1 đến {MAX_INSTALL} gói WinGet."));
    }
    let mut seen = BTreeSet::new();
    let mut entries = Vec::new();
    for &i in ids {
        let item = r
            .apps
            .get(i)
            .filter(|a| a.kind == "winget" && user_app(a) && is_valid_winget_id(&a.name))
            .ok_or("Chỉ cài được các gói WinGet hợp lệ.")?;
        if seen.insert(item.name.to_ascii_lowercase()) {
            let label: String = item.name.chars().take(80).collect();
            entries.push(AppEntry::winget(
                &format!("restore-{i}"),
                &label,
                &item.name,
            ));
        }
    }
    Ok(entries)
}
pub fn preview(
    state: &AppState,
    svc: &dyn InstallerServices,
    token: u64,
    ids: &[usize],
) -> Result<FixPreview, String> {
    let report = state.inventory.get(token)?;
    let mut batch = Vec::new();
    for e in selection(&report, ids)? {
        let fix = svc.install_fix(&e)?;
        batch.push((e.winget_id.unwrap_or_default(), fix));
    }
    Ok(fixes::preview(
        state,
        Box::new(BatchFix::new(
            format!("Cài lại {} ứng dụng từ WinGet", batch.len()),
            "cài",
            batch,
        )),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Inventory {
        Inventory{format:FORMAT.into(),created:1,skipped:0,notes:vec![],apps:packages(br#"{"Sources":[{"SourceDetails":{"Name":"winget"},"Packages":[{"PackageIdentifier":"Google.Chrome","Version":"120"},{"PackageIdentifier":"--evil"}]},{"SourceDetails":{"Name":"custom"},"Packages":[{"PackageIdentifier":"Other.App"}]}]}"#).unwrap()}
    }
    #[test]
    fn manifest_round_trip_and_selected_only() {
        let mut r = sample();
        assert_eq!(r.apps.len(), 1);
        assert_eq!(r.apps[0].version, "120");
        r.apps.push(Item {
            name: "abc.exe".into(),
            kind: "exe".into(),
            version: String::new(),
            path: "C:/abc.exe".into(),
        });
        let parsed = decode(&serde_json::to_vec(&r).unwrap()).unwrap();
        assert_eq!(selection(&parsed, &[0, 0]).unwrap().len(), 1);
        assert_eq!(parsed.apps.len(), 1, "EXE rời không được đưa vào bản sao");
        assert!(selection(&parsed, &[0, 1]).is_err());
        assert!(selection(&parsed, &[2]).is_err());
        r.apps[0].name = "--source abc".into();
        assert!(decode(&serde_json::to_vec(&r).unwrap()).is_err());
        let slot = Slot::default();
        let old = slot.put(sample());
        slot.put(sample());
        assert!(slot.get(old.token).is_err());
    }
    fn item(kind: &str, name: &str, path: &str) -> Item {
        Item { kind: kind.into(), name: name.into(), path: path.into(), version: String::new() }
    }
    #[test]
    fn only_independent_apps_and_matching_packages_are_kept() {
        let mut r = sample();
        r.apps.extend([
            item("registry", "Google Chrome", r"C:\Program Files\Google\Chrome"),
            item("registry", "Microsoft Visual Studio Code (User)", r"C:\Users\me\AppData\Local\Programs\Microsoft VS Code"),
            item("registry", "Microsoft Office Professional", ""),
            item("registry", "Steam", ""),
            item("registry", "Epic Games Launcher", ""),
            item("registry", "WPS Office", ""),
            item("registry", "Kaspersky", ""),
            item("registry", "Microsoft Visual C++ 2015-2022 Redistributable (x64)", ""),
            item("registry", "Microsoft Edge WebView2 Runtime", ""),
            item("registry", "Windows Update (KB5021234)", ""),
            item("registry", "Realtek High Definition Audio Driver", ""),
            item("registry", "Unknown component", r"C:\Windows\System32"),
            item("store", "Microsoft.WindowsCalculator", r"C:\Program Files\WindowsApps\calc"),
            item("store", "SpotifyAB.SpotifyMusic", r"C:\Program Files\WindowsApps\spotify"),
            item("exe", "setup.exe", r"C:\Users\me\Downloads\setup.exe"),
            item("winget", "Microsoft.VCRedist.2015+.x64", ""),
            item("winget", "Microsoft.VisualStudioCode", ""),
            item("winget", "Microsoft.Office", ""),
            item("winget", "Valve.Steam", ""),
            item("winget", "EpicGames.EpicGamesLauncher", ""),
            item("winget", "Kingsoft.WPSOffice", ""),
            item("winget", "Unrelated.UnknownApp", ""),
        ]);
        filter_inventory(&mut r, true);
        for expected in ["Google.Chrome", "Google Chrome", "Microsoft Visual Studio Code (User)",
            "Microsoft.VisualStudioCode", "Microsoft Office Professional", "Microsoft.Office",
            "Valve.Steam", "EpicGames.EpicGamesLauncher", "Kingsoft.WPSOffice",
            "SpotifyAB.SpotifyMusic", "Kaspersky"] {
            assert!(r.apps.iter().any(|a| a.name == expected), "missing {expected}");
        }
        for removed in ["Microsoft Visual C++ 2015-2022 Redistributable (x64)",
            "Microsoft Edge WebView2 Runtime", "Windows Update (KB5021234)", "Realtek High Definition Audio Driver",
            "Unknown component", "Microsoft.WindowsCalculator", "setup.exe",
            "Microsoft.VCRedist.2015+.x64", "Unrelated.UnknownApp"] {
            assert!(!r.apps.iter().any(|a| a.name == removed), "included {removed}");
        }
    }
    #[test]
    fn legacy_import_filters_without_modifying_original_and_save_omits_selected_rows() {
        let mut r = sample();
        r.format = LEGACY_FORMAT.into();
        r.apps.push(item("registry", "Google Chrome", ""));
        r.apps.push(item("winget", "Microsoft.Edge", ""));
        r.apps.push(item("exe", "helper.exe", r"C:\tools\helper.exe"));
        let bytes = serde_json::to_vec(&r).unwrap();
        let filtered = decode(&bytes).unwrap();
        assert_eq!(filtered.format, FORMAT);
        assert_eq!(filtered.apps.len(), 2);
        assert_eq!(r.apps.len(), 4);
        let backup = selected_backup(&filtered, &[1]).unwrap();
        assert_eq!(backup.apps.len(), 1);
        assert_eq!(backup.apps[0].name, "Google.Chrome");
        assert!(selected_backup(&filtered, &[0, 1]).is_err());
        assert!(selected_backup(&filtered, &[9]).is_err());
    }
    #[test]
    fn write_new_refuses_overwriting_backup() {
        let dir = std::env::temp_dir().join(format!("pctool-apps-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("Ung-dung.json");
        write_new(&file, &b"sample"[..]).unwrap();
        assert!(write_new(&file, &b"overwrite"[..]).is_err());
        assert_eq!(read_small(&file).unwrap(), b"sample");
        fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn read_installed_on_windows() {
        let out = PowerShellRunner::new(Duration::from_secs(180))
            .run(include_str!("inventory.ps1"), &CancelToken::new())
            .unwrap();
        assert_eq!(out.exit_code, 0, "{}", out.error);
        let list: Installed = serde_json::from_str(out.output.trim()).unwrap();
        assert!(!list.apps.is_empty(), "Runner Windows có các ứng dụng phát triển được cài độc lập");
        assert!(list.apps.iter().all(|a| matches!(a.kind.as_str(), "registry" | "store")));
    }
}
