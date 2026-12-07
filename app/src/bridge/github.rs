//! Cầu nối cho màn hình Dọn dẹp kho GitHub (quét, gợi ý giữ X bản, xem trước xóa qua FixExecutor).

use std::collections::HashSet;
use std::sync::Arc;

use pctool_core::framework::FixResult;
use pctool_core::github::http::GitHubHttp;
use pctool_core::github::{
    ArtifactDeleteTarget, CleanupSuggestion, GitHubDeleteFix, ReleaseDeleteTarget, scan_all_repos,
    suggest_cleanup,
};

use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind, JobOutput};
use super::{AppState, lock};

/// Chạy quét tất cả các kho GitHub ở nền (`JobKind::ReadOnly`).
pub fn start_scan(
    state: &AppState,
    http: Arc<dyn GitHubHttp>,
    sink: Arc<dyn EventSink>,
) -> Result<u64, String> {
    state.vault.require_unlocked()?;
    let token = lock(&state.vault.session)
        .github_token
        .clone()
        .ok_or_else(|| "Vui lòng nhập GitHub Token trước khi quét.".to_string())?;

    let vault = Arc::clone(&state.vault);
    state
        .jobs
        .start(sink, JobKind::ReadOnly, move |progress, cancel| {
            match scan_all_repos(http.as_ref(), &token, progress, cancel) {
                Ok(report) => {
                    let count = report.repos.len();
                    let data = serde_json::to_value(&report).ok();
                    lock(&vault.session).last_scan = Some(report);
                    JobOutput {
                        result: FixResult::succeeded(format!(
                            "Đã quét xong {count} kho GitHub."
                        )),
                        data,
                    }
                }
                Err(pctool_core::framework::Error::Cancelled) => {
                    FixResult::cancelled("Đã dừng quét GitHub.").into()
                }
                Err(e) => JobOutput::failed(e.to_string()),
            }
        })
        .map_err(|e| e.to_string())
}

/// Tính gợi ý xóa cho một kho đã quét khi giữ lại `keep_releases` và `keep_artifacts` bản mới nhất.
pub fn suggest(
    state: &AppState,
    repo_full_name: &str,
    keep_releases: usize,
    keep_artifacts: usize,
) -> Result<CleanupSuggestion, String> {
    state.vault.require_unlocked()?;
    let sess = lock(&state.vault.session);
    let report = sess
        .last_scan
        .as_ref()
        .ok_or_else(|| "Chưa có dữ liệu quét GitHub. Hãy bấm Quét tất cả kho trước.".to_string())?;
    let repo = report
        .repos
        .iter()
        .find(|r| r.full_name.eq_ignore_ascii_case(repo_full_name))
        .ok_or_else(|| format!("Không tìm thấy kho {repo_full_name} trong kết quả quét."))?;
    Ok(suggest_cleanup(repo, keep_releases, keep_artifacts))
}

/// Tạo bản Xem trước xóa (đi qua `PendingFixes` + `FixExecutor`) từ các ID người dùng đã tick.
pub fn preview_delete(
    state: &AppState,
    http: Arc<dyn GitHubHttp>,
    repo_full_name: &str,
    release_ids: &[u64],
    artifact_ids: &[u64],
) -> Result<FixPreview, String> {
    state.vault.require_unlocked()?;
    if release_ids.is_empty() && artifact_ids.is_empty() {
        return Err("Chưa chọn Release hoặc Artifact nào để xóa.".to_string());
    }

    let (owner, repo_name, token, rel_targets, art_targets) = {
        let sess = lock(&state.vault.session);
        let token = sess
            .github_token
            .clone()
            .ok_or_else(|| "Chưa có GitHub Token trong phiên hiện tại.".to_string())?;
        let report = sess.last_scan.as_ref().ok_or_else(|| {
            "Chưa có dữ liệu quét GitHub. Hãy bấm Quét tất cả kho trước.".to_string()
        })?;
        let repo = report
            .repos
            .iter()
            .find(|r| r.full_name.eq_ignore_ascii_case(repo_full_name))
            .ok_or_else(|| format!("Không tìm thấy kho {repo_full_name} trong kết quả quét."))?;

        let rel_set: HashSet<u64> = release_ids.iter().copied().collect();
        let art_set: HashSet<u64> = artifact_ids.iter().copied().collect();

        let rel_targets: Vec<ReleaseDeleteTarget> = repo
            .releases
            .iter()
            .filter(|r| rel_set.contains(&r.id))
            .map(|r| ReleaseDeleteTarget {
                id: r.id,
                label: if r.name.is_empty() || r.name == r.tag_name {
                    r.tag_name.clone()
                } else {
                    format!("{} ({})", r.tag_name, r.name)
                },
                bytes: r.total_assets_bytes,
            })
            .collect();

        let art_targets: Vec<ArtifactDeleteTarget> = repo
            .artifacts
            .iter()
            .filter(|a| art_set.contains(&a.id))
            .map(|a| ArtifactDeleteTarget {
                id: a.id,
                label: format!("{} (#{})", a.name, a.id),
                bytes: a.size_in_bytes,
            })
            .collect();

        if rel_targets.is_empty() && art_targets.is_empty() {
            return Err("Các mục đã chọn không khớp với kết quả quét hiện tại.".to_string());
        }

        (
            repo.owner.clone(),
            repo.name.clone(),
            token,
            rel_targets,
            art_targets,
        )
    };

    let fix = GitHubDeleteFix::new(owner, repo_name, rel_targets, art_targets, token, http);
    Ok(fixes::preview(state, Box::new(fix)))
}
