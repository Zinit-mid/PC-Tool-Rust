//! Tắt / bật lại các mục theo dõi - quảng cáo của Windows. Danh sách CỐ ĐỊNH bên dưới là thứ
//! duy nhất app được đổi (giao diện chỉ gửi mã mục). Không đụng Defender, Tường lửa, Windows Update.

use std::sync::Arc;

use serde::Serialize;

use crate::framework::{CancelToken, Error, Fix, FixResult};
use crate::system::ScriptRunner;

#[derive(Debug, Clone, Copy)]
pub enum Kind {
    /// (tên dịch vụ, kiểu khởi động khi bật lại)
    Service(&'static str, &'static str),
    /// (đường dẫn tác vụ có \ ở cuối, tên tác vụ)
    Task(&'static str, &'static str),
    /// (khóa HKCU, tên giá trị DWORD); bật = 1, tắt = 0
    Reg(&'static str, &'static str),
}

#[derive(Debug, Clone, Copy)]
pub struct Item {
    pub id: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    pub kind: Kind,
}

const CDM: &str = r"HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
const CEIP: &str = r"\Microsoft\Windows\Customer Experience Improvement Program\";
const APPEXP: &str = r"\Microsoft\Windows\Application Experience\";

pub const ITEMS: &[Item] = &[
    Item {
        id: "svc-diagtrack",
        title: "Dịch vụ thu thập dữ liệu chẩn đoán (DiagTrack)",
        desc: "Gửi dữ liệu sử dụng máy về Microsoft.",
        kind: Kind::Service("DiagTrack", "Automatic"),
    },
    Item {
        id: "svc-dmwap",
        title: "Dịch vụ định tuyến tin nhắn đẩy (dmwappushservice)",
        desc: "Phụ trợ cho việc gửi dữ liệu chẩn đoán.",
        kind: Kind::Service("dmwappushservice", "Manual"),
    },
    Item {
        id: "task-consolidator",
        title: "Tác vụ CEIP Consolidator",
        desc: "Gom dữ liệu cải tiến trải nghiệm để gửi đi.",
        kind: Kind::Task(CEIP, "Consolidator"),
    },
    Item {
        id: "task-usbceip",
        title: "Tác vụ CEIP USB",
        desc: "Gửi thống kê thiết bị USB.",
        kind: Kind::Task(CEIP, "UsbCeip"),
    },
    Item {
        id: "task-kernelceip",
        title: "Tác vụ CEIP Kernel",
        desc: "Thu thập dữ liệu nhân hệ điều hành.",
        kind: Kind::Task(CEIP, "KernelCeipTask"),
    },
    Item {
        id: "task-appraiser",
        title: "Tác vụ đánh giá tương thích (Appraiser)",
        desc: "Quét máy và gửi dữ liệu tương thích; thường ngốn ổ đĩa/CPU.",
        kind: Kind::Task(APPEXP, "Microsoft Compatibility Appraiser"),
    },
    Item {
        id: "task-pdu",
        title: "Tác vụ cập nhật dữ liệu chương trình",
        desc: "Cập nhật dữ liệu thống kê ứng dụng.",
        kind: Kind::Task(APPEXP, "ProgramDataUpdater"),
    },
    Item {
        id: "reg-adid",
        title: "Mã nhận dạng quảng cáo",
        desc: "Cho ứng dụng dùng mã quảng cáo để theo dõi bạn.",
        kind: Kind::Reg(
            r"HKCU:\Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo",
            "Enabled",
        ),
    },
    Item {
        id: "reg-suggest",
        title: "Gợi ý quảng cáo trong Start",
        desc: "Hiện app gợi ý (quảng cáo) trong menu Start.",
        kind: Kind::Reg(CDM, "SystemPaneSuggestionsEnabled"),
    },
    Item {
        id: "reg-silent",
        title: "Tự cài app quảng cáo",
        desc: "Windows tự cài app được tài trợ.",
        kind: Kind::Reg(CDM, "SilentInstalledAppsEnabled"),
    },
    Item {
        id: "reg-338388",
        title: "Nội dung gợi ý (Start)",
        desc: "Nội dung quảng cáo gợi ý trên Start.",
        kind: Kind::Reg(CDM, "SubscribedContent-338388Value"),
    },
    Item {
        id: "reg-338389",
        title: "Mẹo & gợi ý của Windows",
        desc: "Thông báo mẹo/quảng cáo của Windows.",
        kind: Kind::Reg(CDM, "SubscribedContent-338389Value"),
    },
    Item {
        id: "reg-338393",
        title: "Gợi ý trong Cài đặt",
        desc: "Quảng cáo gợi ý trong ứng dụng Settings.",
        kind: Kind::Reg(CDM, "SubscribedContent-338393Value"),
    },
    Item {
        id: "reg-310093",
        title: "Gợi ý sau khi cập nhật",
        desc: "Trang chào mừng / quảng cáo sau khi cập nhật Windows.",
        kind: Kind::Reg(CDM, "SubscribedContent-310093Value"),
    },
];

pub fn find(id: &str) -> Option<&'static Item> {
    ITEMS.iter().find(|i| i.id == id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    /// Đang bật (đang theo dõi / quảng cáo).
    Active,
    Disabled,
    /// Máy này không có mục đó.
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemView {
    pub id: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    pub state: State,
}

fn q(s: &str) -> String {
    s.replace('\'', "''")
}

fn state_snippet(i: &Item) -> String {
    match i.kind {
        Kind::Service(n, _) => format!(
            "$s = Get-Service -Name '{}' -ErrorAction SilentlyContinue; if (-not $s) {{ 'NA' }} elseif ($s.StartType -eq 'Disabled') {{ '0' }} else {{ '1' }}",
            q(n)
        ),
        Kind::Task(p, n) => format!(
            "$t = Get-ScheduledTask -TaskPath '{}' -TaskName '{}' -ErrorAction SilentlyContinue; if (-not $t) {{ 'NA' }} elseif ($t.State -eq 'Disabled') {{ '0' }} else {{ '1' }}",
            q(p),
            q(n)
        ),
        Kind::Reg(p, n) => format!(
            "$v = (Get-ItemProperty -LiteralPath '{}' -ErrorAction SilentlyContinue).PSObject.Properties['{}']; if ($v -and $v.Value -eq 0) {{ '0' }} else {{ '1' }}",
            q(p),
            q(n)
        ),
    }
}

pub fn read_script() -> String {
    let mut s = String::from("$ErrorActionPreference = 'SilentlyContinue'\n");
    for i in ITEMS {
        s += &format!("\"{}|\" + (& {{ {} }})\n", i.id, state_snippet(i));
    }
    s
}

pub fn parse_states(output: &str) -> Vec<ItemView> {
    ITEMS
        .iter()
        .map(|i| {
            let prefix = format!("{}|", i.id);
            let state = output
                .lines()
                .map(str::trim)
                .find_map(|l| l.strip_prefix(prefix.as_str()))
                .map(|v| match v.trim() {
                    "0" => State::Disabled,
                    "1" => State::Active,
                    _ => State::Missing,
                })
                .unwrap_or(State::Missing);
            ItemView {
                id: i.id,
                title: i.title,
                desc: i.desc,
                state,
            }
        })
        .collect()
}

pub fn scan(run: &dyn ScriptRunner, cancel: &CancelToken) -> Result<Vec<ItemView>, Error> {
    let r = run.run(&read_script(), cancel)?;
    if r.exit_code != 0 {
        return Err(Error::other(format!(
            "Không đọc được trạng thái: {}",
            r.error.trim()
        )));
    }
    Ok(parse_states(&r.output))
}

fn change_snippet(i: &Item, enable: bool) -> String {
    match i.kind {
        Kind::Service(n, start) => {
            if enable {
                format!("Set-Service -Name '{}' -StartupType {}", q(n), start)
            } else {
                format!(
                    "Stop-Service -Name '{0}' -Force -ErrorAction SilentlyContinue; Set-Service -Name '{0}' -StartupType Disabled",
                    q(n)
                )
            }
        }
        Kind::Task(p, n) => format!(
            "{} -TaskPath '{}' -TaskName '{}' | Out-Null",
            if enable {
                "Enable-ScheduledTask"
            } else {
                "Disable-ScheduledTask"
            },
            q(p),
            q(n)
        ),
        Kind::Reg(p, n) => format!(
            "if (-not (Test-Path -LiteralPath '{0}')) {{ New-Item -Path '{0}' -Force | Out-Null }}; Set-ItemProperty -LiteralPath '{0}' -Name '{1}' -Value {2} -Type DWord",
            q(p),
            q(n),
            u8::from(enable)
        ),
    }
}

/// Tắt hoặc bật lại các mục theo mã. Hoàn tác = chạy lại với chiều ngược lại.
pub struct TelemetryFix {
    items: Vec<&'static Item>,
    enable: bool,
    run: Arc<dyn ScriptRunner>,
    title: String,
}

impl TelemetryFix {
    pub fn new(ids: &[String], enable: bool, run: Arc<dyn ScriptRunner>) -> Result<Self, String> {
        if ids.is_empty() {
            return Err("Chưa chọn mục nào.".into());
        }
        let mut items = Vec::new();
        for id in ids {
            let item =
                find(id).ok_or_else(|| "Mục không có trong danh sách cho phép.".to_string())?;
            if !items.iter().any(|x: &&Item| x.id == item.id) {
                items.push(item);
            }
        }
        Ok(Self {
            title: if enable {
                "Bật lại các mục theo dõi / quảng cáo đã chọn".into()
            } else {
                "Tắt theo dõi / quảng cáo của Windows".into()
            },
            items,
            enable,
            run,
        })
    }

    fn script(&self) -> String {
        let mut s = String::from("$ErrorActionPreference = 'Stop'\n");
        for i in &self.items {
            s += &format!(
                "try {{ {} }} catch {{ \"LOI|{}|$($_.Exception.Message)\" }}\n",
                change_snippet(i, self.enable),
                i.id
            );
        }
        s + "'OK'\n"
    }
}

impl Fix for TelemetryFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        let verb = if self.enable { "Bật lại" } else { "Tắt" };
        let mut v: Vec<String> = self
            .items
            .iter()
            .map(|i| format!("{verb}: {}", i.title))
            .collect();
        v.push("Không đụng Windows Defender, Tường lửa hay Windows Update".into());
        v.push("Hoàn tác được: bấm nút ngược lại bất cứ lúc nào".into());
        v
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
        progress("Đang đổi thiết lập theo dõi / quảng cáo...");
        let r = self.run.run(&self.script(), cancel)?;
        if r.exit_code != 0 {
            return Ok(FixResult::failed(format!(
                "Không đổi được: {}",
                r.error.trim()
            )));
        }
        let errs: Vec<&str> = r.output.lines().filter(|l| l.starts_with("LOI|")).collect();
        if !errs.is_empty() {
            return Ok(FixResult::failed(format!(
                "Một số mục không đổi được (cần chạy bằng quyền Administrator?): {}",
                errs.iter().take(3).copied().collect::<Vec<_>>().join("; ")
            )));
        }
        Ok(FixResult::succeeded("Đã đổi xong; đang kiểm tra lại."))
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        let now = scan(self.run.as_ref(), cancel)?;
        let want = if self.enable {
            State::Active
        } else {
            State::Disabled
        };
        Ok(self.items.iter().all(|i| {
            now.iter()
                .find(|v| v.id == i.id)
                .is_none_or(|v| v.state == want || v.state == State::Missing)
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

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
    fn ids_unique_and_never_touch_security() {
        for (n, i) in ITEMS.iter().enumerate() {
            assert!(ITEMS.iter().skip(n + 1).all(|j| j.id != i.id));
            let s = format!("{} {}", state_snippet(i), change_snippet(i, false)).to_lowercase();
            for bad in [
                "windefend",
                "wuauserv",
                "mpssvc",
                "sense",
                "bitlocker",
                "defender",
            ] {
                assert!(!s.contains(bad), "{}: {bad}", i.id);
            }
        }
    }

    #[test]
    fn parse_states_defaults_missing() {
        let v = parse_states("svc-diagtrack|1\ntask-usbceip|0\nreg-adid|NA\n");
        assert_eq!(v[0].state, State::Active);
        assert_eq!(
            v.iter().find(|x| x.id == "task-usbceip").unwrap().state,
            State::Disabled
        );
        assert_eq!(
            v.iter().find(|x| x.id == "reg-adid").unwrap().state,
            State::Missing
        );
        assert_eq!(
            v.iter().find(|x| x.id == "reg-silent").unwrap().state,
            State::Missing
        );
    }

    #[test]
    fn rejects_unknown_ids() {
        let run: Arc<dyn ScriptRunner> = Arc::new(|_: &str, _: &CancelToken| ok(""));
        assert!(TelemetryFix::new(&["WinDefend".into()], false, run.clone()).is_err());
        assert!(TelemetryFix::new(&[], false, run.clone()).is_err());
        assert!(TelemetryFix::new(&["svc-diagtrack".into()], false, run).is_ok());
    }

    #[test]
    fn disable_then_verify() {
        let changed = Arc::new(Mutex::new(false));
        let c = changed.clone();
        let runner = move |s: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> {
            if s.contains("Set-Service") {
                *c.lock().unwrap() = true;
                return ok("OK");
            }
            ok(if *c.lock().unwrap() {
                "svc-diagtrack|0\n"
            } else {
                "svc-diagtrack|1\n"
            })
        };
        let fix = TelemetryFix::new(&["svc-diagtrack".into()], false, Arc::new(runner)).unwrap();
        assert!(fix.is_undoable() && fix.requires_restore_point());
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
    }
}
