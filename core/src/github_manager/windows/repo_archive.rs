//! PATCH có xác nhận cho trường archived duy nhất.

use std::time::Instant;

use serde::Deserialize;

use super::super::audit::{self, AuditAction, AuditResult};
use super::super::repo_archive::{
    RepositoryArchiveProof, RepositoryArchiveResult, RepositoryArchiveState, RepositoryArchiveView,
};
use super::super::{Account, Repository};
use super::{get, http_status, request_with_json, valid_repository, with_token};
use crate::framework::{CancelToken, Error};

pub fn prepare_repo_archive(
    state: &RepositoryArchiveState,
    account: u64,
    repository: &str,
    archived: bool,
    cancel: &CancelToken,
) -> Result<RepositoryArchiveView, Error> {
    let generation = state.begin()?;
    cancel.check()?;
    if !valid_repository(repository) {
        return Err(Error::other("Tên kho không hợp lệ."));
    }
    let proof = with_token(account, |token| {
        inspect(account, repository, archived, token)
    });
    cancel.check()?;
    state.issue_plan(
        generation,
        account,
        (),
        proof.map_err(Error::other)?,
        Instant::now(),
        |plan| RepositoryArchiveView {
            plan: plan.audit_id().to_string(),
            repository: plan.proof.repository.clone(),
            archived: plan.proof.desired,
            confirmation: plan.confirmation(),
        },
    )
}

pub fn apply_repo_archive(
    state: &RepositoryArchiveState,
    account: u64,
    id: &str,
    confirmation: &str,
    allowed: impl Fn() -> bool,
    cancel: &CancelToken,
) -> Result<RepositoryArchiveResult, Error> {
    let plan = state.take(id, account, confirmation, Instant::now())?;
    let proof = &plan.proof;
    let gate = || plan.gate(|| allowed() && state.is_current(&plan), cancel);
    let action = if proof.desired {
        AuditAction::RepoArchive
    } else {
        AuditAction::RepoUnarchive
    };
    let result = (|| {
        gate()?;
        let result = with_token(account, |token| {
            let current = inspect(account, &proof.repository, proof.desired, token)?;
            if let Err(error) = gate() {
                return Ok(Err(error));
            }
            if current != *proof {
                return Err("Kho, token hoặc trạng thái đã thay đổi. Hãy xem trước lại.".into());
            }
            let url = format!("https://api.github.com/repos/{}", proof.repository);
            let body = if proof.desired {
                r#"{"archived":true}"#
            } else {
                r#"{"archived":false}"#
            };
            audit::record(
                action,
                AuditResult::Started,
                account,
                &proof.repository,
                proof.repository_id,
                Some(plan.audit_id()),
                None,
            );
            let response = request_with_json("PATCH", &url, token, Some(body)).map_err(
                |_| "Mất phản hồi PATCH. Hãy đọc lại trạng thái kho trước khi thử lần nữa.",
            )?;
            if http_status(&response) != Some(200) {
                return Err(
                    "GitHub từ chối đổi trạng thái. Kiểm tra quyền quản trị và đọc lại kho.".into(),
                );
            }
            let response = get(&url, token)?;
            let verified: Repository = serde_json::from_str(&response.body)
                .map_err(|_| "GitHub trả dữ liệu không hợp lệ khi xác minh.")?;
            if verified.id != proof.repository_id || verified.archived != proof.desired {
                return Err("GitHub chưa xác minh được trạng thái mới của kho.".into());
            }
            Ok(Ok(RepositoryArchiveResult {
                repository: proof.repository.clone(),
                archived: proof.desired,
            }))
        });
        result.map_err(Error::other)?
    })();
    audit::record(
        action,
        audit::operation_result(&result),
        account,
        &proof.repository,
        proof.repository_id,
        Some(plan.audit_id()),
        None,
    );
    result
}

#[derive(Deserialize)]
struct Scope {
    #[serde(flatten)]
    repository: Repository,
    permissions: Option<Permissions>,
}

#[derive(Deserialize)]
struct Permissions {
    admin: Option<bool>,
}

fn inspect(
    account: u64,
    repository: &str,
    archived: bool,
    token: &str,
) -> Result<RepositoryArchiveProof, String> {
    let authenticated: Account =
        serde_json::from_str(&get("https://api.github.com/user", token)?.body)
            .map_err(|_| "Không xác minh được tài khoản GitHub.")?;
    if authenticated.id != account {
        return Err("Token không thuộc tài khoản đã chọn.".into());
    }
    let url = format!("https://api.github.com/repos/{repository}");
    let scope: Scope = serde_json::from_str(&get(&url, token)?.body)
        .map_err(|_| "Không xác minh được phạm vi kho.")?;
    if !scope.repository.full_name.eq_ignore_ascii_case(repository)
        || scope.permissions.and_then(|permission| permission.admin) != Some(true)
    {
        return Err("Chưa xác minh quyền quản trị hoặc tên kho hiện tại.".into());
    }
    RepositoryArchiveProof::from_repo(
        scope.repository,
        archived,
        crate::sha256::hex_of_bytes(token.as_bytes()),
    )
}
