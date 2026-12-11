//! Quét bảo mật & Chạy ngầm: (1) quét virus bằng Windows Defender có sẵn (không tự viết
//! antivirus), (2) tìm tiến trình đáng ngờ / ngốn tài nguyên và dừng qua FixExecutor,
//! (3) tắt / bật lại các mục theo dõi - quảng cáo của Windows (hoàn tác được).

pub mod defender_scan;
pub mod processes;
pub mod telemetry;
