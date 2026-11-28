//! Trạng thái Defender và trạng thái hẹn giờ (file `defender-timer.json`).

use serde::{Deserialize, Serialize};

use crate::framework::local_time::from_unix_utc;
use crate::hardware::parse_iso8601;

/// Các thời lượng tắt tạm được phép (phút).
pub const ALLOWED_MINUTES: [i32; 3] = [15, 30, 60];

pub fn is_allowed_minutes(minutes: i32) -> bool {
    ALLOWED_MINUTES.contains(&minutes)
}

/// Trạng thái Windows Defender. Mỗi trường `None` nghĩa là không đọc được.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DefenderStatus {
    pub real_time_enabled: Option<bool>,
    pub tamper_protected: Option<bool>,
    pub service_enabled: Option<bool>,
}

impl DefenderStatus {
    pub const UNKNOWN: Self = Self {
        real_time_enabled: None,
        tamper_protected: None,
        service_enabled: None,
    };

    pub const fn new(
        real_time_enabled: Option<bool>,
        tamper_protected: Option<bool>,
        service_enabled: Option<bool>,
    ) -> Self {
        Self {
            real_time_enabled,
            tamper_protected,
            service_enabled,
        }
    }

    /// Đọc JSON của `Get-MpComputerStatus | Select-Object ... | ConvertTo-Json`.
    /// Rỗng, hỏng hoặc không phải đối tượng thì trả [`Self::UNKNOWN`].
    pub fn parse(json: Option<&str>) -> Self {
        let Some(text) = json.map(str::trim).filter(|s| !s.is_empty()) else {
            return Self::UNKNOWN;
        };
        let Ok(serde_json::Value::Object(root)) = serde_json::from_str::<serde_json::Value>(text)
        else {
            return Self::UNKNOWN;
        };
        let flag = |name: &str| root.get(name).and_then(serde_json::Value::as_bool);
        Self::new(
            flag("RealTimeProtectionEnabled"),
            flag("IsTamperProtected"),
            flag("AMServiceEnabled"),
        )
    }
}

/// Ghi lại lần tắt tạm để lần sau mở app còn biết và nhắc/bật lại.
/// Thời điểm lưu bằng giây Unix (UTC).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefenderTimerState {
    pub schema_version: u32,
    pub off_at: i64,
    pub re_enable_at: i64,
    pub task_name: String,
}

impl DefenderTimerState {
    pub fn new(off_at: i64, re_enable_at: i64) -> Self {
        Self {
            schema_version: 1,
            off_at,
            re_enable_at,
            task_name: super::service::TASK_NAME.to_string(),
        }
    }

    /// JSON cùng dạng với bản C# (tên trường PascalCase, ngày giờ ISO 8601),
    /// để file do bản C# ghi vẫn đọc được.
    pub fn to_json(&self) -> String {
        let raw = RawTimer {
            schema_version: self.schema_version,
            off_at: Some(format_utc(self.off_at)),
            re_enable_at: Some(format_utc(self.re_enable_at)),
            task_name: Some(self.task_name.clone()),
        };
        serde_json::to_string_pretty(&raw).unwrap_or_default()
    }

    /// `None` khi JSON hỏng hoặc thiếu/sai ngày giờ.
    pub fn from_json(text: &str) -> Option<Self> {
        let raw: RawTimer = serde_json::from_str(text).ok()?;
        Some(Self {
            schema_version: raw.schema_version,
            off_at: parse_iso8601(raw.off_at.as_deref()?)?,
            re_enable_at: parse_iso8601(raw.re_enable_at.as_deref()?)?,
            task_name: raw
                .task_name
                .unwrap_or_else(|| super::service::TASK_NAME.to_string()),
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawTimer {
    #[serde(default = "one")]
    schema_version: u32,
    #[serde(default)]
    off_at: Option<String>,
    #[serde(default)]
    re_enable_at: Option<String>,
    #[serde(default)]
    task_name: Option<String>,
}

fn one() -> u32 {
    1
}

/// Giây Unix → `yyyy-MM-ddTHH:mm:ssZ`.
pub(crate) fn format_utc(secs: i64) -> String {
    let t = from_unix_utc(secs.max(0) as u64);
    format!("{:04}-{:02}-{:02}T{}Z", t.year, t.month, t.day, t.clock())
}

#[cfg(test)]
mod tests {
    use super::*;

    // C#: Parse_ReadsAllFlags
    #[test]
    fn parse_reads_all_flags() {
        let s = DefenderStatus::parse(Some(
            r#"{"RealTimeProtectionEnabled":true,"IsTamperProtected":false,"AMServiceEnabled":true}"#,
        ));
        assert_eq!(s, DefenderStatus::new(Some(true), Some(false), Some(true)));
    }

    // C#: Parse_MissingOrBad_IsUnknown (null, "", "{}", "hỏng", "[1]")
    #[test]
    fn parse_missing_or_bad_is_unknown() {
        for json in [None, Some(""), Some("{}"), Some("hỏng"), Some("[1]")] {
            assert_eq!(
                DefenderStatus::parse(json),
                DefenderStatus::UNKNOWN,
                "{json:?}"
            );
        }
    }

    #[test]
    fn parse_ignores_non_bool_values() {
        let s = DefenderStatus::parse(Some(
            r#"{"RealTimeProtectionEnabled":"true","IsTamperProtected":1,"AMServiceEnabled":null}"#,
        ));
        assert_eq!(s, DefenderStatus::UNKNOWN);
    }

    #[test]
    fn only_15_30_60_minutes_allowed() {
        for m in [15, 30, 60] {
            assert!(is_allowed_minutes(m));
        }
        for m in [0, 5, 10, 14, 16, 45, 61, 120, -5, i32::MAX, i32::MIN] {
            assert!(!is_allowed_minutes(m), "{m}");
        }
    }

    #[test]
    fn timer_json_round_trip() {
        let t = DefenderTimerState::new(1_709_211_909, 1_709_211_909 + 1800);
        let back = DefenderTimerState::from_json(&t.to_json()).unwrap();
        assert_eq!(back, t);
        assert!(
            t.to_json()
                .contains("\"ReEnableAt\": \"2024-02-29T13:35:09Z\"")
        );
    }

    #[test]
    fn timer_reads_file_written_by_csharp_version() {
        let json = r#"{"SchemaVersion":1,"OffAt":"2026-11-20T19:00:00+07:00","ReEnableAt":"2026-11-20T19:15:00+07:00","TaskName":"PCTool-ReEnableDefender"}"#;
        let t = DefenderTimerState::from_json(json).unwrap();
        assert_eq!(t.re_enable_at - t.off_at, 900);
        assert_eq!(Some(t.off_at), parse_iso8601("2026-11-20T12:00:00Z"));
    }

    #[test]
    fn timer_without_dates_is_invalid() {
        assert_eq!(DefenderTimerState::from_json("{}"), None);
        assert_eq!(DefenderTimerState::from_json("{ hỏng"), None);
        assert_eq!(
            DefenderTimerState::from_json(r#"{"OffAt":"hôm qua","ReEnableAt":"mai"}"#),
            None
        );
    }
}
