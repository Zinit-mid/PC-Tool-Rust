//! Cầu nối cho màn hình Google Drive (dùng `rclone.exe`, yêu cầu đã mở khóa bảo mật).

use std::path::PathBuf;
use std::sync::Arc;

use pctool_core::framework::{CancelToken, FixResult};
use pctool_core::gdrive::{
    CleanupTrashFix, CreateDirFix, DeleteEntryFix, DriveTransferFix, InstallRcloneFix,
    RcloneStatus, RcloneTransferRunner, check_status, list_remote_files,
};
use pctool_core::system::ProcessRunner;

use super::AppState;
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind, JobOutput};

pub fn status(state: &AppState, runner: &dyn ProcessRunner) -> Result<RcloneStatus, String> {
    state.vault.require_unlocked()?;
    Ok(check_status(runner, &CancelToken::new()))
}

pub fn preview_install_rclone(
    state: &AppState,
    runner: Arc<dyn ProcessRunner>,
) -> Result<FixPreview, String> {
    state.vault.require_unlocked()?;
    Ok(fixes::preview(
        state,
        Box::new(InstallRcloneFix::new(runner)),
    ))
}

pub fn start_list(
    state: &AppState,
    runner: Arc<dyn ProcessRunner>,
    sink: Arc<dyn EventSink>,
    remote: String,
    remote_path: String,
) -> Result<u64, String> {
    state.vault.require_unlocked()?;
    state
        .jobs
        .start(sink, JobKind::ReadOnly, move |progress, cancel| {
            progress(&format!(
                "Đang đọc danh sách trên {remote}:{remote_path}..."
            ));
            match list_remote_files(runner.as_ref(), &remote, &remote_path, cancel) {
                Ok(entries) => {
                    let count = entries.len();
                    let data = serde_json::to_value(&entries).ok();
                    JobOutput {
                        result: FixResult::succeeded(format!("Đã tải danh sách ({count} mục).")),
                        data,
                    }
                }
                Err(pctool_core::framework::Error::Cancelled) => {
                    FixResult::cancelled("Đã dừng đọc danh sách Google Drive.").into()
                }
                Err(e) => JobOutput::failed(e.to_string()),
            }
        })
        .map_err(|e| e.to_string())
}

pub fn preview_upload(
    state: &AppState,
    runner: Arc<dyn RcloneTransferRunner>,
    local_path: &str,
    remote: &str,
    remote_dir: &str,
) -> Result<FixPreview, String> {
    state.vault.require_unlocked()?;
    let fix = DriveTransferFix::upload(PathBuf::from(local_path), remote, remote_dir, runner)
        .map_err(|e| e.to_string())?;
    Ok(fixes::preview(state, Box::new(fix)))
}

pub fn preview_download(
    state: &AppState,
    runner: Arc<dyn RcloneTransferRunner>,
    remote: &str,
    remote_path: &str,
    local_dir: &str,
    is_dir: bool,
) -> Result<FixPreview, String> {
    state.vault.require_unlocked()?;
    let fix = DriveTransferFix::download(
        remote,
        remote_path,
        PathBuf::from(local_dir),
        is_dir,
        runner,
    )
    .map_err(|e| e.to_string())?;
    Ok(fixes::preview(state, Box::new(fix)))
}

pub fn preview_mkdir(
    state: &AppState,
    runner: Arc<dyn ProcessRunner>,
    remote: &str,
    remote_path: &str,
) -> Result<FixPreview, String> {
    state.vault.require_unlocked()?;
    let fix = CreateDirFix::new(remote, remote_path, runner).map_err(|e| e.to_string())?;
    Ok(fixes::preview(state, Box::new(fix)))
}

pub fn preview_delete(
    state: &AppState,
    runner: Arc<dyn ProcessRunner>,
    remote: &str,
    remote_path: &str,
    is_dir: bool,
) -> Result<FixPreview, String> {
    state.vault.require_unlocked()?;
    let fix =
        DeleteEntryFix::new(remote, remote_path, is_dir, runner).map_err(|e| e.to_string())?;
    Ok(fixes::preview(state, Box::new(fix)))
}

pub fn preview_cleanup_trash(
    state: &AppState,
    runner: Arc<dyn ProcessRunner>,
    remote: &str,
) -> Result<FixPreview, String> {
    state.vault.require_unlocked()?;
    let fix = CleanupTrashFix::new(remote, runner).map_err(|e| e.to_string())?;
    Ok(fixes::preview(state, Box::new(fix)))
}
