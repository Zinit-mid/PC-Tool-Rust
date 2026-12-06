//! Xóa một Release hoặc một tệp phụ trợ sau khi lưu bản sao và xác minh lại.

use std::{path::Path, time::Instant};

use serde::{Deserialize, Serialize};

use super::super::audit::{self, AuditAction, AuditResult};
use super::super::cache_delete::{CacheDeleteOptions, DeleteProof, DeleteState};
use super::super::release_backup::{AssetMetadata, ReleaseMetadata};
use super::super::release_preview::{
    Release, ReleasePreviewOptions, allows_installer_cleanup, preview,
    protected_release_attachment, safe_auxiliary_asset, safe_release_attachment,
};
use super::super::response::{check_release_classic_scopes, delete_reply};
use super::super::{ReleaseAsset, Repository, parse_pinned};
use super::{backup_release, get, http_status, request, scan_array, valid_repository, with_token};
use crate::framework::{CancelToken, Error};

pub type ReleaseDeleteState = DeleteState<ReleaseProof>;

#[derive(PartialEq)]
pub struct ReleaseProof {
    repository_id: u64,
    repository: String,
    latest: u64,
    release: ReleaseMetadata,
    attachment: Option<AssetSnapshot>,
    release_assets: Vec<AssetMetadata>,
    tag_sha: Option<String>,
    prerelease_keep: usize,
    keep_recent: bool,
    credentials: String,
}

#[derive(PartialEq)]
struct AssetSnapshot {
    id: u64,
    name: String,
    size: u64,
    digest: String,
}

impl DeleteProof for ReleaseProof {
    fn confirmation(&self) -> String {
        if let Some(asset) = &self.attachment {
            format!(
                "{} release-asset {} {}",
                self.repository, self.release.id, asset.id
            )
        } else {
            format!("{} release {}", self.repository, self.release.id)
        }
    }
}

#[derive(Serialize)]
pub struct ReleasePlanView {
    pub plan: String,
    pub confirmation: String,
    tag: String,
    title: Option<String>,
}

#[derive(Serialize)]
pub struct ReleaseDeletion {
    path: String,
}

#[derive(Deserialize)]
struct Id {
    id: u64,
}

pub fn prepare_release_delete(
    state: &ReleaseDeleteState,
    account: u64,
    repository: &str,
    target: (u64, Option<u64>),
    options: ReleasePreviewOptions,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<ReleasePlanView, Error> {
    let generation = state.begin()?;
    cancel.check()?;
    if target.0 == 0
        || target.1 == Some(0)
        || !(1..=3650).contains(&options.days)
        || !(1..=10000).contains(&options.keep_stable)
        || !(1..=10000).contains(&options.keep_prerelease)
        || !valid_repository(repository)
    {
        return Err(Error::other("Tham số xem trước xóa Release không hợp lệ."));
    }
    let proof = with_token(account, |token| {
        inspect(
            account,
            repository,
            TargetCheck {
                release_id: target.0,
                asset_id: target.1,
                after_backup: false,
            },
            &options,
            token,
            progress,
            cancel,
        )
    });
    cancel.check()?;
    let policy = CacheDeleteOptions {
        days: options.days,
        keep: options.keep_stable,
        pinned: options.pinned,
    };
    state.issue_plan(
        generation,
        account,
        policy,
        proof.map_err(Error::other)?,
        Instant::now(),
        |plan| ReleasePlanView {
            plan: plan.audit_id().to_string(),
            confirmation: plan.confirmation(),
            tag: plan.proof.release.tag_name.clone(),
            title: plan
                .proof
                .attachment
                .as_ref()
                .map(|asset| asset.name.clone()),
        },
    )
}

pub fn execute_release_delete(
    state: &ReleaseDeleteState,
    account: u64,
    confirmation: (&str, &str),
    directory: &str,
    allowed: impl Fn() -> bool,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<ReleaseDeletion, Error> {
    let plan = state.take(confirmation.0, account, confirmation.1, Instant::now())?;
    let proof = &plan.proof;
    let repo = &proof.repository;
    let release_id = proof.release.id;
    let asset_id = proof.attachment.as_ref().map(|asset| asset.id);
    let log_id = asset_id.unwrap_or(release_id);
    let bytes = proof
        .attachment
        .as_ref()
        .map(|asset| asset.size)
        .or_else(|| {
            proof
                .release_assets
                .iter()
                .try_fold(0u64, |total, asset| total.checked_add(asset.size))
        });
    let action = if asset_id.is_some() {
        AuditAction::ReleaseAssetDelete
    } else {
        AuditAction::ReleaseDelete
    };
    let options = ReleasePreviewOptions {
        days: plan.options.days,
        keep_stable: plan.options.keep,
        keep_prerelease: proof.prerelease_keep,
        keep_recent: proof.keep_recent,
        pinned: plan.options.pinned.clone(),
    };
    let gate = || plan.gate(|| allowed() && state.is_current(&plan), cancel);
    let result = (|| {
        gate()?;
        let fresh = with_token(account, |token| {
            inspect(
                account,
                repo,
                TargetCheck {
                    release_id,
                    asset_id,
                    after_backup: false,
                },
                &options,
                token,
                progress,
                cancel,
            )
        });
        gate()?;
        if fresh.map_err(Error::other)? != *proof {
            return Err(Error::other(
                "Release hoặc dữ liệu bảo vệ đã thay đổi. Hãy xem trước lại.",
            ));
        }
        let backup = backup_release(account, repo, release_id, directory, progress, cancel)?;
        let expected = proof.attachment.as_ref().map(|asset| AssetMetadata {
            id: asset.id,
            name: asset.name.clone(),
            size: asset.size,
            digest: Some(asset.digest.clone()),
        });
        let verified = super::backup::with_verified_release(
            Path::new(&backup.path),
            (proof.repository_id, release_id, &proof.release.tag_name),
            expected
                .as_ref()
                .map(std::slice::from_ref)
                .unwrap_or(&proof.release_assets),
            asset_id.is_none(),
            cancel,
            || {
                with_token(account, |token| {
                    let fresh = inspect(
                        account,
                        repo,
                        TargetCheck {
                            release_id,
                            asset_id,
                            after_backup: true,
                        },
                        &options,
                        token,
                        progress,
                        cancel,
                    )?;
                    gate().map_err(|error| error.to_string())?;
                    if fresh != *proof {
                        return Err(
                            "Release hoặc dữ liệu bảo vệ đã thay đổi. Hãy xem trước lại.".into(),
                        );
                    }
                    audit::record(
                        action,
                        AuditResult::Started,
                        account,
                        repo,
                        log_id,
                        Some(plan.audit_id()),
                        bytes,
                    );
                    let base = format!("https://api.github.com/repos/{repo}");
                    let endpoint = if let Some(asset_id) = asset_id {
                        format!("{base}/releases/assets/{asset_id}")
                    } else {
                        format!("{base}/releases/{release_id}")
                    };
                    delete_reply(
                        &request("DELETE", &endpoint, token).map_err(
                            |_| "Mất phản hồi DELETE. Hãy quét lại, không gửi lệnh lần nữa.",
                        )?,
                        "bản phát hành",
                        "Contents",
                    )?;
                    let current =
                        super::actions_delete::authorized_scope(account, repo, &base, token)?;
                    if current.id != proof.repository_id
                        || http_status(&request("GET", &endpoint, token)?) != Some(404)
                    {
                        return Err("Đã gửi DELETE nhưng chưa xác minh được kết quả.".into());
                    }
                    if let Some(asset_id) = asset_id {
                        let suffix = format!("releases/{release_id}/assets");
                        let assets = scan_array(
                            &format!("{base}/{suffix}"),
                            &suffix,
                            "tệp phát hành",
                            token,
                            progress,
                            cancel,
                            |asset: &Id| asset.id,
                        )?;
                        if assets.iter().any(|asset| asset.id == asset_id) {
                            return Err("Tệp vẫn xuất hiện trong danh sách Release.".into());
                        }
                    } else {
                        let tag = tag_sha(&base, &proof.release.tag_name, token)?;
                        if Some(tag) != proof.tag_sha {
                            return Err(
                                "Release đã bị xóa nhưng chưa xác minh được tag Git.".into()
                            );
                        }
                    }
                    Ok(())
                })
                .map_err(Error::other)
            },
        );
        match verified {
            Ok(()) => Ok(ReleaseDeletion { path: backup.path }),
            Err(Error::Cancelled) => Err(Error::Cancelled),
            Err(error) => Err(Error::other(format!("{error}. Bản sao ở {}", backup.path))),
        }
    })();
    audit::record(
        action,
        audit::operation_result(&result),
        account,
        repo,
        log_id,
        Some(plan.audit_id()),
        bytes,
    );
    result
}

struct TargetCheck {
    release_id: u64,
    asset_id: Option<u64>,
    after_backup: bool,
}

fn inspect(
    account: u64,
    repository: &str,
    target: TargetCheck,
    options: &ReleasePreviewOptions,
    token: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<ReleaseProof, String> {
    let TargetCheck {
        release_id: id,
        asset_id,
        after_backup,
    } = target;
    let base = format!("https://api.github.com/repos/{repository}");
    let repo: Repository = super::actions_delete::authorized_scope_checked(
        account,
        repository,
        &base,
        token,
        |repo, scopes| check_release_classic_scopes(token, scopes, repo.private),
    )?;
    let latest = decode::<Id>(&get(&format!("{base}/releases/latest"), token)?.body)?.id;
    let releases = scan_array(
        &format!("{base}/releases"),
        "releases",
        "bản phát hành",
        token,
        progress,
        cancel,
        |release: &Release| release.id,
    )?;
    let pinned = parse_pinned(&options.pinned)?;
    if asset_id.is_some_and(|id| pinned.contains(&id)) {
        return Err("Tệp được ghim nên phải giữ.".into());
    }
    let cutoff = crate::hardware::unix_now() - i64::from(options.days) * 86_400;
    if !preview(&repo, options, cutoff, Some(latest), &pinned, releases).allows_review(id) {
        return Err("Release thuộc diện bảo vệ hoặc chưa xác minh được quy tắc giữ.".into());
    }
    let direct: ReleaseMetadata = decode(&get(&format!("{base}/releases/{id}"), token)?.body)?;
    if direct.id != id || direct.draft || id == latest {
        return Err("Release đã thay đổi hoặc thuộc diện bảo vệ.".into());
    }
    let suffix = format!("releases/{id}/assets");
    let assets = scan_array(
        &format!("{base}/{suffix}"),
        &suffix,
        "tệp phát hành",
        token,
        progress,
        cancel,
        |asset: &ReleaseAsset| asset.id,
    )?;
    let installer_cleanup = asset_id.is_none() && allows_installer_cleanup(options);
    if assets
        .iter()
        .any(|asset| protected_release_attachment(&asset.name, installer_cleanup))
    {
        return Err("Release có tệp phải giữ theo quy tắc bảo vệ bản phát hành.".into());
    }
    let mut release_assets = Vec::new();
    let (attachment, tag_sha) = if let Some(asset_id) = asset_id {
        let asset = assets
            .iter()
            .find(|asset| asset.id == asset_id)
            .ok_or("Tệp không có trong Release này.")?;
        // Bản tải sao lưu của chính kế hoạch có thể tăng bộ đếm thêm một.
        let permitted_downloads = asset
            .download_count
            .filter(|count| *count <= u64::from(after_backup))
            .map(|_| 0);
        if !safe_auxiliary_asset(&asset.name, permitted_downloads) {
            return Err("Chỉ được chọn tệp log hoặc văn bản phụ trợ chưa có lượt tải.".into());
        }
        let detail: AssetMetadata =
            decode(&get(&format!("{base}/releases/assets/{asset_id}"), token)?.body)?;
        if detail.id != asset_id || detail.name != asset.name || asset.size != Some(detail.size) {
            return Err("Metadata tệp đã thay đổi. Hãy xem trước lại.".into());
        }
        let digest = detail
            .digest
            .as_deref()
            .and_then(crate::update::parse_sha256)
            .ok_or("GitHub chưa cung cấp SHA-256 của tệp.")?;
        (
            Some(AssetSnapshot {
                id: detail.id,
                name: detail.name,
                size: detail.size,
                digest,
            }),
            None,
        )
    } else {
        for asset in assets {
            if !safe_release_attachment(&asset, after_backup, installer_cleanup) {
                return Err(
                    "Release có tệp chưa đủ điều kiện sao lưu và xóa theo quy tắc của kho.".into(),
                );
            }
            release_assets.push(AssetMetadata {
                id: asset.id,
                name: asset.name,
                size: asset.size.ok_or("Thiếu kích thước tệp.")?,
                digest: asset
                    .digest
                    .as_deref()
                    .and_then(crate::update::parse_sha256),
            });
        }
        release_assets.sort_by_key(|asset| asset.id);
        (None, Some(tag_sha(&base, &direct.tag_name, token)?))
    };
    if decode::<Id>(&get(&format!("{base}/releases/latest"), token)?.body)?.id != latest {
        return Err("Bản Latest thay đổi trong lúc quét. Hãy xem trước lại.".into());
    }
    Ok(ReleaseProof {
        repository_id: repo.id,
        repository: repo.full_name,
        latest,
        release: direct,
        attachment,
        release_assets,
        tag_sha,
        prerelease_keep: options.keep_prerelease,
        keep_recent: options.keep_recent,
        credentials: crate::sha256::hex_of_bytes(token.as_bytes()),
    })
}

fn tag_sha(base: &str, tag: &str, token: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Ref {
        #[serde(rename = "ref")]
        name: String,
        object: RefObject,
    }
    #[derive(Deserialize)]
    struct RefObject {
        sha: String,
    }
    let encoded = super::super::package_segment(tag).ok_or("Tag không hợp lệ.")?;
    let reference: Ref = decode(&get(&format!("{base}/git/ref/tags/{encoded}"), token)?.body)?;
    if reference.name != format!("refs/tags/{tag}")
        || !matches!(reference.object.sha.len(), 40 | 64)
        || !reference
            .object
            .sha
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("GitHub chưa xác minh chính xác tag của Release.".into());
    }
    Ok(reference.object.sha)
}

fn decode<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, String> {
    serde_json::from_str(body)
        .map_err(|_| "GitHub trả dữ liệu xác minh Release không hợp lệ.".into())
}
