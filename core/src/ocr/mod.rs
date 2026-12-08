//! Đọc chữ từ ảnh và PDF (Tesseract, tiếng Việt + Anh).
//! Viết lại từ PCTool.Core/Ocr (C#) và phần OCR của OcrView, kèm cải tiến:
//! - Xét từng trang PDF: lấy lớp chữ có sẵn trước (PDFium), chỉ OCR trang scan, trang thiếu chữ,
//!   trang lỗi font/dấu, hoặc chỉ vùng ảnh của trang lẫn lộn (không bỏ sót, không lặp).
//! - Giữ thứ tự đọc (nhiều cột, bảng, danh sách đánh số) — theo quy tắc đoán, không tuyệt đối.
//! - Báo từng trang đọc bằng cách nào, độ tin cậy OCR; cho OCR lại từng trang.
//! - Dữ liệu ngôn ngữ và pdfium.dll tải bản ghim, bắt buộc khớp SHA256.
//! - Một trang lỗi không làm mất chữ các trang khác.
//!
//! Chỉ ĐỌC file người dùng chọn. Việc tải/cài (Tesseract, dữ liệu, pdfium.dll) là các
//! [`crate::framework::Fix`] chạy qua FixExecutor.

pub mod bmp;
pub mod classify;
pub mod download;
pub mod input;
pub mod job;
pub mod layout;
pub mod model;
pub mod pdfium;
pub mod tesseract;
pub mod vision;

pub use classify::PageMethod;
pub use download::{PdfiumFix, TesseractDataFix};
pub use job::{OcrReport, PageReport, ReadOptions, read_file, read_pdf, reocr_pages};
pub use tesseract::OcrLayout;

#[cfg(test)]
pub(crate) mod real_tests;
