//! Tạo điểm khôi phục Windows bằng Checkpoint-Computer (cần quyền Administrator).
//!
//! `RestorePointService::new()` chạy PowerShell thật (EncodedCommand, hẹn giờ 180 giây);
//! kiểm thử dùng `with_runner` với hàm giả.

use std::time::Duration;

use super::{CancelToken, Error, logger};
use crate::system::{PowerShellRunner, ScriptRunner};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestorePointStatus {
    /// Đã tạo điểm khôi phục mới.
    Created,
    /// Không tạo mới nhưng không phải lỗi (ví dụ Windows đã có điểm khôi phục trong 24 giờ qua).
    Skipped,
    /// Không tạo được (ví dụ Bảo vệ hệ thống đang tắt).
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePointResult {
    pub status: RestorePointStatus,
    pub message: String,
}

impl RestorePointResult {
    pub fn new(status: RestorePointStatus, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}

/// Dịch vụ tạo điểm khôi phục. `Err(Error::Cancelled)` khi người dùng dừng.
pub trait RestorePoints: Send + Sync {
    fn create(&self, description: &str, cancel: &CancelToken) -> Result<RestorePointResult, Error>;
}

pub struct RestorePointService {
    run: Box<dyn ScriptRunner>,
}

impl Default for RestorePointService {
    fn default() -> Self {
        Self::new()
    }
}

impl RestorePointService {
    /// Thời gian chờ tối đa (Checkpoint-Computer có thể chạy lâu), giống bản C#.
    pub const TIMEOUT: Duration = Duration::from_secs(180);

    /// Bản thật: chạy Windows PowerShell.
    pub fn new() -> Self {
        Self::with_runner(PowerShellRunner::new(Self::TIMEOUT))
    }

    /// Truyền bộ chạy PowerShell khác (kiểm thử dùng hàm giả).
    pub fn with_runner(run: impl ScriptRunner + 'static) -> Self {
        Self { run: Box::new(run) }
    }

    /// Chỉ giữ chữ, số, khoảng trắng và vài dấu an toàn. Mô tả được đặt trong dấu nháy đơn của PowerShell,
    /// nên loại bỏ dấu nháy, dấu chấm phẩy, ký tự $ và ký tự điều khiển để không thể chèn lệnh.
    pub fn sanitize(description: Option<&str>) -> String {
        let kept: String = description
            .unwrap_or("")
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | ':' | '(' | ')'))
            .collect();
        let mut text: String = kept.trim().to_string();
        if text.chars().count() > 100 {
            text = text
                .chars()
                .take(100)
                .collect::<String>()
                .trim_end()
                .to_string();
        }
        if text.is_empty() {
            "Tool PC".to_string()
        } else {
            text
        }
    }

    pub fn build_script(description: &str) -> String {
        let safe = Self::sanitize(Some(description));
        format!(
            "$ErrorActionPreference = 'Stop'\n\
             try {{\n\
             \x20 $before = (Get-ComputerRestorePoint -ErrorAction SilentlyContinue | Measure-Object -Property SequenceNumber -Maximum).Maximum\n\
             \x20 Checkpoint-Computer -Description '{safe}' -RestorePointType 'MODIFY_SETTINGS' -WarningAction SilentlyContinue\n\
             \x20 $after = (Get-ComputerRestorePoint -ErrorAction SilentlyContinue | Measure-Object -Property SequenceNumber -Maximum).Maximum\n\
             \x20 if ($after -ne $before) {{ 'CREATED' }} else {{ 'SKIPPED' }}\n\
             }} catch {{ 'FAILED:' + $_.Exception.Message }}\n"
        )
    }

    pub fn parse_output(output: Option<&str>, error: Option<&str>) -> RestorePointResult {
        let last_line = output
            .unwrap_or("")
            .split('\n')
            .map(str::trim)
            .rfind(|l| !l.is_empty())
            .unwrap_or("");

        if last_line == "CREATED" {
            return RestorePointResult::new(RestorePointStatus::Created, "Đã tạo điểm khôi phục.");
        }
        if last_line == "SKIPPED" {
            return RestorePointResult::new(
                RestorePointStatus::Skipped,
                "Windows không tạo thêm điểm khôi phục mới (mặc định chỉ cho 1 điểm mỗi 24 giờ), nên dùng điểm gần nhất.",
            );
        }
        if let Some(reason) = last_line.strip_prefix("FAILED:") {
            return RestorePointResult::new(RestorePointStatus::Failed, reason.trim());
        }

        let detail = match error.map(str::trim) {
            Some(e) if !e.is_empty() => e,
            _ => "không rõ nguyên nhân",
        };
        RestorePointResult::new(
            RestorePointStatus::Failed,
            format!("Không đọc được kết quả tạo điểm khôi phục ({detail})."),
        )
    }
}

impl RestorePoints for RestorePointService {
    fn create(&self, description: &str, cancel: &CancelToken) -> Result<RestorePointResult, Error> {
        match self.run.run(&Self::build_script(description), cancel) {
            Ok(r) => Ok(Self::parse_output(Some(&r.output), Some(&r.error))),
            Err(Error::Cancelled) => Err(Error::Cancelled),
            Err(Error::Other(msg)) => {
                logger::error(&format!("Lỗi khi tạo điểm khôi phục: {msg}"));
                Ok(RestorePointResult::new(RestorePointStatus::Failed, msg))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::PowerShellOutput;
    use std::sync::{Arc, Mutex};

    #[test]
    fn sanitize_removes_characters_that_could_break_out_of_the_quoted_string() {
        for input in [
            "a'; Remove-Item C:\\x -Recurse; '",
            "x$(calc)y",
            "dòng 1\r\ndòng 2`n",
        ] {
            let safe = RestorePointService::sanitize(Some(input));
            for bad in ["'", ";", "$", "`", "\n", "\r"] {
                assert!(!safe.contains(bad), "{input:?} -> {safe:?} còn {bad:?}");
            }
        }
    }

    #[test]
    fn sanitize_keeps_vietnamese_text() {
        assert_eq!(
            RestorePointService::sanitize(Some("Tool PC: Tắt ứng dụng khởi động")),
            "Tool PC: Tắt ứng dụng khởi động"
        );
    }

    #[test]
    fn sanitize_empty_result_falls_back_to_default_name() {
        for input in [None, Some(""), Some("';$`")] {
            assert_eq!(RestorePointService::sanitize(input), "Tool PC");
        }
    }

    #[test]
    fn sanitize_limits_length() {
        assert!(
            RestorePointService::sanitize(Some(&"a".repeat(500)))
                .chars()
                .count()
                <= 100
        );
    }

    #[test]
    fn build_script_puts_description_inside_one_quoted_literal() {
        let script = RestorePointService::build_script("Mô tả '; Stop-Computer; '");

        let lines: Vec<&str> = script
            .split('\n')
            .filter(|l| l.contains("Checkpoint-Computer"))
            .collect();
        assert_eq!(lines.len(), 1);
        let line = lines[0];
        assert_eq!(line.matches('\'').count(), 4); // '<mô tả>' và 'MODIFY_SETTINGS'
        let desc = line
            .split("-Description")
            .nth(1)
            .unwrap()
            .split("-RestorePointType")
            .next()
            .unwrap();
        assert!(!desc.contains(';'));
    }

    #[test]
    fn parse_output_created() {
        assert_eq!(
            RestorePointService::parse_output(Some("CREATED\r\n"), None).status,
            RestorePointStatus::Created
        );
    }

    #[test]
    fn parse_output_skipped() {
        assert_eq!(
            RestorePointService::parse_output(Some("SKIPPED"), None).status,
            RestorePointStatus::Skipped
        );
    }

    #[test]
    fn parse_output_failed_keeps_reason() {
        let r = RestorePointService::parse_output(Some("FAILED:Bảo vệ hệ thống đang tắt"), None);
        assert_eq!(r.status, RestorePointStatus::Failed);
        assert!(r.message.contains("Bảo vệ hệ thống đang tắt"));
    }

    #[test]
    fn parse_output_unknown_is_failed_never_created() {
        for output in [Some(""), None, Some("kết quả lạ")] {
            assert_eq!(
                RestorePointService::parse_output(output, None).status,
                RestorePointStatus::Failed
            );
        }
    }

    #[test]
    fn create_uses_runner_output() {
        let seen = Arc::new(Mutex::new(String::new()));
        let seen2 = seen.clone();
        let service = RestorePointService::with_runner(move |script: &str, _: &CancelToken| {
            *seen2.lock().unwrap() = script.to_string();
            Ok(PowerShellOutput {
                exit_code: 0,
                output: "CREATED".into(),
                error: String::new(),
                timed_out: false,
            })
        });

        let r = service.create("Tool PC: thử", &CancelToken::new()).unwrap();

        assert_eq!(r.status, RestorePointStatus::Created);
        assert!(seen.lock().unwrap().contains("Checkpoint-Computer"));
    }

    #[test]
    fn create_runner_error_returns_failed_instead_of_crashing() {
        let service = RestorePointService::with_runner(|_: &str, _: &CancelToken| {
            Err(Error::other("không có PowerShell"))
        });

        let r = service.create("x", &CancelToken::new()).unwrap();

        assert_eq!(r.status, RestorePointStatus::Failed);
        assert!(r.message.contains("không có PowerShell"));
    }

    #[test]
    fn create_cancellation_propagates() {
        let service =
            RestorePointService::with_runner(|_: &str, _: &CancelToken| Err(Error::Cancelled));

        assert_eq!(
            service.create("x", &CancelToken::new()),
            Err(Error::Cancelled)
        );
    }
}
