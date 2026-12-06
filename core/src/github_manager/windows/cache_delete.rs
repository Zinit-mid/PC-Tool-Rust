//! Kiểm tra đầy đủ cache và ref trước khi gọi DELETE theo ID.

use super::super::audit::{self, AuditAction, AuditResult};
use std::time::Instant;

use serde::Deserialize;

use super::super::cache_delete::{
    CacheDeleteOptions, CacheDeleteState, CacheDeletion, CachePlanView, CacheProof,
    confirm_and_execute, disappeared_branch,
};
use super::super::cache_preview::{Cache, preview};
use super::super::{Account, Repository, parse_pinned};
use super::{get, request, scan_array, scan_pages, valid_repository, with_token};
use crate::framework::{CancelToken, Error, logger};

#[derive(Deserialize)]
struct RepositoryScope {
    #[serde(flatten)]
    repository: Repository,
    permissions: Option<RepositoryPermissions>,
}

#[derive(Deserialize)]
struct RepositoryPermissions {
    push: Option<bool>,
}

#[derive(Deserialize)]
struct Branch {
    name: String,
}

#[derive(Deserialize)]
struct Run {
    id: u64,
    head_branch: Option<String>,
    status: Option<String>,
}

#[derive(Deserialize)]
struct CacheList {
    actions_caches: Vec<Cache>,
}

#[derive(Deserialize)]
struct RemoteId {
    id: u64,
}

pub fn prepare_cache_delete(
    state: &CacheDeleteState,
    account: u64,
    repository: &str,
    id: u64,
    options: CacheDeleteOptions,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<CachePlanView, Error> {
    let generation = state.begin()?;
    cancel.check()?;
    if id == 0
        || !(1..=3650).contains(&options.days)
        || !(1..=10000).contains(&options.keep)
        || !valid_repository(repository)
    {
        return Err(Error::other("Tham số xem trước xóa cache không hợp lệ."));
    }
    let proof = with_token(account, |token| {
        inspect(account, repository, id, &options, token, progress, cancel)
    });
    cancel.check()?;
    state.issue(
        generation,
        account,
        options,
        proof.map_err(Error::other)?,
        Instant::now(),
    )
}

pub fn execute_cache_delete(
    state: &CacheDeleteState,
    account: u64,
    plan_id: &str,
    confirmation: &str,
    allowed: impl Fn() -> bool,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<CacheDeletion, Error> {
    let plan = state.take(plan_id, account, confirmation, Instant::now())?;
    let audit = plan.audit_label();
    let repo = &plan.proof.repository;
    let id = plan.proof.cache.id;
    let base = format!("https://api.github.com/repos/{repo}");
    let result = with_token(account, |token| {
        Ok(confirm_and_execute(
            &plan,
            cancel,
            || allowed() && state.is_current(&plan),
            || {
                inspect(account, repo, id, &plan.options, token, progress, cancel)
                    .map_err(Error::other)
            },
            || {
                audit::record(
                    AuditAction::CacheDelete,
                    AuditResult::Started,
                    account,
                    repo,
                    id,
                    Some(plan.audit_id()),
                    plan.proof.cache.size_in_bytes,
                );
                logger::info(&format!("GitHub chuẩn bị xóa {audit}"));
                delete_cache(&format!("{base}/actions/caches/{id}"), token)
            },
            || {
                cancel.check()?;
                let repo: Repository =
                    decode(&get(&base, token).map_err(Error::other)?.body).map_err(Error::other)?;
                if repo.id != plan.proof.repository_id {
                    return Ok(false);
                }
                let ids = scan_pages(
                    &base,
                    "actions/caches",
                    "actions_caches",
                    token,
                    &mut |_| {},
                    cancel,
                    |entry: &RemoteId| entry.id,
                )
                .map_err(Error::other)?;
                Ok(ids.iter().all(|entry| entry.id != id))
            },
        ))
    })
    .map_err(Error::other)
    .and_then(|result| result);
    audit::record(
        AuditAction::CacheDelete,
        audit::operation_result(&result),
        account,
        repo,
        id,
        Some(plan.audit_id()),
        plan.proof.cache.size_in_bytes,
    );
    match &result {
        Ok(_) => logger::info(&format!("GitHub đã xác minh xóa {audit}")),
        Err(error) => logger::warn(&format!("GitHub xóa {audit}: {error}")),
    }
    result
}

fn inspect(
    account: u64,
    repository: &str,
    id: u64,
    options: &CacheDeleteOptions,
    token: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<CacheProof, String> {
    let pinned = parse_pinned(&options.pinned)?;
    if pinned.contains(&id) {
        return Err("Cache đã ghim nên được giữ.".into());
    }
    let authenticated: Account = decode(&get("https://api.github.com/user", token)?.body)?;
    if authenticated.id != account {
        return Err("Token không thuộc tài khoản của kế hoạch.".into());
    }
    let base = format!("https://api.github.com/repos/{repository}");
    let scope: RepositoryScope = decode(&get(&base, token)?.body)?;
    if scope.permissions.and_then(|permissions| permissions.push) != Some(true) {
        return Err("Chưa xác minh được quyền ghi của tài khoản trong kho.".into());
    }
    let repo = scope.repository;
    if !repo.full_name.eq_ignore_ascii_case(repository)
        || repo.archived
        || repo.default_branch.is_empty()
    {
        return Err("Kho mã đã thay đổi, đã lưu trữ hoặc thiếu nhánh mặc định.".into());
    }
    let caches = scan_pages(
        &base,
        "actions/caches",
        "actions_caches",
        token,
        progress,
        cancel,
        |entry: &Cache| entry.id,
    )?;
    let cache = caches
        .iter()
        .find(|entry| entry.id == id)
        .cloned()
        .ok_or("Cache không còn trong danh sách của kho.")?;
    let cutoff = crate::hardware::unix_now() - i64::from(options.days) * 86_400;
    let id_text = id.to_string();
    let report = preview(
        repo.full_name.clone(),
        &repo.default_branch,
        repo.archived,
        options.keep,
        cutoff,
        caches,
        &pinned,
    );
    if !report
        .entries
        .iter()
        .any(|entry| entry.id == id_text && entry.review)
    {
        return Err("Cache đang thuộc diện giữ lại theo quy tắc tuổi hoặc số bản mới nhất.".into());
    }
    let branch = disappeared_branch(cache.reference.as_deref(), &[])
        .ok_or("Chỉ được lập kế hoạch xóa cache của nhánh đã biến mất.")?;
    let runs = scan_pages(
        &base,
        "actions/runs",
        "workflow_runs",
        token,
        progress,
        cancel,
        |run: &Run| run.id,
    )?;
    if runs.iter().any(|run| {
        run.status.as_deref() != Some("completed")
            && run
                .head_branch
                .as_deref()
                .is_none_or(|name| name.eq_ignore_ascii_case(&branch))
    }) {
        return Err(
            "Kho có lượt chạy chưa hoàn tất trên nhánh này hoặc chưa xác định nhánh.".into(),
        );
    }
    let branches = scan_array(
        &format!("{base}/branches"),
        "branches",
        "nhánh đang có",
        token,
        progress,
        cancel,
        |branch: &Branch| branch.name.clone(),
    )?;
    let names = branches
        .into_iter()
        .map(|branch| branch.name)
        .collect::<Vec<_>>();
    if disappeared_branch(cache.reference.as_deref(), &names).is_none() {
        return Err("Nhánh vẫn còn hoặc đã được tạo lại. Hãy giữ cache.".into());
    }
    cancel.check().map_err(|error| error.to_string())?;
    let reference = cache
        .reference
        .as_deref()
        .and_then(super::super::package_segment)
        .ok_or("Không xác minh được ref của cache.")?;
    let key = super::super::package_segment(&cache.key).ok_or("Không xác minh được khóa cache.")?;
    let recent: CacheList = decode(
        &get(
            &format!("{base}/actions/caches?ref={reference}&key={key}&per_page=100"),
            token,
        )?
        .body,
    )?;
    if !recent
        .actions_caches
        .iter()
        .any(|current| current == &cache)
    {
        return Err("Cache thay đổi trong lúc xác minh. Hãy xem trước lại.".into());
    }
    Ok(CacheProof {
        repository_id: repo.id,
        repository: repo.full_name,
        default_branch: repo.default_branch,
        cache,
        token_hash: crate::sha256::hex_of_bytes(token.as_bytes()),
    })
}

fn decode<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, String> {
    serde_json::from_str(body).map_err(|_| "GitHub trả dữ liệu xác minh không hợp lệ.".into())
}

fn delete_cache(url: &str, token: &str) -> Result<(), Error> {
    let bytes = request("DELETE", url, token).map_err(|_| {
        Error::other("Mất phản hồi DELETE. Hãy quét lại trước khi thử thao tác mới.")
    })?;
    let status = bytes
        .split(|byte| *byte == b'\n')
        .next()
        .and_then(|line| std::str::from_utf8(line).ok())
        .and_then(|line| line.strip_prefix("HTTP/"))
        .and_then(|line| line.split_ascii_whitespace().nth(1))
        .and_then(|status| status.parse::<u16>().ok());
    match status {
        Some(204) => Ok(()),
        Some(code) => Err(Error::other(format!(
            "GitHub trả HTTP {code} khi xóa cache. Hãy kiểm tra quyền hoặc quét lại."
        ))),
        None => Err(Error::other("Thiếu trạng thái sau DELETE. Hãy quét lại.")),
    }
}
