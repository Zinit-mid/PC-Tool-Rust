//! Báo cáo phiên bản Packages. Tag và digest vẫn có thể được deployment sử dụng.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::PackageType;
use crate::hardware::parse_iso8601;

#[derive(Deserialize)]
pub struct PackagePreviewOptions {
    pub organization: Option<String>,
    pub kind: PackageType,
    pub package: String,
    pub keep: usize,
    pub pinned: String,
}

#[derive(Deserialize)]
pub(super) struct PackageVersion {
    pub id: u64,
    name: String,
    created_at: Option<String>,
    metadata: Option<Metadata>,
}

#[derive(Deserialize)]
struct Metadata {
    container: Option<Container>,
}

#[derive(Deserialize)]
struct Container {
    tags: Option<Vec<String>>,
}

#[derive(Serialize)]
pub struct PackagePreview {
    package: String,
    review_count: usize,
    entries: Vec<PackageDecision>,
}

#[derive(Serialize)]
struct PackageDecision {
    id: String,
    name: String,
    created_at: Option<String>,
    tags: Option<Vec<String>>,
    review: bool,
    reason: &'static str,
}

pub(super) fn preview(
    policy: &PackagePreviewOptions,
    pinned: &HashSet<u64>,
    versions: Vec<PackageVersion>,
) -> PackagePreview {
    let mut versions: Vec<_> = versions
        .into_iter()
        .map(|version| {
            (
                version.created_at.as_deref().and_then(parse_iso8601),
                version,
            )
        })
        .collect();
    versions.sort_by_key(|(created, version)| std::cmp::Reverse((*created, version.id)));
    let is_container = matches!(policy.kind, PackageType::Container | PackageType::Docker);
    let mut entries: Vec<_> = versions
        .into_iter()
        .enumerate()
        .map(|(position, (created, version))| {
            let tags = version
                .metadata
                .and_then(|metadata| metadata.container)
                .and_then(|container| container.tags);
            let reason = if pinned.contains(&version.id) {
                Some("Giữ theo ID được ghim")
            } else if created.is_none() {
                Some("Giữ vì chưa xác định thời điểm tạo")
            } else if position < policy.keep {
                Some("Giữ theo số phiên bản mới nhất")
            } else if is_container && tags.is_none() {
                Some("Giữ vì API chưa xác minh trạng thái tag")
            } else if tags.as_ref().is_some_and(|values| !values.is_empty()) {
                Some("Giữ vì phiên bản có tag")
            } else {
                None
            };
            PackageDecision {
                id: version.id.to_string(),
                name: version.name,
                created_at: version.created_at,
                tags,
                review: reason.is_none(),
                reason: reason.unwrap_or(if is_container {
                    "Cần kiểm tra digest trong workflow và deployment dù phiên bản không có tag"
                } else {
                    "Cần xác minh các dự án, workflow và deployment đang dùng phiên bản này"
                }),
            }
        })
        .collect();
    entries.sort_by_key(|entry| !entry.review);
    PackagePreview {
        package: policy.package.clone(),
        review_count: entries.iter().filter(|entry| entry.review).count(),
        entries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_newest_pinned_tagged_and_unknown_container_versions() {
        let version = |id, date: &str, tags: Option<Vec<_>>| PackageVersion {
            id,
            name: format!("sha256:{id}"),
            created_at: Some(date.into()),
            metadata: Some(Metadata {
                container: Some(Container { tags }),
            }),
        };
        let policy = PackagePreviewOptions {
            organization: None,
            kind: PackageType::Container,
            package: "image".into(),
            keep: 1,
            pinned: "8".into(),
        };
        let old = "2025-01-01T00:00:00Z";
        let result = preview(
            &policy,
            &HashSet::from([8]),
            vec![
                version(1, "2025-02-01T00:00:00Z", Some(vec![])),
                version(8, old, Some(vec![])),
                version(9, old, Some(vec!["latest".into()])),
                version(10, old, None),
                version(11, old, Some(vec![])),
                version(12, "unknown", Some(vec![])),
            ],
        );
        assert_eq!(result.review_count, 1);
        assert_eq!(result.entries[0].id, "11");
        assert!(result.entries[0].reason.contains("digest"));
    }
}
