//! Cầu nối cho trang Dọn dẹp Gmail (yêu cầu đã mở khóa Vault).

use std::sync::Arc;

use pctool_core::framework::{Fix, FixResult, paths};
use pctool_core::gmail::auth::{
    default_store, delete_credentials, fetch_access_token, load_credentials, run_oauth_login,
    save_credentials,
};
use pctool_core::gmail::fixes::{EmptyGmailTrashFix, TrashMessagesFix};
use pctool_core::gmail::http::{CurlGmailHttp, GmailHttp};
use pctool_core::gmail::scan::{
    GmailScanOptions, default_keep_list, save_keep_list, scan_gmail_with_options,
};
use serde::Serialize;

use super::AppState;
use super::findings::read_output;
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind, JobOutput};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GmailStatusView {
    pub connected: bool,
    pub email: Option<String>,
    pub keep_list: Vec<String>,
}

fn default_http() -> Arc<dyn GmailHttp> {
    Arc::new(CurlGmailHttp)
}

pub fn status(state: &AppState) -> Result<GmailStatusView, String> {
    state.vault.require_unlocked()?;
    let store = default_store();
    let creds = load_credentials(&store).map_err(|e| e.to_string())?;
    Ok(GmailStatusView {
        connected: creds.is_some(),
        email: creds.map(|c| c.email),
        keep_list: default_keep_list(),
    })
}

pub fn start_login(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    client_id: String,
    client_secret: String,
) -> Result<u64, String> {
    state.vault.require_unlocked()?;
    let http = default_http();
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Đăng nhập Gmail (OAuth2)",
        move |progress, cancel| match run_oauth_login(
            http.as_ref(),
            &client_id,
            &client_secret,
            progress,
            cancel,
        ) {
            Ok(creds) => {
                let store = default_store();
                if let Err(e) = save_credentials(&store, &creds) {
                    return JobOutput::failed(e.to_string());
                }
                let view = GmailStatusView {
                    connected: true,
                    email: Some(creds.email.clone()),
                    keep_list: default_keep_list(),
                };
                JobOutput {
                    result: FixResult::succeeded(format!("Đã đăng nhập Gmail: {}", creds.email)),
                    data: serde_json::to_value(view).ok(),
                }
            }
            Err(pctool_core::framework::Error::Cancelled) => {
                FixResult::cancelled("Đã hủy đăng nhập Gmail.").into()
            }
            Err(e) => JobOutput::failed(e.to_string()),
        },
    )
}

pub fn logout(state: &AppState) -> Result<(), String> {
    state.vault.require_unlocked()?;
    delete_credentials(&default_store()).map_err(|e| e.to_string())
}

pub fn update_keep_list(state: &AppState, items: Vec<String>) -> Result<Vec<String>, String> {
    state.vault.require_unlocked()?;
    save_keep_list(&paths::gmail_keep_file(), &items).map_err(|e| e.to_string())
}

pub fn start_scan(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    scope: Option<String>,
    keyword: Option<String>,
    page_token: Option<String>,
) -> Result<u64, String> {
    state.vault.require_unlocked()?;
    let creds = load_credentials(&default_store())
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Chưa đăng nhập Gmail. Hãy đăng nhập trước khi quét.".to_string())?;
    let keep = default_keep_list();
    let http = default_http();
    let opts = GmailScanOptions {
        scope,
        keyword,
        page_token,
    };
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Quét hộp thư Gmail (100 thư/lần)",
        move |progress, cancel| {
            progress("Đang kết nối Gmail...");
            let res = fetch_access_token(http.as_ref(), &creds, cancel).and_then(|tok| {
                scan_gmail_with_options(
                    http.as_ref(),
                    &tok,
                    &creds.email,
                    &keep,
                    &opts,
                    progress,
                    cancel,
                )
            });
            read_output(res, "Đã quét xong hộp thư Gmail.")
        },
    )
}

pub fn preview_trash(
    state: &AppState,
    ids: Vec<String>,
    samples: Vec<String>,
) -> Result<FixPreview, String> {
    state.vault.require_unlocked()?;
    let creds = load_credentials(&default_store())
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Chưa đăng nhập Gmail.".to_string())?;
    let fix: Box<dyn Fix> = Box::new(TrashMessagesFix::new(ids, samples, creds, default_http())?);
    Ok(fixes::preview(state, fix))
}

pub fn preview_empty_trash(state: &AppState) -> Result<FixPreview, String> {
    state.vault.require_unlocked()?;
    let creds = load_credentials(&default_store())
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Chưa đăng nhập Gmail.".to_string())?;
    let fix: Box<dyn Fix> = Box::new(EmptyGmailTrashFix::new(creds, default_http()));
    Ok(fixes::preview(state, fix))
}
