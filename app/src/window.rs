//! Cửa sổ Tauri (chỉ Windows). Các lệnh ở đây chỉ là lớp mỏng gọi vào [`crate::bridge`].
//! Tên lệnh phải có trong `command_list.rs` và `capabilities/main.json`.

use std::sync::Arc;
use std::time::Duration;

use pctool_core::cleanup::{
    EmptyTrashFix, GrantFullAccessFix, RecycleBin, StubbornMoveToTrashFix, WindowsRecycleBin, junk,
};
use pctool_core::defender::{DefenderControl, DefenderService, local_utc_offset_secs};
use pctool_core::framework::{RestorePointService, SettingsService, logger};
use pctool_core::hardware::{HardwareReader, WmiHardwareReader, unix_now};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_dialog::DialogExt;

use crate::bridge::settings::{self, ChangeResult, SettingChange, SettingsView};
use crate::bridge::{
    AppState, EventSink, FixPreview, JobEvent, cleanup, defender, fixes, hardware, log,
};

/// Tham số dòng lệnh: mở cửa sổ, nạp giao diện, giao diện gọi được Rust thì tự thoát mã 0.
/// CI dùng để chứng minh WebView2 + giao diện + cầu nối chạy được.
pub const SELF_TEST_ARG: &str = "--tu-kiem";
/// Tự kiểm quá thời gian này thì thoát mã 3.
const SELF_TEST_TIMEOUT: Duration = Duration::from_secs(120);

struct SelfTest(bool);

/// Các dịch vụ thật của máy (PowerShell / WMI). Test của cầu nối dùng bản giả.
struct Services {
    hardware: Arc<dyn HardwareReader>,
    defender: Arc<dyn DefenderControl>,
    recycle_bin: Arc<dyn RecycleBin>,
}

/// Gửi sự kiện việc chạy nền lên cửa sổ (tên sự kiện "viec").
struct TauriSink(AppHandle);

impl EventSink for TauriSink {
    fn send(&self, event: JobEvent) {
        let _ = self.0.emit("viec", event);
    }
}

fn sink(app: &AppHandle) -> Arc<dyn EventSink> {
    Arc::new(TauriSink(app.clone()))
}

#[tauri::command]
fn ping() -> &'static str {
    "pong"
}

/// Giao diện báo đã nạp xong (và kết quả tự kiểm phía giao diện).
#[tauri::command]
fn bao_san_sang(app: AppHandle, self_test: State<'_, SelfTest>, ok: bool, loi: Option<String>) {
    if ok {
        logger::info("Giao diện đã sẵn sàng.");
    } else {
        logger::error(&format!(
            "Giao diện báo lỗi khi mở: {}",
            loi.as_deref().unwrap_or("không rõ")
        ));
    }
    if self_test.0 {
        logger::info(if ok {
            "Tự kiểm: ĐẠT."
        } else {
            "Tự kiểm: LỖI."
        });
        app.exit(if ok { 0 } else { 2 });
    }
}

#[tauri::command]
fn lay_cai_dat(state: State<'_, AppState>) -> SettingsView {
    settings::view(&state.settings)
}

#[tauri::command]
fn doi_cai_dat(
    state: State<'_, AppState>,
    thay_doi: SettingChange,
) -> Result<ChangeResult, String> {
    settings::change(&state.settings, thay_doi)
}

#[tauri::command]
fn lay_nhat_ky(state: State<'_, AppState>) -> Vec<String> {
    state.log.snapshot()
}

#[tauri::command]
fn mo_thu_muc_nhat_ky() -> Result<(), String> {
    log::open_log_dir()
}

/// Bấm Đồng ý trong hộp xác nhận. Trả về mã việc chạy nền.
#[tauri::command]
fn xac_nhan_sua(
    app: AppHandle,
    state: State<'_, AppState>,
    ma: u64,
    chay_thu: bool,
) -> Result<u64, String> {
    fixes::confirm(&state, sink(&app), ma, chay_thu)
}

/// Bấm Thôi trong hộp xác nhận.
#[tauri::command]
fn bo_sua(state: State<'_, AppState>, ma: u64) {
    state.pending.discard(ma);
}

/// Bấm Dừng.
#[tauri::command]
fn dung_viec(state: State<'_, AppState>, ma_viec: u64) -> bool {
    state.jobs.cancel(ma_viec)
}

/// Nút "Đọc thông số" (chỉ đọc). Trả về mã việc; kết quả đến qua sự kiện "viec".
#[tauri::command]
fn doc_phan_cung(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
) -> Result<u64, String> {
    hardware::start_read(&state, sink(&app), Arc::clone(&services.hardware), unix_now)
}

/// Nút "Kiểm tra trạng thái" Defender (chỉ đọc).
#[tauri::command]
fn kiem_tra_defender(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
) -> Result<u64, String> {
    defender::start_check(
        &state,
        sink(&app),
        Arc::clone(&services.defender),
        unix_now,
        local_utc_offset_secs,
    )
}

#[tauri::command]
fn xem_truoc_tat_defender(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    phut: i32,
) -> Result<FixPreview, String> {
    defender::preview_disable(&state, Arc::clone(&services.defender), phut)
}

#[tauri::command]
fn xem_truoc_bat_defender(state: State<'_, AppState>, services: State<'_, Services>) -> FixPreview {
    defender::preview_enable(&state, Arc::clone(&services.defender))
}

// ---------------------------------------------------------------- Dọn dẹp

/// Thẻ Dọn rác, nút "Quét" (chỉ đọc).
#[tauri::command]
fn quet_rac(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
) -> Result<u64, String> {
    cleanup::start_junk_scan(
        &state,
        sink(&app),
        junk::build_items(),
        Arc::clone(&services.recycle_bin),
    )
}

/// Nút "Dọn": chỉ nhận mã quét + mã các mục đã chọn.
#[tauri::command]
fn xem_truoc_don_rac(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma_quet: u64,
    cac_muc: Vec<String>,
) -> Result<FixPreview, String> {
    cleanup::preview_junk_clean(&state, Arc::clone(&services.recycle_bin), ma_quet, &cac_muc)
}

/// Hộp "Chọn thư mục" của Windows. Phải là lệnh async: hộp chọn chặn luồng chờ người dùng,
/// không được chặn luồng chính của cửa sổ. Đường dẫn trả về vẫn được lõi kiểm tra lại khi dùng.
#[tauri::command]
async fn chon_thu_muc(app: AppHandle) -> Result<Option<String>, String> {
    let picked = app
        .dialog()
        .file()
        .set_title("Chọn thư mục")
        .blocking_pick_folder();
    path_text(picked)
}

/// Hộp "Chọn file" của Windows (thẻ File cứng đầu).
#[tauri::command]
async fn chon_file(app: AppHandle) -> Result<Option<String>, String> {
    let picked = app
        .dialog()
        .file()
        .set_title("Chọn file")
        .blocking_pick_file();
    path_text(picked)
}

fn path_text(picked: Option<tauri_plugin_dialog::FilePath>) -> Result<Option<String>, String> {
    match picked {
        None => Ok(None),
        Some(p) => p
            .into_path()
            .map(|p| Some(p.to_string_lossy().into_owned()))
            .map_err(|_| "Không đọc được đường dẫn đã chọn.".to_string()),
    }
}

#[tauri::command]
fn quet_file_trung(
    app: AppHandle,
    state: State<'_, AppState>,
    duong_dan: String,
) -> Result<u64, String> {
    cleanup::start_duplicate_scan(&state, sink(&app), &duong_dan)
}

#[tauri::command]
fn xem_truoc_chuyen_trung(state: State<'_, AppState>, ma_quet: u64) -> Result<FixPreview, String> {
    cleanup::preview_duplicate_move(&state, ma_quet)
}

#[tauri::command]
fn goi_y_sap_xep(
    app: AppHandle,
    state: State<'_, AppState>,
    duong_dan: String,
) -> Result<u64, String> {
    cleanup::start_organize_plan(&state, sink(&app), &duong_dan)
}

#[tauri::command]
fn xem_truoc_sap_xep(state: State<'_, AppState>, ma_quet: u64) -> Result<FixPreview, String> {
    cleanup::preview_organize(&state, ma_quet)
}

/// Mã "CHUYEN <tên>" cần gõ cho đường dẫn đã chọn.
#[tauri::command]
fn ma_chuyen_vao_thung(duong_dan: String) -> Result<String, String> {
    cleanup::move_code_for(&duong_dan)
}

#[tauri::command]
fn xem_truoc_cap_quyen(
    state: State<'_, AppState>,
    duong_dan: String,
    ma: String,
) -> Result<FixPreview, String> {
    cleanup::preview_built(&state, &duong_dan, &ma, GrantFullAccessFix::new)
}

#[tauri::command]
fn xem_truoc_chuyen_vao_thung(
    state: State<'_, AppState>,
    duong_dan: String,
    ma: String,
) -> Result<FixPreview, String> {
    cleanup::preview_built(&state, &duong_dan, &ma, StubbornMoveToTrashFix::new)
}

#[tauri::command]
fn xem_truoc_don_thung(state: State<'_, AppState>, ma: String) -> Result<FixPreview, String> {
    cleanup::preview_built(&state, "", &ma, |_, code| EmptyTrashFix::new(code))
}

pub fn run() {
    let self_test = std::env::args().any(|a| a == SELF_TEST_ARG);
    let settings = Arc::new(SettingsService::open_default());
    let state = AppState::new(settings, Arc::new(RestorePointService::new()));
    let log_buffer = Arc::clone(&state.log);

    let result = tauri::Builder::default()
        .manage(state)
        .manage(SelfTest(self_test))
        .manage(Services {
            hardware: Arc::new(WmiHardwareReader::new()),
            defender: Arc::new(DefenderService::new()),
            recycle_bin: Arc::new(WindowsRecycleBin),
        })
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let handle = app.handle().clone();
            logger::subscribe(move |line| {
                log_buffer.push(line);
                let _ = handle.emit("nhat-ky", line);
            });
            logger::info("Mở PC Tool (giao diện Tauri).");
            if self_test {
                logger::info("Chạy tự kiểm (--tu-kiem).");
                std::thread::spawn(|| {
                    std::thread::sleep(SELF_TEST_TIMEOUT);
                    logger::error("Tự kiểm: quá 120 giây giao diện chưa báo sẵn sàng.");
                    std::process::exit(3);
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ping,
            bao_san_sang,
            lay_cai_dat,
            doi_cai_dat,
            lay_nhat_ky,
            mo_thu_muc_nhat_ky,
            xac_nhan_sua,
            bo_sua,
            dung_viec,
            doc_phan_cung,
            kiem_tra_defender,
            xem_truoc_tat_defender,
            xem_truoc_bat_defender,
            quet_rac,
            xem_truoc_don_rac,
            chon_thu_muc,
            chon_file,
            quet_file_trung,
            xem_truoc_chuyen_trung,
            goi_y_sap_xep,
            xem_truoc_sap_xep,
            ma_chuyen_vao_thung,
            xem_truoc_cap_quyen,
            xem_truoc_chuyen_vao_thung,
            xem_truoc_don_thung,
        ])
        .run(tauri::generate_context!());

    if let Err(e) = result {
        // Thường gặp nhất: máy thiếu WebView2. Không có cửa sổ để báo nên ghi vào nhật ký.
        logger::error(&format!("Không mở được cửa sổ PC Tool: {e}"));
        std::process::exit(1);
    }
}
