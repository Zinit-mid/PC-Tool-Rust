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
use pctool_core::github_manager::{
    self, Account, AccountStatus, InventoryKind, InventoryPage, PackagePage, PackageType,
    RepositoryPage,
};
use pctool_core::hardware::{HardwareReader, WmiHardwareReader, unix_now};
use pctool_core::system::{PowerShellRunner, ScriptRunner};
use pctool_core::word::PowerShellWordRunner;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

use crate::bridge::doctor::{self, DoctorInfo, DoctorServices, RealDoctor};
use crate::bridge::installer::{
    self, CatalogView, ChangeView, InstallerServices, NewApp, RealInstaller,
};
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
    AppState, EventSink, FixPreview, JobEvent, cleanup, defender, fixes, hardware, log, lowend,
    netspeed, overview, printer, startup,
};

#[tauri::command]
fn github_accounts() -> Result<Vec<Account>, String> {
    github_manager::accounts()
}

#[tauri::command]
async fn github_connect(state: State<'_, AppState>, token: String) -> Result<Account, String> {
    discard_github_plans(&state);
    tauri::async_runtime::spawn_blocking(move || github_manager::connect(&token))
        .await
        .map_err(|_| "Không chạy được tác vụ kết nối GitHub.")?
}

#[tauri::command]
async fn github_check_account(account: u64) -> Result<AccountStatus, String> {
    tauri::async_runtime::spawn_blocking(move || github_manager::check_account(account))
        .await
        .map_err(|_| "Không chạy được tác vụ kiểm tra tài khoản.")?
}

#[tauri::command]
fn github_token_settings() -> Result<(), String> {
    pctool_core::installer::browser::open_in_browser("https://github.com/settings/tokens")
}

#[tauri::command]
fn github_disconnect(state: State<'_, AppState>, account: u64) -> Result<(), String> {
    discard_github_plans(&state);
    github_manager::disconnect(account)?;
    state
        .github_scheduler
        .remove_account(&state.settings, account);
    Ok(())
}

#[tauri::command]
async fn github_repositories(account: u64, page: u32) -> Result<RepositoryPage, String> {
    tauri::async_runtime::spawn_blocking(move || github_manager::list_repositories(account, page))
        .await
        .map_err(|_| "Không chạy được tác vụ đọc kho mã.")?
}

#[tauri::command]
async fn github_inventory(
    account: u64,
    repository: String,
    kind: InventoryKind,
    page: u32,
) -> Result<InventoryPage, String> {
    tauri::async_runtime::spawn_blocking(move || {
        github_manager::inventory(account, &repository, kind, page)
    })
    .await
    .map_err(|_| "Không chạy được tác vụ đọc dữ liệu kho mã.")?
}

#[tauri::command]
async fn github_packages(
    account: u64,
    organization: Option<String>,
    kind: PackageType,
    package: Option<String>,
    page: u32,
) -> Result<PackagePage, String> {
    tauri::async_runtime::spawn_blocking(move || {
        github_manager::list_packages(
            account,
            organization.as_deref(),
            kind,
            package.as_deref(),
            page,
        )
    })
    .await
    .map_err(|_| "Không chạy được tác vụ đọc Packages.")?
}

#[tauri::command]
fn github_preview_caches(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    repository: String,
    days: u16,
    keep: usize,
    pinned: String,
) -> Result<u64, String> {
    state.jobs.start_timed(
        sink(&app),
        crate::bridge::JobKind::ReadOnly,
        "Xem trước cache GitHub",
        move |progress, cancel| {
            let report = github_manager::preview_caches(
                account,
                &repository,
                days,
                keep,
                &pinned,
                progress,
                cancel,
            );
            crate::bridge::findings::read_output(report, "Đã tạo báo cáo cache.")
        },
    )
}

#[tauri::command]
fn github_preview_actions(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    repository: String,
    options: github_manager::ActionsPreviewOptions,
) -> Result<u64, String> {
    state.jobs.start_timed(
        sink(&app),
        crate::bridge::JobKind::ReadOnly,
        "Xem trước Actions và Artifacts",
        move |progress, cancel| {
            let report =
                github_manager::preview_actions(account, &repository, options, progress, cancel);
            crate::bridge::findings::read_output(report, "Đã tạo báo cáo xem trước.")
        },
    )
}

#[tauri::command]
fn github_preview_releases(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    repository: String,
    options: github_manager::ReleasePreviewOptions,
) -> Result<u64, String> {
    state.jobs.start_timed(
        sink(&app),
        crate::bridge::JobKind::ReadOnly,
        "Xem trước bản phát hành",
        move |progress, cancel| {
            let report =
                github_manager::preview_releases(account, &repository, options, progress, cancel);
            crate::bridge::findings::read_output(report, "Đã tạo báo cáo bản phát hành.")
        },
    )
}

#[tauri::command]
fn github_preview_packages(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    options: github_manager::PackagePreviewOptions,
) -> Result<u64, String> {
    state.jobs.start_timed(
        sink(&app),
        crate::bridge::JobKind::ReadOnly,
        "Xem trước phiên bản package",
        move |progress, cancel| {
            let report = github_manager::preview_packages(account, options, progress, cancel);
            crate::bridge::findings::read_output(report, "Đã tạo báo cáo phiên bản package.")
        },
    )
}

#[tauri::command]
async fn github_backup_release(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    repository: String,
    release_id: String,
) -> Result<Option<u64>, String> {
    let release_id: u64 = release_id
        .parse()
        .ok()
        .filter(|id| *id > 0)
        .ok_or("ID bản phát hành không hợp lệ.")?;
    let directory = app
        .dialog()
        .file()
        .set_title("Chọn thư mục lưu bản sao GitHub Release")
        .blocking_pick_folder();
    let Some(directory) = path_text(directory)? else {
        return Ok(None);
    };
    state
        .jobs
        .start_timed(
            sink(&app),
            crate::bridge::JobKind::ChangesPc,
            "Sao lưu bản phát hành GitHub",
            move |progress, cancel| {
                let backup = github_manager::backup_release(
                    account,
                    &repository,
                    release_id,
                    &directory,
                    progress,
                    cancel,
                );
                crate::bridge::findings::read_output(
                    backup,
                    "Đã sao lưu bản phát hành và ghi manifest.",
                )
            },
        )
        .map(Some)
}

#[tauri::command]
async fn github_backup_artifact(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    repository: String,
    artifact_id: String,
) -> Result<Option<u64>, String> {
    let id: u64 = artifact_id
        .parse()
        .ok()
        .filter(|id| *id > 0)
        .ok_or("ID Artifact không hợp lệ.")?;
    let directory = app
        .dialog()
        .file()
        .set_title("Chọn thư mục sao lưu Artifact")
        .blocking_pick_folder();
    let Some(directory) = path_text(directory)? else {
        return Ok(None);
    };
    state
        .jobs
        .start_timed(
            sink(&app),
            crate::bridge::JobKind::ChangesPc,
            "Sao lưu Artifact GitHub",
            move |progress, cancel| {
                let result = github_manager::backup_artifact(
                    account,
                    &repository,
                    id,
                    &directory,
                    progress,
                    cancel,
                );
                crate::bridge::findings::read_output(
                    result,
                    "Đã sao lưu ZIP của Artifact và ghi manifest.",
                )
            },
        )
        .map(Some)
}

#[tauri::command]
fn github_discard_cache_delete(state: State<'_, AppState>) {
    discard_github_plans(&state);
}

#[tauri::command]
fn github_prepare_cache_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    repository: String,
    cache_id: String,
    options: github_manager::CacheDeleteOptions,
) -> Result<u64, String> {
    let id: u64 = cache_id
        .parse()
        .ok()
        .filter(|id| *id > 0)
        .ok_or("ID cache không hợp lệ.")?;
    let plans = Arc::clone(&state.github_cache);
    state.jobs.start_timed(
        sink(&app),
        crate::bridge::JobKind::ReadOnly,
        "Kiểm tra cache trước khi xóa",
        move |progress, cancel| {
            let report = github_manager::prepare_cache_delete(
                &plans,
                account,
                &repository,
                id,
                options,
                progress,
                cancel,
            );
            crate::bridge::findings::read_output(report, "Đã tạo kế hoạch xóa một cache.")
        },
    )
}

#[tauri::command]
fn github_execute_cache_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    plan_id: String,
    confirmation: String,
) -> Result<u64, String> {
    let plans = Arc::clone(&state.github_cache);
    let settings = Arc::clone(&state.settings);
    state.jobs.start_timed(
        sink(&app),
        crate::bridge::JobKind::ChangesPc,
        "Xóa cache GitHub đã xác nhận",
        move |progress, cancel| {
            let result = github_manager::execute_cache_delete(
                &plans,
                account,
                &plan_id,
                &confirmation,
                || !settings.safe_mode(),
                progress,
                cancel,
            );
            crate::bridge::findings::read_output(result, "Đã xác minh cache được xóa.")
        },
    )
}

#[tauri::command]
async fn github_verify_release_backup(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<u64>, String> {
    let Some(path) = pick_release_manifest(&app)? else {
        return Ok(None);
    };
    state
        .jobs
        .start_timed(
            sink(&app),
            crate::bridge::JobKind::ReadOnly,
            "Kiểm tra bản sao GitHub",
            move |progress, cancel| {
                let report = github_manager::verify_release_backup(&path, progress, cancel);
                crate::bridge::findings::read_output(report, "Đã kiểm tra các tệp theo manifest.")
            },
        )
        .map(Some)
}

#[tauri::command]
async fn github_recover_release_backup(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<u64>, String> {
    let Some(path) = pick_release_manifest(&app)? else {
        return Ok(None);
    };
    let picked = app
        .dialog()
        .file()
        .set_title("Chọn thư mục lưu tệp phục hồi")
        .blocking_pick_folder();
    let Some(destination) = path_text(picked)? else {
        return Ok(None);
    };
    state
        .jobs
        .start_timed(
            sink(&app),
            crate::bridge::JobKind::ChangesPc,
            "Phục hồi tệp GitHub ra thư mục",
            move |progress, cancel| {
                let output =
                    github_manager::recover_release_backup(&path, &destination, progress, cancel);
                crate::bridge::findings::read_output(
                    output,
                    "Đã kiểm tra SHA-256 và phục hồi tệp cục bộ.",
                )
            },
        )
        .map(Some)
}

fn pick_release_manifest(app: &AppHandle) -> Result<Option<std::path::PathBuf>, String> {
    app.dialog()
        .file()
        .set_title("Chọn manifest.json của bản sao GitHub")
        .add_filter("Manifest JSON", &["json"])
        .blocking_pick_file()
        .map(|path| {
            path.into_path()
                .map_err(|_| "Không đọc được đường dẫn đã chọn.".to_string())
        })
        .transpose()
}

#[tauri::command]
async fn github_audit(
    filter: github_manager::audit::AuditFilter,
) -> Result<Vec<github_manager::audit::AuditRecord>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        github_manager::audit::recent(&pctool_core::framework::paths::log_dir(), &filter)
            .map_err(|error| format!("Không đọc được nhật ký GitHub: {error}"))
    })
    .await
    .map_err(|_| "Không chạy được tác vụ đọc nhật ký.")?
}

#[tauri::command]
async fn github_export_audit(
    app: AppHandle,
    filter: github_manager::audit::AuditFilter,
    format: github_manager::audit::AuditFormat,
) -> Result<Option<String>, String> {
    let picked = app
        .dialog()
        .file()
        .set_title("Chọn thư mục xuất nhật ký GitHub")
        .blocking_pick_folder();
    let Some(directory) = path_text(picked)? else {
        return Ok(None);
    };
    tauri::async_runtime::spawn_blocking(move || {
        github_manager::export_audit(&directory, &filter, format).map(Some)
    })
    .await
    .map_err(|_| "Không chạy được tác vụ xuất nhật ký.")?
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum ActionsRemoval {
    Artifact,
    Workflow,
}

#[tauri::command]
fn github_prepare_actions_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    repository: String,
    item_id: String,
    options: github_manager::CacheDeleteOptions,
    kind: ActionsRemoval,
) -> Result<u64, String> {
    let id = item_id
        .parse::<u64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or("ID Actions không hợp lệ.")?;
    discard_github_plans(&state);
    let artifacts = Arc::clone(&state.github_artifact);
    let workflows = Arc::clone(&state.github_workflow);
    state.jobs.start_timed(
        sink(&app),
        crate::bridge::JobKind::ReadOnly,
        "Kiểm tra dữ liệu Actions trước khi xóa",
        move |progress, cancel| {
            let result = match kind {
                ActionsRemoval::Artifact => github_manager::prepare_artifact_delete(
                    &artifacts,
                    account,
                    &repository,
                    id,
                    options,
                    progress,
                    cancel,
                ),
                ActionsRemoval::Workflow => github_manager::prepare_workflow_delete(
                    &workflows,
                    account,
                    &repository,
                    id,
                    options,
                    progress,
                    cancel,
                ),
            };
            crate::bridge::findings::read_output(result, "Đã tạo kế hoạch xóa một mục Actions.")
        },
    )
}

#[tauri::command]
async fn github_execute_actions_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    plan_id: String,
    confirmation: String,
    kind: ActionsRemoval,
) -> Result<Option<u64>, String> {
    if state.settings.safe_mode() {
        return Err("Chế độ an toàn đang bật.".into());
    }
    let picked = app
        .dialog()
        .file()
        .set_title("Chọn thư mục sao lưu dữ liệu Actions trước khi xóa")
        .blocking_pick_folder();
    let Some(directory) = path_text(picked)? else {
        state.github_artifact.discard();
        state.github_workflow.discard();
        state.github_release.discard();
        state.github_repo_archive.discard();
        return Ok(None);
    };
    let artifacts = Arc::clone(&state.github_artifact);
    let workflows = Arc::clone(&state.github_workflow);
    let settings = Arc::clone(&state.settings);
    state
        .jobs
        .start_timed(
            sink(&app),
            crate::bridge::JobKind::ChangesPc,
            "Sao lưu và xóa dữ liệu Actions",
            move |progress, cancel| {
                let allowed = || !settings.safe_mode();
                let result = match kind {
                    ActionsRemoval::Artifact => github_manager::execute_artifact_delete(
                        &artifacts,
                        account,
                        (&plan_id, &confirmation),
                        &directory,
                        allowed,
                        progress,
                        cancel,
                    ),
                    ActionsRemoval::Workflow => github_manager::execute_workflow_delete(
                        &workflows,
                        account,
                        (&plan_id, &confirmation),
                        &directory,
                        allowed,
                        progress,
                        cancel,
                    ),
                };
                crate::bridge::findings::read_output(
                    result,
                    "Đã lưu bản sao và xác minh mục Actions được xóa.",
                )
            },
        )
        .map(Some)
}

#[tauri::command]
fn github_prepare_release_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    repository: String,
    release_id: String,
    asset_id: Option<String>,
    options: github_manager::ReleasePreviewOptions,
) -> Result<u64, String> {
    let id = release_id
        .parse::<u64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or("ID Release không hợp lệ.")?;
    let attachment = asset_id
        .as_deref()
        .map(str::parse::<u64>)
        .transpose()
        .map_err(|_| "ID tệp không hợp lệ.")?;
    state.github_cache.discard();
    state.github_artifact.discard();
    state.github_workflow.discard();
    let plans = Arc::clone(&state.github_release);
    state.jobs.start_timed(
        sink(&app),
        crate::bridge::JobKind::ReadOnly,
        "Kiểm tra trước khi xóa dữ liệu Release",
        move |progress, cancel| {
            let result = github_manager::prepare_release_delete(
                &plans,
                account,
                &repository,
                (id, attachment),
                options,
                progress,
                cancel,
            );
            crate::bridge::findings::read_output(result, "Đã tạo kế hoạch xóa dữ liệu Release.")
        },
    )
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", content = "options", rename_all = "snake_case")]
enum GitHubBatchOptions {
    Artifact(github_manager::CacheDeleteOptions),
    Release(github_manager::ReleasePreviewOptions),
}

#[derive(serde::Serialize)]
struct GitHubBatchEntry {
    id: String,
    status: &'static str,
    detail: String,
}

#[derive(serde::Serialize)]
struct GitHubBatchResult {
    entries: Vec<GitHubBatchEntry>,
    total: usize,
    directory: String,
}

#[tauri::command]
async fn github_execute_cleanup_batch(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    repository: String,
    ids: Vec<String>,
    policy: GitHubBatchOptions,
    confirmation: String,
) -> Result<Option<u64>, String> {
    if state.settings.safe_mode() {
        return Err("Chế độ an toàn đang bật.".into());
    }
    if ids.is_empty() || ids.len() > 100 {
        return Err("Chọn từ 1 đến 100 mục mỗi lần.".into());
    }
    let kind = match &policy {
        GitHubBatchOptions::Artifact(_) => "artifact",
        GitHubBatchOptions::Release(_) => "release",
    };
    if confirmation != format!("{repository} {kind} {}", ids.len()) {
        return Err("Nội dung xác nhận không khớp.".into());
    }
    let mut unique = std::collections::HashSet::new();
    let ids: Vec<u64> = ids
        .iter()
        .map(|id| {
            id.parse::<u64>()
                .ok()
                .filter(|id| *id != 0 && unique.insert(*id))
        })
        .collect::<Option<_>>()
        .ok_or("Danh sách có ID không hợp lệ hoặc trùng nhau.")?;
    let picked = match &policy {
        GitHubBatchOptions::Artifact(_) => app
            .dialog()
            .file()
            .set_title("Chọn thư mục sao lưu cho các mục đã chọn")
            .blocking_pick_folder(),
        GitHubBatchOptions::Release(_) => Some(tauri_plugin_dialog::FilePath::Path(
            app.path()
                .download_dir()
                .map_err(|_| "Không tìm được thư mục Downloads để sao lưu.")?,
        )),
    };
    let Some(directory) = path_text(picked)? else {
        return Ok(None);
    };
    discard_github_plans(&state);
    let settings = Arc::clone(&state.settings);
    state
        .jobs
        .start_timed(
            sink(&app),
            crate::bridge::JobKind::ChangesPc,
            "Sao lưu và xóa các mục GitHub đã chọn",
            move |progress, cancel| {
                let artifacts = github_manager::ArtifactDeleteState::default();
                let releases = github_manager::ReleaseDeleteState::default();
                let allowed = || !settings.safe_mode();
                let mut results = Vec::new();
                for (index, id) in ids.iter().copied().enumerate() {
                    if cancel.is_cancelled() || !allowed() {
                        break;
                    }
                    progress(&format!(
                        "Đang xử lý mục {}/{} (ID {id})…",
                        index + 1,
                        ids.len()
                    ));
                    let prepared = match &policy {
                        GitHubBatchOptions::Artifact(options) => {
                            github_manager::prepare_artifact_delete(
                                &artifacts,
                                account,
                                &repository,
                                id,
                                options.clone(),
                                progress,
                                cancel,
                            )
                            .map(|plan| (plan.plan, plan.confirmation))
                        }
                        GitHubBatchOptions::Release(options) => {
                            github_manager::prepare_release_delete(
                                &releases,
                                account,
                                &repository,
                                (id, None),
                                options.clone(),
                                progress,
                                cancel,
                            )
                            .map(|plan| (plan.plan, plan.confirmation))
                        }
                    };
                    let (plan, confirmed) = match prepared {
                        Ok(plan) => plan,
                        Err(_) if cancel.is_cancelled() => break,
                        Err(error) => {
                            results.push(GitHubBatchEntry {
                                id: id.to_string(),
                                status: "skipped",
                                detail: error.to_string(),
                            });
                            continue;
                        }
                    };
                    let attempted = match &policy {
                        GitHubBatchOptions::Artifact(_) => github_manager::execute_artifact_delete(
                            &artifacts,
                            account,
                            (&plan, &confirmed),
                            &directory,
                            allowed,
                            progress,
                            cancel,
                        )
                        .map(|_| ()),
                        GitHubBatchOptions::Release(_) => github_manager::execute_release_delete(
                            &releases,
                            account,
                            (&plan, &confirmed),
                            &directory,
                            allowed,
                            progress,
                            cancel,
                        )
                        .map(|_| ()),
                    };
                    match attempted {
                        Ok(()) => results.push(GitHubBatchEntry {
                            id: id.to_string(),
                            status: "deleted",
                            detail: "Đã xác minh xóa.".into(),
                        }),
                        Err(error) => {
                            results.push(GitHubBatchEntry {
                                id: id.to_string(),
                                status: "unverified",
                                detail: error.to_string(),
                            });
                            break;
                        }
                    }
                }
                let completed = results.len() == ids.len()
                    && results.iter().all(|entry| entry.status == "deleted");
                let mut output = crate::bridge::findings::read_output(
                    Ok(GitHubBatchResult {
                        entries: results,
                        total: ids.len(),
                        directory,
                    }),
                    "Đã xác minh xóa tất cả mục đã chọn.",
                );
                if output.data.is_some() && !completed {
                    output.result = if cancel.is_cancelled() {
                        pctool_core::framework::FixResult::cancelled(
                            "Đã dừng đợt xóa. Xem kết quả từng mục.",
                        )
                    } else {
                        pctool_core::framework::FixResult::failed(
                            "Chưa xóa được tất cả mục đã chọn. Xem lỗi ở bảng bên dưới.",
                        )
                    };
                }
                output
            },
        )
        .map(Some)
}

#[tauri::command]
async fn github_execute_release_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    plan_id: String,
    confirmation: String,
) -> Result<Option<u64>, String> {
    if state.settings.safe_mode() {
        return Err("Chế độ an toàn đang bật.".into());
    }
    let picked = app
        .dialog()
        .file()
        .set_title("Chọn thư mục sao lưu Release trước khi xóa")
        .blocking_pick_folder();
    let Some(directory) = path_text(picked)? else {
        state.github_release.discard();
        state.github_repo_archive.discard();
        return Ok(None);
    };
    let plans = Arc::clone(&state.github_release);
    let settings = Arc::clone(&state.settings);
    state
        .jobs
        .start_timed(
            sink(&app),
            crate::bridge::JobKind::ChangesPc,
            "Sao lưu và xóa dữ liệu Release",
            move |progress, cancel| {
                let result = github_manager::execute_release_delete(
                    &plans,
                    account,
                    (&plan_id, &confirmation),
                    &directory,
                    || !settings.safe_mode(),
                    progress,
                    cancel,
                );
                crate::bridge::findings::read_output(
                    result,
                    "Đã lưu bản sao và xác minh dữ liệu Release được xóa.",
                )
            },
        )
        .map(Some)
}

#[tauri::command]
fn github_review_ref(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    repository: String,
    kind: github_manager::RefReviewKind,
    name: String,
) -> Result<u64, String> {
    state.jobs.start_timed(
        sink(&app),
        crate::bridge::JobKind::ReadOnly,
        "Kiểm tra nhánh hoặc tag GitHub",
        move |progress, cancel| {
            let result =
                github_manager::review_ref(account, &repository, kind, &name, progress, cancel);
            crate::bridge::findings::read_output(result, "Đã đọc bằng chứng của ref.")
        },
    )
}

#[tauri::command]
fn github_prepare_repo_archive(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    repository: String,
    archived: bool,
) -> Result<u64, String> {
    state.github_cache.discard();
    state.github_artifact.discard();
    state.github_workflow.discard();
    state.github_release.discard();
    let plans = Arc::clone(&state.github_repo_archive);
    state.jobs.start_timed(
        sink(&app),
        crate::bridge::JobKind::ReadOnly,
        "Xác minh quyền quản trị kho",
        move |_, cancel| {
            let result = github_manager::prepare_repo_archive(
                &plans,
                account,
                &repository,
                archived,
                cancel,
            );
            crate::bridge::findings::read_output(
                result,
                "Đã xác minh kho và tạo kế hoạch đổi trạng thái.",
            )
        },
    )
}

#[tauri::command]
fn github_apply_repo_archive(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    plan_id: String,
    confirmation: String,
) -> Result<u64, String> {
    let plans = Arc::clone(&state.github_repo_archive);
    let settings = Arc::clone(&state.settings);
    state.jobs.start_timed(
        sink(&app),
        crate::bridge::JobKind::ChangesPc,
        "Đổi trạng thái lưu trữ của kho",
        move |progress, cancel| {
            progress("Đang kiểm tra lại quyền và trạng thái của kho…");
            let result = github_manager::apply_repo_archive(
                &plans,
                account,
                &plan_id,
                &confirmation,
                || !settings.safe_mode(),
                cancel,
            );
            crate::bridge::findings::read_output(
                result,
                "Đã xác minh trạng thái lưu trữ mới của kho.",
            )
        },
    )
}

fn discard_github_plans(state: &AppState) {
    state.github_cache.discard();
    state.github_artifact.discard();
    state.github_workflow.discard();
    state.github_release.discard();
    state.github_repo_archive.discard();
    state.github_branch.discard();
}

#[tauri::command]
fn github_prepare_branch_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    repository: String,
    name: String,
) -> Result<u64, String> {
    discard_github_plans(&state);
    let plans = Arc::clone(&state.github_branch);
    state.jobs.start_timed(
        sink(&app),
        crate::bridge::JobKind::ReadOnly,
        "Xác minh nhánh đã merge",
        move |_, cancel| {
            let result =
                github_manager::prepare_branch_delete(&plans, account, &repository, &name, cancel);
            crate::bridge::findings::read_output(result, "Đã tạo kế hoạch xóa một nhánh.")
        },
    )
}

#[tauri::command]
async fn github_execute_branch_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    plan_id: String,
    confirmation: String,
) -> Result<Option<u64>, String> {
    if state.settings.safe_mode() {
        return Err("Chế độ an toàn đang bật.".into());
    }
    let picked = app
        .dialog()
        .file()
        .set_title("Chọn thư mục sao lưu ref của nhánh")
        .blocking_pick_folder();
    let Some(directory) = path_text(picked)? else {
        state.github_branch.discard();
        return Ok(None);
    };
    let plans = Arc::clone(&state.github_branch);
    let settings = Arc::clone(&state.settings);
    state
        .jobs
        .start_timed(
            sink(&app),
            crate::bridge::JobKind::ChangesPc,
            "Sao lưu ref và xóa nhánh",
            move |progress, cancel| {
                progress("Đang sao lưu SHA và kiểm tra lại nhánh trước khi xóa…");
                let result = github_manager::execute_branch_delete(
                    &plans,
                    account,
                    (&plan_id, &confirmation),
                    &directory,
                    || !settings.safe_mode(),
                    cancel,
                );
                crate::bridge::findings::read_output(
                    result,
                    "Đã lưu ref và xác minh nhánh được xóa.",
                )
            },
        )
        .map(Some)
}

#[tauri::command]
fn github_repositories_overview(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    repositories: Vec<String>,
) -> Result<u64, String> {
    state.jobs.start_timed(
        sink(&app),
        crate::bridge::JobKind::ReadOnly,
        "Tổng quan kho GitHub",
        move |progress, cancel| {
            let result =
                github_manager::repositories_overview(account, &repositories, progress, cancel);
            crate::bridge::findings::read_output(result, "Đã đọc tổng quan các kho.")
        },
    )
}

#[tauri::command]
fn github_schedule_status(
    state: State<'_, AppState>,
) -> Option<github_manager::schedule::OverviewSchedule> {
    state.settings.data().github_schedule
}

#[tauri::command]
fn github_schedule_set(
    state: State<'_, AppState>,
    account: u64,
    repositories: Vec<String>,
    every_days: u16,
) -> Result<(), String> {
    let next = github_manager::schedule::OverviewSchedule::new(
        account,
        repositories,
        every_days,
        unix_now(),
    )
    .ok_or("Lịch tổng quan không hợp lệ.")?;
    if state.github_scheduler.replace(&state.settings, Some(next)) {
        Ok(())
    } else {
        Err("Không lưu được lịch hoặc cấu hình vừa thay đổi.".into())
    }
}

#[tauri::command]
fn github_schedule_stop(state: State<'_, AppState>) -> Result<(), String> {
    if state.github_scheduler.replace(&state.settings, None) {
        Ok(())
    } else {
        Err("Không tắt được lịch hoặc cấu hình vừa thay đổi.".into())
    }
}

#[tauri::command]
async fn github_backup_workflow_run(
    app: AppHandle,
    state: State<'_, AppState>,
    account: u64,
    repository: String,
    run_id: String,
) -> Result<Option<u64>, String> {
    let id = run_id
        .parse::<u64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or("ID lượt chạy không hợp lệ.")?;
    let picked = app
        .dialog()
        .file()
        .set_title("Chọn thư mục sao lưu log Actions")
        .blocking_pick_folder();
    let Some(directory) = path_text(picked)? else {
        return Ok(None);
    };
    state
        .jobs
        .start_timed(
            sink(&app),
            crate::bridge::JobKind::ChangesPc,
            "Sao lưu log Actions",
            move |progress, cancel| {
                let result = github_manager::backup_workflow_run(
                    account,
                    &repository,
                    id,
                    &directory,
                    progress,
                    cancel,
                );
                crate::bridge::findings::read_output(result, "Đã sao lưu ZIP log cùng manifest.")
            },
        )
        .map(Some)
}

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
fn ping() -> &'static str {
    "pong"
}

/// Giao diện báo đã nạp xong (và kết quả tự kiểm phía giao diện).
#[tauri::command]
fn bao_san_sang(app: AppHandle, self_test: State<'_, SelfTest>, ok: bool, loi: Option<String>) {
    if ok {
        logger::info("Giao diện đã sẵn sàng.");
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

/// Nút "Chọn nơi lưu..." (thẻ Cắt / Ghép): hộp Lưu file của Windows. Chỉ trả đường dẫn;
/// lúc xem trước Rust mới kiểm tra (đuôi đúng, không ghi đè, không thư mục hệ thống).
#[tauri::command]
async fn chon_noi_luu_video(app: AppHandle, ten_goi_y: String) -> Result<Option<String>, String> {
    let name: String = ten_goi_y
        .chars()
        .filter(|c| !c.is_control() && !r#"<>:"/\|?*"#.contains(*c))
        .take(120)
        .collect();
    let picked = video_filter(app.dialog().file().set_title("Chọn nơi lưu video"))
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
) -> Result<u64, String> {
    ocr::start_read(
        &state,
        sink(&app),
        Arc::clone(&services.ocr),
        &duong_dan,
        kieu,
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
) -> Result<FixPreview, String> {
    ocr::preview_save_doc(&state, ma_quet, &dinh_dang, Arc::new(PowerShellWordRunner))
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
        pctool_core::word::Direction::PdfToWord => "File PDF",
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

/// Hộp chọn file để xem: PDF, Word, Excel, PowerPoint.
#[tauri::command]
async fn chon_file_xem(app: AppHandle) -> Result<Option<String>, String> {
    let exts: Vec<&str> = viewer::view_extensions()
        .into_iter()
        .map(|e| e.trim_start_matches('.'))
        .collect();
    let picked = app
        .dialog()
        .file()
        .set_title("Mở file để xem")
        .add_filter("PDF, Word, Excel, PowerPoint", &exts)
        .blocking_pick_file();
    path_text(picked)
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

/// Không mở được cửa sổ (thường do thiếu WebView2): hiện hộp báo của Windows.
/// Chữ cố định, không ghép dữ liệu nào vào lệnh PowerShell.
fn show_startup_error() {
    const SCRIPT: &str = "Add-Type -AssemblyName PresentationFramework\n\
[void][System.Windows.MessageBox]::Show('Tool PC không mở được cửa sổ. Lý do thường gặp: máy thiếu Microsoft Edge WebView2 Runtime. Hãy cài WebView2 Runtime từ trang của Microsoft rồi mở lại Tool PC. Chi tiết lỗi nằm trong nhật ký ở C:\\ProgramData\\PCTool\\logs.', 'Tool PC', 'OK', 'Error')";
    let _ = PowerShellRunner::new(Duration::from_secs(600)).run(SCRIPT, &CancelToken::new());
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
    let log_buffer = Arc::clone(&state.log);
    let overview_scheduler = Arc::clone(&state.github_scheduler);
    let scheduler_settings = Arc::clone(&state.settings);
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
            app_update::cleanup_on_start(&RealUpdate);
            if !self_test {
                overview_scheduler.clone().start(scheduler_settings.clone());
            }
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
            github_accounts,
            github_connect,
            github_check_account,
            github_token_settings,
            github_disconnect,
            github_repositories,
            github_inventory,
            github_packages,
            github_preview_caches,
            github_discard_cache_delete,
            github_prepare_cache_delete,
            github_prepare_actions_delete,
            github_execute_actions_delete,
            github_execute_cache_delete,
            github_preview_actions,
            github_preview_releases,
            github_review_ref,
            github_repositories_overview,
            github_schedule_status,
            github_schedule_set,
            github_schedule_stop,
            github_prepare_branch_delete,
            github_execute_branch_delete,
            github_prepare_repo_archive,
            github_apply_repo_archive,
            github_prepare_release_delete,
            github_execute_release_delete,
            github_execute_cleanup_batch,
            github_preview_packages,
            github_backup_release,
            github_backup_artifact,
            github_backup_workflow_run,
            github_audit,
            github_export_audit,
            github_verify_release_backup,
            github_recover_release_backup,
            bao_san_sang,
            lay_cai_dat,
            may_yeu,
            doi_may_yeu,
            quet_khoi_dong,
            xem_truoc_doi_khoi_dong,
            doi_cai_dat,
            lay_nhat_ky,
            mo_thu_muc_nhat_ky,
            xac_nhan_sua,
            bo_sua,
            dung_viec,
            doc_phan_cung,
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
            quet_file_trung,
            xem_truoc_chuyen_trung,
            xem_truoc_xoa_trung,
            goi_y_sap_xep,
            xem_truoc_sap_xep,
            ma_chuyen_vao_thung,
            xem_truoc_cap_quyen,
            xem_truoc_chuyen_vao_thung,
            xem_truoc_don_thung,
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
            chon_nhieu_video,
            chon_noi_luu_video,
            doc_thong_so_video,
            xem_truoc_cat,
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
