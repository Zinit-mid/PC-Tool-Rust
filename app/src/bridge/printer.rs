//! Màn hình Máy in: quét (chỉ đọc), gợi ý + hướng dẫn, nút sửa nhanh qua hộp xác nhận + FixExecutor,
//! và nút mở trang Máy in / Trình quản lý thiết bị.
//!
//! Kết quả quét giữ trong Rust; giao diện chỉ gửi loại nút + số thứ tự máy in, Rust tự lấy tên máy in.

use std::sync::Arc;

use pctool_core::framework::local_time;
use pctool_core::printer::{
    self, BackupRecord, BackupStore, COMMON_ERRORS, ChangeDriverFix, ClearQueueFix, CommonError,
    InstallInfFix, PrinterReport, PrinterRow, PrinterSettingFix, ReinstallFix, RemovePrinterFix,
    RestartSpoolerFix, VENDORS, Vendor,
};
use pctool_core::system::{ProcessRunner, ScriptRunner};
use serde::Serialize;

use super::findings::read_output;
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind};
use super::{AppState, lock};

pub const NO_SCAN: &str = "Chưa có kết quả quét máy in. Hãy bấm Quét máy in trước.";
pub const BAD_PRINTER: &str = "Không thấy máy in đã chọn. Hãy quét lại.";
pub const BAD_KIND: &str = "Nút không hợp lệ.";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinterView {
    pub report: PrinterReport,
    pub text: String,
    pub common_errors: &'static [CommonError],
}

fn when() -> String {
    let t = local_time::now();
    format!("{:02}/{:02}/{:04} {}", t.day, t.month, t.year, t.clock())
}

fn stamp() -> String {
    let t = local_time::now();
    format!("{}{}", t.date_stamp(), t.clock().replace(':', ""))
}

/// Danh sách lỗi hay gặp (hiện ngay khi mở trang, chưa cần quét).
pub fn common_errors() -> &'static [CommonError] {
    COMMON_ERRORS
}

/// Nút "Quét máy in" (chỉ đọc). Kết quả giữ trong `AppState.printer`.
pub fn start_scan(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    run: Arc<dyn ScriptRunner>,
) -> Result<u64, String> {
    let slot = Arc::clone(&state.printer);
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Quét máy in",
        move |progress, cancel| {
            progress("Đang quét máy in (dịch vụ in, driver, kết nối, hàng đợi)...");
            let result = printer::scan(run.as_ref(), cancel).map(|report| {
                *lock(&slot) = Some(report.clone());
                PrinterView {
                    text: report.to_text(&when()),
                    report,
                    common_errors: COMMON_ERRORS,
                }
            });
            read_output(result, "Đã quét máy in.")
        },
    )
}

/// Tên máy in theo số thứ tự trong kết quả quét gần nhất.
fn printer_name(state: &AppState, index: Option<usize>) -> Result<String, String> {
    let slot = lock(&state.printer);
    let report = slot.as_ref().ok_or(NO_SCAN)?;
    let i = index.ok_or(BAD_PRINTER)?;
    let row = report.printers.get(i).ok_or(BAD_PRINTER)?;
    Ok(row.name.clone())
}

/// Nút sửa: `kind` là "restartSpooler" / "clearQueue" / "setOnline" / "setDefault".
pub fn preview_fix(
    state: &AppState,
    run: Arc<dyn ScriptRunner>,
    kind: &str,
    index: Option<usize>,
) -> Result<FixPreview, String> {
    let fix: Box<dyn pctool_core::framework::Fix> = match kind {
        "restartSpooler" => Box::new(RestartSpoolerFix::new(run)),
        "clearQueue" => Box::new(ClearQueueFix::new(run, printer::queue_trash_dir(&stamp()))),
        "setOnline" => {
            let name = printer_name(state, index)?;
            Box::new(PrinterSettingFix::set_online(run, &name).map_err(|e| e.to_string())?)
        }
        "setDefault" => {
            let name = printer_name(state, index)?;
            Box::new(PrinterSettingFix::set_default(run, &name).map_err(|e| e.to_string())?)
        }
        _ => return Err(BAD_KIND.to_string()),
    };
    Ok(fixes::preview(state, fix))
}

/// Nút "Mở trang Máy in" / "Mở Trình quản lý thiết bị": chỉ mở cửa sổ của Windows (đích cố định).
pub fn open(kind: &str) -> Result<(), String> {
    let (exe, arg) = match kind {
        "printers" => ("explorer.exe", printer::PRINTERS_SETTINGS_URI),
        "deviceManager" => (r"System32\mmc.exe", "devmgmt.msc"),
        _ => return Err(BAD_KIND.to_string()),
    };
    if !cfg!(windows) {
        return Err("Chỉ mở được trên Windows.".to_string());
    }
    std::process::Command::new(pctool_core::system::process::windows_path(exe))
        .arg(arg)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Không mở được: {e}"))
}

// ---------------------------------------------------------------- Driver (gỡ / cài)

/// Dịch vụ thật cho phần driver: PowerShell, pnputil, danh sách sao lưu.
pub struct DriverDeps {
    pub run: Arc<dyn ScriptRunner>,
    pub process: Arc<dyn ProcessRunner>,
    pub store: Arc<BackupStore>,
}

pub const BAD_BACKUP: &str = "Không thấy bản sao lưu này. Hãy mở lại trang Máy in.";
pub const BAD_DRIVER: &str = "Không thấy driver đã chọn. Hãy quét lại.";

fn printer_row(state: &AppState, index: Option<usize>) -> Result<PrinterRow, String> {
    let slot = lock(&state.printer);
    let report = slot.as_ref().ok_or(NO_SCAN)?;
    let i = index.ok_or(BAD_PRINTER)?;
    report
        .printers
        .get(i)
        .cloned()
        .ok_or_else(|| BAD_PRINTER.to_string())
}

/// Nút "Gỡ máy in và driver" của một máy in trong kết quả quét.
pub fn preview_remove(
    state: &AppState,
    deps: &DriverDeps,
    index: Option<usize>,
) -> Result<FixPreview, String> {
    let row = printer_row(state, index)?;
    let fix = RemovePrinterFix::new(deps.run.clone(), deps.store.clone(), &row, &stamp())
        .map_err(|e| e.to_string())?;
    Ok(fixes::preview(state, Box::new(fix)))
}

/// Các bản sao lưu đã gỡ xong (mới nhất trước), cho nút "Cài lại từ bản sao lưu".
pub fn backups(deps: &DriverDeps) -> Vec<BackupRecord> {
    deps.store.load().into_iter().filter(|r| r.done).collect()
}

pub fn preview_reinstall(
    state: &AppState,
    deps: &DriverDeps,
    id: &str,
) -> Result<FixPreview, String> {
    if id.is_empty() || id.len() > 20 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BAD_BACKUP.to_string());
    }
    let rec = deps.store.get(id).ok_or(BAD_BACKUP)?;
    let fix = ReinstallFix::new(deps.run.clone(), deps.process.clone(), rec)
        .map_err(|e| e.to_string())?;
    Ok(fixes::preview(state, Box::new(fix)))
}

/// Nút "Cài driver từ file .inf" (đường dẫn từ hộp chọn file; lõi kiểm tra lại).
pub fn preview_install_inf(
    state: &AppState,
    deps: &DriverDeps,
    path: &str,
) -> Result<FixPreview, String> {
    let fix = InstallInfFix::new(
        deps.run.clone(),
        deps.process.clone(),
        std::path::Path::new(path.trim()),
    )
    .map_err(|e| e.to_string())?;
    Ok(fixes::preview(state, Box::new(fix)))
}

/// Nút "Đổi driver": máy in và driver đều chọn theo số thứ tự trong kết quả quét.
pub fn preview_change_driver(
    state: &AppState,
    deps: &DriverDeps,
    index: Option<usize>,
    driver_index: Option<usize>,
) -> Result<FixPreview, String> {
    let row = printer_row(state, index)?;
    let driver = {
        let slot = lock(&state.printer);
        let report = slot.as_ref().ok_or(NO_SCAN)?;
        driver_index
            .and_then(|i| report.drivers.get(i).cloned())
            .ok_or(BAD_DRIVER)?
    };
    let fix = ChangeDriverFix::new(deps.run.clone(), &row, &driver).map_err(|e| e.to_string())?;
    Ok(fixes::preview(state, Box::new(fix)))
}

pub fn vendors() -> &'static [Vendor] {
    VENDORS
}

/// Mở trang tải driver chính hãng (theo số thứ tự trong danh sách cố định).
pub fn open_vendor(index: usize) -> Result<(), String> {
    let v = VENDORS.get(index).ok_or(BAD_KIND)?;
    pctool_core::installer::browser::open_in_browser(v.url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::test_support::{FakeRestorePoints, RecordingSink, TempDir};
    use pctool_core::framework::{CancelToken, Error, SettingsService};
    use pctool_core::system::PowerShellOutput;
    use std::sync::Mutex;

    const SAMPLE: &str = r#"{"spooler":{"status":"Stopped","startType":"Automatic"},
      "printers":[{"name":"HP","driver":"HP U","port":"USB001","status":"Normal","workOffline":true,"isDefault":false}],
      "drivers":["HP U"]}"#;

    struct Fake {
        calls: Mutex<Vec<String>>,
    }

    impl ScriptRunner for Fake {
        fn run(&self, script: &str, cancel: &CancelToken) -> Result<PowerShellOutput, Error> {
            cancel.check()?;
            self.calls.lock().unwrap().push(script.to_string());
            let output = if script == printer::COLLECT_SCRIPT {
                SAMPLE.to_string()
            } else if script.contains("Get-Service -Name Spooler).Status") {
                "Running".to_string()
            } else {
                "OK".to_string()
            };
            Ok(PowerShellOutput {
                exit_code: 0,
                output,
                error: String::new(),
                timed_out: false,
            })
        }
    }

    fn setup(name: &str) -> (TempDir, AppState, Arc<Fake>) {
        let dir = TempDir::new(name);
        let st = AppState::new(
            Arc::new(SettingsService::open(dir.0.join("s.json"))),
            Arc::new(FakeRestorePoints::default()),
        );
        (
            dir,
            st,
            Arc::new(Fake {
                calls: Mutex::new(Vec::new()),
            }),
        )
    }

    fn scan_now(st: &AppState, fake: &Arc<Fake>) -> serde_json::Value {
        let sink = RecordingSink::new();
        let id = start_scan(st, sink.clone(), fake.clone()).unwrap();
        match sink.wait_done(id).last() {
            Some(JobEvent::Done { data: Some(d), .. }) => d.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn scan_keeps_report_and_returns_guides() {
        let (_d, st, fake) = setup("printer-scan");
        let d = scan_now(&st, &fake);
        assert_eq!(d["report"]["printers"][0]["name"], "HP");
        assert_eq!(d["report"]["findings"][0]["suggestion"], "restartSpooler");
        assert!(
            d["report"]["findings"][0]["steps"]
                .as_array()
                .unwrap()
                .len()
                >= 2
        );
        assert!(d["commonErrors"].as_array().unwrap().len() >= 5);
        assert!(d["text"].as_str().unwrap().contains("Print Spooler"));
        assert!(lock(&st.printer).is_some());
    }

    #[test]
    fn printer_fixes_need_scan_and_valid_index() {
        let (_d, st, fake) = setup("printer-fix");
        assert_eq!(
            preview_fix(&st, fake.clone(), "setOnline", Some(0)).unwrap_err(),
            NO_SCAN
        );
        // Không cần chọn máy in.
        assert!(preview_fix(&st, fake.clone(), "restartSpooler", None).is_ok());
        assert!(preview_fix(&st, fake.clone(), "clearQueue", None).is_ok());
        scan_now(&st, &fake);
        assert_eq!(
            preview_fix(&st, fake.clone(), "setOnline", Some(5)).unwrap_err(),
            BAD_PRINTER
        );
        assert_eq!(
            preview_fix(&st, fake.clone(), "setOnline", None).unwrap_err(),
            BAD_PRINTER
        );
        assert_eq!(
            preview_fix(&st, fake.clone(), "xoa", Some(0)).unwrap_err(),
            BAD_KIND
        );
        let p = preview_fix(&st, fake.clone(), "setOnline", Some(0)).unwrap();
        assert!(p.title.contains("\"HP\""), "{}", p.title);
        let p = preview_fix(&st, fake, "setDefault", Some(0)).unwrap();
        assert!(p.title.contains("mặc định"));
    }

    #[test]
    fn clear_queue_preview_points_to_trash() {
        let (_d, st, fake) = setup("printer-queue");
        let p = preview_fix(&st, fake, "clearQueue", None).unwrap();
        assert!(
            p.actions.iter().any(|a| a.contains("hang-doi-in-")),
            "{:?}",
            p.actions
        );
        assert!(!p.undoable);
    }

    #[test]
    fn restart_spooler_runs_through_executor() {
        let (_d, st, fake) = setup("printer-run");
        let p = preview_fix(&st, fake.clone(), "restartSpooler", None).unwrap();
        let sink = RecordingSink::new();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        match sink.wait_done(id).last() {
            Some(JobEvent::Done { outcome, .. }) => assert_eq!(*outcome, "succeeded"),
            other => panic!("{other:?}"),
        }
        assert!(
            fake.calls
                .lock()
                .unwrap()
                .iter()
                .any(|s| s.contains("Restart-Service"))
        );
    }

    #[test]
    fn open_only_known_targets() {
        assert_eq!(open("cmd.exe").unwrap_err(), BAD_KIND);
        #[cfg(not(windows))]
        assert!(open("printers").is_err());
    }

    fn deps(dir: &TempDir, fake: Arc<Fake>) -> DriverDeps {
        DriverDeps {
            run: fake,
            process: Arc::new(pctool_core::system::SystemProcessRunner),
            store: Arc::new(BackupStore::new(
                dir.0.join("printers").join("backups.json"),
            )),
        }
    }

    #[test]
    fn driver_buttons_use_scan_indexes_only() {
        let (d, st, fake) = setup("printer-driver");
        let deps = deps(&d, fake.clone());
        assert_eq!(preview_remove(&st, &deps, Some(0)).unwrap_err(), NO_SCAN);
        scan_now(&st, &fake);
        assert_eq!(
            preview_remove(&st, &deps, Some(9)).unwrap_err(),
            BAD_PRINTER
        );
        let p = preview_remove(&st, &deps, Some(0)).unwrap();
        assert!(p.restore_point);
        assert!(p.actions.iter().any(|a| a.contains("Sao lưu")));
        assert_eq!(
            preview_change_driver(&st, &deps, Some(0), Some(7)).unwrap_err(),
            BAD_DRIVER
        );
        // Driver duy nhất là driver đang dùng: lõi từ chối.
        assert!(preview_change_driver(&st, &deps, Some(0), Some(0)).is_err());
        for bad in ["", "abc", "../x", "1234567890123456789012"] {
            assert_eq!(
                preview_reinstall(&st, &deps, bad).unwrap_err(),
                BAD_BACKUP,
                "{bad}"
            );
        }
        assert_eq!(
            preview_reinstall(&st, &deps, "123").unwrap_err(),
            BAD_BACKUP
        );
        assert!(preview_install_inf(&st, &deps, "C:/khong-co/setup.exe").is_err());
        assert!(backups(&deps).is_empty());
        assert!(open_vendor(999).is_err());
        assert!(vendors().len() >= 5);
    }
}
