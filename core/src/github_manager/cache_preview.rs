//! Quy tắc đọc và phân loại cache trước khi người dùng xem xét.

use crate::hardware::parse_iso8601;
use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize, PartialEq)]
pub(super) struct Cache {
    pub id: u64,
    pub key: String,
    #[serde(rename = "ref")]
    pub(super) reference: Option<String>,
    pub size_in_bytes: Option<u64>,
    created_at: Option<String>,
    last_accessed_at: Option<String>,
}

#[derive(Serialize)]
pub struct CachePreview {
    pub repository: String,
    pub entries: Vec<CacheDecision>,
    pub review_count: usize,
    pub review_bytes: Option<u64>,
}

#[derive(Serialize)]
pub struct CacheDecision {
    pub id: String,
    pub key: String,
    pub reference: Option<String>,
    pub bytes: Option<u64>,
    pub last_accessed_at: Option<String>,
    pub review: bool,
    pub reason: &'static str,
}

pub(super) fn preview(
    repository: String,
    default_branch: &str,
    archived: bool,
    keep: usize,
    cutoff: i64,
    caches: Vec<Cache>,
    pinned: &std::collections::HashSet<u64>,
) -> CachePreview {
    let mut dated: Vec<_> = caches
        .into_iter()
        .map(|cache| {
            let created = cache.created_at.as_deref().and_then(parse_iso8601);
            (created, cache)
        })
        .collect();
    dated.sort_unstable_by(|(left, a), (right, b)| right.cmp(left).then_with(|| b.id.cmp(&a.id)));

    let default_ref = format!("refs/heads/{default_branch}");
    let mut review_count = 0;
    let mut review_bytes = Some(0u64);
    let mut entries = Vec::with_capacity(dated.len());

    for (index, (created, cache)) in dated.into_iter().enumerate() {
        let last_used = cache.last_accessed_at.as_deref().and_then(parse_iso8601);
        let (review, reason) = if pinned.contains(&cache.id) {
            (false, "Giữ theo ID được ghim")
        } else if archived {
            (false, "Giữ vì kho mã đã lưu trữ")
        } else if default_branch.is_empty()
            || cache.reference.as_deref() == Some(default_ref.as_str())
        {
            (
                false,
                "Giữ vì thuộc nhánh mặc định hoặc chưa xác định nhánh mặc định",
            )
        } else if !cache
            .reference
            .as_deref()
            .is_some_and(|r| r.starts_with("refs/heads/"))
            || created.is_none()
            || last_used.is_none()
        {
            (false, "Giữ vì thiếu thông tin nhánh hoặc thời gian")
        } else if index < keep {
            (false, "Giữ theo số cache mới nhất đã chọn")
        } else if last_used.is_some_and(|used| used >= cutoff) {
            (false, "Giữ vì vẫn nằm trong khoảng ngày đã chọn")
        } else {
            review_count += 1;
            review_bytes = review_bytes
                .zip(cache.size_in_bytes)
                .and_then(|(a, b)| a.checked_add(b));
            (
                true,
                "Đã lâu chưa truy cập. Cần kiểm tra workflow trước khi cân nhắc xóa",
            )
        };
        entries.push(CacheDecision {
            id: cache.id.to_string(),
            key: cache.key,
            reference: cache.reference,
            bytes: cache.size_in_bytes,
            last_accessed_at: cache.last_accessed_at,
            review,
            reason,
        });
    }
    entries.sort_by_key(|entry| !entry.review);

    CachePreview {
        repository,
        entries,
        review_count,
        review_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retention_and_protection_keep_recent_default_and_unknown_cache() {
        let cache =
            |id, branch: Option<&str>, created: Option<&str>, last: Option<&str>, size| Cache {
                id,
                key: format!("cache-{id}"),
                reference: branch.map(str::to_owned),
                created_at: created.map(str::to_owned),
                last_accessed_at: last.map(str::to_owned),
                size_in_bytes: size,
            };
        let old = Some("2024-01-01T00:00:00Z");
        let recent = Some("2024-05-01T00:00:00Z");
        let cutoff = parse_iso8601("2024-04-01T00:00:00Z").unwrap();
        let report = preview(
            "owner/repo".into(),
            "main",
            false,
            1,
            cutoff,
            vec![
                cache(5, Some("refs/heads/dev"), recent, old, Some(9)),
                cache(4, Some("refs/heads/main"), old, old, Some(8)),
                cache(3, None, old, old, Some(7)),
                cache(2, Some("refs/heads/dev"), old, recent, None),
                cache(1, Some("refs/heads/dev"), old, old, Some(5)),
            ],
            &std::collections::HashSet::new(),
        );
        assert_eq!(report.review_count, 1);
        assert_eq!(report.review_bytes, Some(5));
        assert_eq!(report.entries[0].id, "1");
        assert!(report.entries[0].review);
    }

    #[test]
    fn archived_repository_keeps_every_cache() {
        let report = preview(
            "owner/archive".into(),
            "main",
            true,
            0,
            i64::MAX,
            vec![Cache {
                id: 10,
                key: "example".into(),
                reference: Some("refs/heads/dev".into()),
                created_at: Some("2024-01-01T00:00:00Z".into()),
                last_accessed_at: Some("2024-01-01T00:00:00Z".into()),
                size_in_bytes: None,
            }],
            &std::collections::HashSet::new(),
        );
        assert_eq!(report.review_count, 0);
        assert!(!report.entries[0].review);
    }
}
