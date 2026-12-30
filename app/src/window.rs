//! Cửa sổ Tauri (chỉ Windows). Các lệnh ở đây chỉ là lớp mỏng gọi vào [`crate::bridge`].
//! Tên lệnh phải có trong `command_list.rs` và `capabilities/main.json`.

use std::sync::Arc;
use std::time::Duration;

use pctool_core::cleanup::{
    EmptyTrashFix, GrantFullAccessFix, RecycleBin, StubbornMoveToTrashFix, WindowsRecycleBin,
    WindowsTrash, junk,
};
use pctool_core::defender::{DefenderControl, DefenderService, local_utc_offset_secs};
use pctool_core::framework::{CancelToken, RestorePointService, SettingsService, logger};
use pctool_core::hardware::{HardwareReader, WmiHardwareReader, unix_now};
use pctool_core::system::{PowerShellRunner, ScriptRunner};
use pctool_core::video::convert::{ConversionOptions, TargetFormat};
use pctool_core::word::PowerShellWordRunner;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_dialog::DialogExt;

use crate::bridge::doctor::{self, DoctorInfo, DoctorServices, RealDoctor};
use crate::bridge::installer::{
    self, CatalogView, ChangeView, InstallerServices, NewApp, RealInstaller,
};
use crate::bridge::inventory;
use crate::bridge::layout;
use crate::bridge::notebook::{self, EntryForm, NotebookView};
use crate::bridge::ocr::{self, OcrServices, OcrStatus, RealOcr};
use crate::bridge::pdftools::{self, PdfToolForm, PdfToolServices, RealPdfTools};
use crate::bridge::settings::{self, ChangeResult, SettingChange, SettingsView};
use crate::bridge::uninstall::{self, RealUninstall, UninstallServices};
use crate::bridge::update::{self as app_update, RealUpdate, UpdateServices};
use crate::bridge::video::{self, EncodeChoice, RealVideo, VideoServices, VideoStatus};
use crate::bridge::viewer::{self, RealViewer, ViewerServices};
use crate::bridge::word::{self, RealWord, WordResultView, WordServices};
use crate::bridge::{
    AppState, EventSink, FixPreview, JobEvent, cleanup, connect, defender, fixes, gmail, hardware,
    log, lowend, netspeed, overview, printer, scanner, security, startup,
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
    installer: Arc<dyn InstallerServices>,
    uninstall: Arc<dyn UninstallServices>,
    video: Arc<dyn VideoServices>,
    ocr: Arc<dyn OcrServices>,
    word: Arc<dyn WordServices>,
    pdftools: Arc<dyn PdfToolServices>,
    viewer: Arc<dyn ViewerServices>,
    doctor: Arc<dyn DoctorServices>,
    update: Arc<dyn UpdateServices>,
    /// PowerShell cho màn Máy in.
    printer: Arc<dyn ScriptRunner>,
    /// PowerShell cho màn Scan tài liệu (WIA 2.0, timeout dài cho khay ADF 35 tờ).
    scanner: Arc<dyn ScriptRunner>,
    /// Gỡ / cài driver máy in.
    printer_drivers: printer::DriverDeps,
    /// Đo tốc độ mạng (curl.exe + Cloudflare).
    netspeed: Arc<netspeed::NetSpeedDeps>,
    /// Trang Khởi động cùng Windows.
    startup: Arc<dyn startup::StartupServices>,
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
fn ping(self_test: State<'_, SelfTest>) -> &'static str {
    if self_test.0 {
        "pong-self-test"
    } else {
        "pong"
    }
}

/// Giao diện báo đã nạp xong (và kết quả tự kiểm phía giao diện).
#[tauri::command]
fn bao_san_sang(app: AppHandle, self_test: State<'_, SelfTest>, ok: bool, loi: Option<String>) {
    if ok {
        logger::info("Giao diện đã sẵn sàng.");
        if !self_test.0 {
            app_update::cleanup_on_start(&RealUpdate);
        }
        pctool_core::perf::PerfTimer::record(
            "Mở app (tới lúc giao diện sẵn sàng)",
            pctool_core::perf::PerfTimer::since_process_start(),
        );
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

/// Công tắc "Máy yếu" ở thanh trên: trạng thái hiện tại.
#[tauri::command]
fn may_yeu(state: State<'_, AppState>) -> lowend::LowEndView {
    lowend::view(&state.settings)
}

/// Đổi công tắc "Máy yếu": "auto" / "on" / "off".
#[tauri::command]
fn doi_may_yeu(state: State<'_, AppState>, che_do: String) -> Result<lowend::LowEndView, String> {
    lowend::change(&state.settings, &che_do)
}

/// Trang Khởi động: đọc danh sách (chỉ đọc). Kết quả đến qua sự kiện "viec".
#[tauri::command]
fn quet_khoi_dong(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
) -> Result<u64, String> {
    startup::start_scan(&state, sink(&app), Arc::clone(&services.startup))
}

/// Trang Khởi động: xem trước Tắt / Bật lại một dòng.
#[tauri::command]
fn xem_truoc_doi_khoi_dong(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma_ds: u64,
    dong: usize,
    bat: bool,
) -> Result<FixPreview, String> {
    startup::preview_toggle(&state, services.startup.as_ref(), ma_ds, dong, bat)
}

/// Quét virus bằng Windows Defender: loai = "quick" hoặc "full".
#[tauri::command]
fn quet_virus(app: AppHandle, state: State<'_, AppState>, loai: String) -> Result<u64, String> {
    security::start_virus_scan(&state, sink(&app), &loai)
}

/// Đọc trạng thái Defender và các mối đe dọa gần đây (chỉ đọc).
#[tauri::command]
fn doc_defender(app: AppHandle, state: State<'_, AppState>) -> Result<u64, String> {
    security::start_defender_status(&state, sink(&app))
}

/// Đọc danh sách tiến trình đang chạy (chỉ đọc).
#[tauri::command]
fn quet_tien_trinh(app: AppHandle, state: State<'_, AppState>) -> Result<u64, String> {
    security::start_process_scan(&state, sink(&app))
}

/// Xem trước việc dừng các tiến trình đã chọn.
#[tauri::command]
fn xem_truoc_dung_tien_trinh(
    state: State<'_, AppState>,
    muc: Vec<pctool_core::security::processes::ProcRef>,
) -> Result<FixPreview, String> {
    security::preview_stop(&state, muc)
}

/// Đọc trạng thái các mục theo dõi / quảng cáo (chỉ đọc).
#[tauri::command]
fn quet_theo_doi(app: AppHandle, state: State<'_, AppState>) -> Result<u64, String> {
    security::start_telemetry_scan(&state, sink(&app))
}

/// Xem trước tắt / bật lại các mục theo dõi / quảng cáo theo mã.
#[tauri::command]
fn xem_truoc_doi_theo_doi(
    state: State<'_, AppState>,
    ma: Vec<String>,
    bat: bool,
) -> Result<FixPreview, String> {
    security::preview_telemetry(&state, ma, bat)
}

/// Trang Gmail: kiểm tra trạng thái đăng nhập và danh sách giữ lại.
#[tauri::command]
fn trang_thai_gmail(state: State<'_, AppState>) -> Result<gmail::GmailStatusView, String> {
    gmail::status(&state)
}

/// Trang Gmail: đăng nhập OAuth2 (mở trình duyệt, lưu refresh_token bằng DPAPI).
#[tauri::command]
fn dang_nhap_gmail(
    app: AppHandle,
    state: State<'_, AppState>,
    client_id: String,
    client_secret: String,
) -> Result<u64, String> {
    gmail::start_login(&state, sink(&app), client_id, client_secret)
}

/// Trang Gmail: đăng xuất và xóa token đã lưu.
#[tauri::command]
fn dang_xuat_gmail(state: State<'_, AppState>) -> Result<(), String> {
    gmail::logout(&state)
}

/// Trang Gmail: lưu danh sách địa chỉ / tên miền luôn giữ lại.
#[tauri::command]
fn luu_giu_lai_gmail(
    state: State<'_, AppState>,
    danh_sach: Vec<String>,
) -> Result<Vec<String>, String> {
    gmail::update_keep_list(&state, danh_sach)
}

/// Trang Gmail: quét hộp thư (mặc định Hộp thư đến, 100 thư mỗi lần) có chọn phạm vi, từ khóa và phân trang.
#[tauri::command]
fn quet_gmail(
    app: AppHandle,
    state: State<'_, AppState>,
    pham_vi: Option<String>,
    tu_khoa: Option<String>,
    page_token: Option<String>,
) -> Result<u64, String> {
    gmail::start_scan(&state, sink(&app), pham_vi, tu_khoa, page_token)
}

/// Trang Gmail: xem trước chuyển các thư đã chọn vào Thùng rác Gmail.
#[tauri::command]
fn xem_truoc_chuyen_thung_gmail(
    state: State<'_, AppState>,
    ids: Vec<String>,
    tieu_de_mau: Vec<String>,
) -> Result<FixPreview, String> {
    gmail::preview_trash(&state, ids, tieu_de_mau)
}

/// Trang Gmail: xem trước dọn sạch Thùng rác Gmail (xóa vĩnh viễn).
#[tauri::command]
fn xem_truoc_don_thung_gmail(state: State<'_, AppState>) -> Result<FixPreview, String> {
    gmail::preview_empty_trash(&state)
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

/// Đọc bố cục phân vùng ở luồng nền, không thay đổi máy.
#[tauri::command]
async fn quet_phan_vung(disk: Option<u32>, partition: Option<u32>) -> Result<crate::bridge::disks::DiskReport, String> {
    tauri::async_runtime::spawn_blocking(move || crate::bridge::disks::inspect(&CancelToken::new(), disk.zip(partition), disk.is_none()).map_err(|e| e.to_string()))
        .await.map_err(|e| e.to_string())?
}

/// Đọc lại bố cục thật ở Rust trước khi tạo yêu cầu xác nhận dùng một lần.
#[tauri::command]
async fn xem_truoc_phan_vung(state: State<'_, AppState>, yeu_cau: crate::bridge::disks::Request) -> Result<FixPreview, String> {
    if yeu_cau.token.len() != 64 { return Err("Thông tin ổ đĩa không hợp lệ. Hãy quét lại.".into()); }
    let fix = tauri::async_runtime::spawn_blocking(move || {
        let report = crate::bridge::disks::inspect(&CancelToken::new(), Some((yeu_cau.disk,yeu_cau.partition)), false).map_err(|e| e.to_string())?;
        crate::bridge::disks::prepare(&report, yeu_cau)
    }).await.map_err(|e| e.to_string())??;
    Ok(fixes::preview(&state, Box::new(fix)))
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

/// Nút "Bắt đầu đo" tốc độ mạng (chỉ đọc). Trả về mã việc; kết quả đến qua sự kiện "viec".
#[tauri::command]
fn do_toc_do_mang(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
) -> Result<u64, String> {
    netspeed::start_test(
        &state,
        sink(&app),
        Arc::clone(&services.netspeed),
        netspeed::now_text,
    )
}

/// Lịch sử 10 lần đo tốc độ mạng gần nhất.
#[tauri::command]
fn lich_su_toc_do_mang(services: State<'_, Services>) -> Vec<pctool_core::netspeed::HistoryEntry> {
    netspeed::history(&services.netspeed)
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

/// Nút "Mở cài đặt Tamper Protection": chỉ MỞ trang của Windows Security để người dùng tự gạt.
#[tauri::command]
fn mo_cai_dat_tamper() -> Result<(), String> {
    defender::open_tamper_settings()
}

#[tauri::command]
fn xem_truoc_bat_defender(state: State<'_, AppState>, services: State<'_, Services>) -> FixPreview {
    defender::preview_enable(&state, Arc::clone(&services.defender))
}

// ---------------------------------------------------------------- Máy in

/// Nút "Quét máy in" (chỉ đọc). Kết quả đến qua sự kiện "viec".
#[tauri::command]
fn quet_may_in(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
) -> Result<u64, String> {
    printer::start_scan(&state, sink(&app), Arc::clone(&services.printer))
}

/// Danh sách lỗi máy in hay gặp (chữ hướng dẫn, chỉ đọc).
#[tauri::command]
fn loi_may_in_hay_gap() -> &'static [pctool_core::printer::CommonError] {
    printer::common_errors()
}

/// Nút sửa máy in: giao diện chỉ gửi loại nút + số thứ tự máy in trong kết quả quét.
#[tauri::command]
fn xem_truoc_sua_may_in(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    loai: String,
    so: Option<usize>,
) -> Result<FixPreview, String> {
    printer::preview_fix(&state, Arc::clone(&services.printer), &loai, so)
}

/// Nút "Mở trang Máy in" / "Mở Trình quản lý thiết bị" (đích cố định).
#[tauri::command]
fn mo_cua_so_may_in(loai: String) -> Result<(), String> {
    printer::open(&loai)
}

/// Nút "Gỡ máy in và driver" (sao lưu trước, qua hộp xác nhận).
#[tauri::command]
fn xem_truoc_go_may_in(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    so: Option<usize>,
) -> Result<FixPreview, String> {
    printer::preview_remove(&state, &services.printer_drivers, so)
}

/// Danh sách bản sao lưu driver (để cài lại).
#[tauri::command]
fn ds_sao_luu_driver(services: State<'_, Services>) -> Vec<pctool_core::printer::BackupRecord> {
    printer::backups(&services.printer_drivers)
}

#[tauri::command]
fn xem_truoc_cai_lai_driver(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma: String,
) -> Result<FixPreview, String> {
    printer::preview_reinstall(&state, &services.printer_drivers, &ma)
}

/// Hộp chọn file driver .inf.
#[tauri::command]
async fn chon_file_driver(app: AppHandle) -> Result<Option<String>, String> {
    let picked = app
        .dialog()
        .file()
        .set_title("Chọn file driver .inf (trong thư mục đã giải nén của hãng)")
        .add_filter("Driver (.inf)", &["inf"])
        .blocking_pick_file();
    path_text(picked)
}

#[tauri::command]
fn xem_truoc_cai_driver(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    duong_dan: String,
) -> Result<FixPreview, String> {
    printer::preview_install_inf(&state, &services.printer_drivers, &duong_dan)
}

#[tauri::command]
fn xem_truoc_doi_driver(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    so: Option<usize>,
    so_driver: Option<usize>,
) -> Result<FixPreview, String> {
    printer::preview_change_driver(&state, &services.printer_drivers, so, so_driver)
}

#[tauri::command]
fn ds_hang_may_in() -> &'static [pctool_core::printer::Vendor] {
    printer::vendors()
}

#[tauri::command]
fn mo_trang_hang(so: usize) -> Result<(), String> {
    printer::open_vendor(so)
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
fn phan_tich_dung_luong(
    app: AppHandle,
    state: State<'_, AppState>,
    duong_dan: String,
) -> Result<u64, String> {
    cleanup::start_usage(&state, sink(&app), &duong_dan)
}

#[tauri::command]
fn xem_truoc_khoi_phuc_trung(state: State<'_, AppState>) -> Result<FixPreview, String> {
    let fix = state.recovery.preview()?;
    Ok(fixes::preview(&state, Box::new(fix)))
}

#[tauri::command]
fn ho_tro_go(hang: String) -> Result<(), String> {
    let url = match hang.as_str() {
        "wps" => "https://www.wps.com/blog/how-to-uninstall-wps-office/",
        "kaspersky" => "https://support.kaspersky.com/common/uninstall/1464",
        "windows" => "ms-settings:appsfeatures",
        _ => return Err("Không hỗ trợ địa chỉ này.".into()),
    };
    std::process::Command::new(pctool_core::system::process::windows_path("explorer.exe"))
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn kiem_tra_truoc_go(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma_ds: u64,
    cac_dong: Vec<usize>,
) -> Result<u64, String> {
    uninstall::preflight(
        &state,
        sink(&app),
        services.uninstall.scripts(),
        ma_ds,
        &cac_dong,
    )
}

#[tauri::command]
fn quet_cau_hinh(
    state: State<'_, AppState>,
    ma_ds: u64,
    dong: usize,
) -> Result<Vec<(String, String, bool)>, String> {
    crate::bridge::care::candidates(&state, ma_ds, dong)
}

#[tauri::command]
fn ban_sao_cau_hinh() -> Vec<(String, String, bool)> {
    crate::bridge::care::saved()
}

#[tauri::command]
fn xem_truoc_cau_hinh(
    state: State<'_, AppState>,
    ma_ds: Option<u64>,
    dong: Option<usize>,
    hang: String,
    san_pham: String,
    khoi_phuc: bool,
) -> Result<FixPreview, String> {
    crate::bridge::care::preview(&state, ma_ds, dong, hang, san_pham, khoi_phuc)
}

#[tauri::command]
fn khoi_phuc_thu_muc(state: State<'_, AppState>, duong_dan: String) -> Result<FixPreview, String> {
    let fix = state.recovery.from_folder(&duong_dan)?;
    Ok(fixes::preview(&state, Box::new(fix)))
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
fn xem_truoc_chuyen_trung(
    state: State<'_, AppState>,
    ma_quet: u64,
    giu_moi_nhat: bool,
) -> Result<FixPreview, String> {
    cleanup::preview_duplicate_move(&state, ma_quet, giu_moi_nhat)
}

/// Nút "Xóa file trùng (vào Thùng rác)".
#[tauri::command]
fn xem_truoc_xoa_trung(
    state: State<'_, AppState>,
    ma_quet: u64,
    giu_moi_nhat: bool,
) -> Result<FixPreview, String> {
    cleanup::preview_duplicate_trash(&state, ma_quet, giu_moi_nhat, Arc::new(WindowsTrash))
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

// ---------------------------------------------------------------- Cài nhanh

/// Đọc nền icon gốc của app đã cài cho màn hình Cài nhanh (chỉ đọc).
#[tauri::command]
fn quet_ung_dung_c(app: AppHandle, state: State<'_, AppState>) -> Result<u64, String> {
    inventory::start(&state, sink(&app))
}

#[tauri::command]
async fn luu_ung_dung_c(
    app: AppHandle,
    state: State<'_, AppState>,
    token: u64,
    kem_tool: bool,
    bo_qua: Option<Vec<usize>>,
) -> Result<Option<String>, String> {
    let picked = app
        .dialog()
        .file()
        .set_title("Chọn USB hoặc ổ khác ổ C để giữ danh sách")
        .blocking_pick_folder();
    let Some(folder) = path_text(picked)? else {
        return Ok(None);
    };
    inventory::save(&state, token, std::path::Path::new(&folder), kem_tool, bo_qua.as_deref().unwrap_or(&[])).map(Some)
}

#[tauri::command]
async fn mo_ung_dung_c(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<inventory::View>, String> {
    let picked = app
        .dialog()
        .file()
        .set_title("Mở Ung-dung.json từ bản sao lưu")
        .add_filter("Danh sách ứng dụng", &["json"])
        .blocking_pick_file();
    let Some(path) = path_text(picked)? else {
        return Ok(None);
    };
    inventory::open(&state, std::path::Path::new(&path)).map(Some)
}

#[tauri::command]
fn cai_lai_ung_dung_c(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    token: u64,
    cac_muc: Vec<usize>,
) -> Result<FixPreview, String> {
    inventory::preview(&state, services.installer.as_ref(), token, &cac_muc)
}

#[tauri::command]
fn doc_icon_cai_nhanh(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
) -> Result<u64, String> {
    installer::start_icons(
        &state,
        sink(&app),
        services.installer.as_ref(),
        services.uninstall.scripts(),
    )
}

#[tauri::command]
fn danh_sach_cai_nhanh(services: State<'_, Services>) -> CatalogView {
    installer::view(services.installer.as_ref())
}

/// Nút "Cài các mục đã chọn": chỉ nhận mã mục.
#[tauri::command]
fn xem_truoc_cai(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    cac_muc: Vec<String>,
) -> Result<FixPreview, String> {
    installer::preview_install(&state, services.installer.as_ref(), &cac_muc)
}

#[tauri::command]
fn them_ung_dung(services: State<'_, Services>, muc: NewApp) -> Result<ChangeView, String> {
    installer::add_app(services.installer.as_ref(), muc)
}

#[tauri::command]
fn xoa_ung_dung(services: State<'_, Services>, ma: String) -> Result<ChangeView, String> {
    installer::remove_app(services.installer.as_ref(), &ma)
}

#[tauri::command]
fn hien_lai_mac_dinh(services: State<'_, Services>) -> Result<ChangeView, String> {
    installer::restore_defaults(services.installer.as_ref())
}

/// Nút "Xuất danh sách": hộp Lưu file của Windows, rồi ghi. `None` nếu bấm Hủy.
#[tauri::command]
async fn xuat_danh_sach(
    app: AppHandle,
    services: State<'_, Services>,
) -> Result<Option<String>, String> {
    let picked = app
        .dialog()
        .file()
        .set_title("Xuất danh sách app")
        .add_filter("Danh sách app", &["json"])
        .set_file_name("pctool-apps-export.json")
        .blocking_save_file();
    let Some(path) = path_text(picked)? else {
        return Ok(None);
    };
    installer::export_to(services.installer.as_ref(), &path, unix_now().max(0) as u64).map(Some)
}

/// Nút "Nhập danh sách": hộp Mở file, rồi nhập. `thay`: mục trùng mã thì thay (đã hỏi một lần).
#[tauri::command]
async fn nhap_danh_sach(
    app: AppHandle,
    services: State<'_, Services>,
    thay: bool,
) -> Result<Option<ChangeView>, String> {
    let picked = app
        .dialog()
        .file()
        .set_title("Nhập danh sách app")
        .add_filter("Danh sách app", &["json"])
        .blocking_pick_file();
    let Some(path) = path_text(picked)? else {
        return Ok(None);
    };
    installer::import_from(services.installer.as_ref(), &path, thay).map(Some)
}

#[tauri::command]
fn mo_thu_muc_desktop() -> Result<(), String> {
    log::open_desktop()
}

// ---------------------------------------------------------------- Gỡ ứng dụng

/// Nút "Tải danh sách" (chỉ đọc).
#[tauri::command]
fn tai_ds_go(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
) -> Result<u64, String> {
    uninstall::start_load(&state, sink(&app), Arc::clone(&services.uninstall))
}

/// Đọc nền icon gốc cho danh sách gỡ (chỉ đọc).
#[tauri::command]
fn doc_icon_ds_go(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma_ds: u64,
) -> Result<u64, String> {
    uninstall::start_icons(&state, sink(&app), Arc::clone(&services.uninstall), ma_ds)
}

/// Nút "Gỡ các mục đã tick": mã danh sách + số dòng.
#[tauri::command]
fn xem_truoc_go(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma_ds: u64,
    cac_dong: Vec<usize>,
) -> Result<FixPreview, String> {
    uninstall::preview_uninstall(&state, services.uninstall.as_ref(), ma_ds, &cac_dong)
}

#[tauri::command]
fn xem_dang_chay(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma_ds: u64,
    dong: usize,
) -> Result<u64, String> {
    uninstall::start_activity(
        &state,
        sink(&app),
        Arc::clone(&services.uninstall),
        ma_ds,
        dong,
    )
}

#[tauri::command]
fn xem_truoc_dung_chuong_trinh(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma_quet: u64,
) -> Result<FixPreview, String> {
    uninstall::preview_stop(&state, services.uninstall.as_ref(), ma_quet)
}

#[tauri::command]
fn quet_tan_du(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma_ds: u64,
    dong: usize,
) -> Result<u64, String> {
    uninstall::start_leftovers(
        &state,
        sink(&app),
        Arc::clone(&services.uninstall),
        ma_ds,
        dong,
    )
}

#[tauri::command]
fn xem_truoc_chuyen_tan_du(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma_quet: u64,
) -> Result<FixPreview, String> {
    uninstall::preview_move_leftovers(&state, services.uninstall.as_ref(), ma_quet)
}

// ---------------------------------------------------------------- Video

#[tauri::command]
fn trang_thai_video(services: State<'_, Services>) -> VideoStatus {
    video::status(services.video.as_ref())
}

#[tauri::command]
fn xem_truoc_cai_ffmpeg(
    state: State<'_, AppState>,
    services: State<'_, Services>,
) -> Result<FixPreview, String> {
    video::preview_install_ffmpeg(&state, services.video.as_ref())
}

/// Ba nút trang web công cụ: chỉ gửi số thứ tự.
#[tauri::command]
fn mo_trang_video(services: State<'_, Services>, so: usize) -> Result<(), String> {
    video::open_page(services.video.as_ref(), so)
}

fn video_filter(
    b: tauri_plugin_dialog::FileDialogBuilder<tauri::Wry>,
) -> tauri_plugin_dialog::FileDialogBuilder<tauri::Wry> {
    let exts: Vec<&str> = pctool_core::video::info::EXTENSIONS
        .iter()
        .map(|e| e.trim_start_matches('.'))
        .collect();
    b.add_filter("Video", &exts)
}

/// Hộp "Chọn file" video (thẻ Cắt).
#[tauri::command]
async fn chon_video(app: AppHandle) -> Result<Option<String>, String> {
    let picked = video_filter(app.dialog().file().set_title("Chọn video")).blocking_pick_file();
    path_text(picked)
}

/// Tách riêng để không đưa DAV vào danh sách cắt nhanh và ghép.
#[tauri::command]
async fn chon_video_doi_dinh_dang(app: AppHandle) -> Result<Option<String>, String> {
    let exts: Vec<_> = std::iter::once("dav")
        .chain(
            pctool_core::video::info::EXTENSIONS
                .iter()
                .map(|e| e.trim_start_matches('.')),
        )
        .collect();
    let picked = app
        .dialog()
        .file()
        .set_title("Chọn video để đổi định dạng")
        .add_filter("Video và bản ghi DAV", &exts)
        .add_filter("Video camera DAV", &["dav"])
        .blocking_pick_file();
    path_text(picked)
}

/// Nút "Chọn nơi lưu..." dùng chung cho các thẻ video. Chỉ trả đường dẫn;
/// lúc xem trước Rust mới kiểm tra (đuôi đúng, không ghi đè, không thư mục hệ thống).
#[tauri::command]
async fn chon_noi_luu_video(
    app: AppHandle,
    ten_goi_y: String,
    dinh_dang: Option<TargetFormat>,
) -> Result<Option<String>, String> {
    let name: String = ten_goi_y
        .chars()
        .filter(|c| !c.is_control() && !r#"<>:"/\|?*"#.contains(*c))
        .take(120)
        .collect();
    let dialog = app.dialog().file().set_title("Chọn nơi lưu video");
    let dialog = if let Some(target) = dinh_dang {
        dialog.add_filter(target.to_string().as_str(), &[target.extension()])
    } else {
        video_filter(dialog)
    };
    let picked = dialog
        .set_file_name(if name.trim().is_empty() {
            "video.mp4"
        } else {
            &name
        })
        .blocking_save_file();
    path_text(picked)
}

/// Hộp chọn nhiều video (thẻ Ghép, nút Thêm...).
#[tauri::command]
async fn chon_nhieu_video(app: AppHandle) -> Result<Vec<String>, String> {
    let picked = video_filter(app.dialog().file().set_title("Thêm video để ghép"))
        .blocking_pick_files()
        .unwrap_or_default();
    let mut out = Vec::new();
    for p in picked {
        if let Some(t) = path_text(Some(p))? {
            out.push(t);
        }
    }
    Ok(out)
}

#[tauri::command]
fn doc_thong_so_video(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
    duong_dan: String,
) -> Result<u64, String> {
    video::start_info(&state, sink(&app), Arc::clone(&services.video), &duong_dan)
}

#[tauri::command]
fn xem_truoc_cat(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    duong_dan: String,
    bat_dau: String,
    ket_thuc: String,
    cat_nhanh: bool,
    noi_luu: Option<String>,
) -> Result<FixPreview, String> {
    video::preview_cut(
        &state,
        services.video.as_ref(),
        &duong_dan,
        &bat_dau,
        &ket_thuc,
        cat_nhanh,
        noi_luu.as_deref(),
    )
}

#[tauri::command]
fn xem_truoc_doi_dinh_dang_video(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    duong_dan: String,
    noi_luu: Option<String>,
    tuy_chon: ConversionOptions,
) -> Result<FixPreview, String> {
    video::preview_convert(
        &state,
        services.video.as_ref(),
        &duong_dan,
        noi_luu.as_deref(),
        tuy_chon,
    )
}

#[tauri::command]
fn xep_video(cac_file: Vec<String>, theo_ngay: bool) -> Result<Vec<String>, String> {
    video::sort_files(&cac_file, theo_ngay)
}

/// Nút "Kiểm tra" trước khi ghép (chỉ đọc).
#[tauri::command]
fn kiem_tra_ghep(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
    cac_file: Vec<String>,
    ghep_nhanh: bool,
    ma_hoa: EncodeChoice,
) -> Result<u64, String> {
    video::start_merge_check(
        &state,
        sink(&app),
        Arc::clone(&services.video),
        &cac_file,
        ghep_nhanh,
        &ma_hoa,
    )
}

#[tauri::command]
fn xem_truoc_ghep(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma_quet: u64,
    noi_luu: Option<String>,
) -> Result<FixPreview, String> {
    video::preview_merge(&state, services.video.as_ref(), ma_quet, noi_luu.as_deref())
}

/// Mở thư mục chứa file kết quả gần nhất (Rust nhớ đường dẫn).
#[tauri::command]
fn mo_thu_muc_ket_qua(state: State<'_, AppState>) -> Result<(), String> {
    log::open_in_explorer(&video::last_output_folder(&state)?)
}

// ---------------------------------------------------------------- Đọc chữ (OCR)

#[tauri::command]
fn trang_thai_doc_chu(services: State<'_, Services>) -> OcrStatus {
    ocr::status(services.ocr.as_ref())
}

#[tauri::command]
fn xem_truoc_cai_tesseract(
    state: State<'_, AppState>,
    services: State<'_, Services>,
) -> Result<FixPreview, String> {
    ocr::preview_install_tesseract(&state, services.ocr.as_ref())
}

#[tauri::command]
fn xem_truoc_tai_du_lieu_ocr(
    state: State<'_, AppState>,
    services: State<'_, Services>,
) -> Result<FixPreview, String> {
    ocr::preview_download_data(&state, services.ocr.as_ref())
}

#[tauri::command]
fn xem_truoc_tai_pdfium(state: State<'_, AppState>, services: State<'_, Services>) -> FixPreview {
    ocr::preview_download_pdfium(&state, services.ocr.as_ref())
}

/// Hộp chọn ảnh / PDF để đọc chữ.
#[tauri::command]
async fn chon_file_doc_chu(app: AppHandle) -> Result<Option<String>, String> {
    let exts: Vec<&str> = pctool_core::ocr::input::INPUT_EXTENSIONS
        .iter()
        .map(|e| e.trim_start_matches('.'))
        .collect();
    let picked = app
        .dialog()
        .file()
        .set_title("Chọn ảnh hoặc PDF")
        .add_filter("Ảnh hoặc PDF", &exts)
        .blocking_pick_file();
    path_text(picked)
}

#[tauri::command]
fn doc_chu(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
    duong_dan: String,
    kieu: usize,
    model_ai: Option<String>,
) -> Result<u64, String> {
    ocr::start_read_with_vision(
        &state,
        sink(&app),
        Arc::clone(&services.ocr),
        &duong_dan,
        kieu,
        model_ai,
    )
}

#[tauri::command]
fn doc_lai_trang(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma_quet: u64,
    cac_trang: Vec<usize>,
    kieu: usize,
    bo_cuc: usize,
) -> Result<u64, String> {
    ocr::start_reocr(
        &state,
        sink(&app),
        Arc::clone(&services.ocr),
        ma_quet,
        &cac_trang,
        kieu,
        bo_cuc,
    )
}

#[tauri::command]
fn xem_truoc_luu_chu(state: State<'_, AppState>, ma_quet: u64) -> Result<FixPreview, String> {
    ocr::preview_save(&state, ma_quet)
}

/// Nút "Lưu thành Word (.docx)" / "Lưu thành PDF" ở thẻ Đọc chữ (`dinh_dang`: docx / pdf).
#[tauri::command]
fn xem_truoc_luu_chu_tai_lieu(
    state: State<'_, AppState>,
    ma_quet: u64,
    dinh_dang: String,
    noi_dung: Option<String>,
) -> Result<FixPreview, String> {
    ocr::preview_edited_doc(
        &state,
        ma_quet,
        &dinh_dang,
        Arc::new(PowerShellWordRunner),
        noi_dung,
    )
}

// ---------------------------------------------------------------- Word <-> PDF

/// Hộp chọn file Word (`wordToPdf`) hoặc PDF (`pdfToWord`).
#[tauri::command]
async fn chon_file_word(app: AppHandle, huong: String) -> Result<Option<String>, String> {
    let dir = word::direction(&huong)?;
    let exts: Vec<&str> = dir
        .input_extensions()
        .iter()
        .map(|e| e.trim_start_matches('.'))
        .collect();
    let label = match dir {
        pctool_core::word::Direction::WordToPdf => "File Word",
        pctool_core::word::Direction::PdfToWord
        | pctool_core::word::Direction::PdfLayout
        | pctool_core::word::Direction::PdfMath => "File PDF",
    };
    let picked = app
        .dialog()
        .file()
        .set_title(dir.title())
        .add_filter(label, &exts)
        .blocking_pick_file();
    path_text(picked)
}

#[tauri::command]
async fn da_cai_bo_cuc(kieu: String) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || layout::installed(&kieu)).await.map_err(|e| e.to_string())?
}
#[tauri::command]
fn cai_bo_cuc(state: State<'_, AppState>, kieu: String) -> Result<FixPreview, String> {
    layout::setup(&state, &kieu)
}
#[tauri::command]
fn dung_bo_cuc(
    state: State<'_, AppState>,
    ma: u64,
    kieu: String,
    trang: Vec<usize>,
    thu_muc: Option<String>,
) -> Result<(FixPreview, u64), String> {
    layout::build(&state, ma, &kieu, trang, thu_muc.as_deref())
}
#[tauri::command]
fn ban_nhap_word(state: State<'_, AppState>, ma: u64) -> Result<layout::Info, String> {
    layout::info(&state, ma)
}
#[tauri::command]
fn luu_ban_nhap_word(
    state: State<'_, AppState>,
    ma: u64,
    thu_muc: String,
) -> Result<FixPreview, String> {
    layout::save(&state, ma, &thu_muc)
}
#[tauri::command]
fn bo_ban_nhap_word(state: State<'_, AppState>, ma: u64) {
    layout::discard(&state, ma)
}
#[tauri::command]
async fn xem_trang_word(
    state: State<'_, AppState>,
    ma: u64,
    trang: usize,
) -> Result<String, String> {
    let slot = Arc::clone(&state.layout);
    tauri::async_runtime::spawn_blocking(move || layout::render(&slot, ma, trang))
        .await
        .map_err(|e| format!("Lỗi xem Word: {e}"))?
}

#[tauri::command]
fn xem_truoc_pdf(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
    duong_dan: String,
) -> Result<u64, String> {
    word::start_precheck(&state, sink(&app), Arc::clone(&services.word), &duong_dan)
}

#[tauri::command]
fn xem_truoc_chuyen_word(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    huong: String,
    duong_dan: String,
    thu_muc: String,
) -> Result<FixPreview, String> {
    word::preview_convert(
        &state,
        Arc::clone(&services.word),
        &huong,
        &duong_dan,
        &thu_muc,
    )
}

#[tauri::command]
fn ket_qua_chuyen_word(state: State<'_, AppState>) -> Option<WordResultView> {
    word::last_result(&state)
}

/// Mở file kết quả gần nhất bằng chương trình mặc định (Rust nhớ đường dẫn).
#[tauri::command]
fn mo_file_ket_qua(state: State<'_, AppState>) -> Result<(), String> {
    log::open_in_explorer(&word::last_output_file(&state)?)
}

// ---------------------------------------------------------------- Tách / ghép PDF

fn pdf_filter(
    b: tauri_plugin_dialog::FileDialogBuilder<tauri::Wry>,
) -> tauri_plugin_dialog::FileDialogBuilder<tauri::Wry> {
    b.add_filter("File PDF", &["pdf"])
}

/// Hộp chọn một file PDF (tách / lấy trang / xoay).
#[tauri::command]
async fn chon_file_pdf(app: AppHandle) -> Result<Option<String>, String> {
    path_text(pdf_filter(app.dialog().file().set_title("Chọn file PDF")).blocking_pick_file())
}

/// Hộp chọn nhiều file PDF (ghép, nút Thêm file...).
#[tauri::command]
async fn chon_nhieu_pdf(app: AppHandle) -> Result<Vec<String>, String> {
    let picked = pdf_filter(app.dialog().file().set_title("Thêm file PDF để ghép"))
        .blocking_pick_files()
        .unwrap_or_default();
    let mut out = Vec::new();
    for p in picked {
        if let Some(t) = path_text(Some(p))? {
            out.push(t);
        }
    }
    Ok(out)
}

#[tauri::command]
fn dem_trang_pdf(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
    cac_duong_dan: Vec<String>,
) -> Result<u64, String> {
    pdftools::start_page_counts(
        &state,
        sink(&app),
        Arc::clone(&services.pdftools),
        cac_duong_dan,
    )
}

#[tauri::command]
fn xem_truoc_tach_ghep(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    viec: PdfToolForm,
) -> Result<FixPreview, String> {
    pdftools::preview(&state, Arc::clone(&services.pdftools), &viec)
}

// ---------------------------------------------------------------- Xem file

/// Một hộp chọn dùng chung cho xem, OCR và chuyển đổi tài liệu.
#[tauri::command]
async fn chon_file_xem(app: AppHandle) -> Result<Option<(String, Option<String>)>, String> {
    let mut allowed = viewer::view_extensions();
    allowed.extend_from_slice(pctool_core::ocr::input::IMAGE_EXTENSIONS);
    let exts: Vec<&str> = allowed
        .into_iter()
        .map(|e| e.trim_start_matches('.'))
        .collect();
    let picked = app
        .dialog()
        .file()
        .set_title("Mở tài liệu hoặc ảnh")
        .add_filter("PDF, ảnh, Word, Excel, PowerPoint", &exts)
        .add_filter("PDF", &["pdf"])
        .blocking_pick_file();
    Ok(path_text(picked)?.map(|path| {
        let image = pctool_core::ocr::input::image_preview(std::path::Path::new(&path));
        (path, image)
    }))
}

#[tauri::command]
fn mo_file_xem(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
    duong_dan: String,
) -> Result<u64, String> {
    viewer::start_open(&state, sink(&app), Arc::clone(&services.viewer), &duong_dan)
}

/// Ảnh một trang (chạy ngoài luồng giao diện).
#[tauri::command]
async fn xem_trang(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma: u64,
    trang: usize,
    rong: u32,
) -> Result<String, String> {
    let v = Arc::clone(&state.viewer);
    let svc = Arc::clone(&services.viewer);
    tauri::async_runtime::spawn_blocking(move || {
        viewer::render_page(&v, svc.as_ref(), ma, trang, rong)
    })
    .await
    .map_err(|e| format!("Lỗi dựng trang: {e}"))?
}

/// Mở file đang xem bằng ứng dụng mặc định của Windows.
#[tauri::command]
fn mo_file_xem_bang_app(state: State<'_, AppState>, ma: u64) -> Result<(), String> {
    log::open_in_explorer(&viewer::viewed_path(&state, ma)?)
}

/// File vừa chọn mà không xem được trong app: mở bằng ứng dụng mặc định.
#[tauri::command]
fn mo_file_bang_app(duong_dan: String) -> Result<(), String> {
    log::open_in_explorer(&viewer::openable_path(&duong_dan)?)
}

/// Lưu ảnh trang (`trang` = số trang) hoặc mọi trang (`trang` trống).
#[tauri::command]
fn xem_truoc_luu_anh(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma: u64,
    trang: Option<usize>,
) -> Result<FixPreview, String> {
    viewer::preview_save(&state, Arc::clone(&services.viewer), ma, trang)
}

// ---------------------------------------------------------------- Tổng quan + Bác sĩ máy tính

/// Ô "Tình trạng nhanh" ở Trang chủ (chỉ đọc).
#[tauri::command]
fn tong_quan(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
) -> Result<u64, String> {
    let sources = overview::Sources {
        hardware: Arc::clone(&services.hardware),
        defender: Arc::clone(&services.defender),
        video: Arc::clone(&services.video),
        ocr: Arc::clone(&services.ocr),
        doctor: Arc::clone(&services.doctor),
    };
    overview::start(&state, sink(&app), sources, unix_now)
}

#[tauri::command]
fn thong_tin_bac_si() -> DoctorInfo {
    doctor::info()
}

#[tauri::command]
fn quet_bac_si(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
) -> Result<u64, String> {
    doctor::start_scan(&state, sink(&app), Arc::clone(&services.doctor))
}

#[tauri::command]
fn kiem_tra_ollama(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
    model: String,
) -> Result<u64, String> {
    doctor::start_check_ollama(&state, sink(&app), Arc::clone(&services.doctor), &model)
}

#[tauri::command]
fn giai_thich_ai(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma_quet: u64,
    model: String,
) -> Result<u64, String> {
    doctor::start_explain(
        &state,
        sink(&app),
        Arc::clone(&services.doctor),
        ma_quet,
        &model,
    )
}

#[tauri::command]
fn xa_vram(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
    model: String,
) -> Result<u64, String> {
    doctor::start_release_vram(&state, sink(&app), Arc::clone(&services.doctor), &model)
}

#[tauri::command]
fn van_ban_bao_cao(state: State<'_, AppState>, ma_quet: u64) -> Result<String, String> {
    doctor::report_text(&state, ma_quet)
}

#[tauri::command]
fn xem_truoc_luu_bao_cao(
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma_quet: u64,
) -> Result<FixPreview, String> {
    doctor::preview_save_report(&state, services.doctor.as_ref(), ma_quet)
}

// ---------------------------------------------------------------- Sổ tay lỗi

/// Nút "AI soạn nháp mục sổ tay" ở màn Bác sĩ (chỉ đọc, không lưu gì).
#[tauri::command]
fn ai_soan_nhap(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
    ma_quet: u64,
    ma_bang_chung: String,
    model: String,
) -> Result<u64, String> {
    doctor::start_draft_entry(
        &state,
        sink(&app),
        Arc::clone(&services.doctor),
        ma_quet,
        &ma_bang_chung,
        &model,
    )
}

#[tauri::command]
fn so_tay_danh_sach(services: State<'_, Services>, tim: String) -> Result<NotebookView, String> {
    notebook::list(&services.doctor.notebook_store(), &tim)
}

#[tauri::command]
fn so_tay_luu(services: State<'_, Services>, muc: EntryForm, moi: bool) -> notebook::ChangeView {
    notebook::save(
        &services.doctor.notebook_store(),
        &muc,
        moi,
        &notebook::today(),
    )
}

#[tauri::command]
fn so_tay_xoa(services: State<'_, Services>, ma: String) -> notebook::ChangeView {
    notebook::remove(&services.doctor.notebook_store(), &ma)
}

#[tauri::command]
fn so_tay_hien_lai(services: State<'_, Services>) -> notebook::ChangeView {
    notebook::restore_hidden(&services.doctor.notebook_store())
}

#[tauri::command]
fn so_tay_da_hieu_qua(
    services: State<'_, Services>,
    ma: String,
    da_sua: bool,
    quet_lai_sach: bool,
    xac_nhan: bool,
) -> notebook::ChangeView {
    notebook::mark_worked(
        &services.doctor.notebook_store(),
        &ma,
        da_sua,
        quet_lai_sach,
        xac_nhan,
    )
}

/// Nút "Xuất": hộp Lưu file, rồi ghi. `None` nếu bấm Hủy.
#[tauri::command]
async fn so_tay_xuat(
    app: AppHandle,
    services: State<'_, Services>,
) -> Result<Option<String>, String> {
    let picked = app
        .dialog()
        .file()
        .set_title("Xuất Sổ tay lỗi")
        .add_filter("Sổ tay lỗi", &["json"])
        .set_file_name("pctool-so-tay.json")
        .blocking_save_file();
    let Some(path) = path_text(picked)? else {
        return Ok(None);
    };
    notebook::export_to(&services.doctor.notebook_store(), &path).map(Some)
}

/// Nút "Nhập": hộp Mở file, rồi nhập (mục nhập vào thành Nháp). `None` nếu bấm Hủy.
#[tauri::command]
async fn so_tay_nhap(
    app: AppHandle,
    services: State<'_, Services>,
) -> Result<Option<notebook::ChangeView>, String> {
    let picked = app
        .dialog()
        .file()
        .set_title("Nhập Sổ tay lỗi")
        .add_filter("Sổ tay lỗi", &["json"])
        .blocking_pick_file();
    let Some(path) = path_text(picked)? else {
        return Ok(None);
    };
    notebook::import_from(&services.doctor.notebook_store(), &path).map(Some)
}

// ---------------------------------------------------------------- Tự cập nhật

/// Nút "Kiểm tra cập nhật" (và lần kiểm tra im lặng lúc mở app). Chỉ đọc.
#[tauri::command]
fn kiem_tra_cap_nhat(
    app: AppHandle,
    state: State<'_, AppState>,
    services: State<'_, Services>,
) -> Result<u64, String> {
    app_update::start_check(&state, sink(&app), Arc::clone(&services.update))
}

#[tauri::command]
fn xem_truoc_cap_nhat(
    state: State<'_, AppState>,
    services: State<'_, Services>,
) -> Result<FixPreview, String> {
    app_update::preview_install(&state, services.update.as_ref())
}

/// Sau khi cập nhật xong: mở bản mới (kiểm lại SHA256 trước) rồi đóng bản này.
#[tauri::command]
fn mo_lai_sau_cap_nhat(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let exe = app_update::restart_target(&state)?;
    std::process::Command::new(&exe).spawn().map_err(|e| {
        format!(
            "Không mở lại được Tool PC ({e}). Hãy tự mở {}.",
            exe.display()
        )
    })?;
    logger::info("Đã mở bản mới, đóng bản cũ.");
    app.exit(0);
    Ok(())
}

// ---------------------------------------------------------------- Cá nhân & Đám mây (Khóa bảo mật + GitHub)

#[tauri::command]
fn trang_thai_khoa(state: State<'_, AppState>) -> crate::bridge::vault::VaultStatusView {
    crate::bridge::vault::status(&state)
}

#[tauri::command]
fn thiet_lap_khoa(
    state: State<'_, AppState>,
    ten_dang_nhap: String,
    mat_khau: String,
    nhap_lai: String,
) -> Result<crate::bridge::vault::VaultStatusView, String> {
    crate::bridge::vault::setup(&state, &ten_dang_nhap, &mat_khau, &nhap_lai)
}

#[tauri::command]
fn mo_khoa(
    state: State<'_, AppState>,
    ten_dang_nhap: String,
    mat_khau: String,
) -> Result<crate::bridge::vault::VaultStatusView, String> {
    crate::bridge::vault::unlock(&state, &ten_dang_nhap, &mat_khau)
}

#[tauri::command]
fn khoa_ngay(state: State<'_, AppState>) -> crate::bridge::vault::VaultStatusView {
    crate::bridge::vault::lock_now(&state)
}

#[tauri::command]
fn doi_mat_khau_khoa(
    state: State<'_, AppState>,
    mat_khau_cu: String,
    mat_khau_moi: String,
    nhap_lai: String,
) -> Result<String, String> {
    crate::bridge::vault::change_password(&state, &mat_khau_cu, &mat_khau_moi, &nhap_lai)
}

#[tauri::command]
fn luu_token_github(
    state: State<'_, AppState>,
    token: String,
    luu_ma_hoa: bool,
) -> Result<crate::bridge::vault::VaultStatusView, String> {
    crate::bridge::vault::set_github_token(&state, &token, luu_ma_hoa)
}

#[tauri::command]
fn xoa_token_github(
    state: State<'_, AppState>,
) -> Result<crate::bridge::vault::VaultStatusView, String> {
    crate::bridge::vault::clear_saved_github_token(&state)
}

#[tauri::command]
fn quet_github(app: AppHandle, state: State<'_, AppState>) -> Result<u64, String> {
    crate::bridge::github::start_scan(
        &state,
        Arc::new(pctool_core::github::http::CurlGitHubHttp),
        sink(&app),
    )
}

#[tauri::command]
fn goi_y_don_github(
    state: State<'_, AppState>,
    kho: String,
    giu_releases: usize,
    giu_artifacts: usize,
) -> Result<pctool_core::github::CleanupSuggestion, String> {
    crate::bridge::github::suggest(&state, &kho, giu_releases, giu_artifacts)
}

#[tauri::command]
fn xem_truoc_xoa_github(
    state: State<'_, AppState>,
    kho: String,
    release_ids: Vec<u64>,
    artifact_ids: Vec<u64>,
) -> Result<FixPreview, String> {
    crate::bridge::github::preview_delete(
        &state,
        Arc::new(pctool_core::github::http::CurlGitHubHttp),
        &kho,
        &release_ids,
        &artifact_ids,
    )
}

#[tauri::command]
fn trang_thai_gdrive(
    state: State<'_, AppState>,
) -> Result<pctool_core::gdrive::RcloneStatus, String> {
    crate::bridge::gdrive::status(&state, &pctool_core::system::SystemProcessRunner)
}

#[tauri::command]
fn xem_truoc_cai_rclone(state: State<'_, AppState>) -> Result<FixPreview, String> {
    crate::bridge::gdrive::preview_install_rclone(
        &state,
        Arc::new(pctool_core::system::SystemProcessRunner),
    )
}

#[tauri::command]
fn ket_noi_gdrive(
    app: AppHandle,
    state: State<'_, AppState>,
    ten_remote: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
) -> Result<u64, String> {
    crate::bridge::gdrive::start_connect(
        &state,
        Arc::new(pctool_core::system::SystemProcessRunner),
        sink(&app),
        ten_remote.unwrap_or_else(|| "gdrive".to_string()),
        client_id,
        client_secret,
    )
}

#[tauri::command]
fn liet_ke_gdrive(
    app: AppHandle,
    state: State<'_, AppState>,
    remote: String,
    duong_dan: String,
) -> Result<u64, String> {
    crate::bridge::gdrive::start_list(
        &state,
        Arc::new(pctool_core::system::SystemProcessRunner),
        sink(&app),
        remote,
        duong_dan,
    )
}

#[tauri::command]
fn xem_truoc_upload_gdrive(
    state: State<'_, AppState>,
    duong_dan_may: String,
    remote: String,
    thu_muc_drive: String,
) -> Result<FixPreview, String> {
    crate::bridge::gdrive::preview_upload(
        &state,
        Arc::new(pctool_core::gdrive::SystemRcloneTransferRunner),
        &duong_dan_may,
        &remote,
        &thu_muc_drive,
    )
}

#[tauri::command]
fn xem_truoc_download_gdrive(
    state: State<'_, AppState>,
    remote: String,
    duong_dan_drive: String,
    thu_muc_luu: String,
    la_thu_muc: bool,
) -> Result<FixPreview, String> {
    crate::bridge::gdrive::preview_download(
        &state,
        Arc::new(pctool_core::gdrive::SystemRcloneTransferRunner),
        &remote,
        &duong_dan_drive,
        &thu_muc_luu,
        la_thu_muc,
    )
}

#[tauri::command]
fn xem_truoc_tao_thu_muc_gdrive(
    state: State<'_, AppState>,
    remote: String,
    duong_dan_drive: String,
) -> Result<FixPreview, String> {
    crate::bridge::gdrive::preview_mkdir(
        &state,
        Arc::new(pctool_core::system::SystemProcessRunner),
        &remote,
        &duong_dan_drive,
    )
}

#[tauri::command]
fn xem_truoc_xoa_gdrive(
    state: State<'_, AppState>,
    remote: String,
    duong_dan_drive: String,
    la_thu_muc: bool,
) -> Result<FixPreview, String> {
    crate::bridge::gdrive::preview_delete(
        &state,
        Arc::new(pctool_core::system::SystemProcessRunner),
        &remote,
        &duong_dan_drive,
        la_thu_muc,
    )
}

#[tauri::command]
fn xem_truoc_don_rac_gdrive(
    state: State<'_, AppState>,
    remote: String,
) -> Result<FixPreview, String> {
    crate::bridge::gdrive::preview_cleanup_trash(
        &state,
        Arc::new(pctool_core::system::SystemProcessRunner),
        &remote,
    )
}

#[tauri::command]
fn trang_thai_ket_noi_dt(
    state: State<'_, AppState>,
) -> pctool_core::connect::ConnectStatusView {
    connect::status(&state)
}

#[tauri::command]
fn bat_ket_noi_dt(
    state: State<'_, AppState>,
    cong: Option<u16>,
) -> Result<pctool_core::connect::ConnectStatusView, String> {
    connect::start(&state, cong)
}

#[tauri::command]
fn tat_ket_noi_dt(state: State<'_, AppState>) -> pctool_core::connect::ConnectStatusView {
    connect::stop(&state)
}

#[tauri::command]
fn tao_lai_pin_dt(
    state: State<'_, AppState>,
) -> Result<pctool_core::connect::ConnectStatusView, String> {
    connect::regenerate_pin(&state)
}

#[tauri::command]
fn doi_thu_muc_nhan_dt(
    state: State<'_, AppState>,
    thu_muc: String,
) -> Result<pctool_core::connect::ConnectStatusView, String> {
    connect::set_receive_dir(&state, thu_muc)
}

#[tauri::command]
fn thu_hoi_thiet_bi_dt(
    state: State<'_, AppState>,
    ma_thiet_bi: String,
) -> pctool_core::connect::ConnectStatusView {
    connect::revoke_device(&state, ma_thiet_bi)
}

#[tauri::command]
fn them_file_gui_dt(
    state: State<'_, AppState>,
    duong_dan: String,
) -> Result<pctool_core::connect::ConnectStatusView, String> {
    connect::queue_file(&state, duong_dan)
}

#[tauri::command]
fn bo_file_gui_dt(
    state: State<'_, AppState>,
    ma_file: String,
) -> pctool_core::connect::ConnectStatusView {
    connect::remove_outbox(&state, ma_file)
}

#[tauri::command]
fn mo_thu_muc_nhan_dt(state: State<'_, AppState>) -> Result<(), String> {
    connect::open_receive_dir(&state)
}

#[tauri::command]
fn mo_vi_tri_file_nhan_dt(state: State<'_, AppState>, ma_file: String) -> Result<(), String> {
    connect::open_received_location(&state, ma_file)
}

#[tauri::command]
fn dat_tu_bat_ket_noi_dt(
    state: State<'_, AppState>,
    bat: bool,
) -> pctool_core::connect::ConnectStatusView {
    connect::set_auto_start(&state, bat)
}

#[tauri::command]
fn chon_ip_ket_noi_dt(
    state: State<'_, AppState>,
    ip: String,
) -> Result<pctool_core::connect::ConnectStatusView, String> {
    connect::select_ip(&state, ip)
}

#[tauri::command]
fn mo_tuong_lua_ket_noi_dt(
    state: State<'_, AppState>,
) -> Result<pctool_core::connect::ConnectStatusView, String> {
    connect::allow_firewall(&state)
}

#[tauri::command]
fn quet_may_scan(
    app: AppHandle,
    state: State<'_, AppState>,
    svc: State<'_, Services>,
) -> Result<u64, String> {
    scanner::start_discover(&state, sink(&app), Arc::clone(&svc.scanner))
}

#[tauri::command]
fn ds_may_scan(state: State<'_, AppState>) -> Vec<pctool_core::scanner::ScannerDevice> {
    scanner::cached_devices(&state)
}

#[tauri::command]
fn them_may_scan_mang(
    state: State<'_, AppState>,
    ip: String,
    cong: Option<u16>,
) -> Result<Vec<pctool_core::scanner::ScannerDevice>, String> {
    scanner::add_network_scanner(&state, ip, cong)
}

#[tauri::command]
fn thuc_hien_scan(
    app: AppHandle,
    state: State<'_, AppState>,
    svc: State<'_, Services>,
    cau_hinh: scanner::ScanForm,
) -> Result<u64, String> {
    scanner::start_scan(&state, sink(&app), Arc::clone(&svc.scanner), cau_hinh)
}

#[tauri::command]
fn ket_qua_scan_gan_nhat(
    state: State<'_, AppState>,
) -> Option<pctool_core::scanner::ScanResult> {
    scanner::last_result(&state)
}

#[tauri::command]
fn xem_anh_trang_scan(
    state: State<'_, AppState>,
    ma_trang: String,
) -> Result<scanner::PagePreviewView, String> {
    scanner::preview_page(&state, &ma_trang)
}

#[tauri::command]
fn danh_gia_trang_scan(
    state: State<'_, AppState>,
    ma_trang: String,
    trang_thai: String,
) -> Result<pctool_core::scanner::ScanResult, String> {
    scanner::mark_page_status(&state, &ma_trang, &trang_thai)
}

#[tauri::command]
fn sap_xep_trang_scan(
    state: State<'_, AppState>,
    ma_trang: String,
    thao_tac: String,
) -> Result<pctool_core::scanner::ScanResult, String> {
    scanner::edit_page_order(&state, &ma_trang, &thao_tac)
}

#[tauri::command]
fn sua_anh_trang_scan(
    state: State<'_, AppState>,
    ma_trang: String,
    thao_tac: String,
) -> Result<scanner::PagePreviewView, String> {
    let run = PowerShellRunner::new(Duration::from_secs(30));
    scanner::edit_page_image(&state, &run, &ma_trang, &thao_tac)
}

#[tauri::command]
fn nhap_anh_vao_scan(
    state: State<'_, AppState>,
    duong_dan: String,
    thu_muc: Option<String>,
    ten_file: Option<String>,
) -> Result<pctool_core::scanner::ScanResult, String> {
    let run = PowerShellRunner::new(Duration::from_secs(30));
    scanner::import_image(&state, &run, &duong_dan, thu_muc, ten_file)
}

#[tauri::command]
fn xuat_pdf_ban_scan(
    state: State<'_, AppState>,
    ten_file: Option<String>,
    bo_trang_loi: Option<bool>,
) -> Result<pctool_core::scanner::ScanResult, String> {
    scanner::export_review_pdf(&state, ten_file, bo_trang_loi.unwrap_or(false))
}

#[tauri::command]
fn thu_muc_scan_mac_dinh() -> String {
    scanner::default_dir()
}

#[tauri::command]
fn gui_ban_scan_sang_dt(
    state: State<'_, AppState>,
) -> Result<pctool_core::connect::ConnectStatusView, String> {
    scanner::send_last_to_phone(&state)
}

/// Không mở được cửa sổ (thường do thiếu WebView2): hiện hộp báo của Windows.
/// Chữ cố định, không ghép dữ liệu nào vào lệnh PowerShell.
fn show_startup_error() {
    const SCRIPT: &str = "Add-Type -AssemblyName PresentationFramework\n\
[void][System.Windows.MessageBox]::Show('Tool PC không mở được cửa sổ. Lý do thường gặp: máy thiếu Microsoft Edge WebView2 Runtime. Hãy cài WebView2 Runtime từ trang của Microsoft rồi mở lại Tool PC. Chi tiết lỗi nằm trong nhật ký ở C:\\ProgramData\\PCTool\\logs.', 'Tool PC', 'OK', 'Error')";
    let _ = PowerShellRunner::new(Duration::from_secs(600)).run(SCRIPT, &CancelToken::new());
}

#[tauri::command]
fn trang_thai_filee() -> crate::bridge::filee::FileePageStatus {
    crate::bridge::filee::status(&pctool_core::system::SystemProcessRunner)
}

#[tauri::command]
fn xem_truoc_cai_filee(state: State<'_, AppState>) -> FixPreview {
    crate::bridge::filee::preview_install(
        &state,
        Arc::new(pctool_core::system::SystemProcessRunner),
    )
}

#[tauri::command]
async fn chon_file_filee(app: AppHandle) -> Result<Vec<String>, String> {
    let picked = app
        .dialog()
        .file()
        .set_title("Chọn file để chuyển đổi (Filee)")
        .blocking_pick_files()
        .unwrap_or_default();
    let mut out = Vec::new();
    for p in picked {
        if let Some(t) = path_text(Some(p))? {
            out.push(t);
        }
    }
    Ok(out)
}

#[tauri::command]
fn xem_truoc_chuyen_filee(
    state: State<'_, AppState>,
    cac_file: Vec<String>,
    dinh_dang_dich: String,
    thu_muc_luu: Option<String>,
    chat_luong: Option<u8>,
    ghi_de: Option<bool>,
) -> Result<FixPreview, String> {
    crate::bridge::filee::preview_convert(
        &state,
        Arc::new(pctool_core::system::SystemProcessRunner),
        cac_file,
        dinh_dang_dich,
        thu_muc_luu,
        chat_luong,
        ghi_de.unwrap_or(false),
    )
}

pub fn run() {
    // Mốc 0 để đo thời gian mở app.
    pctool_core::perf::PerfTimer::since_process_start();
    let self_test = std::env::args().any(|a| a == SELF_TEST_ARG);
    let settings = Arc::new(SettingsService::open_default());
    // Đọc cấu hình máy ở nền (PowerShell mất vài giây) rồi bật / tắt Chế độ máy yếu.
    {
        let settings = Arc::clone(&settings);
        std::thread::spawn(move || {
            lowend::init(&settings, &PowerShellRunner::new(Duration::from_secs(30)));
        });
    }
    let state = AppState::new(settings, Arc::new(RestorePointService::new()));
    {
        let connect = Arc::clone(&state.connect);
        std::thread::spawn(move || {
            connect.attach_storage(pctool_core::framework::paths::connect_state_file());
        });
    }
    scanner::attach_cache(&state, pctool_core::framework::paths::scanner_devices_file());
    {
        let devs = Arc::clone(&state.scanner_devices);
        let cache = Arc::clone(&state.scanner_cache_file);
        std::thread::spawn(move || {
            scanner::warmup_devices(
                devs,
                cache,
                Arc::new(PowerShellRunner::new(Duration::from_secs(20))),
            );
        });
    }
    let log_buffer = Arc::clone(&state.log);
    // PDF tạm của lần xem file Word / Excel / PowerPoint trước (thư mục riêng của Tool PC).
    pctool_core::office::clear_temp(&pctool_core::office::temp_root());

    let result = tauri::Builder::default()
        .manage(state)
        .manage(SelfTest(self_test))
        .manage(Services {
            hardware: Arc::new(WmiHardwareReader::new()),
            defender: Arc::new(DefenderService::new()),
            recycle_bin: Arc::new(WindowsRecycleBin),
            installer: Arc::new(RealInstaller::new()),
            uninstall: Arc::new(RealUninstall),
            video: Arc::new(RealVideo),
            ocr: Arc::new(RealOcr),
            word: Arc::new(RealWord),
            pdftools: Arc::new(RealPdfTools),
            viewer: Arc::new(RealViewer),
            doctor: Arc::new(RealDoctor::new()),
            update: Arc::new(RealUpdate),
            printer: Arc::new(PowerShellRunner::new(Duration::from_secs(180))),
            scanner: Arc::new(PowerShellRunner::new(Duration::from_secs(300))),
            printer_drivers: printer::DriverDeps {
                run: Arc::new(PowerShellRunner::new(Duration::from_secs(600))),
                process: Arc::new(pctool_core::system::SystemProcessRunner),
                store: Arc::new(pctool_core::printer::BackupStore::new(
                    pctool_core::framework::paths::data_dir()
                        .join("printers")
                        .join("backups.json"),
                )),
            },
            netspeed: Arc::new(netspeed::NetSpeedDeps::new(
                Arc::new(pctool_core::netspeed::CurlProbe::default()),
                pctool_core::framework::paths::data_dir()
                    .join("tmp")
                    .join("netspeed"),
                pctool_core::netspeed::HistoryStore::new(
                    pctool_core::netspeed::HistoryStore::default_path(),
                ),
            )),
            startup: Arc::new(startup::RealStartup),
        })
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let handle = app.handle().clone();
            logger::subscribe(move |line| {
                log_buffer.push(line);
                let _ = handle.emit("nhat-ky", line);
            });
            logger::info(&format!(
                "Mở Tool PC {} (giao diện Tauri).",
                app_update::version_text()
            ));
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
            may_yeu,
            doi_may_yeu,
            quet_khoi_dong,
            trang_thai_gmail,
            dang_nhap_gmail,
            dang_xuat_gmail,
            luu_giu_lai_gmail,
            quet_gmail,
            xem_truoc_chuyen_thung_gmail,
            xem_truoc_don_thung_gmail,
            quet_virus,
            doc_defender,
            quet_tien_trinh,
            xem_truoc_dung_tien_trinh,
            quet_theo_doi,
            xem_truoc_doi_theo_doi,
            xem_truoc_doi_khoi_dong,
            doi_cai_dat,
            lay_nhat_ky,
            mo_thu_muc_nhat_ky,
            xac_nhan_sua,
            bo_sua,
            dung_viec,
            doc_phan_cung,
            quet_phan_vung,
            xem_truoc_phan_vung,
            do_toc_do_mang,
            lich_su_toc_do_mang,
            kiem_tra_defender,
            xem_truoc_tat_defender,
            xem_truoc_bat_defender,
            mo_cai_dat_tamper,
            quet_may_in,
            loi_may_in_hay_gap,
            xem_truoc_sua_may_in,
            mo_cua_so_may_in,
            xem_truoc_go_may_in,
            ds_sao_luu_driver,
            xem_truoc_cai_lai_driver,
            chon_file_driver,
            xem_truoc_cai_driver,
            xem_truoc_doi_driver,
            ds_hang_may_in,
            mo_trang_hang,
            quet_rac,
            xem_truoc_don_rac,
            chon_thu_muc,
            chon_file,
            phan_tich_dung_luong,
            xem_truoc_khoi_phuc_trung,
            ho_tro_go,
            kiem_tra_truoc_go,
            quet_cau_hinh,
            ban_sao_cau_hinh,
            xem_truoc_cau_hinh,
            khoi_phuc_thu_muc,
            quet_file_trung,
            xem_truoc_chuyen_trung,
            xem_truoc_xoa_trung,
            goi_y_sap_xep,
            xem_truoc_sap_xep,
            ma_chuyen_vao_thung,
            xem_truoc_cap_quyen,
            xem_truoc_chuyen_vao_thung,
            xem_truoc_don_thung,
            quet_ung_dung_c,
            luu_ung_dung_c,
            mo_ung_dung_c,
            cai_lai_ung_dung_c,
            danh_sach_cai_nhanh,
            doc_icon_cai_nhanh,
            xem_truoc_cai,
            them_ung_dung,
            xoa_ung_dung,
            hien_lai_mac_dinh,
            xuat_danh_sach,
            nhap_danh_sach,
            mo_thu_muc_desktop,
            tai_ds_go,
            doc_icon_ds_go,
            xem_truoc_go,
            xem_dang_chay,
            xem_truoc_dung_chuong_trinh,
            quet_tan_du,
            xem_truoc_chuyen_tan_du,
            trang_thai_video,
            xem_truoc_cai_ffmpeg,
            mo_trang_video,
            chon_video,
            chon_video_doi_dinh_dang,
            chon_nhieu_video,
            chon_noi_luu_video,
            doc_thong_so_video,
            xem_truoc_cat,
            xem_truoc_doi_dinh_dang_video,
            xep_video,
            kiem_tra_ghep,
            xem_truoc_ghep,
            mo_thu_muc_ket_qua,
            trang_thai_doc_chu,
            xem_truoc_cai_tesseract,
            xem_truoc_tai_du_lieu_ocr,
            xem_truoc_tai_pdfium,
            chon_file_doc_chu,
            doc_chu,
            doc_lai_trang,
            xem_truoc_luu_chu,
            xem_truoc_luu_chu_tai_lieu,
            chon_file_word,
            xem_truoc_pdf,
            xem_truoc_chuyen_word,
            ket_qua_chuyen_word,
            mo_file_ket_qua,
            chon_file_pdf,
            chon_nhieu_pdf,
            dem_trang_pdf,
            xem_truoc_tach_ghep,
            chon_file_xem,
            mo_file_xem,
            da_cai_bo_cuc,
            cai_bo_cuc,
            dung_bo_cuc,
            ban_nhap_word,
            luu_ban_nhap_word,
            bo_ban_nhap_word,
            xem_trang_word,
            xem_trang,
            mo_file_xem_bang_app,
            mo_file_bang_app,
            xem_truoc_luu_anh,
            tong_quan,
            thong_tin_bac_si,
            quet_bac_si,
            kiem_tra_ollama,
            giai_thich_ai,
            xa_vram,
            van_ban_bao_cao,
            xem_truoc_luu_bao_cao,
            ai_soan_nhap,
            so_tay_danh_sach,
            so_tay_luu,
            so_tay_xoa,
            so_tay_hien_lai,
            so_tay_da_hieu_qua,
            so_tay_xuat,
            so_tay_nhap,
            kiem_tra_cap_nhat,
            xem_truoc_cap_nhat,
            mo_lai_sau_cap_nhat,
            trang_thai_khoa,
            thiet_lap_khoa,
            mo_khoa,
            khoa_ngay,
            doi_mat_khau_khoa,
            luu_token_github,
            xoa_token_github,
            quet_github,
            goi_y_don_github,
            xem_truoc_xoa_github,
            trang_thai_gdrive,
            xem_truoc_cai_rclone,
            ket_noi_gdrive,
            liet_ke_gdrive,
            xem_truoc_upload_gdrive,
            xem_truoc_download_gdrive,
            xem_truoc_tao_thu_muc_gdrive,
            xem_truoc_xoa_gdrive,
            xem_truoc_don_rac_gdrive,
            trang_thai_ket_noi_dt,
            bat_ket_noi_dt,
            tat_ket_noi_dt,
            tao_lai_pin_dt,
            doi_thu_muc_nhan_dt,
            thu_hoi_thiet_bi_dt,
            them_file_gui_dt,
            bo_file_gui_dt,
            mo_thu_muc_nhan_dt,
            mo_vi_tri_file_nhan_dt,
            dat_tu_bat_ket_noi_dt,
            chon_ip_ket_noi_dt,
            mo_tuong_lua_ket_noi_dt,
            quet_may_scan,
            ds_may_scan,
            them_may_scan_mang,
            thuc_hien_scan,
            ket_qua_scan_gan_nhat,
            xem_anh_trang_scan,
            danh_gia_trang_scan,
            sap_xep_trang_scan,
            sua_anh_trang_scan,
            nhap_anh_vao_scan,
            xuat_pdf_ban_scan,
            thu_muc_scan_mac_dinh,
            gui_ban_scan_sang_dt,
            trang_thai_filee,
            xem_truoc_cai_filee,
            chon_file_filee,
            xem_truoc_chuyen_filee,
        ])
        .run(tauri::generate_context!());

    if let Err(e) = result {
        // Thường gặp nhất: máy thiếu WebView2. Không có cửa sổ để báo nên ghi vào nhật ký.
        logger::error(&format!("Không mở được cửa sổ Tool PC: {e}"));
        if !self_test {
            show_startup_error();
        }
        std::process::exit(1);
    }
}
