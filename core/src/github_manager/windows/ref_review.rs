//! Đọc bằng chứng cho một ref, không đổi ref trên GitHub.

use serde::Deserialize;

use super::super::ref_review::{
    CommitPointer, Comparison, RefReview, RefReviewKind, is_ancestor, protected_name, valid_commit,
};
use super::super::release_preview::Release;
use super::super::{Repository, package_segment};
use super::{get, scan_array, valid_repository, with_token};
use crate::framework::{CancelToken, Error};

#[derive(Deserialize)]
struct Branch {
    name: String,
    protected: bool,
    commit: CommitPointer,
}

#[derive(Deserialize)]
struct Tag {
    #[serde(rename = "ref")]
    reference: String,
    object: TagObject,
}

#[derive(Deserialize)]
struct TagObject {
    sha: String,
    #[serde(rename = "type")]
    kind: String,
}

pub fn review_ref(
    account: u64,
    repository: &str,
    kind: RefReviewKind,
    name: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<RefReview, Error> {
    if !valid_repository(repository) {
        return Err(Error::other("Tên kho không hợp lệ."));
    }
    let encoded =
        package_segment(name).ok_or_else(|| Error::other("Tên nhánh hoặc tag không hợp lệ."))?;
    cancel.check()?;
    let checked = with_token(account, |token| {
        let base = format!("https://api.github.com/repos/{repository}");
        let repo: Repository = decode(&get(&base, token)?.body)?;
        if !repo.full_name.eq_ignore_ascii_case(repository) {
            return Err("Kho đã đổi vị trí. Hãy tải lại danh sách kho.".into());
        }
        progress("Đang đối chiếu ref, trạng thái bảo vệ và dữ liệu GitHub…");
        match kind {
            RefReviewKind::Branch => review_branch(&repo, &base, name, &encoded, token, cancel),
            RefReviewKind::Tag => tag(&repo, &base, name, &encoded, token, progress, cancel),
        }
    });
    cancel.check()?;
    checked.map_err(Error::other)
}

pub(super) fn review_branch(
    repo: &Repository,
    base: &str,
    name: &str,
    encoded: &str,
    token: &str,
    cancel: &CancelToken,
) -> Result<RefReview, String> {
    let item: Branch = decode(&get(&format!("{base}/branches/{encoded}"), token)?.body)?;
    if item.name != name || !valid_commit(&item.commit.sha) {
        return Err("GitHub chưa xác minh chính xác nhánh đã chọn.".into());
    }
    let sha = &item.commit.sha;
    let hold = |reason| Ok(report(repo, name, sha, "Giữ", reason));
    if repo.archived
        || repo.default_branch.is_empty()
        || name.eq_ignore_ascii_case(&repo.default_branch)
        || item.protected
        || protected_name(name)
    {
        return hold("Kho đã lưu trữ, nhánh mặc định hoặc nhánh có bảo vệ.");
    }
    cancel.check().map_err(|error| error.to_string())?;
    if has_items(&format!("{base}/rules/branches/{encoded}"), token)? {
        return hold("GitHub trả quy tắc đang áp dụng cho nhánh.");
    }
    let owner = repo
        .full_name
        .split_once('/')
        .ok_or("Kho không có tên chủ sở hữu.")?
        .0;
    let head = package_segment(&format!("{owner}:{name}")).ok_or("Tên nhánh PR không hợp lệ.")?;
    cancel.check().map_err(|error| error.to_string())?;
    if has_items(
        &format!("{base}/pulls?state=open&head={head}&per_page=1"),
        token,
    )? || has_items(
        &format!("{base}/pulls?state=open&base={encoded}&per_page=1"),
        token,
    )? {
        return hold("Nhánh đang được dùng trong pull request mở.");
    }
    if has_deployment(base, encoded, sha, token)? {
        return hold("Có deployment tham chiếu nhánh hoặc commit.");
    }
    cancel.check().map_err(|error| error.to_string())?;
    let default_name =
        package_segment(&repo.default_branch).ok_or("Tên nhánh mặc định không hợp lệ.")?;
    let default: Branch = decode(&get(&format!("{base}/branches/{default_name}"), token)?.body)?;
    if default.name != repo.default_branch || !valid_commit(&default.commit.sha) {
        return hold("Chưa xác minh được commit của nhánh mặc định.");
    }
    let comparison: Comparison = decode(
        &get(
            &format!("{base}/compare/{}...{}?per_page=1", sha, default.commit.sha),
            token,
        )?
        .body,
    )?;
    if is_ancestor(sha, &comparison) {
        let mut reviewed = report(
            repo,
            name,
            sha,
            "Đã xác minh đã merge",
            "Commit đầu nhánh nằm trong lịch sử nhánh mặc định. Kiểm tra lại trước khi thay đổi ref.",
        );
        reviewed.merged = true;
        Ok(reviewed)
    } else {
        hold("Chưa chứng minh commit đầu nhánh đã merge. Squash hoặc rebase cần bằng chứng riêng.")
    }
}

fn tag(
    repo: &Repository,
    base: &str,
    name: &str,
    encoded: &str,
    token: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<RefReview, String> {
    let item: Tag = decode(&get(&format!("{base}/git/ref/tags/{encoded}"), token)?.body)?;
    if item.reference != format!("refs/tags/{name}") || !valid_commit(&item.object.sha) {
        return Err("GitHub chưa xác minh chính xác tag đã chọn.".into());
    }
    let sha = &item.object.sha;
    let hold = |reason| Ok(report(repo, name, sha, "Giữ", reason));
    if repo.archived || repo.id == 1475623873 || protected_name(name) {
        return hold("Kho đã lưu trữ hoặc tag/kho thuộc diện bảo vệ.");
    }
    let releases = scan_array(
        &format!("{base}/releases"),
        "releases",
        "bản phát hành",
        token,
        progress,
        cancel,
        |release: &Release| release.id,
    )?;
    if releases.iter().any(|release| release.tag_name == name) {
        return hold("Tag liên kết với một GitHub Release.");
    }
    if item.object.kind != "commit" {
        return hold("Tag chú thích hoặc đối tượng khác cần kiểm tra thêm commit đích.");
    }
    if has_deployment(base, encoded, sha, token)? {
        return hold("Có deployment tham chiếu tag hoặc commit.");
    }
    Ok(report(
        repo,
        name,
        sha,
        "Cần xem xét",
        "Chưa thấy Release hay deployment. Cần xác minh updater, bản quay lui và tham chiếu ngoài kho.",
    ))
}

fn has_deployment(base: &str, name: &str, sha: &str, token: &str) -> Result<bool, String> {
    Ok(
        has_items(&format!("{base}/deployments?ref={name}&per_page=1"), token)?
            || has_items(&format!("{base}/deployments?sha={sha}&per_page=1"), token)?,
    )
}

fn has_items(url: &str, token: &str) -> Result<bool, String> {
    let items: Vec<serde_json::Value> = decode(&get(url, token)?.body)?;
    Ok(!items.is_empty())
}

fn decode<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, String> {
    serde_json::from_str(body).map_err(|_| "GitHub trả dữ liệu kiểm tra ref không hợp lệ.".into())
}

fn report(
    repo: &Repository,
    name: &str,
    sha: &str,
    decision: &'static str,
    reason: &'static str,
) -> RefReview {
    RefReview {
        name: name.to_owned(),
        sha: sha.to_owned(),
        repository: repo.full_name.clone(),
        decision,
        reason,
        merged: false,
    }
}
