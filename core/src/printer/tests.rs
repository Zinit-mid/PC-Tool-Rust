//! Test chuyển từ PCTool.Tests/Printer/PrinterFrameworkTests.cs + test đọc kết quả quét.

use std::sync::{Arc, Mutex};

use super::*;
use crate::framework::test_doubles::FakeRestorePoints;
use crate::framework::{FixExecutor, FixOptions, FixOutcome, FixResult};
use crate::system::PowerShellOutput;

type Respond = Box<dyn Fn(&str) -> PowerShellOutput + Send + Sync>;

struct Runner {
    calls: Mutex<Vec<String>>,
    respond: Respond,
}

impl ScriptRunner for Runner {
    fn run(&self, script: &str, cancel: &CancelToken) -> Result<PowerShellOutput, Error> {
        cancel.check()?;
        self.calls.lock().unwrap().push(script.to_string());
        Ok((self.respond)(script))
    }
}

fn out(code: i32, output: &str, error: &str) -> PowerShellOutput {
    PowerShellOutput {
        exit_code: code,
        output: output.into(),
        error: error.into(),
        timed_out: false,
    }
}

fn runner(respond: impl Fn(&str) -> PowerShellOutput + Send + Sync + 'static) -> Arc<Runner> {
    Arc::new(Runner {
        calls: Mutex::new(Vec::new()),
        respond: Box::new(respond),
    })
}

const REAL: FixOptions = FixOptions {
    dry_run: false,
    safe_mode: false,
    create_restore_point: true,
};

fn exec(fix: &dyn Fix, options: FixOptions) -> FixResult {
    FixExecutor::new(Arc::new(FakeRestorePoints::default())).run(
        fix,
        options,
        &mut |_| {},
        &CancelToken::new(),
    )
}

fn dest() -> PathBuf {
    queue_trash_dir("20261129101500")
}

// ---------------------------------------------------------------- Khởi động lại Spooler

#[test]
fn restart_spooler_dry_run_runs_nothing() {
    let r = runner(|_| out(0, "", ""));
    let res = exec(
        &RestartSpoolerFix::new(r.clone()),
        FixOptions {
            dry_run: true,
            ..REAL
        },
    );
    assert_eq!(res.outcome, FixOutcome::Simulated);
    assert!(r.calls.lock().unwrap().is_empty());
}

#[test]
fn restart_spooler_safe_mode_blocked() {
    let r = runner(|_| out(0, "", ""));
    let res = exec(
        &RestartSpoolerFix::new(r.clone()),
        FixOptions {
            safe_mode: true,
            ..REAL
        },
    );
    assert_eq!(res.outcome, FixOutcome::Blocked);
    assert!(r.calls.lock().unwrap().is_empty());
}

#[test]
fn restart_spooler_success_verifies_running() {
    let r = runner(|s| {
        if s == RestartSpoolerFix::STATUS_SCRIPT {
            out(0, "Running\r\n", "")
        } else {
            out(0, "", "")
        }
    });
    let res = exec(&RestartSpoolerFix::new(r.clone()), REAL);
    assert_eq!(res.outcome, FixOutcome::Succeeded, "{res:?}");
    let calls = r.calls.lock().unwrap();
    assert!(
        calls[0].contains("-StartupType Automatic"),
        "đặt tự khởi động trước khi bật"
    );
}

#[test]
fn restart_spooler_still_stopped_is_still_present() {
    let r = runner(|s| {
        if s == RestartSpoolerFix::STATUS_SCRIPT {
            out(0, "Stopped", "")
        } else {
            out(0, "", "")
        }
    });
    assert_eq!(
        exec(&RestartSpoolerFix::new(r), REAL).outcome,
        FixOutcome::StillPresent
    );
}

#[test]
fn restart_spooler_command_fails_with_reason() {
    let r = runner(|_| out(1, "", "Access denied"));
    let res = exec(&RestartSpoolerFix::new(r), REAL);
    assert_eq!(res.outcome, FixOutcome::Failed);
    assert!(res.message.contains("Access denied"), "{}", res.message);
}

// ---------------------------------------------------------------- Dọn hàng đợi

#[test]
fn clear_queue_reports_count_and_verifies_empty_and_running() {
    let r = runner(|s| {
        if s == ClearQueueFix::VERIFY_SCRIPT {
            out(0, "Running:0", "")
        } else {
            out(0, "3", "")
        }
    });
    let res = exec(&ClearQueueFix::new(r, dest()), REAL);
    assert_eq!(res.outcome, FixOutcome::Succeeded, "{res:?}");
    assert!(res.message.contains("3 file"), "{}", res.message);
}

#[test]
fn clear_queue_not_really_cleared_is_still_present() {
    for verify in ["Running:2", "Stopped:0", "rác"] {
        let v = verify.to_string();
        let r = runner(move |s| {
            if s == ClearQueueFix::VERIFY_SCRIPT {
                out(0, &v, "")
            } else {
                out(0, "1", "")
            }
        });
        assert_eq!(
            exec(&ClearQueueFix::new(r, dest()), REAL).outcome,
            FixOutcome::StillPresent,
            "{verify}"
        );
    }
}

#[test]
fn clear_queue_failure_is_reported() {
    let r = runner(|_| out(0, "FAILED:Không tắt được dịch vụ", ""));
    let res = exec(&ClearQueueFix::new(r, dest()), REAL);
    assert_eq!(res.outcome, FixOutcome::Failed);
    assert!(res.message.contains("Không tắt được"));
}

#[test]
fn clear_queue_warns_moves_not_deletes_and_is_not_undoable() {
    let r = runner(|_| out(0, "", ""));
    let fix = ClearQueueFix::new(r, dest());
    assert!(fix.actions().iter().any(|a| a.contains("TOÀN BỘ")));
    assert!(!fix.is_undoable());
    let script = fix.script();
    assert!(script.contains("Move-Item"));
    assert!(
        !script.contains("Remove-Item"),
        "không xóa thẳng (quy tắc 7)"
    );
    // Đường dẫn đi dưới dạng Base64, không nằm thô trong câu lệnh.
    assert!(!script.contains("hang-doi-in-20261129101500"));
    assert!(script.contains("FromBase64String"));
    assert!(
        dest().ends_with("trash/hang-doi-in-20261129101500")
            || dest().ends_with("trash\\hang-doi-in-20261129101500")
    );
}

// ---------------------------------------------------------------- Bỏ Offline / mặc định

#[test]
fn printer_setting_rejects_bad_names() {
    let r = runner(|_| out(0, "OK", ""));
    for bad in ["", "   ", "a\nb", &"x".repeat(MAX_PRINTER_NAME + 1)] {
        assert!(
            PrinterSettingFix::set_online(r.clone(), bad).is_err(),
            "{bad:?}"
        );
        assert!(
            PrinterSettingFix::set_default(r.clone(), bad).is_err(),
            "{bad:?}"
        );
    }
}

#[test]
fn printer_name_never_inlined_in_script() {
    let r = runner(|_| out(0, "OK", ""));
    let evil = "HP'; Remove-Item C:\\ -Recurse; '";
    let fix = PrinterSettingFix::set_online(r, evil).unwrap();
    assert!(!fix.script().contains("Remove-Item"));
    assert!(!fix.verify_script().contains("Remove-Item"));
    assert!(
        fix.title().contains(evil),
        "tên vẫn hiện đúng trong hộp xác nhận"
    );
}

#[test]
fn set_online_and_default_run_and_verify() {
    let r = runner(|s| {
        if s.contains("$p.WorkOffline)") {
            out(0, "online\r\ndefault\r\n", "")
        } else {
            out(0, "OK", "")
        }
    });
    let res = exec(
        &PrinterSettingFix::set_online(r.clone(), "HP LaserJet").unwrap(),
        REAL,
    );
    assert_eq!(res.outcome, FixOutcome::Succeeded, "{res:?}");
    let res = exec(
        &PrinterSettingFix::set_default(r, "HP LaserJet").unwrap(),
        REAL,
    );
    assert_eq!(res.outcome, FixOutcome::Succeeded, "{res:?}");

    let r = runner(|s| {
        if s.contains("$p.WorkOffline)") {
            out(0, "offline\nnotdefault", "")
        } else {
            out(0, "OK", "")
        }
    });
    let res = exec(&PrinterSettingFix::set_online(r, "HP").unwrap(), REAL);
    assert_eq!(res.outcome, FixOutcome::StillPresent);

    let r = runner(|_| out(0, "FAILED:Không thấy máy in này nữa, hãy quét lại.", ""));
    let res = exec(&PrinterSettingFix::set_default(r, "HP").unwrap(), REAL);
    assert_eq!(res.outcome, FixOutcome::Failed);
    assert!(res.message.contains("quét lại"));
}

// ---------------------------------------------------------------- Đổi sang Finding

fn finding(level: Level, code: &str, printer: &str, problem: &str) -> PrinterFinding {
    PrinterFinding {
        level,
        code: code.into(),
        printer: printer.into(),
        printer_index: None,
        problem: problem.into(),
        advice: "gợi ý".into(),
        steps: vec![],
        suggestion: None,
    }
}

#[test]
fn mapper_converts_levels_attaches_fixes_by_code_skips_ok() {
    let report = PrinterReport {
        findings: vec![
            finding(
                Level::Error,
                codes::SPOOLER_STOPPED,
                "",
                "Spooler không chạy",
            ),
            finding(Level::Warn, codes::QUEUE_STUCK, "HP", "Lệnh in kẹt"),
            finding(Level::Warn, codes::DRIVER_GENERIC, "HP", "Driver chung"),
            finding(Level::Ok, codes::ALL_OK, "", "Mọi thứ ổn"),
        ],
        ..Default::default()
    };
    let r = runner(|_| out(0, "", ""));
    let (r1, r2) = (r.clone(), r.clone());
    let list = to_findings(
        &report,
        &move || Box::new(RestartSpoolerFix::new(r1.clone())),
        &move || Box::new(ClearQueueFix::new(r2.clone(), dest())),
    );
    assert_eq!(list.len(), 3);
    assert_eq!(list[0].severity, Severity::Critical);
    assert_eq!(list[0].fixes.len(), 1);
    assert!(list[0].fixes[0].title().contains("Spooler"));
    assert_eq!(list[1].title, "HP: Lệnh in kẹt");
    assert_eq!(list[1].fixes[0].title(), "Dọn hàng đợi in kẹt");
    assert!(list[2].fixes.is_empty());
    let mut ids: Vec<_> = list.iter().map(|f| f.id.clone()).collect();
    ids.dedup();
    assert_eq!(ids.len(), 3, "mã không trùng");
}

#[test]
fn check_uses_diagnosis_and_mapper() {
    let r = runner(|_| out(0, "", ""));
    let check = PrinterCheck::with_diagnose(
        r,
        || "20261129101500".into(),
        |_| {
            Ok(PrinterReport {
                findings: vec![finding(Level::Error, codes::SPOOLER_STOPPED, "", "x")],
                ..Default::default()
            })
        },
    );
    let list = check.run(&CancelToken::new()).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].fixes.len(), 1);
}

// ---------------------------------------------------------------- Đọc kết quả quét

const SAMPLE: &str = r#"{
 "spooler": {"status":"Running","startType":"Automatic"},
 "printers": [
   {"name":"Microsoft Print to PDF","driver":"Microsoft Print To PDF","port":"PORTPROMPT:","status":"Normal","workOffline":false,"isDefault":false},
   {"name":"HP LaserJet","driver":"HP Universal","port":"IP_192.168.1.50","status":"Normal","workOffline":true,"isDefault":true},
   {"name":"Canon USB","driver":"Canon LBP2900","port":"USB001","status":"PaperJam","workOffline":false,"isDefault":false},
   {"name":"Máy chia sẻ","driver":"Generic / Text Only","port":"\\\\KETOAN\\Epson","status":"Normal","workOffline":false,"isDefault":false},
   {"name":"Brother","driver":"Brother Old","port":"IP_10.0.0.9","status":"Offline","workOffline":false,"isDefault":false}
 ],
 "ports": [
   {"name":"IP_192.168.1.50","host":"192.168.1.50","portNumber":9100},
   {"name":"IP_10.0.0.9","host":"10.0.0.9","portNumber":0}
 ],
 "drivers": ["Microsoft Print To PDF","HP Universal","Canon LBP2900","Generic / Text Only"],
 "jobs": [
   {"printer":"HP LaserJet","id":1,"doc":"Hoa don.pdf","status":"Error, Printing"},
   {"printer":"Canon USB","id":2,"doc":"a.docx","status":"Normal"}
 ],
 "probes": [
   {"host":"192.168.1.50","port":9100,"ping":true,"tcp":true},
   {"host":"KETOAN","port":445,"ping":true,"tcp":false},
   {"host":"10.0.0.9","port":9100,"ping":false,"tcp":false}
 ],
 "pnp": {"name":"Canon LBP2900","status":"Error","problem":"CM_PROB_FAILED_INSTALL"},
 "events": [{"time":"28/11 09:00","id":808,"msg":"The print spooler failed to load a plug-in module 0x0000011b"}]
}"#;

fn has(rep: &PrinterReport, code: &str, printer: &str) -> Option<PrinterFinding> {
    rep.findings
        .iter()
        .find(|f| f.code == code && f.printer == printer)
        .cloned()
}

#[test]
fn parse_sample_finds_each_problem() {
    let rep = parse(SAMPLE).unwrap();
    assert!(rep.spooler_running);
    assert_eq!(rep.printers.len(), 5);
    assert!(rep.printers[0].is_virtual);
    assert!(rep.printers[1].is_default);
    assert!(rep.has_stuck_jobs);

    let off = has(&rep, codes::OFFLINE_FLAG, "HP LaserJet").unwrap();
    assert_eq!(off.suggestion, Some(Suggestion::SetOnline));
    assert_eq!(off.printer_index, Some(1));
    assert!(!off.steps.is_empty(), "có hướng dẫn từng bước");
    assert_eq!(
        has(&rep, codes::QUEUE_STUCK, "HP LaserJet")
            .unwrap()
            .suggestion,
        Some(Suggestion::ClearQueue)
    );
    assert!(rep.printers[1].connection.starts_with("Kết nối được"));

    assert_eq!(
        has(&rep, codes::STATUS, "Canon USB").unwrap().level,
        Level::Error
    );
    assert!(has(&rep, codes::USB, "Canon USB").is_some());
    assert_eq!(rep.printers[2].jobs, 1);

    assert!(has(&rep, codes::DRIVER_GENERIC, "Máy chia sẻ").is_some());
    assert!(has(&rep, codes::PORT_CLOSED, "Máy chia sẻ").is_some());

    assert!(has(&rep, codes::DRIVER_GONE, "Brother").is_some());
    assert!(has(&rep, codes::NET_UNREACHABLE, "Brother").is_some());

    let pnp = has(&rep, codes::PNP, "Canon LBP2900").unwrap();
    assert_eq!(pnp.suggestion, Some(Suggestion::OpenDeviceManager));
    let ev = rep
        .findings
        .iter()
        .find(|f| f.code == codes::EVENTS)
        .unwrap();
    assert!(ev.problem.contains("0x0000011b"), "{}", ev.problem);

    // Máy in ảo không bị báo lỗi.
    assert!(
        rep.findings
            .iter()
            .all(|f| f.printer != "Microsoft Print to PDF")
    );
    // Lỗi nặng lên trước.
    let levels: Vec<Level> = rep.findings.iter().map(|f| f.level).collect();
    let mut sorted = levels.clone();
    sorted.sort();
    assert_eq!(levels, sorted);
    assert!(
        rep.to_text("29/11/2026 10:00")
            .contains("HP LaserJet (mặc định)")
    );
}

#[test]
fn parse_spooler_stopped_and_single_objects() {
    let rep = parse(r#"{"spooler":{"status":"Stopped","startType":"Disabled"},"printers":{"name":"X","driver":"","port":"USB001","status":"Normal"},"drivers":"Y"}"#).unwrap();
    assert!(!rep.spooler_running);
    let sp = has(&rep, codes::SPOOLER_STOPPED, "").unwrap();
    assert_eq!(sp.level, Level::Error);
    assert!(sp.problem.contains("tắt hẳn"));
    assert_eq!(sp.suggestion, Some(Suggestion::RestartSpooler));
    assert!(
        has(&rep, codes::DRIVER_MISSING, "X").is_some(),
        "mảng 1 phần tử bị PowerShell thu gọn"
    );
}

#[test]
fn parse_all_ok_and_no_printer() {
    let rep = parse(r#"{"spooler":{"status":"Running","startType":"Automatic"},"printers":[{"name":"P","driver":"D","port":"USB001","status":"Normal"}],"drivers":["D"]}"#).unwrap();
    assert_eq!(rep.findings.len(), 1);
    assert_eq!(rep.findings[0].level, Level::Ok);

    let rep =
        parse(r#"{"spooler":{"status":"Running","startType":"Automatic"},"printers":[]}"#).unwrap();
    assert!(has(&rep, codes::NO_PRINTER, "").is_some());
}

#[test]
fn parse_rejects_garbage_and_clips_text() {
    assert!(parse("không phải json").is_err());
    assert!(parse("[1,2]").is_err());
    let long = "x".repeat(5000);
    let json = format!(
        r#"{{"spooler":{{"status":"Running"}},"printers":[{{"name":"{long}\u0007","driver":"D","port":"USB001","status":"Normal"}}],"drivers":["D"]}}"#
    );
    let rep = parse(&json).unwrap();
    assert!(rep.printers[0].name.chars().count() <= 301);
    assert!(!rep.printers[0].name.contains('\u{7}'));
}

#[test]
fn scan_reports_empty_output_as_error() {
    let r = runner(|_| out(1, "", "Get-Printer: not recognized"));
    let e = scan(r.as_ref(), &CancelToken::new()).unwrap_err();
    assert!(e.to_string().contains("not recognized"));
    let r = runner(|_| out(0, SAMPLE, ""));
    assert_eq!(
        scan(r.as_ref(), &CancelToken::new())
            .unwrap()
            .printers
            .len(),
        5
    );
}

#[test]
fn collect_script_is_read_only() {
    for bad in [
        "Remove-",
        "Set-",
        "Stop-Service",
        "Restart-Service",
        "Add-Printer",
        "reg ",
        "New-ItemProperty",
    ] {
        assert!(!COLLECT_SCRIPT.contains(bad), "{bad}");
    }
}

/// Chỉ chạy trên Windows (CI): PowerShell thật đọc cú pháp mọi đoạn lệnh, và chạy thật đoạn quét
/// (chỉ đọc) để chắc kết quả đọc được.
#[cfg(windows)]
mod real {
    use super::*;
    use crate::system::PowerShellRunner;
    use std::time::Duration;

    fn ps() -> PowerShellRunner {
        PowerShellRunner::new(Duration::from_secs(180))
    }

    fn assert_parses(name: &str, script: &str) {
        let check = format!(
            "$e = $null; $t = $null\n$s = [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String('{}'))\n[void][System.Management.Automation.Language.Parser]::ParseInput($s, [ref]$t, [ref]$e)\n'ERR=' + $e.Count\n$e | ForEach-Object {{ $_.ToString() }}",
            PowerShellRunner::encode(script)
        );
        let r = ps().run(&check, &CancelToken::new()).unwrap();
        assert!(
            r.output.contains("ERR=0"),
            "{name}: {}\n{}",
            r.output,
            r.error
        );
    }

    #[test]
    fn printer_scripts_parse_in_real_powershell() {
        let r: Arc<dyn ScriptRunner> = Arc::new(ps());
        assert_parses("quet", COLLECT_SCRIPT);
        assert_parses("spooler", RestartSpoolerFix::SCRIPT);
        assert_parses("spooler-status", RestartSpoolerFix::STATUS_SCRIPT);
        let q = ClearQueueFix::new(r.clone(), dest());
        assert_parses("hang-doi", &q.script());
        assert_parses("hang-doi-kiem", ClearQueueFix::VERIFY_SCRIPT);
        for f in [
            PrinterSettingFix::set_online(r.clone(), "HP 'x' \"y\"").unwrap(),
            PrinterSettingFix::set_default(r, "Máy in").unwrap(),
        ] {
            assert_parses(f.title(), &f.script());
            assert_parses(f.title(), &f.verify_script());
        }
    }

    #[test]
    fn real_scan_returns_readable_report() {
        let rep = scan(&ps(), &CancelToken::new()).expect("quét máy in trên máy CI");
        assert!(!rep.spooler_text.is_empty());
        assert!(!rep.findings.is_empty());
        eprintln!("{}", rep.to_text("CI"));
    }
}
