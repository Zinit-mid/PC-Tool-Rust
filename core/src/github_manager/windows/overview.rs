//! Đọc số liệu từng kho tuần tự để giữ hạn mức API.

use serde::Deserialize;
use std::collections::HashSet;

use super::super::Repository;
use super::super::overview::{RepositoriesOverview, RepositorySummary, one_item_total};
use super::{Response, get, valid_repository, with_token};
use crate::framework::{CancelToken, Error};

#[derive(Default)]
struct Quota {
    remaining: Option<u32>,
    reset: Option<u64>,
}

impl Quota {
    fn read(&mut self, url: &str, token: &str, cancel: &CancelToken) -> Option<Response> {
        if cancel.is_cancelled() || self.remaining == Some(0) {
            return None;
        }
        let response = get(url, token).ok()?;
        self.remaining = response
            .header("x-ratelimit-remaining")
            .and_then(|header| header.parse().ok())
            .or(self.remaining);
        self.reset = response
            .header("x-ratelimit-reset")
            .and_then(|header| header.parse().ok())
            .or(self.reset);
        Some(response)
    }
}

#[derive(Deserialize)]
struct Usage {
    active_caches_size_in_bytes: Option<u64>,
    active_caches_count: Option<u64>,
}

pub fn repositories_overview(
    account: u64,
    repositories: &[String],
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<RepositoriesOverview, Error> {
    cancel.check()?;
    if repositories.is_empty()
        || repositories.len() > 100
        || repositories.iter().any(|name| !valid_repository(name))
    {
        return Err(Error::other(
            "Chọn từ 1 đến 100 kho hợp lệ cho một lượt tổng quan.",
        ));
    }
    let result = with_token(account, |token| {
        let mut quota = Quota::default();
        let mut seen = HashSet::new();
        let mut entries = Vec::new();
        for name in repositories {
            if cancel.is_cancelled() {
                break;
            }
            if !seen.insert(name.to_ascii_lowercase()) {
                continue;
            }
            progress(&format!("Đang đọc kho {}…", name));
            entries.push(summary(name, token, &mut quota, cancel));
        }
        Ok(RepositoriesOverview {
            scanned_at: crate::hardware::unix_now(),
            remaining: quota.remaining,
            reset: quota.reset,
            repositories: entries,
        })
    });
    cancel.check()?;
    result.map_err(Error::other)
}

fn summary(name: &str, token: &str, quota: &mut Quota, cancel: &CancelToken) -> RepositorySummary {
    let base = format!("https://api.github.com/repos/{name}");
    let mut entry = RepositorySummary {
        repository: name.to_owned(),
        ..RepositorySummary::default()
    };
    let repo: Option<Repository> = quota
        .read(&base, token, cancel)
        .and_then(|response| serde_json::from_str(&response.body).ok());
    let Some(repo) = repo.filter(|repo| repo.full_name.eq_ignore_ascii_case(name)) else {
        entry.message = Some("Không đọc được kho, thiếu quyền hoặc hết hạn mức API.".into());
        return entry;
    };
    entry.repository = repo.full_name;
    entry.git_kb = repo.size;
    entry.archived = Some(repo.archived);
    let mut total = |endpoint| -> Option<u64> {
        let response = quota.read(&format!("{base}/{endpoint}?per_page=1"), token, cancel)?;
        serde_json::from_str::<serde_json::Value>(&response.body).ok()?["total_count"].as_u64()
    };
    entry.artifacts = total("actions/artifacts");
    entry.runs = total("actions/runs");
    let usage: Option<Usage> = quota
        .read(&format!("{base}/actions/cache/usage"), token, cancel)
        .and_then(|response| serde_json::from_str(&response.body).ok());
    if let Some(usage) = usage {
        entry.caches = usage.active_caches_count;
        entry.cache_bytes = usage.active_caches_size_in_bytes;
    }
    let mut array = |endpoint| -> Option<u64> {
        let path = format!("{base}/{endpoint}");
        let response = quota.read(&format!("{path}?per_page=1"), token, cancel)?;
        let items: Vec<serde_json::Value> = serde_json::from_str(&response.body).ok()?;
        one_item_total(
            items.len(),
            response.header("link"),
            &path,
            &format!("https://api.github.com/repositories/{}/{endpoint}", repo.id),
        )
    };
    entry.releases = array("releases");
    entry.branches = array("branches");
    entry.tags = array("tags");
    if [
        entry.artifacts,
        entry.runs,
        entry.caches,
        entry.releases,
        entry.branches,
        entry.tags,
    ]
    .contains(&None)
    {
        entry.message = Some("Một số nhóm chưa xác minh được số liệu từ GitHub.".into());
    }
    entry
}
