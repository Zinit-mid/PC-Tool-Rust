//! Gỡ ứng dụng: danh sách chương trình đã cài (Registry, CHỈ ĐỌC), gỡ bằng chính trình gỡ của
//! chương trình, ứng dụng Microsoft Store, dừng tiến trình đang chạy, chuyển tàn dư vào nơi cách ly.
//! Viết lại từ PCTool.Core/Uninstall (C#).
//!
//! Mọi thao tác thay đổi máy là một `Fix` và chỉ chạy qua `FixExecutor`
//! (Chế độ an toàn → chạy thử → điểm khôi phục → thực hiện → kiểm tra lại → nhật ký).
//! Tàn dư chỉ được CHUYỂN chỗ, không xóa; không dọn Registry.

pub mod activity;
pub mod bloat;
pub mod command;
pub mod leftovers;
pub mod program;
pub mod store;
mod text;
#[cfg(windows)]
pub(crate) use text::expand_env as expand_env_vars;

pub use activity::{AppActivity, AppActivityScanner, InstallPathGuard, StopAppFix};
pub use bloat::{is_bloat, suggest_bloat};
pub use command::{UninstallCommand, UninstallFix};
pub use leftovers::{LeftoverFolder, LeftoverMoveFix, LeftoverRoots, LeftoverScanner};
pub use program::{
    Date, InstalledProgram, ProgramDates, ProgramIcon, ProgramList, UninstallPolicy,
    UninstallVerdict, parse_installed_programs, read_installed_programs_registry,
    scan_installed_programs,
};
pub use store::{StoreApp, StoreAppFix, StoreAppPolicy, parse_store_apps, scan_store_apps};
