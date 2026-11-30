//! Công cụ PDF: tách, ghép, lấy trang, xoay trang. Viết lại từ PCTool.Core/Pdf/PdfOps.cs (C#).
//! Dùng PDFium (đã có cho phần đọc chữ), không thêm thư viện mới.
//! Chưa làm "ảnh sang PDF" của bản C# (ảnh PNG cần thêm thư viện đọc ảnh).

pub mod ops;
pub mod pages;
pub mod view;

pub use ops::{MergeItem, PdfJob, PdfOutcome, page_count, run};
