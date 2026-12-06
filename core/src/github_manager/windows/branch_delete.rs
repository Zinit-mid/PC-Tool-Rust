//! Xóa từng nhánh có bằng chứng đã merge và bản sao ref.

use std::time::Instant;

use serde::{Deserialize, Serialize};

use super::super::audit::{self, AuditAction, AuditResult};
use super::super::cache_delete::{DeleteProof, DeleteState};
use super::super::ref_review::{CommitPointer, valid_commit};
use super::super::{Repository, package_segment};
use super::{get, http_status, request, valid_repository, with_token};
use crate::framework::{CancelToken, Error};

pub type BranchDeleteState = DeleteState<BranchProof, ()>;

#[derive(PartialEq)]
pub struct BranchProof {
    repository: String,
    repository_id: u64,
    name: String,
    sha: String,
    default_branch: String,
    credentials: String,
}

impl DeleteProof for BranchProof {
    fn confirmation(&self) -> String {
        format!("{} branch {}", self.repository, self.name)
    }
}

#[derive(Serialize)]
pub struct BranchPlanView {
    plan: String,
    repository: String,
    branch: String,
    sha: String,
    confirmation: String,
}

#[derive(Serialize)]
pub struct BranchDeletion {
    path: String,
}

#[derive(Serialize)]
struct RefBackup<'a> {
    repository_id: u64,
    repository: &'a str,
    reference: &'a str,
    sha: &'a str,
    created_at_unix: i64,
}

#[derive(Deserialize)]
struct RemoteRef {
    #[serde(rename = "ref")]
    reference: String,
    object: CommitPointer,
}

pub fn prepare_branch_delete(
    state: &BranchDeleteState,
    account: u64,
    repository: &str,
    name: &str,
    cancel: &CancelToken,
) -> Result<BranchPlanView, Error> {
    let generation = state.begin()?;
    cancel.check()?;
    if !valid_repository(repository) {
        return Err(Error::other("Kho mã không hợp lệ."));
    }
    let proof = with_token(account, |token| {
        inspect(account, repository, name, token, cancel)
    });
    cancel.check()?;
    state.issue_plan(
        generation,
        account,
        (),
        proof.map_err(Error::other)?,
        Instant::now(),
        |plan| BranchPlanView {
            plan: plan.audit_id().to_string(),
            repository: plan.proof.repository.clone(),
            branch: plan.proof.name.clone(),
            sha: plan.proof.sha.clone(),
            confirmation: plan.confirmation(),
        },
    )
}

pub fn execute_branch_delete(
    state: &BranchDeleteState,
    account: u64,
    confirmation: (&str, &str),
    directory: &str,
    allowed: impl Fn() -> bool,
    cancel: &CancelToken,
) -> Result<BranchDeletion, Error> {
    let plan = state.take(confirmation.0, account, confirmation.1, Instant::now())?;
    let proof = &plan.proof;
    let gate = || plan.gate(|| allowed() && state.is_current(&plan), cancel);
    gate()?;
    let reference = format!("refs/heads/{}", proof.name);
    let plan_id = Some(plan.audit_id());
    let action = AuditAction::BranchDelete;
    let result = super::backup::with_ref_backup(
        directory,
        &RefBackup {
            repository_id: proof.repository_id,
            repository: &proof.repository,
            reference: &reference,
            sha: &proof.sha,
            created_at_unix: crate::hardware::unix_now(),
        },
        cancel,
        || {
            gate()?;
            let result = with_token(account, |token| {
                let fresh = inspect(account, &proof.repository, &proof.name, token, cancel)?;
                if let Err(error) = gate() {
                    return Ok(Err(error));
                }
                if fresh != *proof {
                    return Err(
                        "Nhánh, SHA hoặc dữ liệu bảo vệ đã thay đổi. Hãy xem trước lại.".into(),
                    );
                }
                let base = format!("https://api.github.com/repos/{}", proof.repository);
                let name = package_segment(&proof.name).ok_or("Tên nhánh không hợp lệ.")?;
                let current: RemoteRef = serde_json::from_str(
                    &get(&format!("{base}/git/ref/heads/{name}"), token)?.body,
                )
                .map_err(|_| "GitHub không xác minh được ref của nhánh.")?;
                if current.reference != reference || current.object.sha != proof.sha {
                    return Err("SHA đã đổi ngay trước khi xóa. Hãy giữ nhánh.".into());
                }
                if let Err(error) = gate() {
                    return Ok(Err(error));
                }
                crate::framework::logger::info(&format!(
                    "GitHub chuẩn bị xóa nhánh {} {} SHA {}",
                    proof.repository, reference, proof.sha
                ));
                audit::record(
                    action,
                    AuditResult::Started,
                    account,
                    &proof.repository,
                    proof.repository_id,
                    plan_id,
                    None,
                );
                let response = request("DELETE", &format!("{base}/git/refs/heads/{name}"), token)
                    .map_err(
                    |_| "Mất phản hồi DELETE. Đọc lại trạng thái và không tự thử lại.",
                )?;
                if http_status(&response) != Some(204) {
                    return Err("GitHub chưa xác nhận xóa nhánh.".into());
                }
                let repo: Repository = serde_json::from_str(&get(&base, token)?.body)
                    .map_err(|_| "Không đọc được ID kho để xác minh kết quả.")?;
                get(&format!("{base}/branches?per_page=1"), token)?;
                if repo.id != proof.repository_id
                    || http_status(&request(
                        "GET",
                        &format!("{base}/git/ref/heads/{name}"),
                        token,
                    )?) != Some(404)
                {
                    return Err("GitHub chưa xác minh được nhánh đã biến mất.".into());
                }
                Ok(Ok(()))
            });
            result.map_err(Error::other)?
        },
    );
    audit::record(
        action,
        audit::operation_result(&result),
        account,
        &proof.repository,
        proof.repository_id,
        plan_id,
        None,
    );
    result.map(|path| BranchDeletion { path })
}

fn inspect(
    account: u64,
    repository: &str,
    name: &str,
    token: &str,
    cancel: &CancelToken,
) -> Result<BranchProof, String> {
    let encoded = package_segment(name).ok_or("Tên nhánh không hợp lệ.")?;
    let base = format!("https://api.github.com/repos/{repository}");
    let repo = super::actions_delete::authorized_scope(account, repository, &base, token)?;
    let checked = super::ref_review::review_branch(&repo, &base, name, &encoded, token, cancel)?;
    if !checked.merged || !valid_commit(&checked.sha) {
        return Err(checked.reason.into());
    }
    Ok(BranchProof {
        repository: repo.full_name,
        repository_id: repo.id,
        name: checked.name,
        sha: checked.sha,
        default_branch: repo.default_branch,
        credentials: crate::sha256::hex_of_bytes(token.as_bytes()),
    })
}
