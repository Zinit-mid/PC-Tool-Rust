//! Cầu nối màn hình "Scan từ máy in" (WIA 2.0, tối ưu Brother MFC-L2701D/DW).

use std::path::PathBuf;
use std::sync::Arc;

use pctool_core::scanner::{
    self, ColorMode, DiscoveryResult, ScanOptions, ScanResult, ScanSource, ScannerDevice,
};
use pctool_core::system::ScriptRunner;
use serde::Deserialize;

use super::findings::read_output;
use super::jobs::{EventSink, JobKind};
use super::{AppState, lock};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanForm {
    pub device_index: usize,
    pub source: String,
    pub color: String,
    pub dpi: u32,
    pub max_pages: Option<u32>,
    pub out_dir: Option<String>,
    pub name_prefix: Option<String>,
    pub export_pdf: Option<bool>,
}

pub fn default_dir() -> String {
    scanner::default_scan_dir().display().to_string()
}

pub fn last_result(state: &AppState) -> Option<ScanResult> {
    lock(&state.scanner_last).clone()
}

pub fn start_discover(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    run: Arc<dyn ScriptRunner>,
) -> Result<u64, String> {
    let slot = Arc::clone(&state.scanner_devices);
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Tìm máy scan",
        move |progress, cancel| {
            progress("Đang dò máy scan WIA 2.0 (Brother MFC-L2701 / USB / Wi-Fi)...");
            let res: Result<DiscoveryResult, _> = scanner::discover(run.as_ref(), cancel).map(|d| {
                *lock(&slot) = d.devices.clone();
                d
            });
            read_output(res, "Đã quét danh sách máy scan.")
        },
    )
}

pub fn start_scan(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    run: Arc<dyn ScriptRunner>,
    form: ScanForm,
) -> Result<u64, String> {
    let device: ScannerDevice = {
        let devs = lock(&state.scanner_devices);
        devs.get(form.device_index)
            .cloned()
            .ok_or_else(|| "Chưa thấy máy scan đã chọn. Hãy bấm 'Tìm máy scan' trước.".to_string())?
    };

    let source = match form.source.as_str() {
        "flatbed" => ScanSource::Flatbed,
        "feeder" => ScanSource::Feeder,
        _ => ScanSource::Auto,
    };
    let color = match form.color.as_str() {
        "gray" | "grayscale" => ColorMode::Grayscale,
        "bw" | "blackWhite" => ColorMode::BlackWhite,
        _ => ColorMode::Color,
    };
    let out_dir = form
        .out_dir
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(scanner::default_scan_dir);

    let opts = ScanOptions {
        device_id: device.id.clone(),
        source,
        color,
        dpi: form.dpi,
        max_pages: form.max_pages.unwrap_or(35).clamp(1, scanner::MAX_SCAN_PAGES),
        out_dir,
        name_prefix: form.name_prefix.unwrap_or_else(|| "Scan".into()),
        export_pdf: form.export_pdf.unwrap_or(true),
    };
    scanner::validate_options(&opts).map_err(|e| e.to_string())?;

    let last_slot = Arc::clone(&state.scanner_last);
    let out_slot = Arc::clone(&state.last_output);
    let dev_label = device.name.clone();

    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Scan tài liệu",
        move |progress, cancel| {
            progress(&format!("Đang quét từ {dev_label}..."));
            let res = scanner::scan_document(run.as_ref(), &opts, cancel).map(|result| {
                if let Some(pdf) = &result.pdf_path {
                    *lock(&out_slot) = Some(PathBuf::from(pdf));
                } else if let Some(first) = result.pages.first() {
                    *lock(&out_slot) = Some(PathBuf::from(&first.path));
                }
                *lock(&last_slot) = Some(result.clone());
                result
            });
            read_output(res, "Đã scan xong tài liệu.")
        },
    )
}

/// Đưa bản scan gần nhất (PDF nếu có, hoặc các ảnh trang) thẳng vào hàng đợi gửi sang điện thoại CamScan.
pub fn send_last_to_phone(state: &AppState) -> Result<pctool_core::connect::ConnectStatusView, String> {
    let last = lock(&state.scanner_last)
        .clone()
        .ok_or_else(|| "Chưa có bản scan gần nhất để gửi sang điện thoại.".to_string())?;
    if let Some(pdf) = last.pdf_path {
        state
            .connect
            .queue_outbox_file(&PathBuf::from(pdf))
            .map_err(|e| e.to_string())?;
    } else {
        for page in &last.pages {
            state
                .connect
                .queue_outbox_file(&PathBuf::from(&page.path))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(state.connect.status())
}
