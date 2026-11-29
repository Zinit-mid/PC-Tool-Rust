//! Chuyển Word <-> PDF bằng chính Microsoft Word trên máy (cần cài Word).
//! Viết lại từ PCTool.Core/Pdf/WordConvert.cs (C#), kèm cải tiến:
//! - Luôn tạo file MỚI (giữ chỗ tên trước, không bao giờ đè), không sửa file gốc.
//! - Trước khi chuyển PDF → Word: cảnh báo trang scan, trang lẫn ảnh, lỗi font/dấu, nhiều cột, bảng.
//! - Sau khi chuyển: so số trang, chữ, con số, số thứ tự đầu dòng ở mức kiểm tra được; chỉ ra chỗ
//!   nghi lệch. Không bao giờ khẳng định "giữ nguyên 100%".
//! - Quá giờ / bấm Dừng: chỉ đóng đúng Word do PC Tool mở (PID + giờ khởi động + `/Automation`),
//!   không đóng Word người dùng đang mở; xóa file dở của lần chạy này.
//! - Tắt macro khi mở file, đóng Word không lưu, mở file kèm mật khẩu giả để không treo.
//!
//! CHƯA KIỂM CHỨNG với Word thật: CI không có Microsoft Word, mọi hành vi của Word trong test là giả.

pub mod input;
pub mod job;
pub mod precheck;
pub mod script;
pub mod text;
pub mod verify;

pub use input::Direction;
pub use job::{
    ConvertRequest, ConvertResult, PdfOpenError, PdfOpener, PdfiumOpener, PowerShellWordRunner,
    TextDoc, WordRunner, convert, precheck_pdf, save_text_as, text_doc_path,
};
pub use precheck::{PageWarning, PreCheck, WarningKind};
pub use verify::{Issue, Verdict, VerifyReport};

#[cfg(test)]
mod real_tests;
