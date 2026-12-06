//! Quy tắc xem trước cho Actions và Artifacts, tách khỏi lớp gọi HTTP.

use std::collections::{HashMap, HashSet};

use crate::hardware::parse_iso8601;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionsPreviewKind {
    Runs,
    Artifacts,
}

#[derive(Clone, Deserialize, PartialEq)]
pub(super) struct Run {
    pub id: u64,
    name: Option<String>,
    workflow_id: Option<u64>,
    pub(super) status: Option<String>,
    conclusion: Option<String>,
    created_at: Option<String>,
    pub(super) head_branch: Option<String>,
    pub(super) event: Option<String>,
    run_attempt: Option<u64>,
    head_sha: Option<String>,
}

#[cfg(any(windows, test))]
impl Run {
    pub(super) fn is_failed_pull_request(&self) -> bool {
        self.event.as_deref() == Some("pull_request")
            && self.status.as_deref() == Some("completed")
            && matches!(self.conclusion.as_deref(), Some("failure" | "cancelled"))
            && self.run_attempt.is_some_and(|number| number > 0)
            && self.head_commit().is_some()
    }

    pub(super) fn head_commit(&self) -> Option<&str> {
        self.head_sha.as_deref().filter(|sha| {
            matches!(sha.len(), 40 | 64) && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    }
}

#[derive(Clone, Deserialize, PartialEq)]
pub(super) struct Artifact {
    pub id: u64,
    name: String,
    size_in_bytes: Option<u64>,
    created_at: Option<String>,
    pub(super) workflow_run: Option<ArtifactRun>,
}

#[derive(Clone, Deserialize, PartialEq)]
pub(super) struct ArtifactRun {
    pub(super) id: u64,
    head_repository_id: Option<u64>,
}

#[derive(Serialize)]
pub struct ActionsPreview {
    repository: String,
    review_count: usize,
    review_bytes: Option<u64>,
    entries: Vec<Decision>,
}

#[derive(Serialize)]
struct Decision {
    id: String,
    name: String,
    created_at: Option<String>,
    bytes: Option<u64>,
    review: bool,
    reason: &'static str,
}

#[cfg(windows)]
impl ActionsPreview {
    pub(super) fn allows_review(&self, id: u64) -> bool {
        let id = id.to_string();
        self.entries
            .iter()
            .any(|entry| entry.id == id && entry.review)
    }
}

struct WorkflowPolicy<'a> {
    repository_id: u64,
    default_branch: &'a str,
    archived: bool,
    pinned: &'a HashSet<u64>,
    cutoff: i64,
    keep: usize,
}

impl<'a> WorkflowPolicy<'a> {
    fn protected_run(&self, run: &Run) -> Option<&'static str> {
        if self.archived {
            return Some("Giữ vì kho mã đã lưu trữ");
        }
        if run.status.as_deref() != Some("completed") {
            return Some("Giữ vì lượt chạy chưa hoàn tất hoặc chưa xác định trạng thái");
        }
        let branch = run.head_branch.as_deref().filter(|name| !name.is_empty());
        if self.default_branch.is_empty() || branch.is_none() || branch == Some(self.default_branch)
        {
            return Some("Giữ vì thuộc nhánh mặc định hoặc chưa xác định nhánh");
        }
        if run.event.as_deref() != Some("pull_request") {
            return Some("Giữ vì chưa loại trừ liên quan phát hành hoặc triển khai");
        }
        if run.workflow_id.is_none() || run.conclusion.as_deref().is_none_or(str::is_empty) {
            return Some("Giữ vì thiếu workflow hoặc kết quả xác minh được");
        }
        None
    }

    fn age(&self, created: Option<i64>) -> Option<&'static str> {
        match created {
            None => Some("Giữ vì chưa xác định ngày tạo"),
            Some(created) if created >= self.cutoff => Some("Giữ theo ngưỡng tuổi đã chọn"),
            Some(_) => None,
        }
    }
}

fn timestamp(value: Option<&str>) -> Option<i64> {
    value.and_then(parse_iso8601)
}

fn report(repository: String, mut entries: Vec<Decision>, measure: bool) -> ActionsPreview {
    entries.sort_by_key(|item| !item.review);
    let review = entries.iter().filter(|item| item.review);
    let review_count = review.clone().count();
    let review_bytes = if measure {
        review
            .into_iter()
            .try_fold(0u64, |total, item| total.checked_add(item.bytes?))
    } else {
        None
    };
    ActionsPreview {
        repository,
        review_count,
        review_bytes,
        entries,
    }
}

pub(super) fn runs(
    repository: &super::Repository,
    keep: usize,
    cutoff: i64,
    pinned: &HashSet<u64>,
    mut runs: Vec<Run>,
) -> ActionsPreview {
    let policy = WorkflowPolicy {
        repository_id: repository.id,
        default_branch: &repository.default_branch,
        archived: repository.archived,
        pinned,
        cutoff,
        keep,
    };
    runs.sort_by_cached_key(|run| {
        std::cmp::Reverse((timestamp(run.created_at.as_deref()), run.id))
    });
    let mut successes = HashMap::new();
    let entries = runs
        .into_iter()
        .map(|run| {
            let created = timestamp(run.created_at.as_deref());
            let success = run.status.as_deref() == Some("completed")
                && run.conclusion.as_deref() == Some("success");
            let retained =
                if let Some(workflow) = run.workflow_id.filter(|_| success && created.is_some()) {
                    let count = successes.entry(workflow).or_insert(0usize);
                    *count += 1;
                    *count <= policy.keep
                } else {
                    false
                };
            let reason = if policy.pinned.contains(&run.id) {
                Some("Giữ theo ID được ghim")
            } else if retained {
                Some("Giữ theo số lượt thành công mới nhất của workflow")
            } else {
                policy
                    .protected_run(&run)
                    .or_else(|| policy.age(created))
                    .or_else(|| {
                        (!matches!(run.conclusion.as_deref(), Some("failure" | "cancelled")))
                            .then_some(
                                "Giữ vì chế độ an toàn chỉ xem xét lượt thất bại hoặc bị hủy",
                            )
                    })
            };
            Decision {
                id: run.id.to_string(),
                name: run.name.unwrap_or_else(|| "Chưa xác định".into()),
                created_at: run.created_at,
                bytes: None,
                review: reason.is_none(),
                reason: reason.unwrap_or(
                    "Đã quá ngưỡng tuổi. Cần kiểm tra log, Artifacts và vai trò phát hành",
                ),
            }
        })
        .collect();
    report(repository.full_name.clone(), entries, false)
}

pub(super) fn artifacts(
    repository: &super::Repository,
    keep: usize,
    cutoff: i64,
    pinned: &HashSet<u64>,
    runs: Vec<Run>,
    mut artifacts: Vec<Artifact>,
) -> ActionsPreview {
    let policy = WorkflowPolicy {
        repository_id: repository.id,
        default_branch: &repository.default_branch,
        archived: repository.archived,
        pinned,
        cutoff,
        keep,
    };
    let runs: HashMap<_, _> = runs.into_iter().map(|run| (run.id, run)).collect();
    artifacts.sort_by_cached_key(|asset| {
        std::cmp::Reverse((timestamp(asset.created_at.as_deref()), asset.id))
    });
    let mut retention = HashMap::new();
    let entries = artifacts
        .into_iter()
        .map(|asset| {
            let created = timestamp(asset.created_at.as_deref());
            let run = asset
                .workflow_run
                .as_ref()
                .filter(|link| link.head_repository_id == Some(policy.repository_id))
                .and_then(|link| runs.get(&link.id));
            let retained = if let Some(workflow) = run
                .and_then(|run| run.workflow_id)
                .filter(|_| created.is_some())
            {
                let count = retention
                    .entry((workflow, asset.name.clone()))
                    .or_insert(0usize);
                *count += 1;
                *count <= policy.keep
            } else {
                false
            };
            let reason = if policy.pinned.contains(&asset.id) {
                Some("Giữ theo ID được ghim")
            } else if retained {
                Some("Giữ artifact mới nhất theo workflow và tên")
            } else if policy.archived {
                Some("Giữ vì kho mã đã lưu trữ")
            } else if let Some(run) = run {
                policy.protected_run(run).or_else(|| policy.age(created))
            } else {
                Some("Giữ vì chưa xác minh lượt chạy hoặc kho của lượt chạy")
            };
            Decision {
                id: asset.id.to_string(),
                name: asset.name,
                created_at: asset.created_at,
                bytes: asset.size_in_bytes,
                review: reason.is_none(),
                reason: reason
                    .unwrap_or("Đã quá ngưỡng tuổi. Cần kiểm tra vai trò phát hành và lưu bản sao"),
            }
        })
        .collect();
    report(repository.full_name.clone(), entries, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github_manager::parse_pinned;

    fn repo() -> super::super::Repository {
        serde_json::from_value(serde_json::json!({
            "id": 10, "full_name": "owner/repo", "archived": false, "private": false, "default_branch": "main"
        })).unwrap()
    }

    fn run(id: u64, status: &str, result: &str, branch: &str, event: &str) -> Run {
        Run {
            id,
            name: Some("CI".into()),
            workflow_id: Some(5),
            status: Some(status.into()),
            conclusion: Some(result.into()),
            created_at: Some("2025-01-01T00:00:00Z".into()),
            head_branch: Some(branch.into()),
            event: Some(event.into()),
            run_attempt: Some(1),
            head_sha: Some("a".repeat(40)),
        }
    }

    fn asset(id: u64, run: Option<u64>, size: Option<u64>) -> Artifact {
        Artifact {
            id,
            name: "bundle".into(),
            size_in_bytes: size,
            created_at: Some("2025-01-01T00:00:00Z".into()),
            workflow_run: run.map(|id| ArtifactRun {
                id,
                head_repository_id: Some(10),
            }),
        }
    }

    #[test]
    fn deletion_allows_only_failed_or_cancelled_completed_pull_request_runs() {
        assert!(run(1, "completed", "failure", "feature", "pull_request").is_failed_pull_request());
        assert!(
            run(1, "completed", "cancelled", "feature", "pull_request").is_failed_pull_request()
        );
        assert!(
            !run(1, "in_progress", "failure", "feature", "pull_request").is_failed_pull_request()
        );
        assert!(
            !run(1, "completed", "success", "feature", "pull_request").is_failed_pull_request()
        );
        assert!(!run(1, "completed", "failure", "feature", "release").is_failed_pull_request());
    }

    #[test]
    fn safe_runs_keep_active_release_default_unknown_pinned_and_success() {
        let items = vec![
            run(1, "in_progress", "failure", "feature", "pull_request"),
            run(2, "completed", "failure", "main", "pull_request"),
            run(3, "completed", "failure", "feature", "release"),
            run(4, "completed", "failure", "feature", "pull_request"),
            run(5, "completed", "success", "feature", "pull_request"),
            run(6, "completed", "cancelled", "feature", "pull_request"),
            run(7, "completed", "", "feature", "pull_request"),
            run(8, "completed", "success", "feature", "pull_request"),
        ];
        let report = runs(&repo(), 1, i64::MAX, &HashSet::from([4]), items);
        assert_eq!(report.review_count, 1);
        assert_eq!(report.entries[0].id, "6");
        assert_eq!(report.review_bytes, None);
        assert!(
            report
                .entries
                .iter()
                .find(|item| item.id == "8")
                .unwrap()
                .reason
                .contains("thành công mới nhất")
        );
        assert!(
            !report
                .entries
                .iter()
                .find(|item| item.id == "5")
                .unwrap()
                .review
        );
    }

    #[test]
    fn artifacts_use_workflow_and_name_retention_and_hold_missing_run() {
        let mut separate_workflow = run(4, "completed", "success", "feature", "pull_request");
        separate_workflow.workflow_id = Some(6);
        let items = vec![
            run(1, "completed", "success", "feature", "pull_request"),
            run(2, "queued", "", "feature", "pull_request"),
            separate_workflow,
        ];
        let report = artifacts(
            &repo(),
            1,
            i64::MAX,
            &HashSet::from([3]),
            items,
            vec![
                asset(7, Some(4), Some(100)),
                asset(6, Some(1), Some(100)),
                asset(5, Some(2), Some(100)),
                asset(4, None, Some(100)),
                asset(3, Some(1), Some(100)),
                asset(2, Some(1), Some(25)),
                asset(1, Some(1), None),
            ],
        );
        assert_eq!(report.review_count, 2);
        assert_eq!(
            (&report.entries[0].id[..], &report.entries[1].id[..]),
            ("2", "1")
        );
        assert_eq!(report.review_bytes, None);
    }

    #[test]
    fn pinned_ids_are_validated_without_javascript_number_conversion() {
        assert_eq!(
            parse_pinned("42, 42\n9007199254740993").unwrap(),
            HashSet::from([42, 9007199254740993])
        );
        assert!(parse_pinned("0, -1").is_err());
        assert!(parse_pinned("1.5").is_err());
        assert!(parse_pinned("+42").is_err());
        assert!(parse_pinned(&" ".repeat(4097)).is_err());
    }
}
