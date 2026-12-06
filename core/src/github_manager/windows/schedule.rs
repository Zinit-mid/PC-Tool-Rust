//! Lịch báo cáo chạy khi PC Tool đang mở.

use std::ffi::c_void;
use std::ptr::null;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::super::schedule::{OverviewSchedule, ScheduleStatus};
use crate::framework::{CancelToken, SettingsService, logger};

#[derive(Default)]
pub struct OverviewScheduler {
    active: Mutex<Option<CancelToken>>,
}

impl OverviewScheduler {
    pub fn replace(&self, settings: &SettingsService, next: Option<OverviewSchedule>) -> bool {
        let Ok(active) = self.active.lock() else {
            return false;
        };
        let expected = settings.data().github_schedule;
        if !settings.update_github_schedule(expected.as_ref(), next) {
            return false;
        }
        if let Some(cancel) = active.as_ref() {
            cancel.cancel();
        }
        true
    }

    pub fn remove_account(&self, settings: &SettingsService, account: u64) {
        let Ok(active) = self.active.lock() else {
            return;
        };
        let expected = settings.data().github_schedule;
        if expected
            .as_ref()
            .is_some_and(|schedule| schedule.account == account)
        {
            if let Some(cancel) = active.as_ref() {
                cancel.cancel();
            }
            let _ = settings.update_github_schedule(expected.as_ref(), None);
        }
    }

    pub fn start(self: Arc<Self>, settings: Arc<SettingsService>) {
        std::thread::spawn(move || {
            let Some(_lock) = ProcessLock::acquire() else {
                return;
            };
            loop {
                self.tick(&settings);
                std::thread::sleep(Duration::from_secs(30));
            }
        });
    }

    fn tick(&self, settings: &SettingsService) {
        let snapshot = settings.data().github_schedule;
        let Some(current) = snapshot.as_ref() else {
            return;
        };
        let Some(claim) = current.claim(crate::hardware::unix_now()) else {
            return;
        };
        let cancel = CancelToken::new();
        {
            let Ok(mut active) = self.active.lock() else {
                return;
            };
            if !settings.update_github_schedule(Some(current), Some(claim.clone())) {
                return;
            }
            *active = Some(cancel.clone());
        }
        let result =
            super::repositories_overview(claim.account, &claim.repositories, &mut |_| {}, &cancel);
        let mut finished = claim.clone();
        match result {
            Ok(report) => {
                finished.status = if report
                    .repositories
                    .iter()
                    .all(|repo| repo.archived.is_none())
                {
                    ScheduleStatus::Failed
                } else {
                    ScheduleStatus::Succeeded
                };
                finished.last_report = Some(report);
            }
            Err(crate::framework::Error::Cancelled) => finished.status = ScheduleStatus::Cancelled,
            Err(_) => finished.status = ScheduleStatus::Failed,
        }
        if let Ok(mut active) = self.active.lock() {
            let _ = settings.update_github_schedule(Some(&claim), Some(finished));
            *active = None;
        }
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(security: *const c_void, initial_owner: i32, name: *const u16) -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn SetLastError(code: u32);
}

struct ProcessLock(*mut c_void);

impl ProcessLock {
    fn acquire() -> Option<Self> {
        let name = super::wide(r"Global\PCTool.GitHubOverviewSchedule");
        // Mỗi phiên PC Tool giữ handle. Chỉ tiến trình tạo mutex đầu tiên chạy lịch.
        let handle = unsafe {
            SetLastError(0);
            CreateMutexW(null(), 0, name.as_ptr())
        };
        if handle.is_null() {
            logger::warn("Không tạo được khóa lịch tổng quan GitHub.");
            return None;
        }
        let last_error = std::io::Error::last_os_error();
        let guard = Self(handle);
        (last_error.raw_os_error() != Some(183)).then_some(guard)
    }
}

impl Drop for ProcessLock {
    fn drop(&mut self) {
        // Handle này được trả từ CreateMutexW.
        unsafe { CloseHandle(self.0) };
    }
}
