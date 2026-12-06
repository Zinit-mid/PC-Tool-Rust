//! Kế hoạch lưu trữ hoặc bỏ lưu trữ một repository.

use serde::Serialize;

use super::Repository;
use super::cache_delete::{DeleteProof, DeleteState};

pub type RepositoryArchiveState = DeleteState<RepositoryArchiveProof, ()>;

#[derive(PartialEq)]
pub struct RepositoryArchiveProof {
    pub(super) repository: String,
    pub(super) repository_id: u64,
    pub(super) archived: bool,
    pub(super) desired: bool,
    pub(super) credential_hash: String,
}

impl RepositoryArchiveProof {
    pub(super) fn from_repo(
        repo: Repository,
        desired: bool,
        credential_hash: String,
    ) -> Result<Self, String> {
        let pc_tool = repo.id == 1475623873
            || repo.full_name.split_once('/').is_some_and(|(owner, name)| {
                owner.eq_ignore_ascii_case(crate::update::OWNER)
                    && name.eq_ignore_ascii_case(crate::update::REPO)
            });
        if pc_tool {
            return Err("Kho PC Tool được bảo vệ vì đang phục vụ updater và bản quay lui.".into());
        }
        if repo.archived == desired {
            return Err("Kho đã ở trạng thái được yêu cầu.".into());
        }
        Ok(Self {
            repository: repo.full_name,
            repository_id: repo.id,
            archived: repo.archived,
            desired,
            credential_hash,
        })
    }
}

impl DeleteProof for RepositoryArchiveProof {
    fn confirmation(&self) -> String {
        format!(
            "{} {}",
            self.repository,
            if self.desired { "archive" } else { "unarchive" }
        )
    }
}

#[derive(Serialize)]
pub struct RepositoryArchiveView {
    pub(super) plan: String,
    pub(super) repository: String,
    pub(super) archived: bool,
    pub(super) confirmation: String,
}

#[derive(Serialize)]
pub struct RepositoryArchiveResult {
    pub(super) repository: String,
    pub(super) archived: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn repo(id: u64, archived: bool) -> Repository {
        serde_json::from_value(serde_json::json!({
            "id": id, "full_name": "owner/tools", "archived": archived,
            "private": false, "default_branch": "main",
        }))
        .unwrap()
    }

    #[test]
    fn repository_confirmation_is_scoped_to_requested_state() {
        let store = RepositoryArchiveState::default();
        let current = store.begin().unwrap();
        let now = Instant::now();
        let proof =
            RepositoryArchiveProof::from_repo(repo(42, false), true, "fixture".into()).unwrap();
        assert!(!proof.archived);
        assert_eq!(proof.confirmation(), "owner/tools archive");
        let view = store
            .issue_plan(current, 10, (), proof, now, |plan| RepositoryArchiveView {
                plan: current.to_string(),
                repository: "owner/tools".into(),
                archived: true,
                confirmation: plan.confirmation(),
            })
            .unwrap();
        assert!(store.take(&view.plan, 11, &view.confirmation, now).is_err());
        assert!(
            store
                .take(&view.plan, 10, "owner/tools unarchive", now)
                .is_err()
        );
        let plan = store.take(&view.plan, 10, &view.confirmation, now).unwrap();
        assert!(plan.proof.desired);
        assert!(store.take(&view.plan, 10, &view.confirmation, now).is_err());
        assert!(
            RepositoryArchiveResult {
                repository: "owner/tools".into(),
                archived: true
            }
            .archived
        );
    }

    #[test]
    fn keeps_pc_tool_and_rejects_unchanged_state() {
        assert!(
            RepositoryArchiveProof::from_repo(repo(1475623873, false), true, "".into()).is_err()
        );
        assert!(RepositoryArchiveProof::from_repo(repo(1, true), true, "".into()).is_err());
        let outcome = RepositoryArchiveProof::from_repo(repo(1, true), false, "".into()).unwrap();
        assert_eq!(outcome.confirmation(), "owner/tools unarchive");
    }
}
