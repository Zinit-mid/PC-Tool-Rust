//! Tổng quan nhiều kho với số liệu có nguồn từ các endpoint GitHub.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct RepositoriesOverview {
    pub scanned_at: i64,
    pub remaining: Option<u32>,
    pub reset: Option<u64>,
    pub repositories: Vec<RepositorySummary>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct RepositorySummary {
    pub repository: String,
    pub git_kb: Option<u64>,
    pub archived: Option<bool>,
    pub artifacts: Option<u64>,
    pub runs: Option<u64>,
    pub caches: Option<u64>,
    pub cache_bytes: Option<u64>,
    pub releases: Option<u64>,
    pub branches: Option<u64>,
    pub tags: Option<u64>,
    pub message: Option<String>,
}

#[cfg(any(windows, test))]
pub(super) fn one_item_total(
    length: usize,
    link: Option<&str>,
    named_url: &str,
    numeric_url: &str,
) -> Option<u64> {
    if length > 1 {
        return None;
    }
    let Some(link) = link else {
        return Some(length as u64);
    };
    if length == 0 {
        return None;
    }
    link.split(',').find_map(|entry| {
        let (url, relations) = entry.trim().strip_prefix('<')?.split_once('>')?;
        if !relations
            .split(';')
            .any(|part| part.trim() == r#"rel="last""#)
        {
            return None;
        }
        let (path, query) = url.split_once('?')?;
        if path != named_url && path != numeric_url {
            return None;
        }
        let mut per_page = None;
        let mut page = None;
        for (key, value) in query.split('&').filter_map(|part| part.split_once('=')) {
            match key {
                "per_page" if per_page.is_none() => per_page = Some(value),
                "page" if page.is_none() => page = value.parse::<u64>().ok(),
                "page" | "per_page" => return None,
                _ => {}
            }
        }
        page.filter(|page| *page >= 2 && per_page == Some("1"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_count_from_one_item_pagination_without_following_link() {
        let named = "https://api.github.com/repos/o/r/tags";
        let numeric = "https://api.github.com/repositories/1/tags";
        assert_eq!(one_item_total(0, None, named, numeric), Some(0));
        assert_eq!(one_item_total(1, None, named, numeric), Some(1));
        let link = format!(
            r#"<{numeric}?per_page=1&page=2>; rel="next", <{numeric}?page=17&per_page=1>; rel="last""#
        );
        assert_eq!(one_item_total(1, Some(&link), named, numeric), Some(17));
        assert_eq!(
            one_item_total(
                1,
                Some(&link.replace("api.github.com", "invalid.test")),
                named,
                numeric
            ),
            None
        );
        assert_eq!(
            one_item_total(
                1,
                Some(&link.replace("per_page=1", "per_page=100")),
                named,
                numeric
            ),
            None
        );
        assert_eq!(one_item_total(0, Some(&link), named, numeric), None);
        assert!(serde_json::to_value(RepositorySummary::default()).unwrap()["artifacts"].is_null());
    }
}
