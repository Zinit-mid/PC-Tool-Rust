//! Thông số phần cứng và sức khỏe máy. CHỈ ĐỌC, không thay đổi gì trên máy.
//! Viết lại từ PCTool.Core/Hardware (C#).

mod analyzer;
mod parser;
mod reader;
mod report;
mod time;

pub use analyzer::analyze;
pub use parser::parse;
pub use reader::{HardwareHealthCheck, HardwareReader, WmiHardwareReader};
pub use report::{
    BatteryInfo, BoardInfo, CpuInfo, DiskInfo, GpuInfo, HardwareReport, OsInfo, VolumeInfo,
    format_bytes,
};
pub use time::{parse_iso8601, unix_now};
