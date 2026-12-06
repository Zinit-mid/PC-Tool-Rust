//! Nhật ký GitHub có kiểu, lưu trong nhật ký hằng ngày của PC Tool.

use serde::{Deserialize, Serialize};

const MARKER: &str = "GITHUB_AUDIT ";
const MAX_FILES: usize = 30;
const MAX_RECORDS: usize = 1000;
const TAIL_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuditAction {
    CacheDelete,
    ArtifactBackup,
    ArtifactDelete,
    WorkflowDelete,
    WorkflowBackup,
    ReleaseBackup,
    ReleaseDelete,
    ReleaseAssetDelete,
    RepoArchive,
    RepoUnarchive,
    BranchDelete,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuditResult {
    Started,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Deserialize, Serialize)]
pub struct AuditRecord {
    pub time: i64,
    action: AuditAction,
    result: AuditResult,
    repository: String,
    account: u64,
    id: String,
    plan: Option<u64>,
    bytes: Option<u64>,
}

#[derive(Default, Deserialize)]
pub struct AuditFilter {
    pub repository: String,
    pub action: Option<AuditAction>,
    pub result: Option<AuditResult>,
    pub from: Option<i64>,
    pub until: Option<i64>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditFormat {
    Json,
    Csv,
    Html,
}

impl AuditFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
            Self::Html => "html",
        }
    }
}

#[cfg(windows)]
pub(super) fn record(
    action: AuditAction,
    result: AuditResult,
    account: u64,
    repository: &str,
    id: u64,
    plan: Option<u64>,
    bytes: Option<u64>,
) {
    let event = AuditRecord {
        time: crate::hardware::unix_now(),
        action,
        result,
        account,
        repository: repository.to_owned(),
        id: id.to_string(),
        plan,
        bytes,
    };
    if let Ok(line) = serde_json::to_string(&event) {
        crate::framework::logger::info(&format!("{MARKER}{line}"));
    }
}

#[cfg(windows)]
pub(super) fn operation_result<T>(result: &Result<T, crate::framework::Error>) -> AuditResult {
    match result {
        Ok(_) => AuditResult::Succeeded,
        Err(crate::framework::Error::Cancelled) => AuditResult::Cancelled,
        Err(_) => AuditResult::Failed,
    }
}

pub fn recent(
    directory: &std::path::Path,
    filter: &AuditFilter,
) -> std::io::Result<Vec<AuditRecord>> {
    use std::io::{Read, Seek, SeekFrom};
    if filter.repository.len() > 256
        || filter
            .from
            .zip(filter.until)
            .is_some_and(|(from, until)| from >= until)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Bộ lọc nhật ký không hợp lệ.",
        ));
    }
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let stamp = name
            .to_str()
            .and_then(|name| name.strip_prefix("pctool-"))
            .and_then(|name| name.strip_suffix(".log"));
        if stamp.is_some_and(|stamp| {
            stamp.len() == 8 && stamp.bytes().all(|byte| byte.is_ascii_digit())
        }) && entry.file_type()?.is_file()
        {
            files.push(entry.path());
        }
    }
    files.sort_unstable_by(|left, right| right.cmp(left));
    let mut out = Vec::new();
    let repository = filter.repository.trim().to_ascii_lowercase();
    for file in files.into_iter().take(MAX_FILES) {
        let mut file = std::fs::File::open(file)?;
        let original_size = file.metadata()?.len();
        let skip = original_size.saturating_sub(TAIL_BYTES);
        file.seek(SeekFrom::Start(skip))?;
        let mut bytes = Vec::new();
        file.take(TAIL_BYTES).read_to_end(&mut bytes)?;
        if skip > 0 {
            let Some(first_line) = bytes.iter().position(|byte| *byte == b'\n') else {
                continue;
            };
            bytes.drain(..=first_line);
        }
        let text = String::from_utf8_lossy(&bytes);
        for item in text.lines().rev().filter_map(parse_line) {
            if filter.action.is_none_or(|action| item.action == action)
                && filter.result.is_none_or(|result| item.result == result)
                && filter.from.is_none_or(|from| item.time >= from)
                && filter.until.is_none_or(|until| item.time < until)
                && item.repository.to_ascii_lowercase().contains(&repository)
            {
                out.push(item);
                if out.len() == MAX_RECORDS {
                    return Ok(out);
                }
            }
        }
    }
    Ok(out)
}

fn parse_line(line: &str) -> Option<AuditRecord> {
    let (_, message) = line.split_once(" [INFO] ")?;
    let item: AuditRecord = serde_json::from_str(message.strip_prefix(MARKER)?).ok()?;
    if item.time < 0
        || item.account == 0
        || item.repository.len() > 256
        || !item
            .repository
            .split_once('/')
            .is_some_and(|(owner, repo)| valid_segment(owner) && valid_segment(repo))
        || item.id.parse::<u64>().ok().filter(|id| *id > 0).is_none()
    {
        return None;
    }
    Some(item)
}

fn valid_segment(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

pub fn render(entries: &[AuditRecord], format: AuditFormat) -> Result<String, serde_json::Error> {
    use std::fmt::Write;
    if matches!(format, AuditFormat::Json) {
        return serde_json::to_string_pretty(entries);
    }
    let headings = [
        "Thời điểm Unix",
        "Tài khoản",
        "Kho mã",
        "Thao tác",
        "ID",
        "Kế hoạch",
        "Kết quả",
        "Byte",
    ];
    let mut output = String::new();
    match format {
        AuditFormat::Html => {
            output.push_str("<!doctype html><html lang=\"vi\"><meta charset=\"utf-8\"><title>Nhật ký GitHub</title><h1>Nhật ký GitHub</h1><table><thead><tr>");
            for head in headings {
                let _ = write!(output, "<th>{head}</th>");
            }
            output.push_str("</tr></thead><tbody>");
        }
        AuditFormat::Csv => {
            output.push('\u{feff}');
            write_csv_row(&mut output, headings);
        }
        AuditFormat::Json => unreachable!(),
    }
    for item in entries {
        let time = item.time.to_string();
        let account = item.account.to_string();
        let bytes = item
            .bytes
            .map(|bytes| bytes.to_string())
            .unwrap_or_default();
        let action = match item.action {
            AuditAction::CacheDelete => "Xóa Cache",
            AuditAction::ArtifactBackup => "Sao lưu Artifact",
            AuditAction::ArtifactDelete => "Xóa Artifact",
            AuditAction::WorkflowDelete => "Xóa lượt chạy Actions",
            AuditAction::WorkflowBackup => "Sao lưu log Actions",
            AuditAction::ReleaseBackup => "Sao lưu Release",
            AuditAction::ReleaseDelete => "Xóa Release",
            AuditAction::ReleaseAssetDelete => "Xóa tệp Release",
            AuditAction::RepoArchive => "Lưu trữ kho",
            AuditAction::RepoUnarchive => "Bỏ lưu trữ kho",
            AuditAction::BranchDelete => "Xóa nhánh",
        };
        let plan = item.plan.map(|id| id.to_string()).unwrap_or_default();
        let result = match item.result {
            AuditResult::Started => "Đang gửi yêu cầu",
            AuditResult::Succeeded => "Thành công",
            AuditResult::Failed => "Lỗi hoặc chưa xác minh",
            AuditResult::Cancelled => "Đã dừng",
        };
        let cells = [
            time.as_str(),
            &account,
            &item.repository,
            action,
            &item.id,
            &plan,
            result,
            &bytes,
        ];
        if matches!(format, AuditFormat::Html) {
            output.push_str("<tr>");
            for cell in cells {
                let _ = write!(output, "<td>{}</td>", escape_html(cell));
            }
            output.push_str("</tr>");
        } else {
            write_csv_row(&mut output, cells);
        }
    }
    if matches!(format, AuditFormat::Html) {
        output.push_str("</tbody></table></html>");
    }
    Ok(output)
}

fn write_csv_row(output: &mut String, cells: [&str; 8]) {
    for (index, cell) in cells.into_iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        output.push('"');
        if cell.starts_with(['\t', '\r', '\n'])
            || cell.trim_start().starts_with(['=', '+', '-', '@'])
        {
            output.push('\'');
        }
        output.push_str(&cell.replace('"', "\"\""));
        output.push('"');
    }
    output.push_str("\r\n");
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_escapes_html_and_csv_formula_cells() {
        let item = AuditRecord {
            time: 100,
            action: AuditAction::CacheDelete,
            result: AuditResult::Succeeded,
            repository: "=HYPERLINK(\"x\")/<bad>".into(),
            account: 12,
            id: "23".into(),
            plan: None,
            bytes: Some(1000),
        };
        let html = render(std::slice::from_ref(&item), AuditFormat::Html).unwrap();
        assert!(!html.contains("<bad>"));
        assert!(html.contains("&lt;bad&gt;"));
        let csv = render(std::slice::from_ref(&item), AuditFormat::Csv).unwrap();
        assert!(csv.contains("\"'=HYPERLINK(\"\"x\"\")/<bad>\""));
        let json = render(&[item], AuditFormat::Json).unwrap();
        assert!(json.contains("cache_delete"));
    }

    #[test]
    fn reader_filters_persisted_events_and_ignores_other_app_logs() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "pctool-github-audit-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir(&directory).unwrap();
        let item = AuditRecord {
            time: 100,
            action: AuditAction::ArtifactBackup,
            result: AuditResult::Succeeded,
            repository: "owner/repo".into(),
            account: 12,
            id: "23".into(),
            plan: None,
            bytes: None,
        };
        let line = format!(
            "10:00:00 [INFO] {MARKER}{}",
            serde_json::to_string(&item).unwrap()
        );
        std::fs::write(
            directory.join("pctool-20261201.log"),
            format!("10:00:00 [INFO] máy in\n{line}\n"),
        )
        .unwrap();
        std::fs::write(directory.join("ignored.log"), &line).unwrap();
        let filter = AuditFilter {
            repository: "OWNER".into(),
            from: Some(99),
            ..AuditFilter::default()
        };
        assert_eq!(recent(&directory, &filter).unwrap().len(), 1);
        let filter = AuditFilter {
            action: Some(AuditAction::CacheDelete),
            ..AuditFilter::default()
        };
        assert!(recent(&directory, &filter).unwrap().is_empty());
        let _ = std::fs::remove_file(directory.join("pctool-20261201.log"));
        let _ = std::fs::remove_file(directory.join("ignored.log"));
        let _ = std::fs::remove_dir(directory);
    }
}
