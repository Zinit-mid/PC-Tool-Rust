//! Cầu nối cho Khóa bảo mật (User + Mật khẩu) và phiên làm việc khu vực Cá nhân & Đám mây.

use std::sync::{Arc, Mutex};

use pctool_core::github::GitHubScanReport;
use pctool_core::github::http::validate_token;
use pctool_core::vault::{DpapiSecretStore, SecretStore, VaultAuth};
use serde::Serialize;

use super::{AppState, lock};

/// Trạng thái khóa bảo mật gửi lên giao diện (không bao giờ chứa mật khẩu hay token).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatusView {
    pub configured: bool,
    pub unlocked: bool,
    pub username: Option<String>,
    pub has_session_github_token: bool,
    pub has_saved_github_token: bool,
    pub dpapi_supported: bool,
}

#[derive(Default)]
pub(crate) struct VaultSession {
    pub unlocked: bool,
    pub username: Option<String>,
    pub github_token: Option<String>,
    pub last_scan: Option<GitHubScanReport>,
}

pub struct VaultState {
    auth: VaultAuth,
    secret_store: Arc<dyn SecretStore>,
    pub(crate) session: Mutex<VaultSession>,
}

impl VaultState {
    pub fn default_state() -> Self {
        Self {
            auth: VaultAuth::default_store(),
            secret_store: Arc::new(DpapiSecretStore::github_token()),
            session: Mutex::new(VaultSession::default()),
        }
    }

    pub fn with_stores(auth: VaultAuth, secret_store: Arc<dyn SecretStore>) -> Self {
        Self {
            auth,
            secret_store,
            session: Mutex::new(VaultSession::default()),
        }
    }

    pub fn status(&self) -> VaultStatusView {
        let configured = self.auth.is_configured();
        let configured_user = self.auth.configured_username().ok().flatten();
        let has_saved = self.secret_store.has_secret();
        let sess = lock(&self.session);
        VaultStatusView {
            configured,
            unlocked: sess.unlocked,
            username: if sess.unlocked {
                sess.username.clone().or(configured_user)
            } else {
                configured_user
            },
            has_session_github_token: sess.unlocked && sess.github_token.is_some(),
            has_saved_github_token: has_saved,
            dpapi_supported: cfg!(windows),
        }
    }

    pub fn require_unlocked(&self) -> Result<(), String> {
        if lock(&self.session).unlocked {
            Ok(())
        } else {
            Err("Khu vực Cá nhân & Đám mây đang khóa. Vui lòng đăng nhập trước.".to_string())
        }
    }
}

pub fn status(state: &AppState) -> VaultStatusView {
    state.vault.status()
}

pub fn setup(
    state: &AppState,
    username: &str,
    password: &str,
    confirm: &str,
) -> Result<VaultStatusView, String> {
    let clean_user = state
        .vault
        .auth
        .setup(username, password, confirm)
        .map_err(|e| e.to_string())?;
    {
        let mut sess = lock(&state.vault.session);
        sess.unlocked = true;
        sess.username = Some(clean_user);
    }
    Ok(state.vault.status())
}

pub fn unlock(
    state: &AppState,
    username: &str,
    password: &str,
) -> Result<VaultStatusView, String> {
    let ok = state
        .vault
        .auth
        .verify(username, password)
        .map_err(|e| e.to_string())?;
    if !ok {
        return Err("Tên đăng nhập hoặc mật khẩu không đúng.".to_string());
    }
    let configured_user = state
        .vault
        .auth
        .configured_username()
        .ok()
        .flatten()
        .unwrap_or_else(|| username.trim().to_string());
    let saved_token = state.vault.secret_store.load_secret().ok().flatten();
    {
        let mut sess = lock(&state.vault.session);
        sess.unlocked = true;
        sess.username = Some(configured_user);
        if sess.github_token.is_none() {
            sess.github_token = saved_token;
        }
    }
    Ok(state.vault.status())
}

pub fn lock_now(state: &AppState) -> VaultStatusView {
    {
        let mut sess = lock(&state.vault.session);
        sess.unlocked = false;
        sess.github_token = None;
        sess.last_scan = None;
    }
    state.vault.status()
}

pub fn change_password(
    state: &AppState,
    current_password: &str,
    new_password: &str,
    confirm: &str,
) -> Result<String, String> {
    state.vault.require_unlocked()?;
    state
        .vault
        .auth
        .change_password(current_password, new_password, confirm)
        .map_err(|e| e.to_string())?;
    Ok("Đã đổi mật khẩu khóa bảo mật thành công.".to_string())
}

pub fn set_github_token(
    state: &AppState,
    token: &str,
    save_dpapi: bool,
) -> Result<VaultStatusView, String> {
    state.vault.require_unlocked()?;
    let clean = validate_token(token).map_err(|e| e.to_string())?;
    if save_dpapi {
        state
            .vault
            .secret_store
            .save_secret(clean)
            .map_err(|e| e.to_string())?;
    }
    {
        let mut sess = lock(&state.vault.session);
        sess.github_token = Some(clean.to_string());
    }
    Ok(state.vault.status())
}

pub fn clear_saved_github_token(state: &AppState) -> Result<VaultStatusView, String> {
    state.vault.require_unlocked()?;
    state
        .vault
        .secret_store
        .delete_secret()
        .map_err(|e| e.to_string())?;
    {
        let mut sess = lock(&state.vault.session);
        sess.github_token = None;
        sess.last_scan = None;
    }
    Ok(state.vault.status())
}
