//! Test gỡ / cài driver máy in (PowerShell và pnputil giả).

use std::sync::{Arc, Mutex};

use super::driver::*;
use super::report::PrinterRow;
use crate::cleanup::fs_util::test_support::TestDir;
use crate::framework::test_doubles::FakeRestorePoints;
use crate::framework::{CancelToken, Error, Fix, FixExecutor, FixOptions, FixOutcome, FixResult};
use crate::system::test_doubles::FakeProcessRunner;
use crate::system::{PowerShellOutput, ProcessOutput, ScriptRunner};

type Respond = Box<dyn Fn(&str) -> String + Send + Sync>;

struct Ps {
    calls: Mutex<Vec<String>>,
    respond: Respond,
}

impl ScriptRunner for Ps {
    fn run(&self, script: &str, cancel: &CancelToken) -> Result<PowerShellOutput, Error> {
        cancel.check()?;
        self.calls.lock().unwrap().push(script.to_string());
        Ok(PowerShellOutput {
            exit_code: 0,
            output: (self.respond)(script),
            error: String::new(),
            timed_out: false,
        })
    }
}

fn ps(respond: impl Fn(&str) -> String + Send + Sync + 'static) -> Arc<Ps> {
    Arc::new(Ps {
        calls: Mutex::new(Vec::new()),
        respond: Box::new(respond),
    })
}

fn pnp(code: i32, out: &str) -> Arc<FakeProcessRunner> {
    Arc::new(FakeProcessRunner::returning(Ok(ProcessOutput {
        exit_code: code,
        output: out.into(),
        error: String::new(),
        timed_out: false,
    })))
}

const REAL: FixOptions = FixOptions {
    dry_run: false,
    safe_mode: false,
    create_restore_point: true,
};

fn exec(fix: &dyn Fix) -> FixResult {
    FixExecutor::new(Arc::new(FakeRestorePoints::default())).run(
        fix,
        REAL,
        &mut |_| {},
        &CancelToken::new(),
    )
}

fn row(name: &str, driver: &str, port: &str) -> PrinterRow {
    PrinterRow {
        name: name.into(),
        driver: driver.into(),
        port: port.into(),
        status: "Sẵn sàng".into(),
        connection: String::new(),
        is_default: true,
        work_offline: false,
        is_virtual: false,
        jobs: 0,
    }
}

fn store(t: &TestDir) -> Arc<BackupStore> {
    Arc::new(BackupStore::new(
        t.path.join("printers").join("backups.json"),
    ))
}

// ---------------------------------------------------------------- Gỡ

#[test]
fn remove_refuses_inbox_virtual_and_bad_input() {
    let t = TestDir::new("drv-refuse");
    let s = store(&t);
    let r = ps(|_| "OK".into());
    let mut v = row("PDF", "Microsoft Print To PDF", "PORTPROMPT:");
    assert!(
        RemovePrinterFix::new(r.clone(), s.clone(), &v, "1").is_err(),
        "driver Microsoft"
    );
    v.is_virtual = true;
    v.driver = "X".into();
    assert!(
        RemovePrinterFix::new(r.clone(), s.clone(), &v, "1").is_err(),
        "máy in ảo"
    );
    assert!(
        RemovePrinterFix::new(r.clone(), s.clone(), &row("HP", "", "USB001"), "1").is_err(),
        "không driver"
    );
    assert!(
        RemovePrinterFix::new(r.clone(), s.clone(), &row("HP", "HP U", "USB001"), "abc").is_err(),
        "mã lạ"
    );
    assert!(RemovePrinterFix::new(r, s, &row("HP", "HP U", "USB001"), "20261129101500").is_ok());
}

#[test]
fn remove_backs_up_first_and_records() {
    let t = TestDir::new("drv-remove");
    let s = store(&t);
    let r = ps(|sc| {
        if sc.contains("'still'") {
            "gone".into()
        } else {
            "OK|store|C:\\b\\hp.inf".into()
        }
    });
    let fix = RemovePrinterFix::new(
        r.clone(),
        s.clone(),
        &row("HP LaserJet", "HP Universal", "IP_1.2.3.4"),
        "20261129101500",
    )
    .unwrap();
    assert!(fix.requires_restore_point());
    let a = fix.actions();
    assert!(a[1].contains("Sao lưu"), "{a:?}");
    assert!(
        a.iter().position(|x| x.contains("Sao lưu"))
            < a.iter().position(|x| x.contains("Xóa máy in"))
    );
    let script = fix.script();
    assert!(
        script.find("Copy-Item").unwrap() < script.find("Remove-Printer ").unwrap(),
        "sao lưu trước khi gỡ"
    );
    assert!(!script.contains("HP LaserJet"), "tên đi qua Base64");
    let res = exec(&fix);
    assert_eq!(res.outcome, FixOutcome::Succeeded, "{res:?}");
    let rec = s.get("20261129101500").unwrap();
    assert!(rec.done && rec.was_default && !rec.shared);
    assert_eq!(rec.inf, "C:\\b\\hp.inf");
    assert_eq!(rec.driver, "HP Universal");
}

#[test]
fn remove_failure_leaves_no_record() {
    let t = TestDir::new("drv-remove-fail");
    let s = store(&t);
    let r = ps(|_| "FAILED:Không tìm thấy gói driver để sao lưu nên KHÔNG gỡ".into());
    let fix = RemovePrinterFix::new(r, s.clone(), &row("HP", "HP U", "USB001"), "20261129101500")
        .unwrap();
    let res = exec(&fix);
    assert_eq!(res.outcome, FixOutcome::Failed);
    assert!(res.message.contains("KHÔNG gỡ"));
    assert!(s.load().is_empty());
}

#[test]
fn shared_printer_only_removes_connection() {
    let t = TestDir::new("drv-shared");
    let s = store(&t);
    let r = ps(|sc| {
        if sc.contains("'still'") {
            "gone".into()
        } else {
            "OK|printer|".into()
        }
    });
    let fix = RemovePrinterFix::new(
        r,
        s.clone(),
        &row(
            "\\\\KETOAN\\Epson",
            "Microsoft enhanced",
            "\\\\KETOAN\\Epson",
        ),
        "20261129101500",
    )
    .unwrap();
    assert!(fix.title().contains("chia sẻ"));
    assert!(
        fix.actions()
            .iter()
            .any(|a| a.contains("không đụng driver"))
    );
    assert!(fix.script().contains("$shared = $true"));
    assert_eq!(exec(&fix).message, "Đã xóa kết nối máy in chia sẻ.");
    assert!(s.get("20261129101500").unwrap().shared);
}

// ---------------------------------------------------------------- Cài lại

fn record(t: &TestDir) -> BackupRecord {
    let inf = t.path.join("hp.inf");
    std::fs::write(&inf, b"[Version]").unwrap();
    BackupRecord {
        id: "20261129101500".into(),
        printer: "HP".into(),
        driver: "HP U".into(),
        port: "USB001".into(),
        was_default: true,
        shared: false,
        inf: inf.to_string_lossy().into_owned(),
        done: true,
    }
}

#[test]
fn reinstall_adds_package_with_arg_list_then_recreates_printer() {
    let t = TestDir::new("drv-reinstall");
    let r = ps(|sc| {
        if sc.contains("'missing'") {
            "ok".into()
        } else {
            "OK".into()
        }
    });
    let p = pnp(0, "Driver package added successfully.");
    let rec = record(&t);
    let fix = ReinstallFix::new(r.clone(), p.clone(), rec.clone()).unwrap();
    let res = exec(&fix);
    assert_eq!(res.outcome, FixOutcome::Succeeded, "{res:?}");
    let calls = p.calls();
    assert!(calls[0].program.to_lowercase().ends_with("pnputil.exe"));
    assert_eq!(
        calls[0].args,
        vec![
            "/add-driver".to_string(),
            rec.inf.clone(),
            "/install".into()
        ]
    );
    assert!(fix.script().contains("$wasDefault = $true"));
}

#[test]
fn reinstall_stops_when_pnputil_refuses() {
    let t = TestDir::new("drv-reinstall-bad");
    let r = ps(|_| "OK".into());
    let res = exec(&ReinstallFix::new(r.clone(), pnp(1, "signature"), record(&t)).unwrap());
    assert_eq!(res.outcome, FixOutcome::Failed);
    assert!(res.message.contains("chữ ký"), "{}", res.message);
    assert!(
        r.calls.lock().unwrap().is_empty(),
        "không tạo máy in khi driver chưa vào"
    );
}

#[test]
fn reinstall_refuses_unfinished_or_missing_backup() {
    let t = TestDir::new("drv-reinstall-refuse");
    let r = ps(|_| "OK".into());
    let mut rec = record(&t);
    rec.done = false;
    assert!(ReinstallFix::new(r.clone(), pnp(0, ""), rec.clone()).is_err());
    rec.done = true;
    rec.inf = t.path.join("khong-co.inf").to_string_lossy().into_owned();
    assert!(ReinstallFix::new(r, pnp(0, ""), rec).is_err());
}

// ---------------------------------------------------------------- Cài từ .inf

#[test]
fn install_inf_checks_file() {
    let t = TestDir::new("drv-inf");
    let r = ps(|_| "ok".into());
    let p = pnp(0, "");
    let exe = t.path.join("setup.exe");
    std::fs::write(&exe, b"MZ").unwrap();
    assert!(
        InstallInfFix::new(r.clone(), p.clone(), &exe).is_err(),
        ".exe"
    );
    assert!(
        InstallInfFix::new(r.clone(), p.clone(), &t.path.join("x.inf")).is_err(),
        "không có file"
    );
    assert!(
        InstallInfFix::new(r.clone(), p.clone(), std::path::Path::new("x.inf")).is_err(),
        "đường dẫn tương đối"
    );
    let empty = t.path.join("rong.inf");
    std::fs::write(&empty, b"").unwrap();
    assert!(
        InstallInfFix::new(r.clone(), p.clone(), &empty).is_err(),
        "rỗng"
    );
    std::fs::create_dir_all(t.path.join("thu-muc.inf")).unwrap();
    assert!(
        InstallInfFix::new(r.clone(), p.clone(), &t.path.join("thu-muc.inf")).is_err(),
        "thư mục"
    );

    let inf = t.path.join("HP Driver.INF");
    std::fs::write(&inf, b"[Version]").unwrap();
    let fix = InstallInfFix::new(r, p.clone(), &inf).unwrap();
    assert!(fix.requires_restore_point() && !fix.is_undoable());
    assert!(fix.actions().iter().any(|a| a.contains("chữ ký")));
    assert!(
        !fix.verify_script().contains("hp driver.inf"),
        "tên file đi qua Base64"
    );
    let res = exec(&fix);
    assert_eq!(res.outcome, FixOutcome::Succeeded, "{res:?}");
    assert_eq!(p.calls()[0].args[0], "/add-driver");
    assert_eq!(p.calls()[0].args[1], inf.to_string_lossy());
}

#[test]
fn install_inf_reports_reboot_and_refusal() {
    let t = TestDir::new("drv-inf-codes");
    let inf = t.path.join("a.inf");
    std::fs::write(&inf, b"[Version]").unwrap();
    let r = ps(|_| "ok".into());
    let res = exec(&InstallInfFix::new(r.clone(), pnp(3010, ""), &inf).unwrap());
    assert_eq!(res.outcome, FixOutcome::Succeeded);
    assert!(res.message.contains("khởi động lại"));
    let res = exec(&InstallInfFix::new(r, pnp(5, "Access is denied"), &inf).unwrap());
    assert_eq!(res.outcome, FixOutcome::Failed);
    assert!(res.message.contains("mã 5"));
}

// ---------------------------------------------------------------- Đổi driver

#[test]
fn change_driver_runs_and_verifies() {
    let r = ps(|sc| {
        if sc.contains(").DriverName") {
            "HP Mới\r\n".into()
        } else {
            "OK".into()
        }
    });
    assert!(
        ChangeDriverFix::new(r.clone(), &row("HP", "HP Mới", "USB001"), "hp mới").is_err(),
        "cùng driver"
    );
    let fix =
        ChangeDriverFix::new(r, &row("HP", "Generic / Text Only", "USB001"), "HP Mới").unwrap();
    assert!(fix.actions()[1].contains("Generic"), "nói cách quay lại");
    assert_eq!(exec(&fix).outcome, FixOutcome::Succeeded);
}

// ---------------------------------------------------------------- Khác

#[test]
fn backup_store_keeps_newest_first_and_limits() {
    let t = TestDir::new("drv-store");
    let s = store(&t);
    let mut rec = record(&t);
    for i in 0..(MAX_BACKUPS + 5) {
        rec.id = format!("{i}");
        s.put(rec.clone()).unwrap();
    }
    let list = s.load();
    assert_eq!(list.len(), MAX_BACKUPS);
    assert_eq!(list[0].id, format!("{}", MAX_BACKUPS + 4));
    s.remove(&list[0].id).unwrap();
    assert_eq!(s.load().len(), MAX_BACKUPS - 1);
    assert!(s.backup_dir("1").ends_with("driver-1"));
}

#[test]
fn vendors_are_fixed_https_links() {
    assert!(VENDORS.len() >= 5);
    for v in VENDORS {
        assert!(
            v.url.starts_with("https://") && !v.url.contains(char::is_whitespace),
            "{}",
            v.url
        );
        assert!(
            crate::installer::entry::validate_url(Some(v.url)).is_none(),
            "{}",
            v.url
        );
    }
}

#[test]
fn inbox_and_shared_detection() {
    assert!(is_inbox_driver("Microsoft Print To PDF"));
    assert!(is_inbox_driver("  microsoft IPP Class Driver"));
    assert!(!is_inbox_driver("HP Universal Printing PCL 6"));
    assert!(is_shared_connection("\\\\KETOAN\\Epson"));
    assert!(!is_shared_connection("USB001"));
}

/// Chỉ chạy trên Windows (CI): PowerShell thật đọc cú pháp các đoạn lệnh gỡ / cài driver.
#[cfg(windows)]
#[test]
fn driver_scripts_parse_in_real_powershell() {
    use crate::system::PowerShellRunner;
    let real = PowerShellRunner::new(std::time::Duration::from_secs(120));
    let parse = |name: &str, script: &str| {
        let check = format!(
            "$e = $null; $t = $null\n$s = [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String('{}'))\n[void][System.Management.Automation.Language.Parser]::ParseInput($s, [ref]$t, [ref]$e)\n'ERR=' + $e.Count\n$e | ForEach-Object {{ $_.ToString() }}",
            PowerShellRunner::encode(script)
        );
        let r = real.run(&check, &CancelToken::new()).unwrap();
        assert!(
            r.output.contains("ERR=0"),
            "{name}: {}\n{}",
            r.output,
            r.error
        );
    };
    let t = TestDir::new("drv-parse");
    let s = store(&t);
    let r = ps(|_| String::new());
    let rm = RemovePrinterFix::new(
        r.clone(),
        s,
        &row("HP 'x'", "HP U", "USB001"),
        "20261129101500",
    )
    .unwrap();
    parse("go", &rm.script());
    parse("go-kiem", &rm.verify_script());
    let re = ReinstallFix::new(r.clone(), pnp(0, ""), record(&t)).unwrap();
    parse("cai-lai", &re.script());
    let inf = t.path.join("a.inf");
    std::fs::write(&inf, b"[Version]").unwrap();
    parse(
        "inf-kiem",
        &InstallInfFix::new(r.clone(), pnp(0, ""), &inf)
            .unwrap()
            .verify_script(),
    );
    let ch = ChangeDriverFix::new(r, &row("HP", "A", "USB001"), "B").unwrap();
    parse("doi", &ch.script());
    parse("doi-kiem", &ch.verify_script());
}
