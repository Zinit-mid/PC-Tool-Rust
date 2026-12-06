//! Một Artifact cho mỗi lần duyệt. Sao lưu và xác minh ZIP trước DELETE.

use std::{path::Path, time::Instant};

use serde::{Deserialize, Serialize};

use super::super::actions_preview::{Artifact, Run, artifacts};
use super::super::audit::{self, AuditAction, AuditResult};
use super::super::cache_delete::{CacheDeleteOptions, DeleteProof, DeleteState};
use super::super::release_backup::ArtifactMetadata;
use super::super::{Account, Repository, parse_pinned};
use super::{backup_artifact, get, request, scan_pages, valid_repository, with_token};
use crate::framework::{CancelToken, Error};

pub type ArtifactDeleteState = DeleteState<ArtifactProof>;

#[derive(PartialEq)]
pub struct ArtifactProof {
    repository_id: u64,
    repository: String,
    default_branch: String,
    artifact: Artifact,
    run: Run,
    size: u64,
    digest: String,
    pull: u64,
    credentials: String,
}

impl DeleteProof for ArtifactProof {
    fn confirmation(&self) -> String {
        format!("{} artifact {}", self.repository, self.artifact.id)
    }
}

#[derive(Serialize)]
pub struct ArtifactPlanView {
    pub plan: String,
    id: String,
    repository: String,
    pull: u64,
    bytes: Option<u64>,
    pub confirmation: String,
}

#[derive(Serialize)]
pub struct ArtifactDeletion {
    pub id: String,
    pub path: String,
}

pub fn prepare_artifact_delete(
    state: &ArtifactDeleteState,
    account: u64,
    repository: &str,
    id: u64,
    options: CacheDeleteOptions,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<ArtifactPlanView, Error> {
    let generation = state.begin()?;
    cancel.check()?;
    if id == 0
        || options.days > 3650
        || !(1..=10000).contains(&options.keep)
        || !valid_repository(repository)
    {
        return Err(Error::other("Tham số xem trước xóa Artifact không hợp lệ."));
    }
    let proof = with_token(account, |token| {
        inspect(account, repository, id, &options, token, progress, cancel)
    });
    cancel.check()?;
    state.issue_plan(
        generation,
        account,
        options,
        proof.map_err(Error::other)?,
        Instant::now(),
        |plan| ArtifactPlanView {
            plan: plan.audit_id().to_string(),
            id: id.to_string(),
            repository: plan.proof.repository.clone(),
            pull: plan.proof.pull,
            bytes: Some(plan.proof.size),
            confirmation: plan.confirmation(),
        },
    )
}

pub fn execute_artifact_delete(
    state: &ArtifactDeleteState,
    account: u64,
    confirmation: (&str, &str),
    directory: &str,
    allowed: impl Fn() -> bool,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<ArtifactDeletion, Error> {
    let plan = state.take(confirmation.0, account, confirmation.1, Instant::now())?;
    let proof = &plan.proof;
    let id = proof.artifact.id;
    let repo = &proof.repository;
    let gate = || plan.gate(|| allowed() && state.is_current(&plan), cancel);
    let recheck = |progress: &mut dyn FnMut(&str)| -> Result<(), Error> {
        gate()?;
        let fresh = with_token(account, |token| {
            inspect(account, repo, id, &plan.options, token, progress, cancel)
        });
        gate()?;
        if fresh.map_err(Error::other)? != *proof {
            return Err(Error::other(
                "Artifact, lượt chạy, kho hoặc tài khoản đã thay đổi. Hãy xem trước lại.",
            ));
        }
        Ok(())
    };
    let result = (|| {
        recheck(progress)?;
        let backup = backup_artifact(account, repo, id, directory, progress, cancel)?;
        let verified = super::backup::verify_artifact_backup(
            Path::new(&backup.path),
            proof.repository_id,
            id,
            &proof.digest,
            cancel,
            || {
                recheck(progress)?;
                with_token(account, |token| {
                    gate().map_err(|error| error.to_string())?;
                    if crate::sha256::hex_of_bytes(token.as_bytes()) != proof.credentials {
                        return Err("Token đã thay đổi. Hãy xem trước lại.".into());
                    }
                    audit::record(
                        AuditAction::ArtifactDelete,
                        AuditResult::Started,
                        account,
                        repo,
                        id,
                        Some(plan.audit_id()),
                        Some(proof.size),
                    );
                    let base = format!("https://api.github.com/repos/{repo}");
                    let endpoint = format!("{base}/actions/artifacts/{id}");
                    super::super::response::delete_reply(
                        &request("DELETE", &endpoint, token).map_err(
                            |_| "Mất phản hồi DELETE. Hãy quét lại, không gửi lệnh lần nữa.",
                        )?,
                        "Artifact",
                        "Actions",
                    )?;
                    let current: Repository = decode(&get(&base, token)?)?;
                    if current.id != proof.repository_id
                        || super::http_status(&request("GET", &endpoint, token)?) != Some(404)
                    {
                        return Err(
                            "GitHub đã nhận lệnh xóa nhưng chưa xác minh Artifact đã biến mất."
                                .into(),
                        );
                    }
                    let remaining = scan_pages(
                        &base,
                        &format!("actions/runs/{}/artifacts", proof.run.id),
                        "artifacts",
                        token,
                        &mut |_| {},
                        cancel,
                        |item: &Artifact| item.id,
                    )?;
                    if remaining.iter().any(|item| item.id == id) {
                        return Err(
                            "Artifact vẫn còn trong danh sách của lượt chạy. Hãy quét lại.".into(),
                        );
                    }
                    Ok(())
                })
                .map_err(Error::other)
            },
        );
        match verified {
            Ok(()) => {}
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(error) => {
                return Err(Error::other(format!(
                    "{error}. Bản sao được lưu tại {}",
                    backup.path
                )));
            }
        }
        Ok(ArtifactDeletion {
            id: id.to_string(),
            path: backup.path,
        })
    })();
    audit::record(
        AuditAction::ArtifactDelete,
        audit::operation_result(&result),
        account,
        repo,
        id,
        Some(plan.audit_id()),
        Some(proof.size),
    );
    result
}

#[derive(Deserialize)]
struct Scope {
    #[serde(flatten)]
    repository: Repository,
    permissions: Option<Permission>,
}

#[derive(Deserialize)]
struct Permission {
    push: bool,
}

#[derive(Deserialize)]
struct PullLink {
    number: u64,
}

#[derive(Deserialize)]
struct DirectRun {
    #[serde(flatten)]
    details: Run,
    pull_requests: Vec<PullLink>,
}

#[derive(Deserialize)]
struct Pull {
    number: u64,
    state: String,
}

fn inspect(
    account: u64,
    repository: &str,
    id: u64,
    options: &CacheDeleteOptions,
    token: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<ArtifactProof, String> {
    let base = format!("https://api.github.com/repos/{repository}");
    let repo = authorized_scope(account, repository, &base, token)?;
    let pinned = parse_pinned(&options.pinned)?;
    let runs = scan_pages(
        &base,
        "actions/runs",
        "workflow_runs",
        token,
        progress,
        cancel,
        |run: &Run| run.id,
    )?;
    let assets = scan_pages(
        &base,
        "actions/artifacts",
        "artifacts",
        token,
        progress,
        cancel,
        |asset: &Artifact| asset.id,
    )?;
    let asset = assets
        .iter()
        .find(|asset| asset.id == id)
        .cloned()
        .ok_or("Artifact không còn trong kho.")?;
    let run_id = asset
        .workflow_run
        .as_ref()
        .ok_or("Chưa xác minh lượt chạy của Artifact.")?
        .id;
    let run = runs
        .iter()
        .find(|run| run.id == run_id)
        .cloned()
        .ok_or("Chưa xác minh lượt chạy của Artifact.")?;
    let cutoff = if options.days == 0 {
        i64::MAX
    } else {
        crate::hardware::unix_now() - i64::from(options.days) * 86_400
    };
    if !artifacts(&repo, options.keep, cutoff, &pinned, runs, assets).allows_review(id) {
        return Err(
            "Artifact thuộc diện giữ lại theo quy tắc tuổi, ghim, workflow hoặc số bản mới nhất."
                .into(),
        );
    }
    cancel.check().map_err(|error| error.to_string())?;
    let pull = closed_pull(&base, &run, token, Some(repo.id))?;
    let response = get(&format!("{base}/actions/artifacts/{id}"), token)?;
    let metadata: ArtifactMetadata = decode(&response)?;
    let current: Artifact = decode(&response)?;
    if current != asset || metadata.expired {
        return Err("Artifact đã thay đổi hoặc hết hạn. Hãy quét lại.".into());
    }
    let digest = metadata
        .digest
        .as_deref()
        .and_then(crate::update::parse_sha256)
        .ok_or("GitHub chưa cung cấp SHA-256 để xác minh bản sao trước khi xóa.")?;
    Ok(ArtifactProof {
        repository_id: repo.id,
        repository: repo.full_name,
        default_branch: repo.default_branch,
        artifact: asset,
        run,
        size: metadata.size_in_bytes,
        digest,
        pull,
        credentials: crate::sha256::hex_of_bytes(token.as_bytes()),
    })
}

pub(super) fn authorized_scope(
    account: u64,
    repository: &str,
    base: &str,
    token: &str,
) -> Result<Repository, String> {
    authorized_scope_checked(account, repository, base, token, |_, _| Ok(()))
}

pub(super) fn authorized_scope_checked(
    account: u64,
    repository: &str,
    base: &str,
    token: &str,
    check: impl FnOnce(&Repository, Option<&str>) -> Result<(), String>,
) -> Result<Repository, String> {
    let profile = get("https://api.github.com/user", token)?;
    if decode::<Account>(&profile)?.id != account {
        return Err("Token không thuộc tài khoản của kế hoạch.".into());
    }
    let scope: Scope = decode(&get(base, token)?)?;
    let repo = scope.repository;
    if scope.permissions.is_none_or(|permission| !permission.push)
        || repo.archived
        || !repo.full_name.eq_ignore_ascii_case(repository)
        || repo.id == 1475623873
    {
        return Err("Kho thiếu quyền ghi, đã lưu trữ hoặc được bảo vệ cho PC Tool.".into());
    }
    check(&repo, profile.header("x-oauth-scopes"))?;
    Ok(repo)
}

fn closed_pull(
    base: &str,
    run: &Run,
    token: &str,
    artifact_repository: Option<u64>,
) -> Result<u64, String> {
    let direct: DirectRun = decode(&get(&format!("{base}/actions/runs/{}", run.id), token)?)?;
    if &direct.details != run
        || direct.details.status.as_deref() != Some("completed")
        || direct.details.event.as_deref() != Some("pull_request")
    {
        return Err("Chỉ xem xét lượt pull request đã hoàn tất và còn khớp với báo cáo.".into());
    }
    if artifact_repository.is_none() && !direct.details.is_failed_pull_request() {
        return Err("Chỉ xóa lượt chạy pull request thất bại hoặc bị hủy.".into());
    }
    match direct.pull_requests.as_slice() {
        [link] if link.number > 0 => {
            let pull: Pull = decode(&get(&format!("{base}/pulls/{}", link.number), token)?)?;
            if pull.number == link.number && pull.state == "closed" {
                return Ok(pull.number);
            }
            Err("Pull request chưa đóng hoặc không xác minh được.".into())
        }
        [] => {
            let repo_id =
                artifact_repository.ok_or("Chưa xác minh được pull request của lượt chạy.")?;
            let sha = run
                .head_commit()
                .ok_or("Lượt chạy thiếu SHA commit hợp lệ.")?;
            let response = get(&format!("{base}/commits/{sha}/pulls?per_page=2"), token)?;
            let pulls: Vec<CommitPull> = decode(&response)?;
            if response.header("link").is_some() {
                return Err("Có nhiều pull request gắn với commit của Artifact.".into());
            }
            linked_closed_pull(&pulls, repo_id, run.head_branch.as_deref()).ok_or_else(|| {
                "Chưa xác minh được một pull request đã đóng cho commit của Artifact.".into()
            })
        }
        _ => Err("Chưa xác minh được một pull request duy nhất của lượt chạy.".into()),
    }
}

#[derive(Deserialize)]
struct CommitPull {
    #[serde(flatten)]
    pull: Pull,
    head: PullHead,
    base: PullHead,
}

#[derive(Deserialize)]
struct PullHead {
    #[serde(rename = "ref")]
    branch: String,
    repo: Option<PullRepository>,
}

#[derive(Deserialize)]
struct PullRepository {
    id: u64,
}

fn linked_closed_pull(pulls: &[CommitPull], repository: u64, branch: Option<&str>) -> Option<u64> {
    let [linked] = pulls else { return None };
    (linked.pull.number > 0
        && linked.pull.state == "closed"
        && branch == Some(linked.head.branch.as_str())
        && linked
            .head
            .repo
            .as_ref()
            .is_some_and(|repo| repo.id == repository)
        && linked
            .base
            .repo
            .as_ref()
            .is_some_and(|repo| repo.id == repository))
    .then_some(linked.pull.number)
}

#[cfg(test)]
mod pull_tests {
    use super::*;

    #[test]
    fn commit_fallback_requires_one_closed_pull_with_matching_repository_and_branch() {
        let raw = |state: &str, head: u64, base: u64| {
            serde_json::json!({
                "number": 25, "state": state,
                "head": { "ref": "work", "repo": { "id": head } },
                "base": { "ref": "main", "repo": { "id": base } },
            })
        };
        for (state, head, base, branch, expected) in [
            ("closed", 1, 1, "work", Some(25)),
            ("open", 1, 1, "work", None),
            ("closed", 2, 1, "work", None),
            ("closed", 1, 2, "work", None),
            ("closed", 1, 1, "other", None),
        ] {
            let pull = serde_json::from_value(raw(state, head, base)).unwrap();
            assert_eq!(linked_closed_pull(&[pull], 1, Some(branch)), expected);
        }
        let ambiguous = serde_json::from_value::<Vec<CommitPull>>(serde_json::json!([
            raw("closed", 1, 1),
            raw("open", 1, 1),
        ]))
        .unwrap();
        assert_eq!(linked_closed_pull(&ambiguous, 1, Some("work")), None);
    }
}

pub type WorkflowDeleteState = DeleteState<WorkflowProof>;

#[derive(PartialEq)]
pub struct WorkflowProof {
    repository_id: u64,
    repository: String,
    default_branch: String,
    run: Run,
    pull: u64,
    credentials: String,
}

impl DeleteProof for WorkflowProof {
    fn confirmation(&self) -> String {
        format!("{} run {}", self.repository, self.run.id)
    }
}

pub fn prepare_workflow_delete(
    state: &WorkflowDeleteState,
    account: u64,
    repository: &str,
    id: u64,
    options: CacheDeleteOptions,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<ArtifactPlanView, Error> {
    let generation = state.begin()?;
    cancel.check()?;
    if id == 0
        || !(1..=3650).contains(&options.days)
        || !(1..=10000).contains(&options.keep)
        || !valid_repository(repository)
    {
        return Err(Error::other(
            "Tham số xem trước xóa lượt chạy không hợp lệ.",
        ));
    }
    let proof = with_token(account, |token| {
        inspect_workflow(account, repository, id, &options, token, progress, cancel)
    });
    cancel.check()?;
    state.issue_plan(
        generation,
        account,
        options,
        proof.map_err(Error::other)?,
        Instant::now(),
        |plan| ArtifactPlanView {
            plan: plan.audit_id().to_string(),
            id: id.to_string(),
            repository: plan.proof.repository.clone(),
            pull: plan.proof.pull,
            bytes: None,
            confirmation: plan.confirmation(),
        },
    )
}

pub fn execute_workflow_delete(
    state: &WorkflowDeleteState,
    account: u64,
    confirmation: (&str, &str),
    directory: &str,
    allowed: impl Fn() -> bool,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<ArtifactDeletion, Error> {
    let plan = state.take(confirmation.0, account, confirmation.1, Instant::now())?;
    let proof = &plan.proof;
    let id = proof.run.id;
    let repo = &proof.repository;
    let gate = || plan.gate(|| allowed() && state.is_current(&plan), cancel);
    let result = (|| {
        gate()?;
        let backed = with_token(account, |token| {
            let fresh =
                inspect_workflow(account, repo, id, &plan.options, token, progress, cancel)?;
            gate().map_err(|error| error.to_string())?;
            if fresh != *proof {
                return Err("Lượt chạy, kho hoặc tài khoản đã thay đổi. Hãy xem trước lại.".into());
            }
            Ok(super::backup::backup_workflow_log(
                (repo, proof.repository_id),
                id,
                directory,
                token,
                progress,
                cancel,
            ))
        });
        cancel.check()?;
        let backup = backed.map_err(Error::other)??;
        let verified = super::backup::with_verified_workflow_log(
            &backup,
            proof.repository_id,
            id,
            cancel,
            || {
                with_token(account, |token| {
                    let fresh = inspect_workflow(
                        account,
                        repo,
                        id,
                        &plan.options,
                        token,
                        progress,
                        cancel,
                    )?;
                    gate().map_err(|error| error.to_string())?;
                    if fresh != *proof {
                        return Err("Lượt chạy đã thay đổi. Hãy xem trước lại.".into());
                    }
                    audit::record(
                        AuditAction::WorkflowDelete,
                        AuditResult::Started,
                        account,
                        repo,
                        id,
                        Some(plan.audit_id()),
                        None,
                    );
                    let base = format!("https://api.github.com/repos/{repo}");
                    let endpoint = format!("{base}/actions/runs/{id}");
                    if super::http_status(&request("DELETE", &endpoint, token).map_err(
                        |_| "Mất phản hồi DELETE. Hãy quét lại, không gửi lệnh lần nữa.",
                    )?) != Some(204)
                    {
                        return Err("GitHub chưa xác nhận xóa lượt chạy.".into());
                    }
                    let current = authorized_scope(account, repo, &base, token)?;
                    get(&format!("{base}/actions/runs?per_page=1"), token)?;
                    if current.id != proof.repository_id
                        || super::http_status(&request("GET", &endpoint, token)?) != Some(404)
                    {
                        return Err("GitHub chưa xác minh lượt chạy đã biến mất.".into());
                    }
                    Ok(())
                })
                .map_err(Error::other)
            },
        );
        if let Err(error) = verified {
            return Err(Error::other(format!("{error}. ZIP log ở {}", backup.path)));
        }
        Ok(ArtifactDeletion {
            id: id.to_string(),
            path: backup.path,
        })
    })();
    audit::record(
        AuditAction::WorkflowDelete,
        audit::operation_result(&result),
        account,
        repo,
        id,
        Some(plan.audit_id()),
        None,
    );
    result
}

fn inspect_workflow(
    account: u64,
    repository: &str,
    id: u64,
    options: &CacheDeleteOptions,
    token: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<WorkflowProof, String> {
    let base = format!("https://api.github.com/repos/{repository}");
    let repo = authorized_scope(account, repository, &base, token)?;
    let pinned = parse_pinned(&options.pinned)?;
    let runs = scan_pages(
        &base,
        "actions/runs",
        "workflow_runs",
        token,
        progress,
        cancel,
        |run: &Run| run.id,
    )?;
    let run = runs
        .iter()
        .find(|run| run.id == id)
        .cloned()
        .ok_or("Lượt chạy không còn trong kho.")?;
    let cutoff = crate::hardware::unix_now() - i64::from(options.days) * 86_400;
    if !super::super::actions_preview::runs(&repo, options.keep, cutoff, &pinned, runs)
        .allows_review(id)
    {
        return Err(
            "Lượt chạy thuộc diện giữ lại theo tuổi, nhánh, ghim hoặc quy tắc thành công.".into(),
        );
    }
    let pull = closed_pull(&base, &run, token, None)?;
    let response = get(
        &format!("{base}/actions/runs/{id}/artifacts?per_page=1"),
        token,
    )?;
    let listing: serde_json::Value = decode(&response)?;
    if listing["total_count"].as_u64() != Some(0)
        || !listing["artifacts"].as_array().is_some_and(Vec::is_empty)
    {
        return Err("Lượt chạy còn Artifact hoặc chưa xác minh được danh sách Artifact.".into());
    }
    Ok(WorkflowProof {
        repository_id: repo.id,
        repository: repo.full_name,
        default_branch: repo.default_branch,
        run,
        pull,
        credentials: crate::sha256::hex_of_bytes(token.as_bytes()),
    })
}

fn decode<T: serde::de::DeserializeOwned>(response: &super::Response) -> Result<T, String> {
    serde_json::from_str(&response.body)
        .map_err(|_| "GitHub trả dữ liệu xác minh Artifact không hợp lệ.".into())
}
