//! Liệt kê tiến trình đang chạy, đánh dấu đáng ngờ / ngốn RAM, và dừng tiến trình đã chọn.
//! Có DANH SÁCH BẢO VỆ cố định: tiến trình hệ thống, Windows Defender và chính Tool PC
//! không bao giờ được liệt vào danh sách dừng, kể cả khi giao diện gửi lên.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::framework::{CancelToken, Error, Fix, FixResult};
use crate::system::ScriptRunner;

/// Tên tiến trình (không phân biệt hoa thường, không có .exe) không bao giờ được dừng.
pub const PROTECTED_NAMES: &[&str] = &[
    "system",
    "idle",
    "registry",
    "memory compression",
    "smss",
    "csrss",
    "wininit",
    "winlogon",
    "services",
    "lsass",
    "lsaiso",
    "svchost",
    "dwm",
    "explorer",
    "fontdrvhost",
    "sihost",
    "taskhostw",
    "ctfmon",
    "spoolsv",
    "msmpeng",
    "nissrv",
    "securityhealthservice",
    "securityhealthsystray",
    "searchindexer",
    "runtimebroker",
    "audiodg",
    "conhost",
    "wudfhost",
    "dllhost",
    "tool-pc",
    "pctool",
    "pctool-core",
    "msedgewebview2",
];

/// RAM từ mức này (MB) trở lên bị đánh dấu "ngốn RAM".
pub const HEAVY_RAM_MB: u64 = 800;

pub const LIST_SCRIPT: &str = "$ErrorActionPreference = 'SilentlyContinue'\n\
Get-Process | ForEach-Object { \"{0}|{1}|{2}|{3}|{4}\" -f $_.Id, ($_.ProcessName -replace '\\|','_'), [int64]($_.WorkingSet64 / 1MB), [int64]$_.CPU, $_.Path }\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Risk {
    Protected,
    Suspicious,
    Heavy,
    Normal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcInfo {
    pub pid: u32,
    pub name: String,
    pub ram_mb: u64,
    pub cpu_seconds: u64,
    pub path: String,
    pub risk: Risk,
    pub reason: String,
}

/// Giao diện gửi lên: chỉ PID + tên để đối chiếu lại lúc dừng.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProcRef {
    pub pid: u32,
    pub name: String,
}

pub fn is_protected_name(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    PROTECTED_NAMES.contains(&n.as_str())
}

fn in_windows_dir(path_lc: &str) -> bool {
    let b = path_lc.as_bytes();
    b.len() > 11 && b[1] == b':' && path_lc[2..].starts_with("\\windows\\")
}

/// Phân loại một tiến trình.
pub fn classify(name: &str, path: &str, ram_mb: u64) -> (Risk, String) {
    let p = path.to_lowercase();
    if is_protected_name(name)
        || in_windows_dir(&p)
        || p.contains("\\windows defender\\")
        || p.contains("\\windows\\system32\\")
    {
        return (
            Risk::Protected,
            "Tiến trình hệ thống / bảo mật, được bảo vệ".into(),
        );
    }
    const ODD: &[(&str, &str)] = &[
        ("\\appdata\\local\\temp\\", "chạy từ thư mục Temp"),
        ("\\temp\\", "chạy từ thư mục Temp"),
        ("\\appdata\\roaming\\", "chạy từ AppData\\Roaming"),
        ("\\users\\public\\", "chạy từ thư mục Public"),
        ("\\programdata\\", "chạy từ ProgramData"),
        ("\\$recycle.bin\\", "chạy từ Thùng rác"),
    ];
    if let Some((_, why)) = ODD.iter().find(|(k, _)| p.contains(k)) {
        return (Risk::Suspicious, format!("Đáng ngờ: {why}"));
    }
    if ram_mb >= HEAVY_RAM_MB {
        return (Risk::Heavy, format!("Dùng nhiều RAM ({ram_mb} MB)"));
    }
    (Risk::Normal, String::new())
}

pub fn parse_list(output: &str) -> Vec<ProcInfo> {
    let mut v = Vec::new();
    for line in output.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let mut f = line.splitn(5, '|');
        let (Some(pid), Some(name), Some(ram), Some(cpu)) =
            (f.next(), f.next(), f.next(), f.next())
        else {
            continue;
        };
        let (Ok(pid), Ok(ram_mb)) = (pid.parse::<u32>(), ram.parse::<u64>()) else {
            continue;
        };
        let path = f.next().unwrap_or("").trim().to_string();
        let (risk, reason) = classify(name, &path, ram_mb);
        v.push(ProcInfo {
            pid,
            name: name.to_string(),
            ram_mb,
            cpu_seconds: cpu.parse().unwrap_or(0),
            path,
            risk,
            reason,
        });
    }
    v.sort_by(|a, b| {
        let rank = |r: Risk| match r {
            Risk::Suspicious => 0,
            Risk::Heavy => 1,
            Risk::Normal => 2,
            Risk::Protected => 3,
        };
        rank(a.risk)
            .cmp(&rank(b.risk))
            .then(b.ram_mb.cmp(&a.ram_mb))
            .then(a.name.cmp(&b.name))
    });
    v.truncate(400);
    v
}

pub fn scan(run: &dyn ScriptRunner, cancel: &CancelToken) -> Result<Vec<ProcInfo>, Error> {
    let r = run.run(LIST_SCRIPT, cancel)?;
    if r.exit_code != 0 {
        return Err(Error::other(format!(
            "Không đọc được danh sách tiến trình: {}",
            r.error.trim()
        )));
    }
    Ok(parse_list(&r.output))
}

fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.chars().count() <= 64
        && n.chars()
            .all(|c| c.is_alphanumeric() || " ._-()".contains(c))
}

/// Dừng các tiến trình đã chọn (đối chiếu lại PID + tên lúc chạy).
pub struct StopProcessesFix {
    items: Vec<ProcRef>,
    run: Arc<dyn ScriptRunner>,
}

impl StopProcessesFix {
    pub fn new(items: Vec<ProcRef>, run: Arc<dyn ScriptRunner>) -> Result<Self, String> {
        if items.is_empty() {
            return Err("Chưa chọn tiến trình nào.".into());
        }
        if items.len() > 50 {
            return Err("Chọn quá nhiều tiến trình một lần (tối đa 50).".into());
        }
        let own = std::process::id();
        for i in &items {
            if !valid_name(&i.name) {
                return Err("Tên tiến trình có ký tự lạ, không xử lý.".into());
            }
            if is_protected_name(&i.name) || i.pid == own || i.pid <= 4 {
                return Err(format!(
                    "\"{}\" là tiến trình hệ thống / bảo mật / của Tool PC nên không được dừng.",
                    i.name
                ));
            }
        }
        Ok(Self { items, run })
    }

    fn script(&self) -> String {
        let mut s = String::from("$ErrorActionPreference = 'SilentlyContinue'\n");
        for i in &self.items {
            s += &format!(
                "$p = Get-Process -Id {} -ErrorAction SilentlyContinue; if ($p -and $p.ProcessName -eq '{}') {{ Stop-Process -Id {} -Force }}\n",
                i.pid,
                i.name.replace('\'', "''"),
                i.pid
            );
        }
        s + "'OK'\n"
    }
}

impl Fix for StopProcessesFix {
    fn title(&self) -> &str {
        "Dừng tiến trình đã chọn"
    }

    fn actions(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .items
            .iter()
            .map(|i| format!("Kết thúc tiến trình {} (mã {})", i.name, i.pid))
            .collect();
        v.push(
            "Dữ liệu chưa lưu trong các chương trình đó có thể bị mất; không xóa file nào".into(),
        );
        v.push("Chương trình có thể tự chạy lại nếu nó còn trong mục khởi động".into());
        v
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        false
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress("Đang dừng các tiến trình đã chọn...");
        let r = self.run.run(&self.script(), cancel)?;
        if r.exit_code != 0 {
            return Ok(FixResult::failed(format!(
                "Không dừng được: {}",
                r.error.trim()
            )));
        }
        Ok(FixResult::succeeded("Đã gửi lệnh dừng; đang kiểm tra lại."))
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        let now = scan(self.run.as_ref(), cancel)?;
        Ok(!self
            .items
            .iter()
            .any(|i| now.iter().any(|p| p.pid == i.pid && p.name == i.name)))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::framework::test_doubles::FakeRestorePoints;
    use crate::framework::{FixExecutor, FixOptions, FixOutcome};
    use crate::system::PowerShellOutput;

    fn ok(s: &str) -> Result<PowerShellOutput, Error> {
        Ok(PowerShellOutput {
            exit_code: 0,
            output: s.into(),
            error: String::new(),
            timed_out: false,
        })
    }

    #[test]
    fn classify_cases() {
        assert_eq!(
            classify("lsass", r"C:\Windows\System32\lsass.exe", 10).0,
            Risk::Protected
        );
        assert_eq!(classify("MsMpEng", "", 900).0, Risk::Protected);
        assert_eq!(
            classify("x", r"C:\Users\a\AppData\Local\Temp\x.exe", 1).0,
            Risk::Suspicious
        );
        assert_eq!(
            classify("y", r"C:\Users\a\AppData\Roaming\y\y.exe", 1).0,
            Risk::Suspicious
        );
        assert_eq!(
            classify("z", r"C:\Program Files\Z\z.exe", 1200).0,
            Risk::Heavy
        );
        assert_eq!(
            classify("z", r"C:\Program Files\Z\z.exe", 50).0,
            Risk::Normal
        );
    }

    #[test]
    fn parse_sorts_and_skips_junk() {
        let out = "4|System|0|0|\n10|a|900|5|C:\\Program Files\\a.exe\nrác\n20|b|5|1|C:\\Users\\x\\AppData\\Local\\Temp\\b.exe\n";
        let v = parse_list(out);
        assert_eq!(v.len(), 3);
        assert_eq!(v[0].name, "b");
        assert_eq!(v[1].name, "a");
        assert_eq!(v[2].risk, Risk::Protected);
    }

    #[test]
    fn protected_and_bad_input_rejected() {
        let run: Arc<dyn ScriptRunner> =
            Arc::new(|_: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> { ok("") });
        let mk = |pid, n: &str| {
            StopProcessesFix::new(
                vec![ProcRef {
                    pid,
                    name: n.into(),
                }],
                run.clone(),
            )
        };
        assert!(mk(500, "lsass").is_err());
        assert!(mk(500, "MsMpEng").is_err());
        assert!(mk(4, "foo").is_err());
        assert!(mk(std::process::id(), "foo").is_err());
        assert!(mk(500, "a'; calc; '").is_err());
        assert!(StopProcessesFix::new(vec![], run.clone()).is_err());
        assert!(mk(500, "foo").is_ok());
    }

    #[test]
    fn stop_runs_and_verifies() {
        let stopped = Arc::new(AtomicBool::new(false));
        let st = stopped.clone();
        let runner = move |s: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> {
            if s.contains("Stop-Process") {
                assert!(s.contains("-Id 500") && s.contains("'foo'"));
                st.store(true, Ordering::SeqCst);
                return ok("OK");
            }
            ok(if st.load(Ordering::SeqCst) {
                ""
            } else {
                "500|foo|10|1|C:\\x\\foo.exe"
            })
        };
        let fix = StopProcessesFix::new(
            vec![ProcRef {
                pid: 500,
                name: "foo".into(),
            }],
            Arc::new(runner),
        )
        .unwrap();
        let out = FixExecutor::new(Arc::new(FakeRestorePoints::default()))
            .run(
                &fix,
                FixOptions {
                    dry_run: false,
                    safe_mode: false,
                    create_restore_point: false,
                },
                &mut |_| {},
                &CancelToken::new(),
            )
            .outcome;
        assert_eq!(out, FixOutcome::Succeeded);
        assert!(stopped.load(Ordering::SeqCst));
    }
}
