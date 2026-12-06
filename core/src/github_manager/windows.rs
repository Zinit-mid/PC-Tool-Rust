mod schedule;
pub use schedule::OverviewScheduler;

mod overview;
pub use overview::repositories_overview;

mod branch_delete;
pub use branch_delete::{
    BranchDeleteState, BranchDeletion, BranchPlanView, execute_branch_delete, prepare_branch_delete,
};

mod repo_archive;
pub use repo_archive::{apply_repo_archive, prepare_repo_archive};

mod ref_review;
pub use ref_review::review_ref;

mod release_delete;
pub use release_delete::{
    ReleaseDeleteState, ReleaseDeletion, ReleasePlanView, execute_release_delete,
    prepare_release_delete,
};

mod actions_delete;
pub use actions_delete::{
    ArtifactDeleteState, ArtifactDeletion, ArtifactPlanView, WorkflowDeleteState,
    execute_artifact_delete, execute_workflow_delete, prepare_artifact_delete,
    prepare_workflow_delete,
};

mod audit_export;
pub use audit_export::export_audit;

mod cache_delete;
pub use cache_delete::{execute_cache_delete, prepare_cache_delete};

mod backup;
pub use backup::{
    backup_artifact, backup_release, backup_workflow_run, recover_release_backup,
    verify_release_backup,
};

use super::response::{Response, parse_http};
use super::{
    Account, InventoryKind, InventoryPage, InventoryRow, REPOSITORIES, RepositoryPage, next_page,
    valid_token,
};
use std::ffi::c_void;
use std::io::Write;
use std::os::windows::{ffi::OsStringExt, process::CommandExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::Mutex;

const PREFIX: &str = "PCTool/GitHub/";
const CRED_TYPE_GENERIC: u32 = 1;
const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;
const ERROR_NOT_FOUND: i32 = 1168;
static REQUEST: Mutex<()> = Mutex::new(());

#[repr(C)]
struct Credential {
    flags: u32,
    kind: u32,
    target: *const u16,
    comment: *const u16,
    last_written: [u32; 2],
    blob_size: u32,
    blob: *const u8,
    persist: u32,
    attribute_count: u32,
    attributes: *const c_void,
    target_alias: *const u16,
    user_name: *const u16,
}

#[link(name = "Advapi32")]
unsafe extern "system" {
    fn CredWriteW(credential: *const Credential, flags: u32) -> i32;
    fn CredReadW(target: *const u16, kind: u32, flags: u32, out: *mut *mut Credential) -> i32;
    fn CredEnumerateW(
        filter: *const u16,
        flags: u32,
        count: *mut u32,
        out: *mut *mut *mut Credential,
    ) -> i32;
    fn CredDeleteW(target: *const u16, kind: u32, flags: u32) -> i32;
    fn CredFree(buffer: *mut c_void);
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
}

fn system_curl() -> Result<PathBuf, String> {
    let mut path = vec![0u16; 32768];
    // Windows trả số ký tự đã ghi, không tính ký tự kết thúc NUL khi thành công.
    let length = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    if length == 0 || length >= path.len() {
        return Err("Không tìm được thư mục hệ thống Windows.".into());
    }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&path[..length])).join("curl.exe"))
}

struct CredentialBuffer(*mut c_void);

impl Drop for CredentialBuffer {
    fn drop(&mut self) {
        // Windows cấp phát và yêu cầu giải phóng toàn bộ kết quả bằng CredFree.
        unsafe { CredFree(self.0) };
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn credential_error(action: &str, error: std::io::Error) -> String {
    format!("Không thể {action} trong Windows Credential Manager ({error}).")
}

pub fn accounts() -> Result<Vec<Account>, String> {
    let filter = wide(&format!("{PREFIX}*"));
    let mut count = 0;
    let mut result: *mut *mut Credential = null_mut();
    // Các con trỏ được Windows điền và hợp lệ cho đến khi CredFree.
    if unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut result) } == 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_NOT_FOUND) {
            return Ok(Vec::new());
        }
        return Err(credential_error("đọc tài khoản", error));
    }
    if result.is_null() {
        return Ok(Vec::new());
    }
    let _buffer = CredentialBuffer(result.cast());
    let mut accounts = Vec::new();
    for &ptr in unsafe { std::slice::from_raw_parts(result, count as usize) } {
        let record = unsafe { &*ptr };
        if record.kind != CRED_TYPE_GENERIC || record.user_name.is_null() {
            continue;
        }
        let mut length = 0;
        // UserName là chuỗi UTF-16 kết thúc bằng NUL do Windows cấp phát.
        while unsafe { *record.user_name.add(length) } != 0 {
            length += 1;
        }
        let label = String::from_utf16_lossy(unsafe {
            std::slice::from_raw_parts(record.user_name, length)
        });
        if let Some((id, login)) = label.split_once(':') {
            if let Ok(id) = id.parse() {
                accounts.push(Account {
                    id,
                    login: login.to_owned(),
                });
            }
        }
    }
    accounts.sort_by(|a, b| a.login.cmp(&b.login));
    Ok(accounts)
}

pub fn connect(token: &str) -> Result<Account, String> {
    let account: Account = serde_json::from_str(&get("https://api.github.com/user", token)?.body)
        .map_err(|_| "GitHub trả về thông tin tài khoản không hợp lệ.")?;
    let target = wide(&format!("{PREFIX}{}", account.id));
    let username = wide(&format!("{}:{}", account.id, account.login));
    let record = Credential {
        flags: 0,
        kind: CRED_TYPE_GENERIC,
        target: target.as_ptr(),
        comment: null(),
        last_written: [0; 2],
        blob_size: token.len() as u32,
        blob: token.as_ptr(),
        persist: CRED_PERSIST_LOCAL_MACHINE,
        attribute_count: 0,
        attributes: null(),
        target_alias: null(),
        user_name: username.as_ptr(),
    };
    // Các vùng nhớ đích, tên và token sống suốt lời gọi đồng bộ.
    if unsafe { CredWriteW(&record, 0) } == 0 {
        return Err(credential_error(
            "lưu token",
            std::io::Error::last_os_error(),
        ));
    }
    Ok(account)
}

pub fn check_account(account: u64) -> Result<super::AccountStatus, String> {
    with_token(account, |token| {
        let response = get("https://api.github.com/user", token)?;
        let profile: Account = serde_json::from_str(&response.body)
            .map_err(|_| "GitHub trả về thông tin tài khoản không hợp lệ.")?;
        if profile.id != account {
            return Err("Token đã lưu thuộc tài khoản GitHub khác.".into());
        }
        Ok(super::AccountStatus {
            login: profile.login,
            expires_at: response
                .header("github-authentication-token-expiration")
                .map(str::to_owned),
            scopes: response.header("x-oauth-scopes").map(str::to_owned),
            remaining: response
                .header("x-ratelimit-remaining")
                .and_then(|value| value.parse().ok()),
            reset: response
                .header("x-ratelimit-reset")
                .and_then(|value| value.parse().ok()),
        })
    })
}

pub fn disconnect(account: u64) -> Result<(), String> {
    let target = wide(&format!("{PREFIX}{account}"));
    if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        return Err(credential_error(
            "xóa token",
            std::io::Error::last_os_error(),
        ));
    }
    Ok(())
}

pub fn list_repositories(account: u64, page: u32) -> Result<RepositoryPage, String> {
    if page == 0 {
        return Err("Số trang không hợp lệ.".into());
    }
    with_token(account, |token| {
        let response = get(&format!("{REPOSITORIES}&page={page}"), token)?;
        Ok(RepositoryPage {
            repositories: serde_json::from_str(&response.body)
                .map_err(|_| "GitHub trả về danh sách kho mã không hợp lệ.")?,
            next: next_page(
                response.header("link").unwrap_or_default(),
                "https://api.github.com/user/repos",
                page,
            ),
            remaining: response
                .header("x-ratelimit-remaining")
                .and_then(|v| v.parse().ok()),
            reset: response
                .header("x-ratelimit-reset")
                .and_then(|v| v.parse().ok()),
        })
    })
}

fn with_token<T>(
    account: u64,
    action: impl FnOnce(&str) -> Result<T, String>,
) -> Result<T, String> {
    let target = wide(&format!("{PREFIX}{account}"));
    let mut result = null_mut();
    if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut result) } == 0 {
        return Err(credential_error(
            "đọc token",
            std::io::Error::last_os_error(),
        ));
    }
    if result.is_null() {
        return Err("Không đọc được mục Credential Manager.".into());
    }
    let _buffer = CredentialBuffer(result.cast());
    let record = unsafe { &*result };
    if record.blob.is_null() || record.blob_size == 0 {
        return Err("Token đã lưu không hợp lệ.".into());
    }
    let bytes = unsafe { std::slice::from_raw_parts(record.blob, record.blob_size as usize) };
    let token = std::str::from_utf8(bytes).map_err(|_| "Token đã lưu không hợp lệ.")?;
    action(token)
}

fn valid_segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && !matches!(value, "." | "..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

pub fn list_packages(
    account: u64,
    organization: Option<&str>,
    kind: super::PackageType,
    package: Option<&str>,
    page: u32,
) -> Result<super::PackagePage, String> {
    if page == 0 || organization.is_some_and(|org| !valid_segment(org)) {
        return Err("Tên tổ chức hoặc số trang không hợp lệ.".into());
    }
    let scope = organization.map_or_else(|| "user".into(), |org| format!("orgs/{org}"));
    let kind = kind.api_name();
    let base = format!("https://api.github.com/{scope}/packages");
    let (path, query) = match package {
        Some(name) => {
            let name = super::package_segment(name).ok_or("Tên package không hợp lệ.")?;
            (
                format!("{base}/{kind}/{name}/versions"),
                format!("per_page=100&page={page}"),
            )
        }
        None => (
            base,
            format!("package_type={kind}&per_page=100&page={page}"),
        ),
    };
    with_token(account, |token| {
        let response = get(&format!("{path}?{query}"), token)?;
        let items: Vec<serde_json::Value> = serde_json::from_str(&response.body)
            .map_err(|_| "GitHub trả về danh sách package không hợp lệ.")?;
        let entries = items
            .iter()
            .map(|item| {
                let text = |key: &str| item[key].as_str().map(str::to_owned);
                let tags = item
                    .pointer("/metadata/container/tags")
                    .and_then(|value| value.as_array());
                let detail = match tags {
                    Some(tags) if tags.is_empty() => Some("Không có tag".into()),
                    Some(tags) => Some(
                        tags.iter()
                            .filter_map(|tag| tag.as_str())
                            .collect::<Vec<_>>()
                            .join(", "),
                    ),
                    None => text("visibility").map(|scope| match scope.as_str() {
                        "public" => "Công khai".into(),
                        "private" => "Riêng tư".into(),
                        "internal" => "Nội bộ".into(),
                        _ => scope,
                    }),
                };
                Ok(super::PackageEntry {
                    id: item["id"].as_u64().ok_or("Thiếu ID package.")?.to_string(),
                    name: text("name").ok_or("Thiếu tên package.")?,
                    created_at: text("created_at"),
                    detail,
                    repository: item
                        .pointer("/repository/full_name")
                        .and_then(|value| value.as_str())
                        .map(str::to_owned),
                })
            })
            .collect::<Result<Vec<_>, &str>>()?;
        Ok(super::PackagePage {
            entries,
            next: next_page(response.header("link").unwrap_or_default(), &path, page),
            remaining: response
                .header("x-ratelimit-remaining")
                .and_then(|value| value.parse().ok()),
        })
    })
}

fn scan_pages<T>(
    base: &str,
    endpoint: &str,
    envelope: &str,
    token: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &crate::framework::CancelToken,
    id: impl Fn(&T) -> u64,
) -> Result<Vec<T>, String>
where
    T: serde::de::DeserializeOwned,
{
    let path = format!("{base}/{endpoint}");
    let mut page = 1;
    let mut scan = super::preview_scan::PreviewScan::default();
    while !cancel.is_cancelled() {
        let label = match endpoint {
            "actions/runs" => "lượt chạy",
            "actions/artifacts" => "artifacts",
            _ => "cache",
        };
        progress(&format!("Đang đọc {label}, trang {page}…"));
        let response = get(&format!("{path}?per_page=100&page={page}"), token)?;
        let mut body: serde_json::Value = serde_json::from_str(&response.body)
            .map_err(|_| "GitHub trả về dữ liệu xem trước không hợp lệ.")?;
        let count = body["total_count"]
            .as_u64()
            .ok_or("GitHub không trả số mục.")?;
        let batch: Vec<T> = serde_json::from_value(body[envelope].take())
            .map_err(|_| "GitHub trả về danh sách xem trước không hợp lệ.")?;
        let next = inventory_next(response.header("link"), &path, endpoint, page);
        match scan.append(count, batch, next, &id)? {
            Some(next) => page = next,
            None => return Ok(scan.finish()),
        }
    }
    Err("Đã dừng theo yêu cầu.".into())
}

fn read_preview<T>(
    account: u64,
    repository: &str,
    days: u16,
    keep: usize,
    cancel: &crate::framework::CancelToken,
    read: impl FnOnce(&str, &str, super::Repository, i64) -> Result<T, String>,
) -> Result<T, crate::framework::Error> {
    use crate::framework::Error;
    if !(1..=3650).contains(&days) || !(1..=10000).contains(&keep) || !valid_repository(repository)
    {
        return Err(Error::other(
            "Kho mã, số ngày hoặc số mục cần giữ không hợp lệ.",
        ));
    }
    cancel.check()?;
    let base = format!("https://api.github.com/repos/{repository}");
    let cutoff = crate::hardware::unix_now() - i64::from(days) * 86_400;
    let result = with_token(account, |token| {
        let repo: super::Repository = serde_json::from_str(&get(&base, token)?.body)
            .map_err(|_| "Thiếu thông tin kho mã.")?;
        read(&base, token, repo, cutoff)
    });
    cancel.check()?;
    result.map_err(Error::other)
}

pub fn preview_caches(
    account: u64,
    repository: &str,
    days: u16,
    keep: usize,
    pinned: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &crate::framework::CancelToken,
) -> Result<super::cache_preview::CachePreview, crate::framework::Error> {
    use super::cache_preview::{self, Cache};
    let pinned = super::parse_pinned(pinned).map_err(crate::framework::Error::other)?;
    read_preview(
        account,
        repository,
        days,
        keep,
        cancel,
        |base, token, repo, cutoff| {
            let caches = scan_pages(
                base,
                "actions/caches",
                "actions_caches",
                token,
                progress,
                cancel,
                |cache: &Cache| cache.id,
            )?;
            Ok(cache_preview::preview(
                repo.full_name,
                &repo.default_branch,
                repo.archived,
                keep,
                cutoff,
                caches,
                &pinned,
            ))
        },
    )
}

#[derive(serde::Deserialize)]
pub struct ActionsPreviewOptions {
    pub kind: super::ActionsPreviewKind,
    pub days: u16,
    pub keep: usize,
    pub pinned: String,
}

pub fn preview_actions(
    account: u64,
    repository: &str,
    options: ActionsPreviewOptions,
    progress: &mut dyn FnMut(&str),
    cancel: &crate::framework::CancelToken,
) -> Result<super::ActionsPreview, crate::framework::Error> {
    use super::actions_preview::{self, ActionsPreviewKind, Artifact, Run};
    let pinned = super::parse_pinned(&options.pinned).map_err(crate::framework::Error::other)?;
    read_preview(
        account,
        repository,
        if matches!(options.kind, ActionsPreviewKind::Artifacts) {
            options.days.max(1)
        } else {
            options.days
        },
        options.keep,
        cancel,
        |base, token, repo, cutoff| {
            let runs = scan_pages(
                base,
                "actions/runs",
                "workflow_runs",
                token,
                progress,
                cancel,
                |run: &Run| run.id,
            )?;
            Ok(match options.kind {
                ActionsPreviewKind::Runs => {
                    actions_preview::runs(&repo, options.keep, cutoff, &pinned, runs)
                }
                ActionsPreviewKind::Artifacts => {
                    let artifacts = scan_pages(
                        base,
                        "actions/artifacts",
                        "artifacts",
                        token,
                        progress,
                        cancel,
                        |asset: &Artifact| asset.id,
                    )?;
                    actions_preview::artifacts(
                        &repo,
                        options.keep,
                        if options.days == 0 { i64::MAX } else { cutoff },
                        &pinned,
                        runs,
                        artifacts,
                    )
                }
            })
        },
    )
}

pub fn preview_releases(
    account: u64,
    repository: &str,
    options: super::ReleasePreviewOptions,
    progress: &mut dyn FnMut(&str),
    cancel: &crate::framework::CancelToken,
) -> Result<super::ReleasePreview, crate::framework::Error> {
    use super::release_preview::{self, Release};
    use crate::framework::Error;

    let pinned = super::parse_pinned(&options.pinned).map_err(Error::other)?;
    if !(1..=10000).contains(&options.keep_prerelease) {
        return Err(Error::other("Số bản thử nghiệm cần giữ không hợp lệ."));
    }
    read_preview(
        account,
        repository,
        options.days,
        options.keep_stable,
        cancel,
        |base, token, repo, cutoff| {
            let endpoint = format!("{base}/releases");
            let latest_url = format!("{endpoint}/latest");
            let latest_release = || -> Option<u64> {
                let response = get(&latest_url, token).ok()?;
                let release: serde_json::Value = serde_json::from_str(&response.body).ok()?;
                release["id"].as_u64()
            };
            let before = latest_release();
            let releases = scan_array(
                &endpoint,
                "releases",
                "bản phát hành",
                token,
                progress,
                cancel,
                |release: &Release| release.id,
            )?;
            let latest = before.filter(|_| !cancel.is_cancelled() && latest_release() == before);
            Ok(release_preview::preview(
                &repo, &options, cutoff, latest, &pinned, releases,
            ))
        },
    )
}

fn scan_array<T: serde::de::DeserializeOwned, K: Eq + std::hash::Hash>(
    path: &str,
    suffix: &str,
    label: &str,
    token: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &crate::framework::CancelToken,
    id: impl Fn(&T) -> K,
) -> Result<Vec<T>, String> {
    let mut entries = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut page = 1;
    while !cancel.is_cancelled() {
        progress(&format!("Đang đọc {label}, trang {page}…"));
        let response = get(&format!("{path}?per_page=100&page={page}"), token)?;
        let batch: Vec<T> = serde_json::from_str(&response.body)
            .map_err(|_| format!("GitHub trả về danh sách {label} không hợp lệ."))?;
        if batch.iter().any(|item| !seen.insert(id(item))) {
            return Err(format!(
                "Danh sách {label} đã thay đổi trong lúc quét. Hãy quét lại."
            ));
        }
        let link = response.header("link");
        let following = inventory_next(link, path, suffix, page);
        if following.is_some_and(|next| next > 100 || batch.is_empty()) || batch.len() > 100 {
            return Err(format!("Không đọc được đủ các trang của {label}."));
        }
        entries.extend(batch);
        match following {
            Some(next) => page = next,
            None if link.is_some_and(|header| {
                header
                    .split(';')
                    .any(|part| part.trim_start().starts_with(r#"rel="next""#))
            }) =>
            {
                return Err(format!(
                    "GitHub trả liên kết phân trang {label} không hợp lệ."
                ));
            }
            None => return Ok(entries),
        }
    }
    Err("Đã dừng theo yêu cầu.".into())
}

pub fn preview_packages(
    account: u64,
    options: super::PackagePreviewOptions,
    progress: &mut dyn FnMut(&str),
    cancel: &crate::framework::CancelToken,
) -> Result<super::PackagePreview, crate::framework::Error> {
    use super::package_preview::{self, PackageVersion};
    use crate::framework::Error;
    cancel.check()?;
    if !(1..=10000).contains(&options.keep)
        || options
            .organization
            .as_deref()
            .is_some_and(|org| !valid_segment(org))
    {
        return Err(Error::other(
            "Tên tổ chức hoặc số bản cần giữ không hợp lệ.",
        ));
    }
    let pinned = super::parse_pinned(&options.pinned).map_err(Error::other)?;
    let scope = options
        .organization
        .as_ref()
        .map_or_else(|| "user".into(), |org| format!("orgs/{org}"));
    let encoded = super::package_segment(&options.package)
        .ok_or_else(|| Error::other("Tên package không hợp lệ."))?;
    let endpoint = format!(
        "https://api.github.com/{scope}/packages/{}/{encoded}/versions",
        options.kind.api_name()
    );
    let result = with_token(account, |token| {
        scan_array(
            &endpoint,
            "versions",
            "phiên bản package",
            token,
            progress,
            cancel,
            |version: &PackageVersion| version.id,
        )
    });
    cancel.check()?;
    Ok(package_preview::preview(
        &options,
        &pinned,
        result.map_err(Error::other)?,
    ))
}

fn valid_repository(repository: &str) -> bool {
    repository
        .split_once('/')
        .is_some_and(|(owner, repo)| valid_segment(owner) && valid_segment(repo))
}

pub fn inventory(
    account: u64,
    repository: &str,
    kind: InventoryKind,
    page: u32,
) -> Result<InventoryPage, String> {
    if page == 0 || !valid_repository(repository) {
        return Err("Kho mã hoặc số trang không hợp lệ.".into());
    }
    let (endpoint, envelope, name, size, date, detail) = match kind {
        InventoryKind::Artifacts => (
            "actions/artifacts",
            "artifacts",
            "name",
            "size_in_bytes",
            "created_at",
            "expires_at",
        ),
        InventoryKind::Runs => (
            "actions/runs",
            "workflow_runs",
            "name",
            "",
            "created_at",
            "status",
        ),
        InventoryKind::Caches => (
            "actions/caches",
            "actions_caches",
            "key",
            "size_in_bytes",
            "last_accessed_at",
            "ref",
        ),
        InventoryKind::Releases => ("releases", "", "tag_name", "", "published_at", "name"),
        InventoryKind::Branches => ("branches", "", "name", "", "", ""),
        InventoryKind::Tags => ("tags", "", "name", "", "", ""),
    };
    let path = format!("https://api.github.com/repos/{repository}/{endpoint}");
    with_token(account, |token| {
        let response = get(&format!("{path}?per_page=100&page={page}"), token)?;
        let root: serde_json::Value = serde_json::from_str(&response.body)
            .map_err(|_| "GitHub trả về dữ liệu không hợp lệ.")?;
        let items = if envelope.is_empty() {
            &root
        } else {
            &root[envelope]
        };
        let items = items
            .as_array()
            .ok_or("Thiếu danh sách trong phản hồi GitHub.")?;
        let rows = items
            .iter()
            .map(|item| {
                let text = |key: &str| item.get(key).and_then(|v| v.as_str()).map(str::to_owned);
                let id = item["id"]
                    .as_u64()
                    .map(|v| v.to_string())
                    .or_else(|| item["commit"]["sha"].as_str().map(str::to_owned));
                let assets = if matches!(kind, InventoryKind::Releases) {
                    serde_json::from_value(item["assets"].clone())
                        .map_err(|_| "GitHub trả về danh sách tệp phát hành không hợp lệ.")?
                } else {
                    Vec::new()
                };
                Ok(InventoryRow {
                    id,
                    name: text(name).unwrap_or_else(|| "Chưa xác định".into()),
                    bytes: item.get(size).and_then(|v| v.as_u64()),
                    date: text(date),
                    detail: match kind {
                        InventoryKind::Branches => item["protected"].as_bool().map(|protected| {
                            if protected {
                                "Được bảo vệ".into()
                            } else {
                                "Không bật bảo vệ nhánh".into()
                            }
                        }),
                        InventoryKind::Runs => text("conclusion").or_else(|| text(detail)),
                        InventoryKind::Releases => {
                            let channel =
                                match (item["draft"].as_bool(), item["prerelease"].as_bool()) {
                                    (Some(true), _) => "Bản nháp",
                                    (Some(false), Some(true)) => "Bản thử nghiệm",
                                    (Some(false), Some(false)) => "Bản ổn định",
                                    _ => "Chưa xác định",
                                };
                            Some(match text(detail) {
                                Some(title) if !title.is_empty() => format!("{channel} · {title}"),
                                _ => channel.into(),
                            })
                        }
                        _ => text(detail),
                    },
                    assets,
                })
            })
            .collect::<Result<Vec<_>, &str>>()?;
        let next = inventory_next(response.header("link"), &path, endpoint, page);
        Ok(InventoryPage {
            rows,
            next,
            remaining: response
                .header("x-ratelimit-remaining")
                .and_then(|v| v.parse().ok()),
        })
    })
}

fn inventory_next(link: Option<&str>, path: &str, endpoint: &str, page: u32) -> Option<u32> {
    let link = link?;
    next_page(link, path, page).or_else(|| {
        // API có thể trả URL phân trang dạng /repositories/ID/... .
        link.split(',').find_map(|entry| {
            let (candidate, _) = entry.trim().strip_prefix('<')?.split_once('?')?;
            let relative = candidate.strip_prefix("https://api.github.com/repositories/")?;
            let (id, suffix) = relative.split_once('/')?;
            if id.parse::<u64>().is_ok() && suffix == endpoint {
                return next_page(entry, candidate, page);
            }
            None
        })
    })
}

fn get(url: &str, token: &str) -> Result<Response, String> {
    parse_http(request("GET", url, token)?)
}

fn http_status(bytes: &[u8]) -> Option<u16> {
    let line = bytes.split(|byte| *byte == b'\n').next()?;
    std::str::from_utf8(line)
        .ok()?
        .strip_prefix("HTTP/")?
        .split_ascii_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

fn request(method: &str, url: &str, token: &str) -> Result<Vec<u8>, String> {
    request_with_json(method, url, token, None)
}

fn request_with_json(
    method: &str,
    url: &str,
    token: &str,
    json: Option<&str>,
) -> Result<Vec<u8>, String> {
    if !valid_token(token) {
        return Err("Token GitHub không đúng định dạng.".into());
    }
    let _request = REQUEST
        .try_lock()
        .map_err(|_| "Đang có yêu cầu GitHub khác. Hãy đợi yêu cầu đó hoàn tất.")?;
    // URL do module tạo. Token đi qua stdin, curl không đọc .curlrc hay theo chuyển hướng.
    let mut command = Command::new(system_curl()?);
    command
        .creation_flags(0x08000000)
        .env_remove("SSLKEYLOGFILE")
        .args([
            "-q",
            "--silent",
            "--include",
            "--globoff",
            "--suppress-connect-headers",
            "--proto",
            "=https",
            "--connect-timeout",
            "8",
            "--max-time",
            "25",
            "--max-filesize",
            "4194304",
            "--request",
            method,
            "--header",
            "Accept: application/vnd.github+json",
            "--header",
            "X-GitHub-Api-Version: 2022-11-28",
            "--user-agent",
            "PCTool",
            "--config",
            "-",
            "--url",
            url,
        ]);
    if let Some(json) = json {
        command.args([
            "--header",
            "Content-Type: application/json",
            "--data-binary",
            json,
        ]);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Không mở được curl.exe của Windows.")?;
    let written = child.stdin.take().is_some_and(|mut stdin| {
        writeln!(stdin, "header = \"Authorization: Bearer {token}\"").is_ok()
    });
    let output = child
        .wait_with_output()
        .map_err(|_| "Không đọc được phản hồi GitHub.")?;
    if !written || !output.status.success() {
        return Err("Không đọc được GitHub. Kiểm tra mạng hoặc thử lại sau.".into());
    }
    Ok(output.stdout)
}
