//! Đổi `Finding` của lõi sang dạng giao diện vẽ được (JSON).

use pctool_core::framework::{Error, Finding, FixResult, Severity};
use serde::Serialize;

use super::jobs::JobOutput;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FindingView {
    pub id: String,
    /// "info" / "warning" / "critical" (để tô màu).
    pub severity: &'static str,
    /// Chữ hiển thị: "Thông tin" / "Cảnh báo" / "Nghiêm trọng" (không chỉ dựa vào màu).
    pub severity_label: &'static str,
    pub title: String,
    pub cause: String,
}

pub fn severity_code(s: Severity) -> &'static str {
    match s {
        Severity::Info => "info",
        Severity::Warning => "warning",
        Severity::Critical => "critical",
    }
}

pub fn view(f: &Finding) -> FindingView {
    FindingView {
        id: f.id.clone(),
        severity: severity_code(f.severity),
        severity_label: f.severity.label(),
        title: f.title.clone(),
        cause: f.cause.clone(),
    }
}

/// Mức nặng nhất đứng trước.
pub fn views(list: &[Finding]) -> Vec<FindingView> {
    let mut sorted: Vec<&Finding> = list.iter().collect();
    sorted.sort_by_key(|f| std::cmp::Reverse(f.severity));
    sorted.into_iter().map(view).collect()
}

/// Kết quả của việc chỉ đọc: thành công kèm dữ liệu JSON, hoặc lỗi / bị dừng.
pub fn read_output<T: Serialize>(result: Result<T, Error>, done_message: &str) -> JobOutput {
    match result {
        Ok(data) => match serde_json::to_value(data) {
            Ok(v) => JobOutput {
                result: FixResult::succeeded(done_message),
                data: Some(v),
            },
            Err(e) => JobOutput::failed(format!("Lỗi dựng kết quả: {e}")),
        },
        Err(Error::Cancelled) => FixResult::cancelled("Đã dừng theo yêu cầu.").into(),
        Err(Error::Other(msg)) => JobOutput::failed(msg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worst_first_with_label() {
        let list = vec![
            Finding::new("a", "A", "a", Severity::Info),
            Finding::new("b", "B", "b", Severity::Critical),
            Finding::new("c", "C", "c", Severity::Warning),
        ];
        let v = views(&list);
        let ids: Vec<_> = v.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["b", "c", "a"]);
        assert_eq!(v[0].severity, "critical");
        assert_eq!(v[0].severity_label, "Nghiêm trọng");
        let json = serde_json::to_value(&v[0]).unwrap();
        assert!(json.get("severityLabel").is_some(), "{json}");
    }

    #[test]
    fn read_output_maps_errors() {
        let ok = read_output(Ok(5), "xong");
        assert!(ok.result.is_success());
        assert_eq!(ok.data, Some(serde_json::json!(5)));
        let c = read_output::<i32>(Err(Error::Cancelled), "xong");
        assert_eq!(
            c.result.outcome,
            pctool_core::framework::FixOutcome::Cancelled
        );
        let f = read_output::<i32>(Err(Error::other("hỏng")), "xong");
        assert_eq!(f.result.message, "hỏng");
        assert!(f.data.is_none());
    }
}
