//! Cầu nối giữa giao diện và lõi. Rust thuần, không cần cửa sổ, test được.

pub mod batch;
pub mod cleanup;
pub mod defender;
pub mod doctor;
pub mod findings;
pub mod fixes;
pub mod hardware;
pub mod installer;
pub mod jobs;
pub mod log;
pub mod lowend;
pub mod netspeed;
pub mod notebook;
pub mod ocr;
pub mod overview;
pub mod pdftools;
pub mod printer;
pub mod scans;
pub mod settings;
pub mod startup;
pub mod uninstall;
pub mod update;
pub mod video;
pub mod viewer;
pub mod word;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use pctool_core::framework::restore_point::RestorePoints;
use pctool_core::framework::{FixExecutor, SettingsService};

pub use fixes::{FixPreview, PendingFixes};
pub use jobs::{EventSink, JobEvent, JobKind, JobOutput, Jobs};
pub use log::LogBuffer;

/// Trạng thái chung của app, dùng cho mọi lệnh.
pub struct AppState {
    pub settings: Arc<SettingsService>,
    pub jobs: Arc<Jobs>,
    pub pending: PendingFixes,
    pub executor: Arc<FixExecutor>,
    pub log: Arc<LogBuffer>,
    /// Kết quả quét (dọn rác, file trùng, sắp xếp) giữ trong Rust theo mã.
    pub scans: Arc<scans::ScanStore>,
    /// File kết quả gần nhất (video...), để nút "Mở thư mục" không phải nhận đường dẫn từ giao diện.
    pub last_output: Arc<Mutex<Option<PathBuf>>>,
    /// Kết quả chi tiết của lần chuyển Word <-> PDF gần nhất.
    pub word_result: Arc<Mutex<Option<word::WordResultView>>>,
    /// Bản mới tìm thấy lần kiểm tra gần nhất (giao diện không gửi link / mã SHA256).
    pub update: Arc<Mutex<Option<update::PendingUpdate>>>,
    /// Kết quả quét máy in gần nhất (nút sửa chỉ gửi số thứ tự máy in).
    pub printer: Arc<Mutex<Option<pctool_core::printer::PrinterReport>>>,
    /// File đang mở ở thẻ Xem file.
    pub viewer: Arc<viewer::ViewerState>,
    #[cfg(windows)]
    pub github_cache: Arc<pctool_core::github_manager::CacheDeleteState>,
    #[cfg(windows)]
    pub github_artifact: Arc<pctool_core::github_manager::ArtifactDeleteState>,
    #[cfg(windows)]
    pub github_workflow: Arc<pctool_core::github_manager::WorkflowDeleteState>,
    #[cfg(windows)]
    pub github_release: Arc<pctool_core::github_manager::ReleaseDeleteState>,
    #[cfg(windows)]
    pub github_repo_archive: Arc<pctool_core::github_manager::RepositoryArchiveState>,
    #[cfg(windows)]
    pub github_branch: Arc<pctool_core::github_manager::BranchDeleteState>,
    #[cfg(windows)]
    pub github_scheduler: Arc<pctool_core::github_manager::OverviewScheduler>,
}

impl AppState {
    pub fn new(settings: Arc<SettingsService>, restore_points: Arc<dyn RestorePoints>) -> Self {
        Self {
            settings,
            jobs: Arc::new(Jobs::new()),
            pending: PendingFixes::new(),
            executor: Arc::new(FixExecutor::new(restore_points)),
            log: Arc::new(LogBuffer::new()),
            scans: Arc::new(scans::ScanStore::new()),
            last_output: Arc::new(Mutex::new(None)),
            word_result: Arc::new(Mutex::new(None)),
            update: Arc::new(Mutex::new(None)),
            printer: Arc::new(Mutex::new(None)),
            viewer: Arc::new(viewer::ViewerState::new()),
            #[cfg(windows)]
            github_cache: Arc::new(pctool_core::github_manager::CacheDeleteState::default()),
            #[cfg(windows)]
            github_artifact: Arc::new(pctool_core::github_manager::ArtifactDeleteState::default()),
            #[cfg(windows)]
            github_workflow: Arc::new(pctool_core::github_manager::WorkflowDeleteState::default()),
            #[cfg(windows)]
            github_release: Arc::new(pctool_core::github_manager::ReleaseDeleteState::default()),
            #[cfg(windows)]
            github_repo_archive: Arc::new(
                pctool_core::github_manager::RepositoryArchiveState::default(),
            ),
            #[cfg(windows)]
            github_branch: Arc::new(pctool_core::github_manager::BranchDeleteState::default()),
            #[cfg(windows)]
            github_scheduler: Arc::new(pctool_core::github_manager::OverviewScheduler::default()),
        }
    }
}

/// Khóa không bị "nhiễm độc" khi một luồng khác panic lúc đang giữ khóa.
pub(crate) fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
pub(crate) mod test_support;
