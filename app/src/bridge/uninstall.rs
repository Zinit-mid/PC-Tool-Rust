//! Màn hình Gỡ ứng dụng.
//!
//! Danh sách chương trình (Registry, CHỈ ĐỌC) + ứng dụng Store được giữ trong Rust theo mã danh sách.
//! Giao diện chỉ gửi mã danh sách + số dòng đã tick; Rust tự kiểm tra lại chính sách (không cho gỡ
//! thành phần hệ thống...) rồi mới dựng cách gỡ của lõi. Tàn dư chỉ được CHUYỂN vào nơi cách ly.

use std::collections::BTreeSet;
use std::sync::Arc;

use pctool_core::framework::{CancelToken, Error, Fix};
use pctool_core::installer::icons::load_images;
use pctool_core::system::{PowerShellRunner, ScriptRunner};
use pctool_core::uninstall::{
    AppActivity, AppActivityScanner, InstallPathGuard, InstalledProgram, LeftoverFolder,
    LeftoverMoveFix, LeftoverRoots, LeftoverScanner, ProgramDates, ProgramIcon, ProgramList,
    StopAppFix, StoreApp, StoreAppFix, StoreAppPolicy, UninstallFix, UninstallPolicy,
    UninstallVerdict, scan_installed_programs, scan_store_apps, suggest_bloat,
};
use serde::Serialize;

use super::AppState;
use super::batch::BatchFix;
use super::findings::read_output;
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind};
use super::scans::{SCAN_EXPIRED, ScanData};

/// Gỡ tối đa bấy nhiêu mục một lần.
pub const MAX_UNINSTALL: usize = 50;

/// Một dòng trong danh sách gỡ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgramEntry {
    Program(InstalledProgram),
    Store(StoreApp),
}

impl ProgramEntry {
    #[cfg(test)]
    fn is_store(&self) -> bool {
        matches!(self, ProgramEntry::Store(_))
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Program(p) => &p.name,
            Self::Store(a) => &a.name,
        }
    }

    pub fn verdict(&self) -> UninstallVerdict {
        match self {
            Self::Program(p) => UninstallPolicy::evaluate(p),
            Self::Store(a) => StoreAppPolicy::evaluate(a),
        }
    }
}

/// Những gì màn hình Gỡ cần từ máy. Bản thật: [`RealUninstall`]; test dùng bản giả.
pub trait UninstallServices: Send + Sync {
    /// Chạy các đoạn PowerShell CHỈ ĐỌC cố định của lõi (danh sách, tiến trình đang chạy).
    fn scripts(&self) -> Arc<dyn ScriptRunner>;
    /// Danh sách chương trình đọc thẳng Registry (nhanh). `None` = dùng PowerShell.
    fn native_programs(&self) -> Option<Vec<InstalledProgram>> {
        None
    }
    fn uninstall_fix(&self, p: InstalledProgram) -> Result<Box<dyn Fix>, String>;
    fn store_fix(&self, a: StoreApp) -> Result<Box<dyn Fix>, String>;
    fn stop_fix(&self, p: InstalledProgram, a: AppActivity) -> Result<Box<dyn Fix>, String>;
    /// Các nơi được phép tìm / chuyển tàn dư.
    fn leftover_roots(&self) -> Vec<String>;
    fn leftover_fix(
        &self,
        program_name: &str,
        folders: Vec<LeftoverFolder>,
    ) -> Result<Box<dyn Fix>, String>;
}

/// Bản thật trên máy: PowerShell, trình gỡ của chương trình, cách ly trong ProgramData.
pub struct RealUninstall;

impl UninstallServices for RealUninstall {
    fn scripts(&self) -> Arc<dyn ScriptRunner> {
        Arc::new(PowerShellRunner::default())
    }
    fn native_programs(&self) -> Option<Vec<InstalledProgram>> {
        pctool_core::uninstall::read_installed_programs_registry()
    }
    fn uninstall_fix(&self, p: InstalledProgram) -> Result<Box<dyn Fix>, String> {
        Ok(Box::new(UninstallFix::for_this_pc(p)?))
    }
    fn store_fix(&self, a: StoreApp) -> Result<Box<dyn Fix>, String> {
        Ok(Box::new(StoreAppFix::for_this_pc(a)?))
    }
    fn stop_fix(&self, p: InstalledProgram, a: AppActivity) -> Result<Box<dyn Fix>, String> {
        Ok(Box::new(StopAppFix::for_this_pc(p, a)?))
    }
    fn leftover_roots(&self) -> Vec<String> {
        LeftoverRoots::default_roots()
    }
    fn leftover_fix(
        &self,
        program_name: &str,
        folders: Vec<LeftoverFolder>,
    ) -> Result<Box<dyn Fix>, String> {
        Ok(Box::new(LeftoverMoveFix::for_this_pc(
            program_name,
            folders,
        )?))
    }
}

// ---------------------------------------------------------------- Danh sách

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgramRow {
    /// Số dòng: giao diện gửi lại số này (kèm mã danh sách) khi tick / chọn.
    pub index: usize,
    pub name: String,
    pub publisher: String,
    pub date: String,
    pub size: String,
    pub version: String,
    /// "Chương trình" hoặc "Store".
    pub kind: &'static str,
    pub installation: String,
    pub is_store: bool,
    /// Gỡ được từ PC Tool không; không thì `reason` nói vì sao.
    pub allowed: bool,
    /// App rác / quảng cáo cài sẵn (theo danh sách Win11Debloat): nút "Tick app rác gợi ý".
    pub bloat: bool,
    pub reason: String,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgramListView {
    pub token: u64,
    pub rows: Vec<ProgramRow>,
    pub allowed_count: usize,
    /// Không đọc được ứng dụng Store (vẫn có danh sách chương trình thường).
    pub warning: Option<String>,
}

fn row(index: usize, e: &ProgramEntry) -> ProgramRow {
    let v = e.verdict();
    let (publisher, date, size, version, kind, is_store) = match e {
        ProgramEntry::Program(p) => (
            p.publisher.clone(),
            ProgramDates::text(&p.install_date),
            p.size_text(),
            p.version.clone(),
            "Chương trình",
            false,
        ),
        ProgramEntry::Store(a) => (
            a.publisher_text(),
            String::new(),
            String::new(),
            a.version.clone(),
            "Store",
            true,
        ),
    };
    ProgramRow {
        index,
        name: e.name().to_string(),
        publisher,
        date,
        size,
        version,
        kind,
        installation: match e {
            ProgramEntry::Program(p) => format!(
                "{}{} · {}",
                if p.hive == "HKCU" {
                    "Tài khoản hiện tại"
                } else {
                    "Toàn máy"
                },
                if p.wow64 { " (32 bit)" } else { "" },
                if p.install_location.is_empty() {
                    &p.key
                } else {
                    &p.install_location
                }
            ),
            ProgramEntry::Store(_) => String::new(),
        },
        is_store,
        bloat: matches!(e, ProgramEntry::Store(a) if suggest_bloat(a)),
        allowed: v.allowed,
        reason: v.reason,
        warning: v.warning,
    }
}

/// Đọc danh sách (chỉ đọc): chương trình (bỏ trùng) + ứng dụng Store, xếp theo tên.
/// Không đọc được Store thì vẫn trả danh sách chương trình kèm cảnh báo.
pub fn load_list(
    run: &dyn ScriptRunner,
    cancel: &CancelToken,
) -> Result<(Vec<ProgramEntry>, Option<String>), Error> {
    load_list_with(run, None, cancel)
}

/// Như [`load_list`]; `native` là danh sách đã đọc thẳng Registry (có thì không gọi PowerShell).
pub fn load_list_with(
    run: &dyn ScriptRunner,
    native: Option<Vec<InstalledProgram>>,
    cancel: &CancelToken,
) -> Result<(Vec<ProgramEntry>, Option<String>), Error> {
    let programs = match native {
        Some(list) => list,
        None => scan_installed_programs(run, cancel)?,
    };
    let mut list: Vec<ProgramEntry> = ProgramList::dedupe(&programs)
        .into_iter()
        .map(ProgramEntry::Program)
        .collect();
    cancel.check()?;
    let warning = match scan_store_apps(run, cancel) {
        Ok(apps) => {
            list.extend(apps.into_iter().map(ProgramEntry::Store));
            None
        }
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(e) => Some(format!("Không đọc được ứng dụng Store: {e}")),
    };
    list.sort_by_cached_key(|e| e.name().to_lowercase());
    Ok((list, warning))
}

/// Nút "Tải danh sách" (chỉ đọc).
pub fn start_load(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn UninstallServices>,
) -> Result<u64, String> {
    let scans = Arc::clone(&state.scans);
    let token = scans.reserve();
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Đọc danh sách phần mềm",
        move |progress, cancel| {
            progress("Đang đọc danh sách chương trình đã cài...");
            let native = svc.native_programs();
            let result =
                load_list_with(svc.scripts().as_ref(), native, cancel).map(|(list, warning)| {
                    let rows: Vec<ProgramRow> =
                        list.iter().enumerate().map(|(i, e)| row(i, e)).collect();
                    scans.put(token, ScanData::Programs(list));
                    ProgramListView {
                        token,
                        allowed_count: rows.iter().filter(|r| r.allowed).count(),
                        rows,
                        warning,
                    }
                });
            read_output(result, "Đã tải danh sách.")
        },
    )
}

/// Icon gốc của một dòng trong danh sách gỡ.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowIcon {
    pub index: usize,
    /// `data:image/png;base64,...`
    pub icon: String,
}

/// Dòng nào của danh sách có file icon (chỉ chương trình thường, không phải ứng dụng Store).
fn icon_paths(
    entries: &[ProgramEntry],
    file_exists: &dyn Fn(&str) -> bool,
) -> Vec<(usize, String)> {
    entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| match e {
            ProgramEntry::Program(p) => {
                ProgramIcon::path_from(&p.display_icon, &p.uninstall_string, file_exists)
                    .map(|path| (i, path))
            }
            ProgramEntry::Store(_) => None,
        })
        .collect()
}

/// Đọc nền icon gốc cho danh sách đã tải (chỉ đọc file icon của chương trình). Dòng nào không
/// có icon thì không nằm trong kết quả; giao diện hiện ô chữ cái.
pub fn start_icons(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn UninstallServices>,
    token: u64,
) -> Result<u64, String> {
    let entries = list(state, token)?;
    state
        .jobs
        .start(sink, JobKind::ReadOnly, move |progress, cancel| {
            progress("Đang lấy icon của các chương trình...");
            let wanted = icon_paths(&entries, &|p| std::path::Path::new(p).is_file());
            let mut paths: Vec<String> = wanted.iter().map(|w| w.1.clone()).collect();
            paths.sort();
            paths.dedup();
            let result = load_images(svc.scripts().as_ref(), &paths, cancel).map(|images| {
                wanted
                    .into_iter()
                    .filter_map(|(index, path)| {
                        images.get(&path).map(|icon| RowIcon {
                            index,
                            icon: icon.clone(),
                        })
                    })
                    .collect::<Vec<_>>()
            });
            read_output(result, "Đã lấy icon.")
        })
}

fn list(state: &AppState, token: u64) -> Result<Vec<ProgramEntry>, String> {
    match state.scans.get(token) {
        Some(ScanData::Programs(list)) => Ok(list),
        _ => Err(SCAN_EXPIRED.into()),
    }
}

fn entry(state: &AppState, token: u64, index: usize) -> Result<ProgramEntry, String> {
    list(state, token)?
        .into_iter()
        .nth(index)
        .ok_or_else(|| SCAN_EXPIRED.to_string())
}

pub(super) fn program(
    state: &AppState,
    token: u64,
    index: usize,
) -> Result<InstalledProgram, String> {
    match entry(state, token, index)? {
        ProgramEntry::Program(p) => Ok(p),
        ProgramEntry::Store(_) => {
            Err("Việc này chỉ dùng cho chương trình thường, không dùng cho ứng dụng Store.".into())
        }
    }
}

// ---------------------------------------------------------------- Gỡ

/// Nút "Gỡ các mục đã tick": mã danh sách + số dòng.
pub fn preview_uninstall(
    state: &AppState,
    svc: &dyn UninstallServices,
    token: u64,
    indexes: &[usize],
) -> Result<FixPreview, String> {
    if indexes.is_empty() {
        return Err("Chưa tick mục nào để gỡ.".into());
    }
    if indexes.len() > MAX_UNINSTALL {
        return Err(format!("Mỗi lần gỡ tối đa {MAX_UNINSTALL} mục."));
    }
    let all = list(state, token)?;
    let wanted: BTreeSet<usize> = indexes.iter().copied().collect();
    if wanted.iter().any(|&i| i >= all.len()) {
        return Err(SCAN_EXPIRED.into());
    }
    let mut batch = Vec::new();
    let mut skipped = Vec::new();
    for i in wanted {
        let e = &all[i];
        // Kiểm tra lại ở đây, không tin dấu tick của giao diện.
        let v = e.verdict();
        if !v.allowed {
            skipped.push(format!("{}: {}", e.name(), v.reason));
            continue;
        }
        let fix = match e.clone() {
            ProgramEntry::Program(p) => svc.uninstall_fix(p),
            ProgramEntry::Store(a) => svc.store_fix(a),
        };
        match fix {
            Ok(f) => batch.push((e.name().to_string(), f)),
            Err(err) => skipped.push(format!("{}: {err}", e.name())),
        }
    }
    if batch.is_empty() {
        return Err(skipped.join("; "));
    }
    let title = format!("Gỡ {} ứng dụng", batch.len());
    Ok(fixes::preview(
        state,
        Box::new(BatchFix::uninstall(title, batch).with_skipped(skipped)),
    ))
}

// ---------------------------------------------------------------- Đang chạy

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityView {
    pub token: u64,
    pub name: String,
    pub processes: Vec<String>,
    pub services: Vec<String>,
}

/// Nút "Xem đang chạy" cho dòng đang chọn (chỉ đọc).
// Một lần đọc cho cả lô, không tạo thêm mã quét làm hết hạn danh sách gỡ.
pub fn preflight(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    runner: Arc<dyn ScriptRunner>,
    token: u64,
    ids: &[usize],
) -> Result<u64, String> {
    if ids.is_empty() || ids.len() > MAX_UNINSTALL {
        return Err("Chọn từ 1 đến 50 mục.".into());
    }
    let list = list(state, token)?;
    let mut apps = Vec::new();
    for &id in ids {
        if let ProgramEntry::Program(p) = list.get(id).ok_or(SCAN_EXPIRED)? {
            if UninstallPolicy::evaluate(p).allowed {
                apps.push(p.clone());
            }
        }
    }
    state.jobs.start(sink,JobKind::ReadOnly,move |progress,cancel|{
        progress("Đang đối chiếu tiến trình và dịch vụ…");
        let result=(||->Result<_,Error>{
            let mut active=Vec::new();
            let mut unknown=Vec::new();
            if apps.is_empty(){return Ok((active,unknown));}
            let data=runner.run(r#"
$ErrorActionPreference='Stop'
Get-Process | ForEach-Object { try { if ($_.Path) { "$($_.ProcessName)|$($_.Path)" } } catch {} }
try {
 Get-CimInstance Win32_Service | Where-Object { $_.State -eq 'Running' -and $_.PathName } | ForEach-Object { "$($_.Name)|$($_.PathName.Replace('"',''))" }
} catch { 'SERVICES_UNAVAILABLE' }
"#,cancel)?;
            if data.output.lines().any(|s| s.trim()=="SERVICES_UNAVAILABLE"){unknown.push("Dịch vụ Windows (không đủ quyền đọc)".to_string());}
            let paths:Vec<_>=data.output.lines().filter_map(|l| l.split_once('|')).map(|(n,p)|(n,p.to_lowercase())).collect();
            for p in apps {
                cancel.check()?;
                if InstallPathGuard::check(&p.install_location).is_err() || paths.is_empty() || data.exit_code!=0 || data.timed_out {
                    unknown.push(p.name);continue;
                }
                let root=format!("{}\\",p.install_location.trim_end_matches('\\').to_lowercase());
                let names:BTreeSet<_>=paths.iter().filter(|(_,path)|path.starts_with(&root)).map(|(n,_)|*n).collect();
                if !names.is_empty(){active.push(format!("{} — {}",p.name,names.into_iter().collect::<Vec<_>>().join(", ")));}
            }
            Ok((active,unknown))
        })();
        read_output(result,"Đã kiểm tra các tiến trình có thể đọc.")
    })
}

pub fn start_activity(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn UninstallServices>,
    token: u64,
    index: usize,
) -> Result<u64, String> {
    let p = program(state, token, index)?;
    InstallPathGuard::check(&p.install_location)?;
    let scans = Arc::clone(&state.scans);
    let new_token = scans.reserve();
    state
        .jobs
        .start(sink, JobKind::ReadOnly, move |progress, cancel| {
            progress(&format!("Đang xem {} có đang chạy không...", p.name));
            let result =
                AppActivityScanner::scan(&p.install_location, svc.scripts().as_ref(), cancel).map(
                    |activity| {
                        let view = ActivityView {
                            token: new_token,
                            name: p.name.clone(),
                            processes: activity.processes.clone(),
                            services: activity.services.clone(),
                        };
                        scans.put(
                            new_token,
                            ScanData::Activity {
                                program: Box::new(p),
                                activity,
                            },
                        );
                        view
                    },
                );
            read_output(result, "Đã xem xong.")
        })
}

/// Nút "Dừng chương trình": dùng đúng kết quả "Xem đang chạy" lần `token`.
pub fn preview_stop(
    state: &AppState,
    svc: &dyn UninstallServices,
    token: u64,
) -> Result<FixPreview, String> {
    let Some(ScanData::Activity { program, activity }) = state.scans.get(token) else {
        return Err(SCAN_EXPIRED.into());
    };
    let fix = svc.stop_fix(*program, activity)?;
    Ok(fixes::preview(state, fix))
}

// ---------------------------------------------------------------- Tàn dư

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftoverRow {
    pub path: String,
    pub size: String,
    pub files: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftoverView {
    pub token: u64,
    pub name: String,
    pub folders: Vec<LeftoverRow>,
}

/// Nút "Quét tàn dư" cho dòng đang chọn, sau khi đã gỡ (chỉ đọc). Đọc lại danh sách đã cài
/// để chắc chương trình đã gỡ xong.
pub fn start_leftovers(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn UninstallServices>,
    token: u64,
    index: usize,
) -> Result<u64, String> {
    let p = program(state, token, index)?;
    let scans = Arc::clone(&state.scans);
    let new_token = scans.reserve();
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Quét tàn dư",
        move |progress, cancel| {
            progress(&format!("Đang tìm thư mục còn sót của {}...", p.name));
            let now = match svc.native_programs() {
                Some(list) => Ok(list),
                None => scan_installed_programs(svc.scripts().as_ref(), cancel),
            };
            let result = now
                .and_then(|now| LeftoverScanner::scan(&p, &now, &svc.leftover_roots(), cancel))
                .map(|folders| {
                    let view = LeftoverView {
                        token: new_token,
                        name: p.name.clone(),
                        folders: folders
                            .iter()
                            .map(|f| LeftoverRow {
                                path: f.path.clone(),
                                size: pctool_core::cleanup::size_text(f.bytes),
                                files: f.files,
                            })
                            .collect(),
                    };
                    scans.put(
                        new_token,
                        ScanData::Leftovers {
                            program_name: p.name,
                            folders,
                        },
                    );
                    view
                });
            read_output(result, "Quét tàn dư xong.")
        },
    )
}

/// Nút "Chuyển tàn dư": dùng đúng kết quả "Quét tàn dư" lần `token`.
pub fn preview_move_leftovers(
    state: &AppState,
    svc: &dyn UninstallServices,
    token: u64,
) -> Result<FixPreview, String> {
    let Some(ScanData::Leftovers {
        program_name,
        folders,
    }) = state.scans.get(token)
    else {
        return Err(SCAN_EXPIRED.into());
    };
    let fix = svc.leftover_fix(&program_name, folders)?;
    Ok(fixes::preview(state, fix))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use pctool_core::framework::SettingsService;
    use pctool_core::system::ProcessOutput;

    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::test_support::{FakeFix, FakeRestorePoints, RecordingSink, TempDir};

    const COOL: &str = r#"{"hive":"HKLM","wow":false,"key":"cool","name":"Cool App","version":"2.0","publisher":"Cool Co","uninstall":"\"C:\\Apps\\Cool App\\unins.exe\"","location":"C:\\Apps\\Cool App","sizeKb":2048,"system":false,"date":"20260115"}"#;
    const SYSTEM: &str = r#"{"hive":"HKLM","wow":false,"key":"sys","name":"Bộ phận hệ thống","uninstall":"x.exe","system":true}"#;
    const GONE: &str = r#"{"hive":"HKLM","wow":false,"key":"gone","name":"Gone Tool","version":"1","uninstall":"\"C:\\Gone\\unins.exe\"","location":""}"#;
    const STORE: &str = r#"[{"name":"Vendor.Game","full":"Vendor.Game_1.0.0.0_x64__abcdefghijk12","version":"1.0.0.0","publisher":"CN=Vendor, O=Vendor","framework":false,"nonremovable":false,"sig":"Store","resource":false}]"#;

    /// PowerShell giả: trả danh sách theo đoạn lệnh; danh sách chương trình đổi được giữa chừng.
    struct FakeUninstall {
        programs: Arc<Mutex<String>>,
        store_ok: bool,
        roots: Vec<String>,
        executed: Arc<AtomicUsize>,
        built: AtomicUsize,
    }

    impl FakeUninstall {
        fn new(roots: Vec<String>) -> Self {
            Self {
                programs: Arc::new(Mutex::new(format!("[{COOL},{SYSTEM},{GONE}]"))),
                store_ok: true,
                roots,
                executed: Arc::new(AtomicUsize::new(0)),
                built: AtomicUsize::new(0),
            }
        }

        fn fake_fix(&self) -> Box<dyn Fix> {
            self.built.fetch_add(1, Ordering::SeqCst);
            let (mut f, _) = FakeFix::new();
            f.restore_point = true;
            f.executed = Arc::clone(&self.executed);
            Box::new(f)
        }
    }

    fn ok(output: &str) -> Result<ProcessOutput, Error> {
        Ok(ProcessOutput {
            exit_code: 0,
            output: output.to_string(),
            error: String::new(),
            timed_out: false,
        })
    }

    impl UninstallServices for FakeUninstall {
        fn scripts(&self) -> Arc<dyn ScriptRunner> {
            let programs = Arc::clone(&self.programs);
            let store_ok = self.store_ok;
            Arc::new(move |script: &str, _c: &CancelToken| {
                if script.contains("ExtractAssociatedIcon") {
                    ok(r#"["iVBORw0KGgoAAAAA"]"#)
                } else if script.contains("Get-AppxPackage") {
                    if store_ok {
                        ok(STORE)
                    } else {
                        Err(Error::other("không chạy được"))
                    }
                } else if script.contains("Get-Process") {
                    ok("P|cool\nS|CoolService\n")
                } else {
                    ok(&programs.lock().unwrap())
                }
            })
        }
        fn uninstall_fix(&self, _p: InstalledProgram) -> Result<Box<dyn Fix>, String> {
            Ok(self.fake_fix())
        }
        fn store_fix(&self, _a: StoreApp) -> Result<Box<dyn Fix>, String> {
            Ok(self.fake_fix())
        }
        fn stop_fix(&self, p: InstalledProgram, a: AppActivity) -> Result<Box<dyn Fix>, String> {
            assert_eq!(p.name, "Cool App");
            assert_eq!(a.processes, vec!["cool"]);
            Ok(self.fake_fix())
        }
        fn leftover_roots(&self) -> Vec<String> {
            self.roots.clone()
        }
        fn leftover_fix(
            &self,
            name: &str,
            folders: Vec<LeftoverFolder>,
        ) -> Result<Box<dyn Fix>, String> {
            assert_eq!(name, "Gone Tool");
            assert_eq!(folders.len(), 1);
            Ok(self.fake_fix())
        }
    }

    fn state(dir: &TempDir) -> AppState {
        AppState::new(
            Arc::new(SettingsService::open(dir.0.join("s.json"))),
            Arc::new(FakeRestorePoints::default()),
        )
    }

    fn last(sink: &RecordingSink, id: u64) -> (&'static str, String, Option<serde_json::Value>) {
        match sink.wait_done(id).pop() {
            Some(JobEvent::Done {
                outcome,
                message,
                data,
                ..
            }) => (outcome, message, data),
            other => panic!("{other:?}"),
        }
    }

    fn load(st: &AppState, svc: &Arc<FakeUninstall>) -> serde_json::Value {
        let sink = RecordingSink::new();
        let id = start_load(st, sink.clone(), svc.clone()).unwrap();
        let (o, m, d) = last(&sink, id);
        assert_eq!(o, "succeeded", "{m}");
        d.unwrap()
    }

    fn index_of(list: &serde_json::Value, name: &str) -> usize {
        list["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == name)
            .unwrap()["index"]
            .as_u64()
            .unwrap() as usize
    }

    #[test]
    fn icon_paths_skip_store_apps_and_missing_files() {
        let dir = TempDir::new("un-icons");
        let svc = Arc::new(FakeUninstall::new(vec![]));
        let st = state(&dir);
        let list = load(&st, &svc);
        let token = list["token"].as_u64().unwrap();
        let entries = super::list(&st, token).unwrap();
        let cool = index_of(&list, "Cool App");

        let found = icon_paths(&entries, &|_| true);
        assert!(
            found
                .iter()
                .any(|(i, p)| *i == cool && p.ends_with("unins.exe")),
            "{found:?}"
        );
        assert!(
            found.iter().all(|(i, _)| !entries[*i].is_store()),
            "{found:?}"
        );
        assert!(icon_paths(&entries, &|_| false).is_empty());
    }

    #[test]
    fn icons_job_runs_and_old_token_is_refused() {
        let dir = TempDir::new("un-icons-job");
        let svc = Arc::new(FakeUninstall::new(vec![]));
        let st = state(&dir);
        let token = load(&st, &svc)["token"].as_u64().unwrap();
        let sink = RecordingSink::new();
        let id = start_icons(&st, sink.clone(), svc.clone(), token).unwrap();
        let (o, m, d) = last(&sink, id);
        assert_eq!(o, "succeeded", "{m}");
        // Trên máy test không có file icon thật: danh sách rỗng, không lỗi.
        assert!(d.unwrap().as_array().unwrap().is_empty());
        assert!(start_icons(&st, sink, svc, token + 99).is_err());
    }

    #[test]
    fn load_lists_programs_and_store_apps_sorted_with_reasons() {
        let dir = TempDir::new("un-load");
        let st = state(&dir);
        let svc = Arc::new(FakeUninstall::new(vec![]));
        let d = load(&st, &svc);
        let names: Vec<&str> = d["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            ["Bộ phận hệ thống", "Cool App", "Gone Tool", "Vendor.Game"]
        );
        let cool = &d["rows"][1];
        assert_eq!(cool["publisher"], "Cool Co");
        assert_eq!(cool["date"], "15/01/2026");
        assert_eq!(cool["size"], "2.0 MB");
        assert_eq!(cool["kind"], "Chương trình");
        assert_eq!(d["rows"][0]["allowed"], false);
        assert!(!d["rows"][0]["reason"].as_str().unwrap().is_empty());
        assert_eq!(d["rows"][3]["isStore"], true);
        assert_eq!(d["rows"][3]["publisher"], "Vendor");
        assert_eq!(d["allowedCount"], 3);
        assert!(d["warning"].is_null());
    }

    #[test]
    fn store_failure_still_lists_programs_with_a_warning() {
        let dir = TempDir::new("un-store-fail");
        let st = state(&dir);
        let mut fake = FakeUninstall::new(vec![]);
        fake.store_ok = false;
        let d = load(&st, &Arc::new(fake));
        assert_eq!(d["rows"].as_array().unwrap().len(), 3);
        assert!(d["warning"].as_str().unwrap().contains("Store"));
    }

    #[test]
    fn preflight_checks_whole_batch_without_replacing_list() {
        let dir = TempDir::new("un-preflight");
        let st = state(&dir);
        let svc = Arc::new(FakeUninstall::new(vec![]));
        let d = load(&st, &svc);
        let token = d["token"].as_u64().unwrap();
        let ids = [index_of(&d, "Cool App"), index_of(&d, "Gone Tool")];
        let runner: Arc<dyn ScriptRunner> = Arc::new(|_: &str, _: &CancelToken| {
            ok(
                "Cool|C:\\Apps\\Cool App\\cool.exe\nOther|C:\\Apps\\Cool App 2\\app.exe\nSERVICES_UNAVAILABLE",
            )
        });
        let sink = RecordingSink::new();
        let id = preflight(&st, sink.clone(), runner, token, &ids).unwrap();
        let (outcome, msg, result) = last(&sink, id);
        assert_eq!(outcome, "succeeded", "{msg}");
        let data = result.unwrap();
        assert_eq!(data[0], serde_json::json!(["Cool App — Cool"]));
        assert_eq!(data[1].as_array().unwrap().len(), 2);
        assert!(list(&st, token).is_ok());
        assert_eq!(svc.executed.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn uninstall_checks_rows_again_and_runs_as_one_batch() {
        let dir = TempDir::new("un-run");
        let st = state(&dir);
        let svc = Arc::new(FakeUninstall::new(vec![]));
        let d = load(&st, &svc);
        let token = d["token"].as_u64().unwrap();
        let (cool, sys, game) = (
            index_of(&d, "Cool App"),
            index_of(&d, "Bộ phận hệ thống"),
            index_of(&d, "Vendor.Game"),
        );

        assert!(preview_uninstall(&st, svc.as_ref(), token, &[]).is_err());
        assert_eq!(
            preview_uninstall(&st, svc.as_ref(), token + 99, &[cool]),
            Err(SCAN_EXPIRED.to_string())
        );
        assert_eq!(
            preview_uninstall(&st, svc.as_ref(), token, &[cool, 99]),
            Err(SCAN_EXPIRED.to_string())
        );
        let blocked = preview_uninstall(&st, svc.as_ref(), token, &[sys]).unwrap_err();
        assert!(blocked.starts_with("Bộ phận hệ thống: "), "{blocked}");
        let many: Vec<usize> = (0..=MAX_UNINSTALL).collect();
        assert!(preview_uninstall(&st, svc.as_ref(), token, &many).is_err());
        assert_eq!(svc.built.load(Ordering::SeqCst), 0);
        assert!(st.pending.is_empty());

        let p = preview_uninstall(&st, svc.as_ref(), token, &[game, cool, cool]).unwrap();
        assert_eq!(p.title, "Gỡ 2 ứng dụng");
        assert!(p.actions[0].starts_with("Cool App: "), "{:?}", p.actions);
        let sink = RecordingSink::new();
        let id = fixes::confirm(&st, sink.clone(), p.token, true).unwrap();
        assert_eq!(last(&sink, id).0, "simulated");
        assert_eq!(svc.executed.load(Ordering::SeqCst), 0, "chạy thử không gỡ");

        let p = preview_uninstall(&st, svc.as_ref(), token, &[game, cool]).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        assert_eq!(last(&sink, id).0, "succeeded");
        assert_eq!(svc.executed.load(Ordering::SeqCst), 2);
        let p = preview_uninstall(&st, svc.as_ref(), token, &[cool, sys]).unwrap();
        assert!(
            p.actions
                .iter()
                .any(|a| a.starts_with("Bỏ qua: Bộ phận hệ thống"))
        );
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        assert_eq!(last(&sink, id).0, "failed");
        assert_eq!(svc.executed.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn disabled_restore_service_requires_a_new_one_use_confirmation() {
        use pctool_core::framework::{
            RestorePointResult, RestorePointStatus, restore_point::RestorePoints,
        };
        struct Disabled(AtomicUsize);
        impl RestorePoints for Disabled {
            fn create(&self, _: &str, _: &CancelToken) -> Result<RestorePointResult, Error> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(RestorePointResult::new(
                    RestorePointStatus::Failed,
                    "The service cannot be started because it is disabled",
                ))
            }
        }
        let dir = TempDir::new("un-restore");
        let restore = Arc::new(Disabled(AtomicUsize::new(0)));
        let st = AppState::new(
            Arc::new(SettingsService::open(dir.0.join("s.json"))),
            restore.clone(),
        );
        let svc = Arc::new(FakeUninstall::new(vec![]));
        let d = load(&st, &svc);
        let token = d["token"].as_u64().unwrap();
        let sink = RecordingSink::new();
        let attempt = || {
            let p =
                preview_uninstall(&st, svc.as_ref(), token, &[index_of(&d, "Cool App")]).unwrap();
            assert!(p.restore_point);
            let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
            let (status, _, data) = last(&sink, id);
            assert_eq!(status, "failed");
            let retry = data.unwrap()["uninstallRetry"].clone();
            assert_eq!(retry["restorePoint"], false);
            assert_eq!(retry["undoable"], false);
            assert_eq!(retry["actions"], serde_json::json!(p.actions));
            let next = retry["token"].as_u64().unwrap();
            assert_ne!(next, p.token);
            next
        };
        let declined = attempt();
        st.pending.discard(declined);
        assert!(fixes::confirm(&st, sink.clone(), declined, false).is_err());
        let blocked = attempt();
        st.settings.set_safe_mode(true);
        let id = fixes::confirm(&st, sink.clone(), blocked, false).unwrap();
        assert_eq!(last(&sink, id).0, "blocked");
        st.settings.set_safe_mode(false);
        let yes = attempt();
        assert_eq!(svc.executed.load(Ordering::SeqCst), 0);
        let id = fixes::confirm(&st, sink.clone(), yes, false).unwrap();
        assert_eq!(last(&sink, id).0, "succeeded");
        assert!(fixes::confirm(&st, sink.clone(), yes, false).is_err());
        assert_eq!(svc.executed.load(Ordering::SeqCst), 1);
        assert_eq!(restore.0.load(Ordering::SeqCst), 3);
        st.pending.discard(attempt());
        assert_eq!(restore.0.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn safe_mode_blocks_uninstall() {
        let dir = TempDir::new("un-safe");
        let st = state(&dir);
        st.settings.set_safe_mode(true);
        let svc = Arc::new(FakeUninstall::new(vec![]));
        let d = load(&st, &svc);
        let token = d["token"].as_u64().unwrap();
        let p = preview_uninstall(&st, svc.as_ref(), token, &[index_of(&d, "Cool App")]).unwrap();
        let sink = RecordingSink::new();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        assert_eq!(last(&sink, id).0, "blocked");
        assert_eq!(svc.executed.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn activity_then_stop_uses_the_kept_result() {
        let dir = TempDir::new("un-activity");
        let st = state(&dir);
        let svc = Arc::new(FakeUninstall::new(vec![]));
        let d = load(&st, &svc);
        let token = d["token"].as_u64().unwrap();
        let sink = RecordingSink::new();

        // Ứng dụng Store, chương trình không rõ thư mục cài: từ chối trước khi chạy.
        let game = index_of(&d, "Vendor.Game");
        assert!(start_activity(&st, sink.clone(), svc.clone(), token, game).is_err());
        let gone = index_of(&d, "Gone Tool");
        assert!(start_activity(&st, sink.clone(), svc.clone(), token, gone).is_err());

        let id = start_activity(
            &st,
            sink.clone(),
            svc.clone(),
            token,
            index_of(&d, "Cool App"),
        )
        .unwrap();
        let (o, _, data) = last(&sink, id);
        assert_eq!(o, "succeeded");
        let a = data.unwrap();
        assert_eq!(a["processes"], serde_json::json!(["cool"]));
        assert_eq!(a["services"], serde_json::json!(["CoolService"]));

        let t = a["token"].as_u64().unwrap();
        assert_eq!(
            preview_stop(&st, svc.as_ref(), token).unwrap_err(),
            SCAN_EXPIRED
        );
        let p = preview_stop(&st, svc.as_ref(), t).unwrap();
        assert!(!p.actions.is_empty());
    }

    #[test]
    fn leftovers_only_after_uninstall_and_only_inside_roots() {
        let dir = TempDir::new("un-left");
        std::fs::create_dir_all(dir.0.join("Gone Tool")).unwrap();
        std::fs::write(dir.0.join("Gone Tool").join("a.dat"), b"12345").unwrap();
        let st = state(&dir);
        let svc = Arc::new(FakeUninstall::new(vec![
            dir.0.to_string_lossy().into_owned(),
        ]));
        let d = load(&st, &svc);
        let token = d["token"].as_u64().unwrap();
        let gone = index_of(&d, "Gone Tool");
        let sink = RecordingSink::new();

        // Vẫn còn trong danh sách đã cài: chưa cho quét.
        let id = start_leftovers(&st, sink.clone(), svc.clone(), token, gone).unwrap();
        let (o, m, _) = last(&sink, id);
        assert_eq!(o, "failed");
        assert!(m.contains("vẫn còn"), "{m}");

        // Gỡ xong (không còn trong Registry): tìm thấy thư mục trùng tên trong nơi được phép.
        *svc.programs.lock().unwrap() = format!("[{COOL}]");
        let id = start_leftovers(&st, sink.clone(), svc.clone(), token, gone).unwrap();
        let (o, m, data) = last(&sink, id);
        assert_eq!(o, "succeeded", "{m}");
        let v = data.unwrap();
        assert_eq!(v["folders"].as_array().unwrap().len(), 1);
        assert_eq!(v["folders"][0]["files"], 1);

        let p = preview_move_leftovers(&st, svc.as_ref(), v["token"].as_u64().unwrap()).unwrap();
        assert!(!p.actions.is_empty());
        assert_eq!(
            preview_move_leftovers(&st, svc.as_ref(), token).unwrap_err(),
            SCAN_EXPIRED
        );
    }
}
