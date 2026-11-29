//! Trang Cài đặt và công tắc Chế độ an toàn / Chạy thử ở thanh trên.

use pctool_core::framework::{SettingsService, logger, paths};
use serde::{Deserialize, Serialize};

/// Những gì giao diện cần để vẽ trang Cài đặt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    pub safe_mode: bool,
    pub dry_run_default: bool,
    pub defender_off_minutes: i32,
    pub log_retention_days: i32,
    /// File cài đặt do bản mới hơn tạo: chỉ đọc, thay đổi không được lưu.
    pub read_only: bool,
    pub warning: Option<String>,
    pub data_dir: String,
    pub log_dir: String,
    /// Phiên bản PCTool đang chạy.
    pub version: String,
}

/// Một thay đổi người dùng làm. JSON: `{"ten": "safeMode", "giaTri": true}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "ten", content = "giaTri", rename_all = "camelCase")]
pub enum SettingChange {
    SafeMode(bool),
    DryRunDefault(bool),
    DefenderOffMinutes(i32),
    LogRetentionDays(i32),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeResult {
    pub view: SettingsView,
    /// `false`: đã đổi cho phiên này nhưng KHÔNG ghi được ra file (giao diện phải báo).
    pub saved: bool,
}

pub fn view(s: &SettingsService) -> SettingsView {
    let d = s.data();
    SettingsView {
        safe_mode: d.safe_mode,
        dry_run_default: d.dry_run_default,
        defender_off_minutes: d.defender_off_minutes,
        log_retention_days: d.log_retention_days,
        read_only: s.read_only(),
        warning: s.warning().map(str::to_string),
        data_dir: paths::data_dir().display().to_string(),
        log_dir: paths::log_dir().display().to_string(),
        version: pctool_core::update::current_version().to_string(),
    }
}

/// Đổi một cài đặt. Giá trị ngoài khoảng cho phép bị từ chối (không lặng lẽ đổi thành số khác).
pub fn change(s: &SettingsService, c: SettingChange) -> Result<ChangeResult, String> {
    let saved = match c {
        SettingChange::SafeMode(on) => {
            logger::info(if on {
                "Bật Chế độ an toàn."
            } else {
                "Tắt Chế độ an toàn."
            });
            s.set_safe_mode(on)
        }
        SettingChange::DryRunDefault(on) => s.set_dry_run_default(on),
        SettingChange::DefenderOffMinutes(m) => {
            if !matches!(m, 15 | 30 | 60) {
                return Err("Chỉ chọn được 15, 30 hoặc 60 phút.".to_string());
            }
            s.set_defender_off_minutes(m)
        }
        SettingChange::LogRetentionDays(d) => {
            if !(7..=365).contains(&d) {
                return Err("Số ngày giữ nhật ký phải từ 7 đến 365.".to_string());
            }
            s.set_log_retention_days(d)
        }
    };
    Ok(ChangeResult {
        view: view(s),
        saved,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::test_support::TempDir;

    fn parse(json: &str) -> Result<SettingChange, serde_json::Error> {
        serde_json::from_str(json)
    }

    #[test]
    fn changes_are_parsed_from_ui_json() {
        assert_eq!(
            parse(r#"{"ten":"safeMode","giaTri":true}"#).unwrap(),
            SettingChange::SafeMode(true)
        );
        assert_eq!(
            parse(r#"{"ten":"defenderOffMinutes","giaTri":60}"#).unwrap(),
            SettingChange::DefenderOffMinutes(60)
        );
        assert!(
            parse(r#"{"ten":"backupRoot","giaTri":"C:\\"}"#).is_err(),
            "trường lạ bị từ chối"
        );
        assert!(
            parse(r#"{"ten":"safeMode","giaTri":"có"}"#).is_err(),
            "sai kiểu bị từ chối"
        );
        assert!(
            parse(r#"{"ten":"confirmBeforeFix","giaTri":false}"#).is_err(),
            "không cho tắt hộp xác nhận"
        );
    }

    #[test]
    fn change_saves_and_returns_new_view() {
        let dir = TempDir::new("settings-change");
        let s = SettingsService::open(dir.0.join("settings.json"));
        let r = change(&s, SettingChange::SafeMode(true)).unwrap();
        assert!(r.saved);
        assert!(r.view.safe_mode);
        let r = change(&s, SettingChange::DryRunDefault(false)).unwrap();
        assert!(!r.view.dry_run_default);
        let r = change(&s, SettingChange::DefenderOffMinutes(15)).unwrap();
        assert_eq!(r.view.defender_off_minutes, 15);
        let r = change(&s, SettingChange::LogRetentionDays(90)).unwrap();
        assert_eq!(r.view.log_retention_days, 90);

        let again = view(&SettingsService::open(dir.0.join("settings.json")));
        assert!(again.safe_mode && !again.dry_run_default);
        assert_eq!(
            (again.defender_off_minutes, again.log_retention_days),
            (15, 90)
        );
    }

    #[test]
    fn out_of_range_values_are_refused() {
        let dir = TempDir::new("settings-range");
        let s = SettingsService::open(dir.0.join("settings.json"));
        assert!(change(&s, SettingChange::DefenderOffMinutes(45)).is_err());
        assert!(change(&s, SettingChange::DefenderOffMinutes(0)).is_err());
        assert!(change(&s, SettingChange::LogRetentionDays(6)).is_err());
        assert!(change(&s, SettingChange::LogRetentionDays(366)).is_err());
        let v = view(&s);
        assert_eq!((v.defender_off_minutes, v.log_retention_days), (30, 30));
        assert!(
            !dir.0.join("settings.json").exists(),
            "bị từ chối thì không ghi file"
        );
    }

    #[test]
    fn newer_settings_file_is_read_only_and_reported() {
        let dir = TempDir::new("settings-newer");
        let file = dir.0.join("settings.json");
        std::fs::write(&file, r#"{"schemaVersion": 99, "safeMode": false}"#).unwrap();
        let s = SettingsService::open(&file);
        let r = change(&s, SettingChange::SafeMode(true)).unwrap();
        assert!(!r.saved, "không ghi đè file của bản mới hơn");
        assert!(r.view.safe_mode, "phiên này vẫn an toàn");
        assert!(r.view.read_only);
        assert!(r.view.warning.is_some());
    }
}
