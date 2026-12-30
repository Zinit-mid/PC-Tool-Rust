//! Logic của PCTool (không có giao diện).

pub mod cleanup;
pub mod connect;
pub mod defender;
pub mod doctor;
pub mod filee;
pub mod framework;
pub mod gdrive;
pub mod github;
pub mod gmail;
pub mod hardware;
pub mod installer;
pub mod netspeed;
pub mod ocr;
pub mod office;
pub mod pdftools;
pub mod perf;
pub mod printer;
pub mod scanner;
pub mod security;
pub mod sha256;
pub mod startup;
pub mod system;
pub mod uninstall;
pub mod update;
pub mod vault;
pub mod video;
pub mod word;

/// Tên app, dùng chung cho core và app.
pub const APP_NAME: &str = "Tool PC";
