//! Khung chung: Check → Finding → Fix, bộ thực thi FixExecutor, quét, nhật ký, cài đặt.
//! Viết lại từ PCTool.Core/Framework (C#).

pub mod atomic_file;
mod cancel;
mod error;
mod executor;
mod finding;
mod fix_result;
pub mod local_time;
pub mod logger;
pub mod paths;
pub mod restore_point;
mod scan;
pub mod settings;
mod severity;

pub use cancel::CancelToken;
pub use error::Error;
pub use executor::{FixExecutor, FixOptions};
pub use finding::{Check, Finding, Fix};
pub use fix_result::{FixOutcome, FixResult};
pub use restore_point::{RestorePointResult, RestorePointService, RestorePointStatus};
pub use scan::{CheckFailure, ScanProgress, ScanReport, run_scan};
pub use settings::{SettingsData, SettingsService};
pub use severity::Severity;

#[cfg(test)]
pub(crate) mod test_doubles;
