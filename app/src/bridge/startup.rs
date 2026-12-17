//! Trang "Khởi động cùng Windows": đọc danh sách (chỉ đọc) và tắt / bật lại từng mục
//! (qua FixExecutor như mọi thay đổi khác: Chế độ an toàn, chạy thử, xác nhận, nhật ký).

use std::sync::Arc;

use pctool_core::framework::{CancelToken, Error, Fix};
use pctool_core::startup::{self as core_startup, StartupItem, StartupToggleFix};
use pctool_core::system::{PowerShellRunner, ScriptRunner};
use serde::Serialize;

use super::AppState;
use super::findings::read_output;
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind};
use super::scans::{SCAN_EXPIRED, ScanData};

/// Cách đọc / đổi danh sách. Bản thật dùng PowerShell; test dùng bản giả.
pub trait StartupServices: Send + Sync {
    fn scripts(&self) -> Arc<dyn ScriptRunner>;
    fn toggle_fix(&self, item: StartupItem, enable: bool) -> Result<Box<dyn Fix>, String> {
        Ok(Box::new(StartupToggleFix::new(
            item,
            enable,
            self.scripts(),
        )?))
    }
}

pub struct RealStartup;

impl StartupServices for RealStartup {
    fn scripts(&self) -> Arc<dyn ScriptRunner> {
        Arc::new(PowerShellRunner::default())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupRow {
    pub index: usize,
    pub name: String,
    pub publisher: String,
    pub icon: String,
    pub packaged: bool,
    pub command: String,
    pub place: &'static str,
    pub enabled: bool,
    pub is_task: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupView {
    pub token: u64,
    pub rows: Vec<StartupRow>,
    pub enabled_count: usize,
}

fn view(token: u64, items: &[StartupItem]) -> StartupView {
    let rows: Vec<StartupRow> = items
        .iter()
        .enumerate()
        .map(|(index, i)| StartupRow {
            index,
            name: i.name.clone(),
            publisher: i.publisher.clone(),
            icon: i.icon.clone(),
            packaged: i.location == core_startup::StartupLocation::Package,
            command: i.command.clone(),
            place: i.location.where_text(),
            enabled: i.enabled,
            is_task: i.location == core_startup::StartupLocation::Task,
        })
        .collect();
    StartupView {
        token,
        enabled_count: rows.iter().filter(|r| r.enabled).count(),
        rows,
    }
}

/// Đọc và xếp: mục đang bật trước, rồi theo tên.
pub fn load(run: &dyn ScriptRunner, cancel: &CancelToken) -> Result<Vec<StartupItem>, Error> {
    let mut items = core_startup::scan(run, cancel)?;
    items.sort_by_cached_key(|i| (!i.enabled, i.name.to_lowercase()));
    Ok(items)
}

/// Nút "Đọc danh sách" (chỉ đọc).
pub fn start_scan(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn StartupServices>,
) -> Result<u64, String> {
    let scans = Arc::clone(&state.scans);
    let token = scans.reserve();
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Đọc danh sách khởi động",
        move |progress, cancel| {
            progress("Đang đọc các chương trình tự chạy khi bật máy...");
            let result = load(svc.scripts().as_ref(), cancel).map(|items| {
                let v = view(token, &items);
                scans.put(token, ScanData::Startup(items));
                v
            });
            read_output(result, "Đã đọc danh sách khởi động.")
        },
    )
}

/// Nút "Tắt" / "Bật lại" của một dòng: giao diện chỉ gửi mã danh sách + số dòng.
pub fn preview_toggle(
    state: &AppState,
    svc: &dyn StartupServices,
    token: u64,
    index: usize,
    enable: bool,
) -> Result<FixPreview, String> {
    let Some(ScanData::Startup(items)) = state.scans.get(token) else {
        return Err(SCAN_EXPIRED.into());
    };
    let item = items
        .get(index)
        .cloned()
        .ok_or_else(|| "Không có dòng này trong danh sách.".to_string())?;
    if item.enabled == enable {
        return Err(if enable {
            "Mục này đang bật rồi.".into()
        } else {
            "Mục này đang tắt rồi.".into()
        });
    }
    Ok(fixes::preview(state, svc.toggle_fix(item, enable)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::test_support::{FakeRestorePoints, RecordingSink, TempDir};
    use pctool_core::framework::SettingsService;
    use pctool_core::system::PowerShellOutput;

    struct Fake;
    impl StartupServices for Fake {
        fn scripts(&self) -> Arc<dyn ScriptRunner> {
            Arc::new(
                |_: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> {
                    Ok(PowerShellOutput {
                    exit_code: 0,
                    output: r#"[{"loc":"HkcuRun","name":"zalo","cmd":"z.exe","enabled":false},{"loc":"UserFolder","name":"A.lnk","cmd":"a.exe","enabled":true},{"loc":"Task","name":"\\Microsoft\\X","cmd":"x","enabled":true}]"#.into(),
                    error: String::new(),
                    timed_out: false,
                })
                },
            )
        }
    }

    fn state(dir: &TempDir) -> AppState {
        AppState::new(
            Arc::new(SettingsService::open(dir.0.join("settings.json"))),
            Arc::new(FakeRestorePoints::default()),
        )
    }

    #[test]
    fn load_sorts_enabled_first_and_drops_windows_tasks() {
        let items = load(Fake.scripts().as_ref(), &CancelToken::new()).unwrap();
        let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["A.lnk", "zalo"]);
        let v = view(7, &items);
        assert_eq!(v.enabled_count, 1);
        assert_eq!(v.rows[1].place, "Tài khoản của bạn");
    }

    #[test]
    fn scan_then_toggle_by_index_only() {
        let dir = TempDir::new("startup-bridge");
        let st = state(&dir);
        let sink = RecordingSink::new();
        let id = start_scan(&st, sink.clone(), Arc::new(Fake)).unwrap();
        let token = match sink.wait_done(id).pop() {
            Some(JobEvent::Done { data: Some(d), .. }) => d["token"].as_u64().unwrap(),
            other => panic!("{other:?}"),
        };
        let p = preview_toggle(&st, &Fake, token, 1, true).unwrap();
        assert!(
            p.title.contains("Bật khởi động cùng Windows: zalo"),
            "{}",
            p.title
        );
        assert!(
            preview_toggle(&st, &Fake, token, 0, true).is_err(),
            "đang bật rồi"
        );
        assert!(preview_toggle(&st, &Fake, token, 9, false).is_err());
        assert_eq!(
            preview_toggle(&st, &Fake, 999, 0, false).unwrap_err(),
            SCAN_EXPIRED
        );
    }
}
