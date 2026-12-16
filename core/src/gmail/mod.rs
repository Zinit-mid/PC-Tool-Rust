//! Dọn dẹp Gmail an toàn: OAuth2 (lưu refresh token bằng DPAPI), quét theo nhóm & người gửi,
//! bảo vệ thư quan trọng / danh sách giữ lại, chuyển vào Thùng rác hoặc dọn sạch Thùng rác qua FixExecutor.

pub mod auth;
pub mod fixes;
pub mod http;
pub mod scan;
