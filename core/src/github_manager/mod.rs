//! Đọc GitHub REST API cho trang Quản lý GitHub.

use serde::{Deserialize, Serialize};

#[cfg(any(windows, test))]
mod actions_preview;
#[cfg(any(windows, test))]
mod cache_preview;

#[cfg(any(windows, test))]
pub use actions_preview::{ActionsPreview, ActionsPreviewKind};
#[cfg(any(windows, test))]
mod preview_scan;
#[cfg(any(windows, test))]
mod response;

#[cfg(any(windows, test))]
mod release_preview;

#[cfg(any(windows, test))]
pub use release_preview::{ReleasePreview, ReleasePreviewOptions};

#[cfg(any(windows, test))]
mod package_preview;

#[cfg(any(windows, test))]
pub use package_preview::{PackagePreview, PackagePreviewOptions};

#[cfg(any(windows, test))]
mod release_backup;
#[cfg(windows)]
pub use release_backup::{BackupRecovery, BackupVerification, ReleaseBackup};

#[cfg(any(windows, test))]
mod cache_delete;
#[cfg(windows)]
pub use cache_delete::{CacheDeleteOptions, CacheDeleteState, CacheDeletion, CachePlanView};

pub mod audit;

#[cfg(any(windows, test))]
mod ref_review;
#[cfg(windows)]
pub use ref_review::{RefReview, RefReviewKind};
#[cfg(windows)]
pub use windows::review_ref;

#[cfg(any(windows, test))]
mod repo_archive;
#[cfg(windows)]
pub use repo_archive::{RepositoryArchiveResult, RepositoryArchiveState, RepositoryArchiveView};
#[cfg(windows)]
pub use windows::{apply_repo_archive, prepare_repo_archive};

mod overview;
pub use overview::{RepositoriesOverview, RepositorySummary};
#[cfg(windows)]
pub use windows::repositories_overview;

pub mod schedule;

#[cfg(windows)]
pub use windows::OverviewScheduler;

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use windows::{
    ActionsPreviewOptions, accounts, backup_artifact, backup_release, backup_workflow_run,
    check_account, connect, disconnect, inventory, list_packages, list_repositories,
    preview_actions, preview_caches, preview_packages, preview_releases,
};

#[cfg(windows)]
pub use windows::{
    execute_cache_delete, export_audit, prepare_cache_delete, recover_release_backup,
    verify_release_backup,
};

#[cfg(windows)]
pub use windows::{
    ArtifactDeleteState, ArtifactDeletion, ArtifactPlanView, WorkflowDeleteState,
    execute_artifact_delete, execute_workflow_delete, prepare_artifact_delete,
    prepare_workflow_delete,
};

#[cfg(windows)]
pub use windows::{
    ReleaseDeleteState, ReleaseDeletion, ReleasePlanView, execute_release_delete,
    prepare_release_delete,
};

#[cfg(windows)]
pub use windows::{
    BranchDeleteState, BranchDeletion, BranchPlanView, execute_branch_delete, prepare_branch_delete,
};

#[cfg(any(windows, test))]
fn parse_pinned(text: &str) -> Result<std::collections::HashSet<u64>, &'static str> {
    if text.len() > 4096 {
        return Err("Danh sách ID ghim quá dài.");
    }
    text.split(|character: char| character == ',' || character.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .map(|part| {
            if !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(
                    "ID ghim phải là số nguyên dương, cách nhau bằng dấu phẩy hoặc khoảng trắng.",
                );
            }
            part.parse::<u64>().ok().filter(|id| *id > 0).ok_or(
                "ID ghim phải là số nguyên dương, cách nhau bằng dấu phẩy hoặc khoảng trắng.",
            )
        })
        .collect()
}

#[derive(Deserialize, Serialize)]
pub struct Account {
    pub id: u64,
    pub login: String,
}

#[derive(Serialize)]
pub struct AccountStatus {
    pub login: String,
    pub expires_at: Option<String>,
    pub scopes: Option<String>,
    pub remaining: Option<u32>,
    pub reset: Option<u64>,
}

#[derive(Deserialize, Serialize)]
pub struct Repository {
    pub id: u64,
    pub full_name: String,
    pub private: bool,
    pub archived: bool,
    pub default_branch: String,
    pub size: Option<u64>,
    pub updated_at: Option<String>,
}

#[derive(Serialize)]
pub struct RepositoryPage {
    pub repositories: Vec<Repository>,
    pub next: Option<u32>,
    pub remaining: Option<u32>,
    pub reset: Option<u64>,
}

#[cfg(any(windows, test))]
const REPOSITORIES: &str =
    "https://api.github.com/user/repos?per_page=100&sort=full_name&direction=asc";

#[cfg(any(windows, test))]
fn next_page(link: &str, path_expected: &str, page: u32) -> Option<u32> {
    link.split(',').find_map(|entry| {
        let (url, params) = entry.trim().split_once('>')?;
        if !params.split(';').any(|p| p.trim() == r#"rel="next""#) {
            return None;
        }
        let (path, query) = url.strip_prefix('<')?.split_once('?')?;
        if path != path_expected {
            return None;
        }
        let next: u32 = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("page="))?
            .parse()
            .ok()?;
        (page.checked_add(1) == Some(next)).then_some(next)
    })
}

#[cfg(any(windows, test))]
fn valid_token(token: &str) -> bool {
    (20..=255).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pagination_accepts_only_next_page_on_github() {
        let link =
            format!("<{REPOSITORIES}&page=2>; rel=\"next\", <{REPOSITORIES}&page=5>; rel=\"last\"");
        assert_eq!(
            next_page(&link, "https://api.github.com/user/repos", 1),
            Some(2)
        );
        assert_eq!(
            next_page(&link, "https://api.github.com/user/repos", 2),
            None
        );
        assert_eq!(
            next_page(
                &link.replace("api.github.com", "example.com"),
                "https://api.github.com/user/repos",
                1
            ),
            None
        );
    }

    #[test]
    fn blocks_curl_config_injection() {
        assert!(valid_token("github_pat_abcdefghijklmnopqrstuvwxyz"));
        assert!(!valid_token("github_pat_abcdefghijklmn\"\nurl = evil"));
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InventoryKind {
    Artifacts,
    Runs,
    Caches,
    Releases,
    Branches,
    Tags,
}

#[derive(Serialize)]
pub struct InventoryPage {
    pub rows: Vec<InventoryRow>,
    pub next: Option<u32>,
    pub remaining: Option<u32>,
}

#[derive(Serialize)]
pub struct InventoryRow {
    pub id: Option<String>,
    pub name: String,
    pub bytes: Option<u64>,
    pub date: Option<String>,
    pub detail: Option<String>,
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize, Serialize)]
pub struct ReleaseAsset {
    #[serde(serialize_with = "serialize_github_id")]
    pub id: u64,
    pub name: String,
    pub size: Option<u64>,
    pub download_count: Option<u64>,
    #[serde(skip_serializing)]
    pub digest: Option<String>,
}

fn serialize_github_id<S: serde::Serializer>(id: &u64, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&id.to_string())
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageType {
    Container,
    Npm,
    Nuget,
    Maven,
    Rubygems,
    Docker,
}

#[cfg(any(windows, test))]
impl PackageType {
    fn api_name(self) -> &'static str {
        match self {
            Self::Container => "container",
            Self::Npm => "npm",
            Self::Nuget => "nuget",
            Self::Maven => "maven",
            Self::Rubygems => "rubygems",
            Self::Docker => "docker",
        }
    }
}

#[derive(Serialize)]
pub struct PackagePage {
    pub entries: Vec<PackageEntry>,
    pub next: Option<u32>,
    pub remaining: Option<u32>,
}

#[derive(Serialize)]
pub struct PackageEntry {
    pub id: String,
    pub name: String,
    pub created_at: Option<String>,
    pub detail: Option<String>,
    pub repository: Option<String>,
}

#[cfg(any(windows, test))]
fn package_segment(name: &str) -> Option<String> {
    use std::fmt::Write;
    if name.is_empty()
        || name.len() > 512
        || matches!(name, "." | "..")
        || name.chars().any(char::is_control)
    {
        return None;
    }
    let mut encoded = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            write!(encoded, "%{byte:02X}").expect("writing to String does not fail");
        }
    }
    Some(encoded)
}

#[cfg(test)]
mod package_tests {
    use super::*;

    #[test]
    fn package_names_are_encoded_as_one_segment() {
        assert_eq!(package_segment("@org/name"), Some("%40org%2Fname".into()));
        assert_eq!(package_segment("a?b#c%2F"), Some("a%3Fb%23c%252F".into()));
        assert_eq!(package_segment(".."), None);
        assert_eq!(package_segment("a\r\nb"), None);
        assert_eq!(PackageType::Nuget.api_name(), "nuget");
    }
}
