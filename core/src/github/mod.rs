//! Dọn dẹp kho GitHub: quét tất cả kho mà Token có quyền truy cập, thống kê Releases & Artifacts,
//! gợi ý giữ lại X bản mới nhất và xóa vĩnh viễn qua luồng an toàn [`FixExecutor`].

pub mod http;

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::framework::{CancelToken, Error, Fix, FixResult, logger};
use crate::update;
use http::{API_BASE, GitHubHttp};

const PER_PAGE: usize = 100;
const MAX_PAGES: usize = 20;

// ---------------------------------------------------------------- Dữ liệu trả về cho giao diện

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitHubRelease {
    pub id: u64,
    pub tag_name: String,
    pub name: String,
    pub created_at: String,
    pub published_at: String,
    pub draft: bool,
    pub prerelease: bool,
    pub assets_count: usize,
    pub total_assets_bytes: u64,
}

impl GitHubRelease {
    /// Mốc thời gian dùng để sắp xếp (ưu tiên `published_at`, nếu rỗng thì dùng `created_at`).
    pub fn sort_date(&self) -> &str {
        if !self.published_at.is_empty() {
            &self.published_at
        } else {
            &self.created_at
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitHubArtifact {
    pub id: u64,
    pub name: String,
    pub size_in_bytes: u64,
    pub created_at: String,
    pub updated_at: String,
    pub expired: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepoScanSummary {
    pub full_name: String,
    pub owner: String,
    pub name: String,
    pub private: bool,
    pub is_self_update_repo: bool,

    pub release_count: usize,
    pub release_total_bytes: u64,
    pub release_newest_date: Option<String>,
    pub release_oldest_date: Option<String>,
    pub releases: Vec<GitHubRelease>,

    pub artifact_count: usize,
    pub artifact_total_bytes: u64,
    pub artifact_newest_date: Option<String>,
    pub artifact_oldest_date: Option<String>,
    pub artifacts: Vec<GitHubArtifact>,

    /// Lỗi phụ nếu kho không đọc được Releases hoặc Artifacts (ví dụ thiếu quyền).
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitHubScanReport {
    pub repos: Vec<RepoScanSummary>,
    pub total_releases: usize,
    pub total_release_bytes: u64,
    pub total_artifacts: usize,
    pub total_artifact_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanupSuggestion {
    pub repo_full_name: String,
    pub keep_releases: usize,
    pub keep_artifacts: usize,
    pub release_ids_to_delete: Vec<u64>,
    pub artifact_ids_to_delete: Vec<u64>,
    pub total_bytes_to_free: u64,
    /// Cảnh báo đỏ (ví dụ giữ lại 0 bản Release trên kho PC-Tool-Rust sẽ hỏng Tự cập nhật).
    pub danger_warning: Option<String>,
}

// ---------------------------------------------------------------- JSON thô từ GitHub REST API

#[derive(Deserialize)]
struct ApiRepo {
    full_name: String,
    name: String,
    owner: ApiOwner,
    private: bool,
}

#[derive(Deserialize)]
struct ApiOwner {
    login: String,
}

#[derive(Deserialize)]
struct ApiRelease {
    id: u64,
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize)]
struct ApiArtifactsPage {
    #[serde(default)]
    artifacts: Vec<ApiArtifact>,
}

#[derive(Deserialize)]
struct ApiArtifact {
    id: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    size_in_bytes: u64,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    expired: bool,
}

// ---------------------------------------------------------------- Kiểm tra kho Tự cập nhật

pub fn is_self_update_repo(full_name: &str) -> bool {
    let expected = format!("{}/{}", update::OWNER, update::REPO);
    full_name.eq_ignore_ascii_case(&expected)
}

/// Kiểm tra tên `owner` hoặc `repo` hợp lệ trước khi ghép vào URL GitHub API.
pub fn is_valid_github_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 100
        && seg != "."
        && seg != ".."
        && seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

// ---------------------------------------------------------------- Quét tất cả các kho

pub fn scan_all_repos(
    http: &dyn GitHubHttp,
    token: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<GitHubScanReport, Error> {
    progress("Đang lấy danh sách kho GitHub...");
    let api_repos = fetch_all_repos(http, token, cancel)?;
    let total = api_repos.len();
    progress(&format!(
        "Tìm thấy {total} kho. Đang quét Releases và Artifacts..."
    ));

    let mut repos = Vec::with_capacity(total);
    let mut total_releases = 0usize;
    let mut total_release_bytes = 0u64;
    let mut total_artifacts = 0usize;
    let mut total_artifact_bytes = 0u64;

    for (idx, repo) in api_repos.into_iter().enumerate() {
        cancel.check()?;
        progress(&format!(
            "Đang quét ({}/{}) {}...",
            idx + 1,
            total,
            repo.full_name
        ));

        let mut warnings = Vec::new();
        let mut releases = match fetch_releases(http, token, &repo.owner.login, &repo.name, cancel)
        {
            Ok(list) => list,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => {
                warnings.push(format!("Không đọc được Releases: {e}"));
                Vec::new()
            }
        };
        // Sắp xếp mới nhất trước.
        releases.sort_by(|a, b| {
            b.sort_date()
                .cmp(a.sort_date())
                .then_with(|| b.id.cmp(&a.id))
        });

        let mut artifacts =
            match fetch_artifacts(http, token, &repo.owner.login, &repo.name, cancel) {
                Ok(list) => list,
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(e) => {
                    warnings.push(format!("Không đọc được Artifacts: {e}"));
                    Vec::new()
                }
            };
        // Sắp xếp mới nhất trước.
        artifacts.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });

        let release_count = releases.len();
        let release_total_bytes: u64 = releases.iter().map(|r| r.total_assets_bytes).sum();
        let release_newest_date = releases
            .first()
            .map(|r| r.sort_date().to_string())
            .filter(|s| !s.is_empty());
        let release_oldest_date = releases
            .last()
            .map(|r| r.sort_date().to_string())
            .filter(|s| !s.is_empty());

        let artifact_count = artifacts.len();
        let artifact_total_bytes: u64 = artifacts.iter().map(|a| a.size_in_bytes).sum();
        let artifact_newest_date = artifacts
            .first()
            .map(|a| a.created_at.clone())
            .filter(|s| !s.is_empty());
        let artifact_oldest_date = artifacts
            .last()
            .map(|a| a.created_at.clone())
            .filter(|s| !s.is_empty());

        total_releases += release_count;
        total_release_bytes = total_release_bytes.saturating_add(release_total_bytes);
        total_artifacts += artifact_count;
        total_artifact_bytes = total_artifact_bytes.saturating_add(artifact_total_bytes);

        let is_self = is_self_update_repo(&repo.full_name);
        repos.push(RepoScanSummary {
            full_name: repo.full_name,
            owner: repo.owner.login,
            name: repo.name,
            private: repo.private,
            is_self_update_repo: is_self,
            release_count,
            release_total_bytes,
            release_newest_date,
            release_oldest_date,
            releases,
            artifact_count,
            artifact_total_bytes,
            artifact_newest_date,
            artifact_oldest_date,
            artifacts,
            warnings,
        });
    }

    Ok(GitHubScanReport {
        repos,
        total_releases,
        total_release_bytes,
        total_artifacts,
        total_artifact_bytes,
    })
}

fn fetch_all_repos(
    http: &dyn GitHubHttp,
    token: &str,
    cancel: &CancelToken,
) -> Result<Vec<ApiRepo>, Error> {
    let mut all = Vec::new();
    for page in 1..=MAX_PAGES {
        cancel.check()?;
        let url = format!(
            "{API_BASE}/user/repos?affiliation=owner,collaborator,organization_member&sort=updated&per_page={PER_PAGE}&page={page}"
        );
        let resp = http.request("GET", &url, token, cancel)?;
        check_http_status(resp.status, "lấy danh sách kho")?;
        let batch: Vec<ApiRepo> = serde_json::from_str(&resp.body)
            .map_err(|e| Error::Other(format!("Không đọc được JSON danh sách kho: {e}")))?;
        let count = batch.len();
        all.extend(batch);
        if count < PER_PAGE {
            break;
        }
    }
    Ok(all)
}

fn fetch_releases(
    http: &dyn GitHubHttp,
    token: &str,
    owner: &str,
    repo: &str,
    cancel: &CancelToken,
) -> Result<Vec<GitHubRelease>, Error> {
    if !is_valid_github_segment(owner) || !is_valid_github_segment(repo) {
        return Err(Error::Other("Tên kho GitHub không hợp lệ.".to_string()));
    }
    let mut all = Vec::new();
    for page in 1..=MAX_PAGES {
        cancel.check()?;
        let url =
            format!("{API_BASE}/repos/{owner}/{repo}/releases?per_page={PER_PAGE}&page={page}");
        let resp = http.request("GET", &url, token, cancel)?;
        check_http_status(resp.status, "đọc Releases")?;
        let batch: Vec<ApiRelease> = serde_json::from_str(&resp.body)
            .map_err(|e| Error::Other(format!("Không đọc được JSON Releases: {e}")))?;
        let count = batch.len();
        for r in batch {
            let assets_count = r.assets.len();
            let total_assets_bytes: u64 = r.assets.iter().map(|a| a.size).sum();
            all.push(GitHubRelease {
                id: r.id,
                tag_name: r.tag_name,
                name: r.name.unwrap_or_default(),
                created_at: r.created_at,
                published_at: r.published_at.unwrap_or_default(),
                draft: r.draft,
                prerelease: r.prerelease,
                assets_count,
                total_assets_bytes,
            });
        }
        if count < PER_PAGE {
            break;
        }
    }
    Ok(all)
}

fn fetch_artifacts(
    http: &dyn GitHubHttp,
    token: &str,
    owner: &str,
    repo: &str,
    cancel: &CancelToken,
) -> Result<Vec<GitHubArtifact>, Error> {
    if !is_valid_github_segment(owner) || !is_valid_github_segment(repo) {
        return Err(Error::Other("Tên kho GitHub không hợp lệ.".to_string()));
    }
    let mut all = Vec::new();
    for page in 1..=MAX_PAGES {
        cancel.check()?;
        let url = format!(
            "{API_BASE}/repos/{owner}/{repo}/actions/artifacts?per_page={PER_PAGE}&page={page}"
        );
        let resp = http.request("GET", &url, token, cancel)?;
        check_http_status(resp.status, "đọc Artifacts")?;
        let parsed: ApiArtifactsPage = serde_json::from_str(&resp.body)
            .map_err(|e| Error::Other(format!("Không đọc được JSON Artifacts: {e}")))?;
        let count = parsed.artifacts.len();
        for a in parsed.artifacts {
            all.push(GitHubArtifact {
                id: a.id,
                name: a.name,
                size_in_bytes: a.size_in_bytes,
                created_at: a.created_at,
                updated_at: a.updated_at,
                expired: a.expired,
            });
        }
        if count < PER_PAGE {
            break;
        }
    }
    Ok(all)
}

fn check_http_status(status: u16, action: &str) -> Result<(), Error> {
    match status {
        200..=299 => Ok(()),
        401 => Err(Error::Other(
            "GitHub Token không hợp lệ hoặc đã hết hạn (HTTP 401).".to_string(),
        )),
        403 => Err(Error::Other(format!(
            "Token không đủ quyền hoặc vượt giới hạn gọi GitHub API khi {action} (HTTP 403)."
        ))),
        404 => Err(Error::Other(format!(
            "Không tìm thấy dữ liệu khi {action} (HTTP 404)."
        ))),
        _ => Err(Error::Other(format!(
            "GitHub API trả về mã lỗi HTTP {status} khi {action}."
        ))),
    }
}

// ---------------------------------------------------------------- Gợi ý xóa & giữ lại X bản

/// Gợi ý danh sách Releases và Artifacts cần xóa để chỉ giữ lại `keep_releases` và `keep_artifacts`
/// bản mới nhất. Riêng kho `PC-Tool-Rust`, nếu `keep_releases == 0` (và kho có Release) sẽ trả
/// cảnh báo đỏ vì sẽ làm hỏng tính năng Tự cập nhật.
pub fn suggest_cleanup(
    repo: &RepoScanSummary,
    keep_releases: usize,
    keep_artifacts: usize,
) -> CleanupSuggestion {
    let mut releases_sorted = repo.releases.clone();
    releases_sorted.sort_by(|a, b| {
        b.sort_date()
            .cmp(a.sort_date())
            .then_with(|| b.id.cmp(&a.id))
    });

    let mut artifacts_sorted = repo.artifacts.clone();
    artifacts_sorted.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.id.cmp(&a.id))
    });

    let mut release_ids_to_delete = Vec::new();
    let mut total_bytes = 0u64;
    for r in releases_sorted.iter().skip(keep_releases) {
        release_ids_to_delete.push(r.id);
        total_bytes = total_bytes.saturating_add(r.total_assets_bytes);
    }

    let mut artifact_ids_to_delete = Vec::new();
    for a in artifacts_sorted.iter().skip(keep_artifacts) {
        artifact_ids_to_delete.push(a.id);
        total_bytes = total_bytes.saturating_add(a.size_in_bytes);
    }

    let danger_warning = if repo.is_self_update_repo
        && keep_releases == 0
        && !repo.releases.is_empty()
    {
        Some(
            "CẢNH BÁO NGUY HIỂM: Đây là kho PC-Tool-Rust! Nếu xóa toàn bộ Releases (giữ lại 0 bản), tính năng Tự cập nhật của app sẽ bị hỏng."
                .to_string(),
        )
    } else {
        None
    };

    CleanupSuggestion {
        repo_full_name: repo.full_name.clone(),
        keep_releases,
        keep_artifacts,
        release_ids_to_delete,
        artifact_ids_to_delete,
        total_bytes_to_free: total_bytes,
        danger_warning,
    }
}

// ---------------------------------------------------------------- Fix xóa qua FixExecutor

#[derive(Debug, Clone)]
pub struct ReleaseDeleteTarget {
    pub id: u64,
    pub label: String,
    pub bytes: u64,
}

#[derive(Debug, Clone)]
pub struct ArtifactDeleteTarget {
    pub id: u64,
    pub label: String,
    pub bytes: u64,
}

/// Cách sửa: xóa vĩnh viễn các Releases và Artifacts đã chọn trên một kho GitHub.
/// Đi qua [`crate::framework::FixExecutor`] để đảm bảo Chế độ an toàn, chạy thử, xác nhận, tiến độ, dừng và nhật ký.
pub struct GitHubDeleteFix {
    owner: String,
    repo: String,
    releases: Vec<ReleaseDeleteTarget>,
    artifacts: Vec<ArtifactDeleteTarget>,
    token: String,
    http: Arc<dyn GitHubHttp>,
    title_text: String,
}

impl GitHubDeleteFix {
    pub fn new(
        owner: impl Into<String>,
        repo: impl Into<String>,
        releases: Vec<ReleaseDeleteTarget>,
        artifacts: Vec<ArtifactDeleteTarget>,
        token: impl Into<String>,
        http: Arc<dyn GitHubHttp>,
    ) -> Self {
        let owner = owner.into();
        let repo = repo.into();
        let total_bytes: u64 = releases
            .iter()
            .map(|r| r.bytes)
            .chain(artifacts.iter().map(|a| a.bytes))
            .sum();
        let title_text = format!(
            "Xóa vĩnh viễn {} Release và {} Artifact trên {owner}/{repo} ({})",
            releases.len(),
            artifacts.len(),
            format_bytes(total_bytes)
        );
        Self {
            owner,
            repo,
            releases,
            artifacts,
            token: token.into(),
            http,
            title_text,
        }
    }
}

impl Fix for GitHubDeleteFix {
    fn title(&self) -> &str {
        &self.title_text
    }

    fn actions(&self) -> Vec<String> {
        let mut list = Vec::new();
        let total_bytes: u64 = self
            .releases
            .iter()
            .map(|r| r.bytes)
            .chain(self.artifacts.iter().map(|a| a.bytes))
            .sum();
        list.push(format!(
            "Xóa VĨNH VIỄN (không khôi phục được) trên kho {}/{}: {} Release, {} Artifact — tổng dung lượng {}.",
            self.owner,
            self.repo,
            self.releases.len(),
            self.artifacts.len(),
            format_bytes(total_bytes)
        ));
        for r in self.releases.iter().take(15) {
            list.push(format!(
                "Xóa Release: {} ({})",
                r.label,
                format_bytes(r.bytes)
            ));
        }
        if self.releases.len() > 15 {
            list.push(format!("... và {} Release khác.", self.releases.len() - 15));
        }
        for a in self.artifacts.iter().take(15) {
            list.push(format!(
                "Xóa Artifact: {} ({})",
                a.label,
                format_bytes(a.bytes)
            ));
        }
        if self.artifacts.len() > 15 {
            list.push(format!(
                "... và {} Artifact khác.",
                self.artifacts.len() - 15
            ));
        }
        list
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        false
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        if !is_valid_github_segment(&self.owner) || !is_valid_github_segment(&self.repo) {
            return Ok(FixResult::failed("Tên kho GitHub không hợp lệ."));
        }

        let total = self.releases.len() + self.artifacts.len();
        let mut done = 0usize;
        let mut deleted_releases = 0usize;
        let mut deleted_artifacts = 0usize;
        let mut freed_bytes = 0u64;
        let mut failures = Vec::new();

        for r in &self.releases {
            cancel.check()?;
            done += 1;
            progress(&format!("Đang xóa ({done}/{total}) Release {}...", r.label));
            let url = format!(
                "{API_BASE}/repos/{}/{}/releases/{}",
                self.owner, self.repo, r.id
            );
            match self.http.request("DELETE", &url, &self.token, cancel) {
                Ok(resp) if (200..=299).contains(&resp.status) => {
                    deleted_releases += 1;
                    freed_bytes = freed_bytes.saturating_add(r.bytes);
                    logger::info(&format!(
                        "Đã xóa Release {} trên {}/{}",
                        r.label, self.owner, self.repo
                    ));
                }
                Ok(resp) => {
                    let msg = format!("Release {} lỗi HTTP {}", r.label, resp.status);
                    logger::warn(&msg);
                    failures.push(msg);
                }
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(e) => {
                    let msg = format!("Release {} lỗi: {e}", r.label);
                    logger::warn(&msg);
                    failures.push(msg);
                }
            }
        }

        for a in &self.artifacts {
            cancel.check()?;
            done += 1;
            progress(&format!(
                "Đang xóa ({done}/{total}) Artifact {}...",
                a.label
            ));
            let url = format!(
                "{API_BASE}/repos/{}/{}/actions/artifacts/{}",
                self.owner, self.repo, a.id
            );
            match self.http.request("DELETE", &url, &self.token, cancel) {
                Ok(resp) if (200..=299).contains(&resp.status) => {
                    deleted_artifacts += 1;
                    freed_bytes = freed_bytes.saturating_add(a.bytes);
                    logger::info(&format!(
                        "Đã xóa Artifact {} trên {}/{}",
                        a.label, self.owner, self.repo
                    ));
                }
                Ok(resp) => {
                    let msg = format!("Artifact {} lỗi HTTP {}", a.label, resp.status);
                    logger::warn(&msg);
                    failures.push(msg);
                }
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(e) => {
                    let msg = format!("Artifact {} lỗi: {e}", a.label);
                    logger::warn(&msg);
                    failures.push(msg);
                }
            }
        }

        let summary = format!(
            "Đã xóa {deleted_releases}/{} Release và {deleted_artifacts}/{} Artifact trên {}/{} (giải phóng khoảng {}).",
            self.releases.len(),
            self.artifacts.len(),
            self.owner,
            self.repo,
            format_bytes(freed_bytes)
        );
        if failures.is_empty() {
            Ok(FixResult::succeeded(summary))
        } else {
            let shown: Vec<&str> = failures.iter().take(5).map(String::as_str).collect();
            let mut detail = shown.join("; ");
            if failures.len() > 5 {
                detail.push_str(&format!(
                    " ... và {} mục lỗi khác (xem Nhật ký thao tác để biết chi tiết).",
                    failures.len() - 5
                ));
            }
            let perm_hint = if failures
                .iter()
                .any(|f| f.contains("HTTP 401") || f.contains("HTTP 403") || f.contains("HTTP 404"))
            {
                " Gợi ý: kiểm tra GitHub Token đã bật quyền Read and write cho Contents (xóa Release) và Actions (xóa Artifact) chưa."
            } else {
                ""
            };
            if deleted_releases + deleted_artifacts == 0 {
                Ok(FixResult::failed(format!(
                    "Không xóa được mục nào. Chi tiết: {detail}{perm_hint}"
                )))
            } else {
                Ok(FixResult::failed(format!(
                    "{summary} Có {} mục lỗi: {detail}{perm_hint}",
                    failures.len()
                )))
            }
        }
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(true)
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framework::restore_point::{RestorePointStatus, RestorePoints};
    use crate::framework::{FixExecutor, FixOptions, FixOutcome, RestorePointResult};
    use http::HttpResponse;
    use std::collections::HashMap;
    use std::sync::Mutex;

    struct FakeHttp {
        responses: Mutex<HashMap<(String, String), HttpResponse>>,
        calls: Mutex<Vec<(String, String)>>,
    }

    impl FakeHttp {
        fn new(items: Vec<(&str, &str, u16, &str)>) -> Self {
            let mut map = HashMap::new();
            for (m, u, status, body) in items {
                map.insert(
                    (m.to_string(), u.to_string()),
                    HttpResponse {
                        status,
                        body: body.to_string(),
                    },
                );
            }
            Self {
                responses: Mutex::new(map),
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl GitHubHttp for FakeHttp {
        fn request(
            &self,
            method: &str,
            url: &str,
            _token: &str,
            cancel: &CancelToken,
        ) -> Result<HttpResponse, Error> {
            cancel.check()?;
            self.calls
                .lock()
                .unwrap()
                .push((method.to_string(), url.to_string()));
            let map = self.responses.lock().unwrap();
            Ok(map
                .get(&(method.to_string(), url.to_string()))
                .cloned()
                .unwrap_or(HttpResponse {
                    status: 404,
                    body: "{}".to_string(),
                }))
        }
    }

    struct NoopRestore;
    impl RestorePoints for NoopRestore {
        fn create(&self, _: &str, _: &CancelToken) -> Result<RestorePointResult, Error> {
            Ok(RestorePointResult::new(RestorePointStatus::Skipped, "test"))
        }
    }

    #[test]
    fn scan_all_repos_aggregates_stats_and_sorts_newest_first() {
        let http = FakeHttp::new(vec![
            (
                "GET",
                "https://api.github.com/user/repos?affiliation=owner,collaborator,organization_member&sort=updated&per_page=100&page=1",
                200,
                r#"[{"full_name":"Zinit-mid/PC-Tool-Rust","name":"PC-Tool-Rust","owner":{"login":"Zinit-mid"},"private":false}]"#,
            ),
            (
                "GET",
                "https://api.github.com/repos/Zinit-mid/PC-Tool-Rust/releases?per_page=100&page=1",
                200,
                r#"[
                    {"id":1,"tag_name":"v0.1.1","name":"Old","created_at":"2026-01-01T00:00:00Z","published_at":"2026-01-01T00:00:00Z","assets":[{"size":1000}]},
                    {"id":2,"tag_name":"v0.1.2","name":"New","created_at":"2026-03-01T00:00:00Z","published_at":"2026-03-01T00:00:00Z","assets":[{"size":2000},{"size":500}]}
                ]"#,
            ),
            (
                "GET",
                "https://api.github.com/repos/Zinit-mid/PC-Tool-Rust/actions/artifacts?per_page=100&page=1",
                200,
                r#"{"artifacts":[
                    {"id":10,"name":"build-1","size_in_bytes":4096,"created_at":"2026-02-01T00:00:00Z","updated_at":"2026-02-01T00:00:00Z","expired":false}
                ]}"#,
            ),
        ]);

        let cancel = CancelToken::new();
        let report = scan_all_repos(&http, "fake_token", &mut |_| {}, &cancel).unwrap();
        assert_eq!(report.repos.len(), 1);
        let r = &report.repos[0];
        assert!(r.is_self_update_repo);
        assert_eq!(r.release_count, 2);
        assert_eq!(r.release_total_bytes, 3500);
        assert_eq!(
            r.release_newest_date.as_deref(),
            Some("2026-03-01T00:00:00Z")
        );
        assert_eq!(
            r.release_oldest_date.as_deref(),
            Some("2026-01-01T00:00:00Z")
        );
        assert_eq!(r.releases[0].id, 2);
        assert_eq!(r.artifact_count, 1);
        assert_eq!(r.artifact_total_bytes, 4096);
    }

    #[test]
    fn suggest_cleanup_warns_when_keep_zero_on_self_update_repo() {
        let repo = RepoScanSummary {
            full_name: "Zinit-mid/PC-Tool-Rust".into(),
            owner: "Zinit-mid".into(),
            name: "PC-Tool-Rust".into(),
            private: false,
            is_self_update_repo: true,
            release_count: 2,
            release_total_bytes: 3000,
            release_newest_date: Some("2026-03-01T00:00:00Z".into()),
            release_oldest_date: Some("2026-01-01T00:00:00Z".into()),
            releases: vec![
                GitHubRelease {
                    id: 2,
                    tag_name: "v2".into(),
                    name: "v2".into(),
                    created_at: "2026-03-01T00:00:00Z".into(),
                    published_at: "2026-03-01T00:00:00Z".into(),
                    draft: false,
                    prerelease: false,
                    assets_count: 1,
                    total_assets_bytes: 2000,
                },
                GitHubRelease {
                    id: 1,
                    tag_name: "v1".into(),
                    name: "v1".into(),
                    created_at: "2026-01-01T00:00:00Z".into(),
                    published_at: "2026-01-01T00:00:00Z".into(),
                    draft: false,
                    prerelease: false,
                    assets_count: 1,
                    total_assets_bytes: 1000,
                },
            ],
            artifact_count: 0,
            artifact_total_bytes: 0,
            artifact_newest_date: None,
            artifact_oldest_date: None,
            artifacts: vec![],
            warnings: vec![],
        };

        // Giữ lại 1 bản -> không cảnh báo, chỉ xóa id 1
        let s1 = suggest_cleanup(&repo, 1, 0);
        assert!(s1.danger_warning.is_none());
        assert_eq!(s1.release_ids_to_delete, vec![1]);
        assert_eq!(s1.total_bytes_to_free, 1000);

        // Giữ lại 0 bản -> có cảnh báo đỏ
        let s0 = suggest_cleanup(&repo, 0, 0);
        assert!(s0.danger_warning.is_some());
        assert_eq!(s0.release_ids_to_delete, vec![2, 1]);
    }

    #[test]
    fn delete_fix_goes_through_executor_respecting_dry_run_and_safe_mode() {
        let http = Arc::new(FakeHttp::new(vec![
            (
                "DELETE",
                "https://api.github.com/repos/Zinit-mid/demo/releases/11",
                204,
                "",
            ),
            (
                "DELETE",
                "https://api.github.com/repos/Zinit-mid/demo/actions/artifacts/22",
                204,
                "",
            ),
        ]));
        let fix = GitHubDeleteFix::new(
            "Zinit-mid",
            "demo",
            vec![ReleaseDeleteTarget {
                id: 11,
                label: "v0.1.0".into(),
                bytes: 1024,
            }],
            vec![ArtifactDeleteTarget {
                id: 22,
                label: "art-1".into(),
                bytes: 2048,
            }],
            "fake_token",
            http.clone(),
        );

        let exec = FixExecutor::new(Arc::new(NoopRestore));
        let cancel = CancelToken::new();

        // Chế độ an toàn -> bị chặn, không gọi API
        let blocked = exec.run(
            &fix,
            FixOptions {
                dry_run: false,
                safe_mode: true,
                create_restore_point: false,
            },
            &mut |_| {},
            &cancel,
        );
        assert_eq!(blocked.outcome, FixOutcome::Blocked);
        assert!(http.calls.lock().unwrap().is_empty());

        // Chạy thử -> không gọi API
        let dry = exec.run(
            &fix,
            FixOptions {
                dry_run: true,
                safe_mode: false,
                create_restore_point: false,
            },
            &mut |_| {},
            &cancel,
        );
        assert_eq!(dry.outcome, FixOutcome::Simulated);
        assert!(http.calls.lock().unwrap().is_empty());

        // Chạy thật -> gọi đúng 2 lệnh DELETE
        let real = exec.run(
            &fix,
            FixOptions {
                dry_run: false,
                safe_mode: false,
                create_restore_point: false,
            },
            &mut |_| {},
            &cancel,
        );
        assert_eq!(real.outcome, FixOutcome::Succeeded);
        assert_eq!(http.calls.lock().unwrap().len(), 2);
    }
}
