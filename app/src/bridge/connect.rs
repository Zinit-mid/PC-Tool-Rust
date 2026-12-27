//! Cầu nối màn hình "Kết nối điện thoại" (CamScan Connect v1).

use std::path::PathBuf;

use pctool_core::connect::ConnectStatusView;

use super::AppState;

pub fn status(state: &AppState) -> ConnectStatusView {
    state.connect.status()
}

pub fn start(state: &AppState, port: Option<u16>) -> Result<ConnectStatusView, String> {
    state.connect.start(port).map_err(|e| e.to_string())
}

pub fn stop(state: &AppState) -> ConnectStatusView {
    state.connect.stop()
}

pub fn regenerate_pin(state: &AppState) -> Result<ConnectStatusView, String> {
    state.connect.regenerate_pin().map_err(|e| e.to_string())
}

pub fn set_receive_dir(state: &AppState, dir: String) -> Result<ConnectStatusView, String> {
    state
        .connect
        .set_receive_dir(PathBuf::from(dir.trim()))
        .map_err(|e| e.to_string())
}

pub fn revoke_device(state: &AppState, device_id: String) -> ConnectStatusView {
    state.connect.revoke_device(device_id.trim())
}

pub fn queue_file(state: &AppState, path: String) -> Result<ConnectStatusView, String> {
    state
        .connect
        .queue_outbox_file(&PathBuf::from(path.trim()))
        .map_err(|e| e.to_string())?;
    Ok(state.connect.status())
}

pub fn remove_outbox(state: &AppState, id: String) -> ConnectStatusView {
    state.connect.remove_outbox_item(id.trim())
}

pub fn open_receive_dir(state: &AppState) -> Result<(), String> {
    let dir = state.connect.status().receive_dir;
    if !cfg!(windows) {
        return Err("Chỉ mở thư mục bằng Explorer trên Windows.".into());
    }
    let _ = std::fs::create_dir_all(&dir);
    std::process::Command::new(pctool_core::system::process::windows_path("explorer.exe"))
        .arg(&dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Không mở được thư mục nhận: {e}"))
}

pub fn set_auto_start(state: &AppState, enabled: bool) -> ConnectStatusView {
    state.connect.set_auto_start(enabled)
}

pub fn select_ip(state: &AppState, ip: String) -> Result<ConnectStatusView, String> {
    state.connect.select_ip(&ip).map_err(|e| e.to_string())
}

pub fn allow_firewall(state: &AppState) -> Result<ConnectStatusView, String> {
    state.connect.allow_firewall().map_err(|e| e.to_string())
}

/// Mở Windows Explorer tới đúng thư mục chứa tệp đã nhận (bôi chọn sẵn tệp nếu còn tồn tại).
pub fn open_received_location(state: &AppState, file_id: String) -> Result<(), String> {
    let target = state
        .connect
        .received_file_path(file_id.trim())
        .ok_or_else(|| "Không tìm thấy tệp trong danh sách đã nhận.".to_string())?;
    if !cfg!(windows) {
        return Err("Chỉ mở thư mục bằng Explorer trên Windows.".into());
    }
    let explorer = pctool_core::system::process::windows_path("explorer.exe");
    let mut cmd = std::process::Command::new(explorer);
    if target.is_file() {
        cmd.arg("/select,").arg(&target);
    } else if let Some(parent) = target.parent().filter(|p| p.is_dir()) {
        cmd.arg(parent);
    } else {
        let dir = state.connect.status().receive_dir;
        let _ = std::fs::create_dir_all(&dir);
        cmd.arg(&dir);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Không mở được thư mục chứa tệp: {e}"))
}
