//! Cài nhanh: danh sách app (mặc định, gợi ý, bộ chọn sẵn, app người dùng tự thêm), cài bằng winget,
//! tạo lối tắt web ra Desktop, mở trang tải. Viết lại từ PCTool.Core/AppInstaller (C#).
//!
//! Mọi việc cài/tạo lối tắt/mở trang là một `Fix` ([`InstallAppFix`]) và chỉ chạy qua `FixExecutor`.
//! winget chạy qua `ProcessRunner` với danh sách tham số, không qua shell. Dữ liệu người dùng nhập
//! được kiểm tra khi lưu, khi đọc file và kiểm tra lại ngay trước khi cài.

pub mod browser;
pub mod catalog;
pub mod entry;
pub mod icons;
pub mod install;

pub use catalog::{
    AppCatalog, AppProfile, CatalogOpResult, CatalogState, ImportError, ImportResult, PROFILES,
};
pub use entry::{AppEntry, AppKind};
pub use install::{InstallAppFix, WingetCheck};
