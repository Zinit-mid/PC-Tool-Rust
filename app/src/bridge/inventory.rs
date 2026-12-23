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
const FORMAT: &str = "PC-Tool-Apps/1";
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

#[cfg(windows)]
fn linked(m: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes() & 0x400 != 0
}
#[cfg(not(windows))]
fn linked(m: &fs::Metadata) -> bool {
    m.is_symlink()
}

fn walk(
    root: &Path,
    r: &mut Inventory,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<(), Error> {
    let mut stack = vec![root.to_path_buf()];
    let mut visited = 0usize;
    let mut last = std::time::Instant::now();
    let mut stored = 0;
    while let Some(dir) = stack.pop() {
        cancel.check()?;
        visited += 1;
        if last.elapsed() >= Duration::from_millis(750) {
            progress(&format!(
                "Đã duyệt {visited} thư mục · {stored} file EXE ngoài hệ thống · {} mục bỏ qua",
                r.skipped
            ));
            last = std::time::Instant::now();
        }
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if dir == root => return Err(Error::other(format!("Không mở được ổ C: {e}"))),
            Err(_) => {
                r.skipped += 1;
                continue;
            }
        };
        for entry in entries {
            cancel.check()?;
            let Ok(e) = entry else {
                r.skipped += 1;
                continue;
            };
            let Ok(m) = e.metadata() else {
                r.skipped += 1;
                continue;
            };
            if linked(&m) {
                r.skipped += 1;
                continue;
            }
            let path = e.path();
            if m.is_dir() {
                stack.push(path);
                continue;
            }
            if !m.is_file()
                || !path
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("exe"))
            {
                continue;
            }
            let lower = path.to_string_lossy().to_lowercase();
            if [
                r"c:\windows\",
                r"c:\$recycle.bin\",
                r"c:\system volume information\",
            ]
            .iter()
            .any(|p| lower.starts_with(p))
            {
                continue;
            }
            if stored >= 30000 {
                r.skipped += 1;
                continue;
            }
            r.apps.push(Item {
                kind: "exe".into(),
                name: e.file_name().to_string_lossy().into_owned(),
                version: String::new(),
                path: path.to_string_lossy().into_owned(),
            });
            stored += 1;
        }
    }
    if stored >= 30000 {
        r.notes.push("Đã đạt giới hạn lưu 30.000 file EXE.".into())
    }
    Ok(())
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
    progress("Đang đọc ứng dụng đã cài và Microsoft Store…");
    let result =
        PowerShellRunner::new(Duration::from_secs(120)).run(include_str!("inventory.ps1"), cancel);
    cancel.check()?;
    if let Some(list) = result
        .ok()
        .filter(|o| o.exit_code == 0)
        .and_then(|o| serde_json::from_str::<Installed>(o.output.trim()).ok())
    {
        r.apps = list.apps;
        for n in list.notes {
            r.notes.push(
                if n == "store" {
                    "Không đọc đủ ứng dụng Store."
                } else {
                    "Một số mục Registry không đọc được."
                }
                .into(),
            );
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
    progress("Đang duyệt toàn bộ ổ C…");
    walk(Path::new(r"C:\"), &mut r, progress, cancel)?;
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
    let report: Inventory = serde_json::from_slice(bytes)
        .map_err(|_| "Tệp không phải bản sao lưu ứng dụng của PC Tool.")?;
    if report.format != FORMAT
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
) -> Result<String, String> {
    let report = state.inventory.get(token)?;
    let bytes = serde_json::to_vec_pretty(report.as_ref()).map_err(|e| e.to_string())?;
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
            .filter(|a| a.kind == "winget" && is_valid_winget_id(&a.name))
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
        assert!(selection(&parsed, &[0, 1]).is_err());
        assert!(selection(&parsed, &[2]).is_err());
        r.apps[0].name = "--source abc".into();
        assert!(decode(&serde_json::to_vec(&r).unwrap()).is_err());
        let slot = Slot::default();
        let old = slot.put(sample());
        slot.put(sample());
        assert!(slot.get(old.token).is_err());
    }
    #[test]
    fn scan_nested_exes_and_cancel() {
        let dir = std::env::temp_dir().join(format!("pctool-scan-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("Việt")).unwrap();
        let file = dir.join("Việt/test.EXE");
        write_new(&file, &b"sample"[..]).unwrap();
        assert!(write_new(&file, &b"overwrite"[..]).is_err());
        assert_eq!(read_small(&file).unwrap(), b"sample");
        fs::write(dir.join("other.txt"), "").unwrap();
        let mut r = sample();
        let cancel = CancelToken::new();
        walk(&dir, &mut r, &mut |_| {}, &cancel).unwrap();
        assert_eq!(r.apps.len(), 2);
        assert_eq!(r.apps[1].name, "test.EXE");
        cancel.cancel();
        assert!(matches!(
            walk(&dir, &mut r, &mut |_| {}, &cancel),
            Err(Error::Cancelled)
        ));
        fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn read_installed_on_windows() {
        let out = PowerShellRunner::new(Duration::from_secs(120))
            .run(include_str!("inventory.ps1"), &CancelToken::new())
            .unwrap();
        assert_eq!(out.exit_code, 0, "{}", out.error);
        let list: Installed = serde_json::from_str(out.output.trim()).unwrap();
        assert!(!list.apps.is_empty());
    }
}
