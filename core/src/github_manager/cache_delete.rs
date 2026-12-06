//! Kế hoạch xóa một cache có xác nhận, giữ trong bộ nhớ và chỉ dùng một lần.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::cache_preview::Cache;
use crate::framework::{CancelToken, Error};

const LIFETIME: Duration = Duration::from_secs(300);

#[derive(Clone, Deserialize)]
pub struct CacheDeleteOptions {
    pub days: u16,
    pub keep: usize,
    pub pinned: String,
}

#[derive(PartialEq)]
pub struct CacheProof {
    pub repository_id: u64,
    pub repository: String,
    pub default_branch: String,
    pub(super) cache: Cache,
    pub token_hash: String,
}

pub(super) type CachePlan = DeletePlan<CacheProof>;

pub(super) struct DeletePlan<P, O = CacheDeleteOptions> {
    id: u64,
    account: u64,
    expires: Instant,
    pub options: O,
    pub proof: P,
}

#[derive(Serialize)]
pub struct CachePlanView {
    plan: String,
    id: String,
    repository: String,
    reference: String,
    key: String,
    bytes: Option<u64>,
    confirmation: String,
}

pub type CacheDeleteState = DeleteState<CacheProof>;

pub struct DeleteState<P, O = CacheDeleteOptions> {
    store: Mutex<(u64, Option<DeletePlan<P, O>>)>,
}

impl<P, O> Default for DeleteState<P, O> {
    fn default() -> Self {
        Self {
            store: Mutex::new((0, None)),
        }
    }
}

pub trait DeleteProof {
    fn confirmation(&self) -> String;
}

impl DeleteProof for CacheProof {
    fn confirmation(&self) -> String {
        format!("{} {}", self.repository, self.cache.id)
    }
}

impl<P: DeleteProof, O> DeleteState<P, O> {
    pub fn discard(&self) {
        let _ = self.begin();
    }

    pub(super) fn begin(&self) -> Result<u64, Error> {
        let mut store = self
            .store
            .lock()
            .map_err(|_| Error::other("Không đọc được kế hoạch thao tác."))?;
        store.1 = None;
        store.0 = store
            .0
            .checked_add(1)
            .ok_or_else(|| Error::other("Đã hết mã kế hoạch."))?;
        Ok(store.0)
    }

    pub(super) fn issue_plan<V>(
        &self,
        generation: u64,
        account: u64,
        options: O,
        proof: P,
        now: Instant,
        view: impl FnOnce(&DeletePlan<P, O>) -> V,
    ) -> Result<V, Error> {
        let mut store = self
            .store
            .lock()
            .map_err(|_| Error::other("Không đọc được kế hoạch thao tác."))?;
        if store.0 != generation || store.1.is_some() {
            return Err(Error::other("Đã đổi ngữ cảnh xem trước. Hãy quét lại."));
        }
        let plan = DeletePlan {
            id: generation,
            account,
            expires: now + LIFETIME,
            options,
            proof,
        };
        let output = view(&plan);
        store.1 = Some(plan);
        Ok(output)
    }

    pub(super) fn is_current(&self, plan: &DeletePlan<P, O>) -> bool {
        self.store.lock().is_ok_and(|store| store.0 == plan.id)
    }

    pub(super) fn take(
        &self,
        id: &str,
        account: u64,
        confirmation: &str,
        now: Instant,
    ) -> Result<DeletePlan<P, O>, Error> {
        let mut store = self
            .store
            .lock()
            .map_err(|_| Error::other("Không đọc được kế hoạch thao tác."))?;
        let id = id.parse::<u64>().ok();
        let plan = store
            .1
            .as_ref()
            .filter(|plan| Some(plan.id) == id && plan.account == account && plan.expires > now)
            .ok_or_else(|| Error::other("Kế hoạch không còn hiệu lực. Hãy xem trước lại."))?;
        if plan.confirmation() != confirmation {
            return Err(Error::other("Nội dung xác nhận không khớp."));
        }
        store
            .1
            .take()
            .ok_or_else(|| Error::other("Kế hoạch đã được sử dụng."))
    }
}

impl DeleteState<CacheProof> {
    pub(super) fn issue(
        &self,
        generation: u64,
        account: u64,
        options: CacheDeleteOptions,
        proof: CacheProof,
        now: Instant,
    ) -> Result<CachePlanView, Error> {
        self.issue_plan(generation, account, options, proof, now, |plan| {
            CachePlanView {
                id: plan.proof.cache.id.to_string(),
                plan: plan.id.to_string(),
                repository: plan.proof.repository.clone(),
                reference: plan.proof.cache.reference.clone().unwrap_or_default(),
                key: plan.proof.cache.key.clone(),
                bytes: plan.proof.cache.size_in_bytes,
                confirmation: plan.confirmation(),
            }
        })
    }
}

impl<P: DeleteProof, O> DeletePlan<P, O> {
    pub(super) fn confirmation(&self) -> String {
        self.proof.confirmation()
    }

    #[cfg(windows)]
    pub fn audit_id(&self) -> u64 {
        self.id
    }

    pub(super) fn gate(
        &self,
        allowed: impl FnOnce() -> bool,
        cancel: &CancelToken,
    ) -> Result<(), Error> {
        cancel.check()?;
        if !allowed() || Instant::now() >= self.expires {
            return Err(Error::other(
                "Kế hoạch hết hạn, đã bị bỏ hoặc Chế độ an toàn đang bật.",
            ));
        }
        Ok(())
    }
}

impl CachePlan {
    pub fn audit_label(&self) -> String {
        format!(
            "kế hoạch {} tài khoản {} kho {} ID kho {} cache {}",
            self.id,
            self.account,
            self.proof.repository,
            self.proof.repository_id,
            self.proof.cache.id
        )
    }
}

#[derive(Serialize)]
pub struct CacheDeletion {
    pub id: String,
    pub repository: String,
}

pub(super) fn confirm_and_execute(
    plan: &CachePlan,
    cancel: &CancelToken,
    allowed: impl Fn() -> bool,
    check: impl FnOnce() -> Result<CacheProof, Error>,
    delete: impl FnOnce() -> Result<(), Error>,
    verify: impl FnOnce() -> Result<bool, Error>,
) -> Result<CacheDeletion, Error> {
    cancel.check()?;
    if !allowed() {
        return Err(Error::other(
            "Kế hoạch đã bị bỏ hoặc Chế độ an toàn đang bật.",
        ));
    }
    let fresh = check();
    cancel.check()?;
    if fresh? != plan.proof {
        return Err(Error::other(
            "Dữ liệu cache, kho hoặc tài khoản đã thay đổi. Hãy xem trước lại.",
        ));
    }
    plan.gate(allowed, cancel)?;
    delete()?;
    if !matches!(verify(), Ok(true)) {
        return Err(Error::other(
            "GitHub đã nhận lệnh xóa nhưng chưa xác minh cache đã biến mất. Hãy quét lại.",
        ));
    }
    Ok(CacheDeletion {
        id: plan.proof.cache.id.to_string(),
        repository: plan.proof.repository.clone(),
    })
}

pub(super) fn disappeared_branch(
    reference: Option<&str>,
    live_branches: &[String],
) -> Option<String> {
    let branch = reference?.strip_prefix("refs/heads/")?;
    if branch.is_empty()
        || ["main", "master"]
            .iter()
            .any(|protected| branch.eq_ignore_ascii_case(protected))
        || live_branches
            .iter()
            .any(|live| live.eq_ignore_ascii_case(branch))
    {
        return None;
    }
    Some(branch.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn proof() -> CacheProof {
        CacheProof {
            repository_id: 1,
            repository: "owner/tool".into(),
            default_branch: "main".into(),
            token_hash: "fixture".into(),
            cache: serde_json::from_value(serde_json::json!({
                "id": 42, "key": "cache", "ref": "refs/heads/old",
                "size_in_bytes": 10, "created_at": "2025-01-01T00:00:00Z",
                "last_accessed_at": "2025-01-01T00:00:00Z"
            }))
            .unwrap(),
        }
    }

    fn issue(store: &CacheDeleteState, time: Instant) -> CachePlanView {
        store
            .issue(
                store.begin().unwrap(),
                10,
                CacheDeleteOptions {
                    days: 30,
                    keep: 5,
                    pinned: "".into(),
                },
                proof(),
                time,
            )
            .unwrap()
    }

    #[test]
    fn plan_is_account_bound_single_use_and_expiring() {
        let store = CacheDeleteState::default();
        let now = Instant::now();
        let view = issue(&store, now);
        assert!(store.take(&view.plan, 11, &view.confirmation, now).is_err());
        assert!(store.take(&view.plan, 10, "owner/tool 43", now).is_err());
        assert!(
            store
                .take(&view.plan, 10, &view.confirmation, now + LIFETIME)
                .is_err()
        );
        let plan = store.take(&view.plan, 10, &view.confirmation, now).unwrap();
        assert!(store.is_current(&plan));
        store.discard();
        assert!(!store.is_current(&plan));
        assert!(store.take(&view.plan, 10, &view.confirmation, now).is_err());
    }

    #[test]
    fn no_delete_on_dry_run_changed_proof_or_safe_mode() {
        let store = CacheDeleteState::default();
        let now = Instant::now();
        let view = issue(&store, now);
        let plan = store.take(&view.plan, 10, &view.confirmation, now).unwrap();
        assert_eq!(
            (
                plan.options.days,
                plan.options.keep,
                plan.options.pinned.as_str()
            ),
            (30, 5, "")
        );
        assert!(plan.audit_label().contains("cache 42"));
        let cancel = CancelToken::new();
        let count = Cell::new(0);
        let delete = || {
            count.set(count.get() + 1);
            Ok(())
        };
        let mut changed = proof();
        changed.cache.size_in_bytes = Some(11);
        assert!(
            confirm_and_execute(&plan, &cancel, || true, || Ok(changed), delete, || Ok(true))
                .is_err()
        );
        assert!(
            confirm_and_execute(
                &plan,
                &cancel,
                || false,
                || Ok(proof()),
                delete,
                || Ok(true)
            )
            .is_err()
        );
        assert_eq!(count.get(), 0);
        let result =
            confirm_and_execute(&plan, &cancel, || true, || Ok(proof()), delete, || Ok(true))
                .unwrap();
        assert_eq!(result.id, "42");
        assert_eq!(count.get(), 1);
    }

    #[test]
    fn switched_context_invalidates_pending_scan_and_prepared_plan() {
        let store = CacheDeleteState::default();
        let now = Instant::now();
        let first = store.begin().unwrap();
        store.discard();
        let options = CacheDeleteOptions {
            days: 30,
            keep: 5,
            pinned: "".into(),
        };
        assert!(store.issue(first, 10, options, proof(), now).is_err());
        let view = issue(&store, now);
        store.discard();
        assert!(store.take(&view.plan, 10, &view.confirmation, now).is_err());
    }

    #[test]
    fn stops_when_policy_changes_or_confirmation_scan_is_cancelled() {
        let store = CacheDeleteState::default();
        let now = Instant::now();
        let view = issue(&store, now);
        let plan = store.take(&view.plan, 10, &view.confirmation, now).unwrap();
        let cancel = CancelToken::new();
        let writable = Cell::new(true);
        assert!(
            confirm_and_execute(
                &plan,
                &cancel,
                || writable.get(),
                || {
                    writable.set(false);
                    Ok(proof())
                },
                || panic!("DELETE must remain blocked"),
                || Ok(true)
            )
            .is_err()
        );
        assert!(matches!(
            confirm_and_execute(
                &plan,
                &cancel,
                || true,
                || {
                    cancel.cancel();
                    Err(Error::other("scan interrupted"))
                },
                || panic!("DELETE must remain blocked"),
                || Ok(true)
            ),
            Err(Error::Cancelled)
        ));
    }

    #[test]
    fn unverified_removal_is_not_reported_as_success() {
        let store = CacheDeleteState::default();
        let now = Instant::now();
        let view = issue(&store, now);
        let plan = store.take(&view.plan, 10, &view.confirmation, now).unwrap();
        let cancelled = CancelToken::new();
        let count = Cell::new(0);
        let result = confirm_and_execute(
            &plan,
            &cancelled,
            || true,
            || Ok(proof()),
            || {
                count.set(count.get() + 1);
                Ok(())
            },
            || Ok(false),
        );
        assert!(result.is_err());
        assert_eq!(count.get(), 1);
    }

    #[test]
    fn rejects_live_reserved_or_non_branch_refs() {
        assert!(disappeared_branch(Some("refs/heads/main"), &[]).is_none());
        assert!(disappeared_branch(Some("refs/heads/dev"), &["DEV".into()]).is_none());
        assert!(disappeared_branch(Some("refs/pull/1/merge"), &[]).is_none());
        assert_eq!(
            disappeared_branch(Some("refs/heads/dev"), &[]).as_deref(),
            Some("dev")
        );
    }
}
