//! Cầu nối giữa giao diện và lõi. Rust thuần, không cần cửa sổ, test được.

pub mod batch;
pub mod care;
pub mod cleanup;
pub mod connect;
pub mod defender;
pub mod doctor;
pub mod filee;
pub mod disks;
pub mod findings;
pub mod fixes;
pub mod gdrive;
pub mod github;
pub mod gmail;
pub mod hardware;
pub mod installer;
pub mod inventory;
pub mod jobs;
pub mod layout;
pub mod log;
pub mod lowend;
pub mod netspeed;
pub mod notebook;
pub mod ocr;
pub mod overview;
pub mod pdftools;
pub mod printer;
pub mod scanner;
pub mod scans;
pub mod security;
pub mod settings;
pub mod startup;
pub mod uninstall;
pub mod update;
pub mod vault;
mod portable;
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
    pub pending: Arc<PendingFixes>,
    pub executor: Arc<FixExecutor>,
    pub log: Arc<LogBuffer>,
    /// Kết quả quét (dọn rác, file trùng, sắp xếp) giữ trong Rust theo mã.
    pub recovery: Arc<pctool_core::cleanup::duplicates::Recovery>,
    pub scans: Arc<scans::ScanStore>,
    /// File kết quả gần nhất (video...), để nút "Mở thư mục" không phải nhận đường dẫn từ giao diện.
    pub last_output: Arc<Mutex<Option<PathBuf>>>,
    /// Kết quả chi tiết của lần chuyển Word <-> PDF gần nhất.
    pub word_result: Arc<Mutex<Option<word::WordResultView>>>,
    /// Bản mới tìm thấy lần kiểm tra gần nhất (giao diện không gửi link / mã SHA256).
    pub update: Arc<Mutex<Option<update::PendingUpdate>>>,
    /// Kết quả quét máy in gần nhất (nút sửa chỉ gửi số thứ tự máy in).
    pub printer: Arc<Mutex<Option<pctool_core::printer::PrinterReport>>>,
    /// Danh sách máy scan WIA tìm thấy gần nhất và kết quả scan gần nhất.
    pub scanner_devices: Arc<Mutex<Vec<pctool_core::scanner::ScannerDevice>>>,
    pub scanner_cache_file: Arc<Mutex<Option<PathBuf>>>,
    pub scanner_last: Arc<Mutex<Option<pctool_core::scanner::ScanResult>>>,
    /// Dịch vụ CamScan Connect (LAN).
    pub connect: Arc<pctool_core::connect::ConnectService>,
    /// File đang mở ở thẻ Xem file.
    pub inventory: Arc<inventory::Slot>,
    pub layout: layout::Slot,
    pub viewer: Arc<viewer::ViewerState>,
    /// Khu vực Cá nhân & Đám mây (khóa mật khẩu + phiên GitHub/Drive).
    pub vault: Arc<vault::VaultState>,
}

impl AppState {
    pub fn new(settings: Arc<SettingsService>, restore_points: Arc<dyn RestorePoints>) -> Self {
        Self {
            settings,
            jobs: Arc::new(Jobs::new()),
            pending: Arc::new(PendingFixes::new()),
            executor: Arc::new(FixExecutor::new(restore_points)),
            log: Arc::new(LogBuffer::new()),
            recovery: Arc::default(),
            scans: Arc::new(scans::ScanStore::new()),
            last_output: Arc::new(Mutex::new(None)),
            word_result: Arc::new(Mutex::new(None)),
            update: Arc::new(Mutex::new(None)),
            printer: Arc::new(Mutex::new(None)),
            scanner_devices: Arc::new(Mutex::new(Vec::new())),
            scanner_cache_file: Arc::new(Mutex::new(None)),
            scanner_last: Arc::new(Mutex::new(None)),
            connect: Arc::new(pctool_core::connect::ConnectService::default()),
            inventory: Arc::default(),
            layout: Default::default(),
            viewer: Arc::new(viewer::ViewerState::new()),
            vault: Arc::new(vault::VaultState::default_state()),
        }
    }
}

/// Khóa không bị "nhiễm độc" khi một luồng khác panic lúc đang giữ khóa.
pub(crate) fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
pub(crate) mod test_support;
