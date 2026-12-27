//! Cầu nối màn hình "Scan tài liệu" đa hãng (WIA 2.0 + eSCL mạng LAN) và bảng kiểm tra sau scan.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use pctool_core::framework::CancelToken;
use pctool_core::scanner::{
    self, ColorMode, DiscoveryResult, ScanOptions, ScanResult, ScanSource, ScannedPage,
    ScannerDevice, escl, jpeg_pdf,
};
use pctool_core::system::ScriptRunner;
use serde::{Deserialize, Serialize};

use super::findings::read_output;
use super::jobs::{EventSink, JobKind};
use super::{AppState, lock};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanForm {
    pub device_index: Option<usize>,
    pub source: String,
    pub color: String,
    pub dpi: u32,
    pub max_pages: Option<u32>,
    pub out_dir: Option<String>,
    pub name_prefix: Option<String>,
    pub export_pdf: Option<bool>,
    pub use_native_dialog: Option<bool>,
    /// `true`: nối thêm các trang mới vào bảng kết quả hiện tại.
    pub append: Option<bool>,
    /// Nếu có giá trị: scan lại đúng 1 trang và thay thế vào vị trí trang có `id` này.
    pub replace_page_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PagePreviewView {
    pub page: ScannedPage,
    pub data_url: String,
}

pub fn default_dir() -> String {
    scanner::default_scan_dir().display().to_string()
}

pub fn cached_devices(state: &AppState) -> Vec<ScannerDevice> {
    lock(&state.scanner_devices).clone()
}

pub fn last_result(state: &AppState) -> Option<ScanResult> {
    lock(&state.scanner_last).clone()
}

fn load_devices_cache(path: &Path) -> Vec<ScannerDevice> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<ScannerDevice>>(&raw).unwrap_or_default()
}

fn save_devices_cache(path: &Path, devices: &[ScannerDevice]) {
    let Some(parent) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(json) = serde_json::to_string_pretty(devices) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn persist_devices_if_configured(
    cache_slot: &Arc<Mutex<Option<PathBuf>>>,
    devices: &[ScannerDevice],
) {
    let path = lock(cache_slot).clone();
    if let Some(p) = path {
        save_devices_cache(&p, devices);
    }
}

fn merge_with_existing_escl(
    fresh: &mut Vec<ScannerDevice>,
    existing: &[ScannerDevice],
) {
    for net_dev in existing.iter().filter(|x| x.backend == "escl") {
        if !fresh.iter().any(|x| x.id == net_dev.id) {
            fresh.push(net_dev.clone());
        }
    }
}

/// Gắn tệp cache danh sách máy scan và nạp ngay vào bộ nhớ lúc mở app (0ms).
pub fn attach_cache(state: &AppState, cache_file: PathBuf) {
    let cached = load_devices_cache(&cache_file);
    *lock(&state.scanner_cache_file) = Some(cache_file);
    if !cached.is_empty() {
        let mut guard = lock(&state.scanner_devices);
        if guard.is_empty() {
            *guard = cached;
        }
    }
}

/// Dò nhanh danh sách máy scan WIA ở nền ngay khi khởi động app để sẵn sàng trước khi người dùng mở mục Scan.
pub fn warmup_devices(
    slot: Arc<Mutex<Vec<ScannerDevice>>>,
    cache_slot: Arc<Mutex<Option<PathBuf>>>,
    run: Arc<dyn ScriptRunner>,
) {
    let cancel = CancelToken::new();
    let Ok(mut res) = scanner::discover(run.as_ref(), &cancel) else {
        return;
    };
    if res.devices.is_empty() {
        return;
    }
    let updated = {
        let mut guard = lock(&slot);
        merge_with_existing_escl(&mut res.devices, &guard);
        *guard = res.devices;
        guard.clone()
    };
    persist_devices_if_configured(&cache_slot, &updated);
}

pub fn add_network_scanner(
    state: &AppState,
    ip: String,
    port: Option<u16>,
) -> Result<Vec<ScannerDevice>, String> {
    let dev = escl::probe_escl(&ip, port).map_err(|e| e.to_string())?;
    let snapshot = {
        let mut devs = lock(&state.scanner_devices);
        devs.retain(|d| d.id != dev.id);
        devs.push(dev);
        devs.clone()
    };
    persist_devices_if_configured(&state.scanner_cache_file, &snapshot);
    Ok(snapshot)
}

pub fn start_discover(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    run: Arc<dyn ScriptRunner>,
) -> Result<u64, String> {
    let slot = Arc::clone(&state.scanner_devices);
    let cache_slot = Arc::clone(&state.scanner_cache_file);
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Tìm máy scan",
        move |progress, cancel| {
            progress("Đang dò nhanh danh sách máy scan WIA 2.0 trên Windows...");
            let res: Result<DiscoveryResult, _> = scanner::discover(run.as_ref(), cancel).map(|mut d| {
                // Giữ lại các máy mạng eSCL mà người dùng đã thêm thủ công trước đó
                let snapshot = {
                    let mut guard = lock(&slot);
                    merge_with_existing_escl(&mut d.devices, &guard);
                    *guard = d.devices.clone();
                    guard.clone()
                };
                persist_devices_if_configured(&cache_slot, &snapshot);
                d
            });
            read_output(res, "Đã cập nhật danh sách máy scan.")
        },
    )
}

pub fn start_scan(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    run: Arc<dyn ScriptRunner>,
    form: ScanForm,
) -> Result<u64, String> {
    let use_dialog = form.use_native_dialog.unwrap_or(false);
    let device: ScannerDevice = if use_dialog {
        ScannerDevice {
            id: "wia-dialog".into(),
            name: "Hộp thoại chuẩn Windows WIA".into(),
            manufacturer: "Windows".into(),
            vendor: "Windows".into(),
            description: "Chọn máy trực tiếp từ hộp thoại Windows".into(),
            backend: "wia".into(),
            connection: "Hộp thoại Windows".into(),
            host: None,
            port: None,
            is_brother: false,
            supports_adf: false,
            supports_flatbed: true,
            supports_duplex: false,
            adf_ready: false,
        }
    } else {
        let idx = form
            .device_index
            .ok_or_else(|| "Chưa chọn máy scan. Hãy bấm 'Tìm máy scan' hoặc thêm máy mạng eSCL trước.".to_string())?;
        let devs = lock(&state.scanner_devices);
        devs.get(idx)
            .cloned()
            .ok_or_else(|| "Không thấy máy scan đã chọn. Hãy bấm 'Tìm máy scan' lại.".to_string())?
    };

    let replace_id = form
        .replace_page_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let append_mode = form.append.unwrap_or(false);

    let source = match form.source.as_str() {
        "flatbed" => ScanSource::Flatbed,
        "feeder" => ScanSource::Feeder,
        "duplex" => ScanSource::Duplex,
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

    let is_single_replace = replace_id.is_some();
    let opts = ScanOptions {
        device_id: device.id.clone(),
        source: if is_single_replace && source == ScanSource::Duplex {
            ScanSource::Feeder
        } else {
            source
        },
        color,
        dpi: form.dpi,
        max_pages: if is_single_replace {
            1
        } else {
            form.max_pages.unwrap_or(35).clamp(1, scanner::MAX_SCAN_PAGES)
        },
        out_dir,
        name_prefix: form.name_prefix.unwrap_or_else(|| "Scan".into()),
        // Khi nối thêm hoặc thay trang, ta sẽ ghép lại PDF sau khi gộp bảng
        export_pdf: if is_single_replace || append_mode {
            false
        } else {
            form.export_pdf.unwrap_or(true)
        },
        use_native_dialog: use_dialog,
    };
    scanner::validate_options(&opts).map_err(|e| e.to_string())?;

    let last_slot = Arc::clone(&state.scanner_last);
    let out_slot = Arc::clone(&state.last_output);
    let dev_label = device.name.clone();
    let title = if is_single_replace {
        "Scan lại trang"
    } else if append_mode {
        "Scan thêm trang"
    } else {
        "Scan tài liệu"
    };

    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        title,
        move |progress, cancel| {
            progress(&format!("Đang quét từ {dev_label}..."));
            let res = scanner::scan_document(run.as_ref(), &device, &opts, cancel).map(|fresh| {
                let mut guard = lock(&last_slot);
                let final_res = if let Some(ref rid) = replace_id {
                    if let (Some(existing), Some(new_page)) = (guard.as_mut(), fresh.pages.into_iter().next()) {
                        if let Some(slot_page) = existing.pages.iter_mut().find(|p| p.id == *rid) {
                            let old_num = slot_page.page_num;
                            *slot_page = ScannedPage {
                                page_num: old_num,
                                ..new_page
                            };
                        } else {
                            existing.pages.push(new_page);
                        }
                        renumber_pages(&mut existing.pages);
                        existing.pdf_path = None; // Cần xuất lại PDF sau khi thay trang
                        existing.warnings.extend(fresh.warnings);
                        existing.clone()
                    } else {
                        guard.clone().unwrap_or(ScanResult {
                            device_name: fresh.device_name,
                            source_used: fresh.source_used,
                            out_dir: fresh.out_dir,
                            name_prefix: fresh.name_prefix,
                            pages: Vec::new(),
                            pdf_path: None,
                            warnings: fresh.warnings,
                        })
                    }
                } else if append_mode {
                    if let Some(existing) = guard.as_mut() {
                        existing.pages.extend(fresh.pages);
                        renumber_pages(&mut existing.pages);
                        existing.pdf_path = None;
                        existing.warnings.extend(fresh.warnings);
                        existing.clone()
                    } else {
                        *guard = Some(fresh.clone());
                        fresh
                    }
                } else {
                    *guard = Some(fresh.clone());
                    fresh
                };

                if let Some(pdf) = &final_res.pdf_path {
                    *lock(&out_slot) = Some(PathBuf::from(pdf));
                } else if let Some(first) = final_res.pages.first() {
                    *lock(&out_slot) = Some(PathBuf::from(&first.path));
                }
                final_res
            });
            read_output(res, "Đã scan xong. Hãy nhấp vào từng dòng trong bảng để kiểm tra.")
        },
    )
}

pub fn preview_page(state: &AppState, page_id: &str) -> Result<PagePreviewView, String> {
    let page = {
        let guard = lock(&state.scanner_last);
        let res = guard
            .as_ref()
            .ok_or_else(|| "Chưa có bản scan nào để xem trước.".to_string())?;
        res.pages
            .iter()
            .find(|p| p.id == page_id.trim())
            .cloned()
            .ok_or_else(|| "Không tìm thấy trang scan đã chọn.".to_string())?
    };
    let data_url = scanner::encode_jpeg_data_url(&PathBuf::from(&page.path))
        .map_err(|e| e.to_string())?;
    Ok(PagePreviewView { page, data_url })
}

pub fn mark_page_status(
    state: &AppState,
    page_id: &str,
    status: &str,
) -> Result<ScanResult, String> {
    let clean = match status.trim() {
        "ok" => "ok",
        "rescan" => "rescan",
        "pending" => "pending",
        _ => return Err("Trạng thái đánh giá không hợp lệ.".into()),
    };
    let mut guard = lock(&state.scanner_last);
    let res = guard
        .as_mut()
        .ok_or_else(|| "Chưa có bản scan nào.".to_string())?;
    let page = res
        .pages
        .iter_mut()
        .find(|p| p.id == page_id.trim())
        .ok_or_else(|| "Không tìm thấy trang cần đánh giá.".to_string())?;
    page.review_status = clean.to_string();
    Ok(res.clone())
}

pub fn edit_page_order(
    state: &AppState,
    page_id: &str,
    action: &str,
) -> Result<ScanResult, String> {
    let mut guard = lock(&state.scanner_last);
    let res = guard
        .as_mut()
        .ok_or_else(|| "Chưa có bản scan nào.".to_string())?;
    match action.trim() {
        "reverse" => {
            res.pages.reverse();
        }
        "interleave" => {
            res.pages = scanner::interleave_pages(&res.pages, false);
        }
        "interleave_reverse" => {
            res.pages = scanner::interleave_pages(&res.pages, true);
        }
        "clear" => {
            res.pages.clear();
        }
        other => {
            let Some(idx) = res.pages.iter().position(|p| p.id == page_id.trim()) else {
                return Err("Không tìm thấy trang đã chọn.".into());
            };
            match other {
                "up" if idx > 0 => res.pages.swap(idx, idx - 1),
                "down" if idx + 1 < res.pages.len() => res.pages.swap(idx, idx + 1),
                "delete" => {
                    res.pages.remove(idx);
                }
                "up" | "down" => {}
                _ => return Err("Thao tác sắp xếp trang không hợp lệ.".into()),
            }
        }
    }
    renumber_pages(&mut res.pages);
    res.pdf_path = None; // Thay đổi danh sách -> cần xuất lại PDF
    Ok(res.clone())
}

/// Áp dụng sửa ảnh thật lên trang scan (xoay 90°/180°, làm rõ văn bản, xám, trắng đen) và trả về ảnh xem trước mới.
pub fn edit_page_image(
    state: &AppState,
    run: &dyn ScriptRunner,
    page_id: &str,
    op: &str,
) -> Result<PagePreviewView, String> {
    let target_path = {
        let guard = lock(&state.scanner_last);
        let res = guard
            .as_ref()
            .ok_or_else(|| "Chưa có bản scan nào để chỉnh sửa.".to_string())?;
        let page = res
            .pages
            .iter()
            .find(|p| p.id == page_id.trim())
            .ok_or_else(|| "Không tìm thấy trang scan cần sửa.".to_string())?;
        PathBuf::from(&page.path)
    };
    let cancel = pctool_core::framework::CancelToken::new();
    let (w, h, size_bytes) =
        scanner::edit_page_image(run, &target_path, op, &cancel).map_err(|e| e.to_string())?;

    let updated_page = {
        let mut guard = lock(&state.scanner_last);
        let res = guard
            .as_mut()
            .ok_or_else(|| "Phiên scan đã thay đổi.".to_string())?;
        let page = res
            .pages
            .iter_mut()
            .find(|p| p.id == page_id.trim())
            .ok_or_else(|| "Không tìm thấy trang scan sau khi sửa.".to_string())?;
        if w > 0 && h > 0 {
            page.width = w;
            page.height = h;
        }
        page.size_bytes = size_bytes;
        if let Ok(hash) = pctool_core::sha256::hex_of_file(&target_path) {
            page.sha256 = hash;
        }
        res.pdf_path = None;
        page.clone()
    };
    let data_url = scanner::encode_jpeg_data_url(&target_path).map_err(|e| e.to_string())?;
    Ok(PagePreviewView {
        page: updated_page,
        data_url,
    })
}

/// Nhập tệp ảnh có sẵn trên PC vào bảng kiểm tra scan (giống nút Import của NAPS2).
pub fn import_image(
    state: &AppState,
    run: &dyn ScriptRunner,
    src_path: &str,
    out_dir_opt: Option<String>,
    prefix_opt: Option<String>,
) -> Result<ScanResult, String> {
    let (out_dir, prefix) = {
        let guard = lock(&state.scanner_last);
        let dir = out_dir_opt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                guard
                    .as_ref()
                    .map(|r| r.out_dir.trim())
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
            })
            .unwrap_or_else(scanner::default_scan_dir);
        let pfx = prefix_opt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| guard.as_ref().map(|r| r.name_prefix.clone()))
            .unwrap_or_else(|| "TaiLieu-Scan".to_string());
        (dir, pfx)
    };
    let cancel = pctool_core::framework::CancelToken::new();
    let dest = scanner::import_image_to_scan_dir(
        run,
        &PathBuf::from(src_path.trim()),
        &out_dir,
        &prefix,
        &cancel,
    )
    .map_err(|e| e.to_string())?;

    let raw = std::fs::read(&dest).map_err(|e| format!("Không đọc được ảnh vừa nhập: {e}"))?;
    let (width, height) = jpeg_pdf::jpeg_dimensions(&raw).unwrap_or((0, 0));
    let file_name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "nhap.jpg".into());
    let new_page = ScannedPage {
        id: format!(
            "pg-{}",
            pctool_core::connect::random_hex(6).unwrap_or_else(|_| "imp".into())
        ),
        page_num: 1,
        path: dest.display().to_string(),
        file_name,
        size_bytes: raw.len() as u64,
        width,
        height,
        dpi: 300,
        color_mode: "color".into(),
        source_used: "import".into(),
        review_status: "pending".into(),
        sha256: pctool_core::sha256::hex_of_bytes(&raw),
        scanned_at: pctool_core::connect::unix_now().to_string(),
    };

    let mut guard = lock(&state.scanner_last);
    let final_res = if let Some(existing) = guard.as_mut() {
        existing.pages.push(new_page);
        renumber_pages(&mut existing.pages);
        existing.pdf_path = None;
        existing.clone()
    } else {
        let fresh = ScanResult {
            device_name: "Ảnh nhập từ máy tính".into(),
            source_used: "import".into(),
            out_dir: out_dir.display().to_string(),
            name_prefix: prefix,
            pages: vec![new_page],
            pdf_path: None,
            warnings: Vec::new(),
        };
        *guard = Some(fresh.clone());
        fresh
    };
    *lock(&state.last_output) = Some(dest);
    Ok(final_res)
}

pub fn export_review_pdf(
    state: &AppState,
    name_prefix: Option<String>,
    skip_rescan: bool,
) -> Result<ScanResult, String> {
    let (paths, out_dir, stem) = {
        let guard = lock(&state.scanner_last);
        let res = guard
            .as_ref()
            .ok_or_else(|| "Chưa có trang scan nào để xuất PDF.".to_string())?;
        let selected: Vec<PathBuf> = res
            .pages
            .iter()
            .filter(|p| !skip_rescan || p.review_status != "rescan")
            .map(|p| PathBuf::from(&p.path))
            .collect();
        if selected.is_empty() {
            return Err("Không có trang hợp lệ nào để xuất PDF.".into());
        }
        let stem = name_prefix
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&res.name_prefix)
            .to_string();
        let out_dir = if res.out_dir.is_empty() {
            scanner::default_scan_dir()
        } else {
            PathBuf::from(&res.out_dir)
        };
        (selected, out_dir, stem)
    };

    let pdf_path = jpeg_pdf::pack_jpegs_to_pdf(&paths, &out_dir, &stem).map_err(|e| e.to_string())?;
    *lock(&state.last_output) = Some(pdf_path.clone());

    let mut guard = lock(&state.scanner_last);
    let res = guard
        .as_mut()
        .ok_or_else(|| "Phiên scan đã thay đổi.".to_string())?;
    res.pdf_path = Some(pdf_path.display().to_string());
    Ok(res.clone())
}

/// Đưa bản scan gần nhất (PDF nếu có, hoặc các ảnh trang) thẳng vào hàng đợi gửi sang điện thoại CamScan.
pub fn send_last_to_phone(
    state: &AppState,
) -> Result<pctool_core::connect::ConnectStatusView, String> {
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

fn renumber_pages(pages: &mut [ScannedPage]) {
    for (i, p) in pages.iter_mut().enumerate() {
        p.page_num = (i + 1) as u32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::test_support::{FakeRestorePoints, TempDir};
    use pctool_core::framework::SettingsService;

    #[test]
    fn review_table_preview_mark_reorder_and_export_pdf() {
        let tmp = TempDir::new("scanner-review");
        let state = AppState::new(
            Arc::new(SettingsService::open(tmp.0.join("settings.json"))),
            Arc::new(FakeRestorePoints::default()),
        );
        let dir = tmp.0.join("out");
        std::fs::create_dir_all(&dir).unwrap();
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08];
        jpg.extend_from_slice(&1700u16.to_be_bytes());
        jpg.extend_from_slice(&1200u16.to_be_bytes());
        jpg.extend_from_slice(&[0x03, 0x01, 0x11, 0x00, 0xFF, 0xD9]);
        let p1 = dir.join("p1.jpg");
        let p2 = dir.join("p2.jpg");
        std::fs::write(&p1, &jpg).unwrap();
        std::fs::write(&p2, &jpg).unwrap();

        *lock(&state.scanner_last) = Some(ScanResult {
            device_name: "HP MFP".into(),
            source_used: "feeder".into(),
            out_dir: dir.display().to_string(),
            name_prefix: "KiemTra".into(),
            pages: vec![
                ScannedPage {
                    id: "id-1".into(),
                    page_num: 1,
                    file_name: "p1.jpg".into(),
                    path: p1.display().to_string(),
                    width: 1200,
                    height: 1700,
                    size_bytes: jpg.len() as u64,
                    sha256: "AA".into(),
                    source_used: "feeder".into(),
                    dpi: 300,
                    color_mode: "Màu".into(),
                    review_status: "pending".into(),
                    scanned_at: "10:00:00".into(),
                },
                ScannedPage {
                    id: "id-2".into(),
                    page_num: 2,
                    file_name: "p2.jpg".into(),
                    path: p2.display().to_string(),
                    width: 1200,
                    height: 1700,
                    size_bytes: jpg.len() as u64,
                    sha256: "BB".into(),
                    source_used: "feeder".into(),
                    dpi: 300,
                    color_mode: "Màu".into(),
                    review_status: "pending".into(),
                    scanned_at: "10:00:02".into(),
                },
            ],
            pdf_path: None,
            warnings: Vec::new(),
        });

        let preview = preview_page(&state, "id-1").unwrap();
        assert!(preview.data_url.starts_with("data:image/jpeg;base64,"));

        let marked = mark_page_status(&state, "id-1", "ok").unwrap();
        assert_eq!(marked.pages[0].review_status, "ok");

        let marked2 = mark_page_status(&state, "id-2", "rescan").unwrap();
        assert_eq!(marked2.pages[1].review_status, "rescan");

        let swapped = edit_page_order(&state, "id-2", "up").unwrap();
        assert_eq!(swapped.pages[0].id, "id-2");
        assert_eq!(swapped.pages[0].page_num, 1);

        let exported = export_review_pdf(&state, Some("BanChinhThuc".into()), true).unwrap();
        assert!(PathBuf::from(exported.pdf_path.unwrap()).is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_and_warmup_preserves_escl_and_persists_to_disk() {
        use pctool_core::framework::Error;
        use pctool_core::system::ProcessOutput;

        struct FakeDiscoverRunner(String);
        impl ScriptRunner for FakeDiscoverRunner {
            fn run(&self, _script: &str, _cancel: &CancelToken) -> Result<ProcessOutput, Error> {
                Ok(ProcessOutput {
                    exit_code: 0,
                    output: self.0.clone(),
                    error: String::new(),
                    timed_out: false,
                })
            }
        }

        let tmp = TempDir::new("scanner-cache");
        let cache_file = tmp.0.join("scan-devices.json");
        let cached_escl = ScannerDevice {
            id: "escl-192-168-1-50".into(),
            name: "Canon Wi-Fi".into(),
            manufacturer: "Canon".into(),
            vendor: "Canon".into(),
            description: "eSCL".into(),
            backend: "escl".into(),
            connection: "Mạng LAN (eSCL)".into(),
            host: Some("192.168.1.50".into()),
            port: Some(80),
            is_brother: false,
            supports_adf: true,
            supports_flatbed: true,
            supports_duplex: false,
            adf_ready: false,
        };
        save_devices_cache(&cache_file, &[cached_escl.clone()]);

        let state = AppState::new(
            Arc::new(SettingsService::open(tmp.0.join("settings.json"))),
            Arc::new(FakeRestorePoints::default()),
        );
        attach_cache(&state, cache_file.clone());
        assert_eq!(cached_devices(&state).len(), 1);
        assert_eq!(cached_devices(&state)[0].id, cached_escl.id);

        let fake_wia = r#"{"wiaServiceRunning":true,"devices":[{"id":"wia-brother","name":"Brother MFC-L2700DW LAN","manufacturer":"Brother","description":"Brother","backend":"wia","connection":"Mạng LAN / Wi-Fi (WIA)","isBrother":true,"supportsAdf":true,"supportsFlatbed":true,"supportsDuplex":true,"adfReady":false}]}"#;
        warmup_devices(
            Arc::clone(&state.scanner_devices),
            Arc::clone(&state.scanner_cache_file),
            Arc::new(FakeDiscoverRunner(fake_wia.into())),
        );

        let devs = cached_devices(&state);
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].id, "wia-brother");
        assert_eq!(devs[1].id, cached_escl.id);

        // Reload on next startup -> both devices ready immediately in 0ms
        let reloaded = load_devices_cache(&cache_file);
        assert_eq!(reloaded.len(), 2);
    }
}
