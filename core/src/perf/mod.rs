//! Tăng tốc cho máy yếu: đo thời gian ([`PerfTimer`]), xếp hạng máy ([`MachineProfile`]),
//! Chế độ máy yếu ([`WorkPlan`]) và ưu tiên thấp cho chương trình phụ.
//! Viết lại từ PCTool.Core/Perf (C#). Chỉ ĐỌC cấu hình máy, không đổi gì vĩnh viễn.

mod machine;
mod plan;
mod timer;
pub(crate) mod win;

pub use machine::{DISK_SCRIPT, DiskKind, MachineProfile, MachineTier, parse_disk, read_profile};
pub use plan::{
    BackgroundIoScope, LowEndMode, WorkPlan, current_plan, low_priority_children, set_plan,
};
pub use timer::{PerfSample, PerfTimer, format_elapsed, format_sample};
