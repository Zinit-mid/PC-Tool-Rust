//! "Bác sĩ máy tính": app QUÉT (chỉ đọc) → gộp + che dữ liệu riêng tư → tìm trong Sổ tay lỗi →
//! (nếu có Ollama trên máy) AI giải thích → app kiểm tra lại câu trả lời → hiện / xuất báo cáo.
//!
//! Giai đoạn 1: chỉ quét và giải thích, CHƯA có nút sửa. AI chỉ được nhắc mã hành động trong
//! [`actions::ACTIONS`], không bao giờ viết hay chạy lệnh.
//! Chưa có giao diện (bước 5); mọi hàm ở đây chạy được trong luồng nền ([`scan::spawn_scan`]).

pub mod actions;
pub mod ai;
pub mod evidence;
pub mod mask;
pub mod notebook;
pub mod report;
pub mod scan;
mod scripts;

pub use evidence::{Area, Evidence, Section, SectionStatus};
pub use scan::{DoctorScan, DoctorScanner, NEEDS_ADMIN, spawn_scan};
