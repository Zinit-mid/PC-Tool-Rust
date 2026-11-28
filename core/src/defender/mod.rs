//! Windows Defender: xem trạng thái, tắt TẠM bảo vệ thời gian thực 15/30/60 phút có hẹn giờ
//! tự bật lại, và bật lại ngay. Viết lại từ PCTool.Core/Defender (C#).
//!
//! Quy tắc an toàn (CLAUDE.md quy tắc 4 và 7):
//! - Tạo tác vụ hẹn giờ bật lại (Task Scheduler, chạy bằng SYSTEM) TRƯỚC khi tắt. Hẹn giờ lỗi thì không tắt.
//! - Chỉ cho 15, 30 hoặc 60 phút. Không bao giờ tắt vĩnh viễn.
//! - Không tìm cách vượt Tamper Protection: Windows không cho tắt thì chỉ báo lại và hướng dẫn.
//! - Mọi thao tác thay đổi máy là một `Fix`, chỉ chạy qua `FixExecutor`.

mod fixes;
mod service;
mod status;

pub use fixes::{
    DefenderCheck, DisableDefenderFix, EnableDefenderFix, analyze, local_utc_offset_secs,
};
pub use service::{DefenderControl, DefenderOpResult, DefenderService};
pub use status::{ALLOWED_MINUTES, DefenderStatus, DefenderTimerState, is_allowed_minutes};
