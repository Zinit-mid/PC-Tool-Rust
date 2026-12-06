//! Bằng chứng dùng để xem xét nhánh và tag.

use serde::Deserialize;

#[cfg(windows)]
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefReviewKind {
    Branch,
    Tag,
}

#[cfg(windows)]
#[derive(serde::Serialize)]
pub struct RefReview {
    pub name: String,
    pub sha: String,
    pub repository: String,
    pub decision: &'static str,
    pub reason: &'static str,
    pub(super) merged: bool,
}

pub(super) fn valid_commit(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[derive(Deserialize)]
pub(super) struct CommitPointer {
    pub sha: String,
}

#[derive(Deserialize)]
pub(super) struct Comparison {
    status: String,
    behind_by: u64,
    merge_base_commit: CommitPointer,
}

pub(super) fn is_ancestor(commit: &str, comparison: &Comparison) -> bool {
    valid_commit(commit)
        && matches!(comparison.status.as_str(), "ahead" | "identical")
        && comparison.behind_by == 0
        && comparison
            .merge_base_commit
            .sha
            .eq_ignore_ascii_case(commit)
}

pub(super) fn protected_name(name: &str) -> bool {
    [
        "main",
        "master",
        "gh-pages",
        "latest",
        "stable",
        "production",
    ]
    .iter()
    .any(|protected| name.eq_ignore_ascii_case(protected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ancestor_proof_requires_matching_merge_base_and_no_divergence() {
        let branch = "a".repeat(40);
        for (status, behind, sha, expected) in [
            ("ahead", 0, branch.clone(), true),
            ("identical", 0, branch.clone(), true),
            ("diverged", 3, branch.clone(), false),
            ("ahead", 0, "b".repeat(40), false),
        ] {
            let comparison = Comparison {
                status: status.into(),
                behind_by: behind,
                merge_base_commit: CommitPointer { sha },
            };
            assert_eq!(is_ancestor(&branch, &comparison), expected);
        }
        assert!(protected_name("MAIN"));
        assert!(!protected_name("feature/main"));
    }
}
