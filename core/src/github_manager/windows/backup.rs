//! Tải tài sản release vào thư mục mới trên ổ cục bộ và ghi manifest sau khi xác minh.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::ptr::null_mut;

use super::super::audit::{self, AuditAction};
use super::super::{
    Repository,
    release_backup::{
        ArtifactManifest, ArtifactMetadata, AssetMetadata, Manifest, ReleaseBackup,
        ReleaseMetadata, SavedAsset, copy_verified, copy_verified_zip, signed_artifact_url,
        signed_release_url,
    },
};
use super::{REQUEST, get, scan_array, system_curl, valid_repository, wide, with_token};
use crate::framework::{CancelToken, Error};

const PACKING_HINT: &str = "Dùng original_name và SHA-256 để kiểm tra và tải lại tệp vào release khi có quyền. Bản sao gồm metadata release và tệp đính kèm, không chứa Git refs, mã nguồn hoặc lịch sử tải.";

#[repr(C)]
struct FileInformation {
    attributes: u32,
    creation: [u32; 2],
    accessed: [u32; 2],
    written: [u32; 2],
    volume: u32,
    size_high: u32,
    size_low: u32,
    links: u32,
    index_high: u32,
    index_low: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandle(
        handle: std::os::windows::io::RawHandle,
        info: *mut FileInformation,
    ) -> i32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn MoveFileW(source: *const u16, target: *const u16) -> i32;
    fn GetDiskFreeSpaceExW(
        directory: *const u16,
        available: *mut u64,
        total: *mut u64,
        free: *mut u64,
    ) -> i32;
}

pub fn backup_release(
    account: u64,
    repository: &str,
    release_id: u64,
    directory: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<ReleaseBackup, Error> {
    cancel.check()?;
    if release_id == 0 || !valid_repository(repository) {
        return Err(Error::other("Kho mã hoặc ID bản phát hành không hợp lệ."));
    }
    let directory = crate::cleanup::folder_guard::check(directory).map_err(Error::other)?;
    let root = Path::new(&directory);
    let _locks = lock_local_folder(root)?;
    let base = format!("https://api.github.com/repos/{repository}");
    let result = with_token(account, |token| {
        let result = download_release(root, &directory, &base, release_id, token, progress, cancel);
        result.map_err(|error| error.to_string())
    });
    let result = match result {
        Ok(backup) => Ok(backup),
        Err(_) if cancel.is_cancelled() => Err(Error::Cancelled),
        Err(error) => Err(Error::other(error)),
    };
    audit::record(
        AuditAction::ReleaseBackup,
        audit::operation_result(&result),
        account,
        repository,
        release_id,
        None,
        result.as_ref().ok().map(|backup| backup.bytes),
    );
    result
}

pub fn backup_artifact(
    account: u64,
    repository: &str,
    artifact_id: u64,
    directory: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<ReleaseBackup, Error> {
    cancel.check()?;
    if artifact_id == 0 || !valid_repository(repository) {
        return Err(Error::other("Kho mã hoặc ID Artifact không hợp lệ."));
    }
    let directory = crate::cleanup::folder_guard::check(directory).map_err(Error::other)?;
    let root = Path::new(&directory);
    let _locks = lock_local_folder(root)?;
    let base = format!("https://api.github.com/repos/{repository}");
    let result = with_token(account, |token| {
        Ok(download_artifact(
            root,
            &directory,
            &base,
            artifact_id,
            token,
            progress,
            cancel,
        ))
    });
    let result = match result {
        Ok(Ok(backup)) => Ok(backup),
        Ok(Err(_)) | Err(_) if cancel.is_cancelled() => Err(Error::Cancelled),
        Ok(Err(error)) => Err(error),
        Err(error) => Err(Error::other(error)),
    };
    audit::record(
        AuditAction::ArtifactBackup,
        audit::operation_result(&result),
        account,
        repository,
        artifact_id,
        None,
        result.as_ref().ok().map(|backup| backup.bytes),
    );
    result
}

fn download_artifact(
    root: &Path,
    directory: &str,
    base: &str,
    artifact_id: u64,
    token: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<ReleaseBackup, Error> {
    progress("Đang đọc metadata của Artifact…");
    let repo: Repository = serde_json::from_str(&get(base, token).map_err(Error::other)?.body)
        .map_err(|_| Error::other("GitHub trả metadata kho mã không hợp lệ."))?;
    cancel.check()?;
    let endpoint = format!("{base}/actions/artifacts/{artifact_id}");
    let artifact: ArtifactMetadata =
        serde_json::from_str(&get(&endpoint, token).map_err(Error::other)?.body)
            .map_err(|_| Error::other("GitHub trả metadata Artifact không hợp lệ."))?;
    if artifact.id != artifact_id {
        return Err(Error::other("ID Artifact không khớp dữ liệu GitHub."));
    }
    let stamp = crate::hardware::unix_now();
    if artifact.expired
        || artifact
            .expires_at
            .as_deref()
            .and_then(crate::hardware::parse_iso8601)
            .is_some_and(|expires| expires <= stamp)
    {
        return Err(Error::other(
            "Artifact đã hết hạn. GitHub không còn cung cấp bản tải.",
        ));
    }
    check_free_space(directory, artifact.size_in_bytes)?;
    cancel.check()?;
    let path = root.join(format!("pctool-artifact-{}-{artifact_id}-{stamp}", repo.id));
    fs::create_dir(&path).map_err(local_error)?;
    let mut backup = PendingBackup {
        path,
        created: Vec::new(),
        committed: false,
    };
    let _lock = lock_directory(&backup.path)?;
    let asset = AssetMetadata {
        id: artifact.id,
        name: format!("{}.zip", artifact.name),
        size: artifact.size_in_bytes,
        digest: artifact.digest.clone(),
    };
    progress("Đang tải và xác minh ZIP của Artifact…");
    let mut file = backup.create(&format!("artifact-{artifact_id}.zip"))?;
    let saved = download_asset(
        &format!("{endpoint}/zip"),
        token,
        &mut file,
        &asset,
        DownloadKind::Artifact,
        cancel,
    )?;
    file.sync_all().map_err(local_error)?;
    if file.metadata().map_err(local_error)?.len() != saved.size {
        return Err(Error::other("Kích thước ZIP đã lưu không khớp bản tải."));
    }
    drop(file);
    cancel.check()?;
    backup.manifest(&ArtifactManifest {
        schema_version: 1, repository_id: repo.id, repository: repo.full_name, downloaded_at_unix: stamp,
        artifact, assets: vec![saved],
        recovery: "Kiểm tra SHA-256 và phục hồi ZIP vào thư mục cục bộ. GitHub không khôi phục được Artifact nguyên trạng từ bản sao này.",
    })?;
    Ok(ReleaseBackup {
        path: backup.path.to_string_lossy().into_owned(),
        assets: 1,
        bytes: asset.size,
    })
}

pub fn backup_workflow_run(
    account: u64,
    repository: &str,
    id: u64,
    directory: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<ReleaseBackup, Error> {
    #[derive(serde::Deserialize)]
    struct RunStatus {
        id: u64,
        status: Option<String>,
    }

    cancel.check()?;
    if id == 0 || !valid_repository(repository) {
        return Err(Error::other("Kho mã hoặc ID lượt chạy không hợp lệ."));
    }
    let base = format!("https://api.github.com/repos/{repository}");
    let raw = with_token(account, |token| {
        let repo: Repository = serde_json::from_str(&get(&base, token)?.body)
            .map_err(|_| "GitHub không trả metadata kho hợp lệ.")?;
        let run: RunStatus =
            serde_json::from_str(&get(&format!("{base}/actions/runs/{id}"), token)?.body)
                .map_err(|_| "GitHub không trả metadata lượt chạy hợp lệ.")?;
        if !repo.full_name.eq_ignore_ascii_case(repository)
            || run.id != id
            || run.status.as_deref() != Some("completed")
        {
            return Err("Chỉ sao lưu log của lượt chạy đã hoàn tất trong đúng kho.".into());
        }
        Ok(backup_workflow_log(
            (&repo.full_name, repo.id),
            id,
            directory,
            token,
            progress,
            cancel,
        ))
    });
    let result = match raw {
        Ok(Ok(backup)) => Ok(ReleaseBackup {
            path: backup.path,
            assets: 1,
            bytes: backup.bytes,
        }),
        Ok(Err(_)) | Err(_) if cancel.is_cancelled() => Err(Error::Cancelled),
        Ok(Err(error)) => Err(error),
        Err(error) => Err(Error::other(error)),
    };
    audit::record(
        AuditAction::WorkflowBackup,
        audit::operation_result(&result),
        account,
        repository,
        id,
        None,
        result.as_ref().ok().map(|backup| backup.bytes),
    );
    result
}

pub(super) struct WorkflowLogBackup {
    pub path: String,
    pub digest: String,
    pub bytes: u64,
}

pub(super) fn backup_workflow_log(
    repository: (&str, u64),
    run_id: u64,
    directory: &str,
    token: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<WorkflowLogBackup, Error> {
    use super::super::release_backup::{
        WorkflowLogIdentity, WorkflowLogManifest, copy_workflow_log,
    };
    const MAX_LOG_BYTES: u64 = 128 * 1024 * 1024;
    cancel.check()?;
    let directory = crate::cleanup::folder_guard::check(directory).map_err(Error::other)?;
    let root = Path::new(&directory);
    let _locks = lock_local_folder(root)?;
    check_free_space(&directory, MAX_LOG_BYTES)?;
    let stamp = crate::hardware::unix_now();
    let path = root.join(format!("pctool-workflow-{}-{run_id}-{stamp}", repository.1));
    fs::create_dir(&path).map_err(local_error)?;
    let mut backup = PendingBackup {
        path,
        created: vec![],
        committed: false,
    };
    let _lock = lock_directory(&backup.path)?;
    let mut file = backup.create(&format!("workflow-{run_id}.zip"))?;
    let base = format!(
        "https://api.github.com/repos/{}/actions/runs/{run_id}/logs",
        repository.0
    );
    progress("Đang tải ZIP log của lượt chạy…");
    let _request = REQUEST
        .try_lock()
        .map_err(|_| Error::other("Đang có yêu cầu GitHub khác."))?;
    if !super::valid_token(token) {
        return Err(Error::other("Token GitHub không đúng định dạng."));
    }
    let (reply, headers) = AssetResponse::open(&base, Some(token), DownloadKind::Artifact)?;
    let mut reply = if headers.status == 200 {
        reply
    } else {
        let url = headers
            .location
            .filter(|url| headers.status == 302 && signed_artifact_url(url))
            .ok_or_else(|| Error::other("Không lấy được URL ZIP log an toàn từ GitHub."))?;
        drop(reply);
        cancel.check()?;
        let (reply, blob) = AssetResponse::open(&url, None, DownloadKind::Artifact)?;
        if blob.status != 200 {
            return Err(Error::other("Máy lưu trữ từ chối ZIP log."));
        }
        reply
    };
    let mut body = reply
        .body
        .take()
        .ok_or_else(|| Error::other("Không đọc được ZIP log."))?;
    let saved = copy_workflow_log(&mut body, &mut file, run_id, MAX_LOG_BYTES, cancel)?;
    let status = reply
        .process
        .wait()
        .map_err(|_| Error::other("Không kiểm tra được trạng thái tải ZIP log."))?;
    if !status.success() {
        return Err(Error::other("Tải ZIP log kết thúc với lỗi."));
    }
    file.sync_all().map_err(local_error)?;
    drop(file);
    cancel.check()?;
    let outcome = WorkflowLogBackup {
        path: backup.path.to_string_lossy().into_owned(),
        digest: saved.sha256.clone(),
        bytes: saved.size,
    };
    backup.manifest(&WorkflowLogManifest {
        schema_version: 1,
        repository_id: repository.1,
        repository: repository.0.to_owned(),
        downloaded_at_unix: stamp,
        workflow_log: WorkflowLogIdentity {
            id: run_id,
            name: format!("Log lượt chạy #{run_id}"),
        },
        assets: vec![saved],
    })?;
    Ok(outcome)
}

pub(super) fn with_verified_workflow_log(
    saved: &WorkflowLogBackup,
    repository_id: u64,
    run_id: u64,
    cancel: &CancelToken,
    action: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    let backup = open_backup(&Path::new(&saved.path).join("manifest.json"), cancel)?;
    let entry = backup
        .index
        .assets
        .first()
        .filter(|entry| {
            backup.index.is_workflow_log(run_id)
                && backup.index.repository_id == repository_id
                && entry.sha256 == saved.digest
                && entry.size == saved.bytes
        })
        .ok_or_else(|| Error::other("Bản sao không khớp log của lượt chạy."))?;
    let mut input = open_local_file(&backup.root.join(&entry.path)).map_err(local_error)?;
    let computed = super::super::release_backup::copy_workflow_log(
        &mut input,
        &mut std::io::sink(),
        run_id,
        saved.bytes,
        cancel,
    )?;
    if computed.sha256 != saved.digest || computed.size != saved.bytes {
        return Err(Error::other("ZIP log không khớp bản sao đã tải."));
    }
    cancel.check()?;
    action()
}

pub(super) fn lock_local_folder(root: &Path) -> Result<Vec<File>, Error> {
    let mut ancestors = root
        .ancestors()
        .filter(|path| !path.as_os_str().is_empty())
        .collect::<Vec<_>>();
    ancestors.reverse();
    let drive = ancestors
        .first()
        .and_then(|path| path.to_str())
        .ok_or_else(|| Error::other("Không xác định được ổ lưu bản sao."))?;
    let drive = wide(drive);
    // DRIVE_REMOVABLE = 2, DRIVE_FIXED = 3. Không ghi qua ổ mạng được ánh xạ.
    if !matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3) {
        return Err(Error::other("Hãy chọn thư mục trên ổ cục bộ hoặc ổ USB."));
    }

    ancestors.into_iter().map(lock_directory).collect()
}

pub fn verify_release_backup(
    manifest: &Path,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<super::super::release_backup::BackupVerification, Error> {
    let backup = open_backup(manifest, cancel)?;
    verify_files(&backup.root, backup.index, progress, cancel)
}

struct OpenBackup {
    root: PathBuf,
    _locks: Vec<File>,
    _manifest: Option<File>,
    index: super::super::release_backup::BackupIndex,
}

fn open_backup(manifest: &Path, cancel: &CancelToken) -> Result<OpenBackup, Error> {
    use super::super::release_backup::BackupIndex;

    cancel.check()?;
    if manifest.file_name().and_then(|name| name.to_str()) != Some("manifest.json") {
        return Err(Error::other(
            "Hãy chọn tệp manifest.json của bản sao GitHub.",
        ));
    }
    let folder = manifest
        .parent()
        .and_then(|parent| parent.to_str())
        .ok_or_else(|| Error::other("Đường dẫn bản sao không hợp lệ."))?;
    let folder = crate::cleanup::folder_guard::check(folder).map_err(Error::other)?;
    let root = PathBuf::from(folder);
    let _locks = lock_local_folder(&root)?;
    let mut manifest = open_local_file(&root.join("manifest.json")).map_err(local_error)?;
    let limit = 16 * 1024 * 1024;
    let mut data = Vec::new();
    (&mut manifest)
        .take(limit + 1)
        .read_to_end(&mut data)
        .map_err(local_error)?;
    if data.len() as u64 > limit {
        return Err(Error::other("Manifest vượt giới hạn 16 MB."));
    }
    Ok(OpenBackup {
        root,
        _locks,
        _manifest: Some(manifest),
        index: BackupIndex::parse(&data)?,
    })
}

pub fn recover_release_backup(
    manifest: &Path,
    destination: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<super::super::release_backup::BackupRecovery, Error> {
    let backup = open_backup(manifest, cancel)?;
    let destination = crate::cleanup::folder_guard::check(destination).map_err(Error::other)?;
    let destination_root = Path::new(&destination);
    let _destination_locks = lock_local_folder(destination_root)?;
    let size = backup
        .index
        .assets
        .iter()
        .try_fold(0u64, |size, asset| size.checked_add(asset.size))
        .ok_or_else(|| Error::other("Không xác định được dung lượng cần phục hồi."))?;
    check_free_space(&destination, size)?;
    recover_files(&backup, destination_root, progress, cancel)
}

pub(super) fn verify_artifact_backup(
    path: &Path,
    repository_id: u64,
    artifact_id: u64,
    expected: &str,
    cancel: &CancelToken,
    use_backup: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    let backup = open_backup(&path.join("manifest.json"), cancel)?;
    let asset = backup
        .index
        .assets
        .first()
        .filter(|asset| {
            backup.index.is_artifact(artifact_id)
                && backup.index.repository_id == repository_id
                && asset.github_digest_verified
                && asset.sha256.eq_ignore_ascii_case(expected)
        })
        .ok_or_else(|| Error::other("Bản sao không khớp Artifact và SHA-256 của GitHub."))?;
    let mut input = open_local_file(&backup.root.join(&asset.path)).map_err(local_error)?;
    let metadata = AssetMetadata {
        id: artifact_id,
        name: asset.original_name.clone(),
        size: asset.size,
        digest: Some(expected.to_owned()),
    };
    super::super::release_backup::with_verified_zip(
        &mut input, &metadata, expected, cancel, use_backup,
    )
}

pub(super) fn with_verified_release(
    path: &Path,
    identity: (u64, u64, &str),
    assets: &[AssetMetadata],
    whole_release: bool,
    cancel: &CancelToken,
    action: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    let backup = open_backup(&path.join("manifest.json"), cancel)?;
    let (repository_id, release_id, tag) = identity;
    if backup.index.repository_id != repository_id || !backup.index.matches_release(release_id, tag)
    {
        return Err(Error::other("Manifest không khớp kho hoặc bản phát hành."));
    }
    if whole_release && backup.index.assets.len() != assets.len() {
        return Err(Error::other(
            "Số tệp trong bản sao không khớp Release đã kiểm tra.",
        ));
    }
    let mut files = Vec::with_capacity(assets.len());
    for asset in assets {
        let digest = asset
            .digest
            .as_deref()
            .and_then(crate::update::parse_sha256)
            .ok_or_else(|| Error::other("GitHub không cung cấp SHA-256 của tệp."))?;
        let saved = backup
            .index
            .assets
            .iter()
            .find(|entry| {
                entry.remote_id == asset.id
                    && entry.original_name == asset.name
                    && entry.size == asset.size
                    && entry.github_digest_verified
                    && entry.sha256.eq_ignore_ascii_case(&digest)
            })
            .ok_or_else(|| Error::other("Chưa xác minh bản sao tệp theo SHA-256 GitHub."))?;
        let mut input = open_local_file(&backup.root.join(&saved.path)).map_err(local_error)?;
        copy_verified(&mut input, &mut std::io::sink(), asset, cancel)?;
        files.push(input);
    }
    cancel.check()?;
    action()
}

pub(super) fn with_ref_backup(
    directory: &str,
    record: &impl serde::Serialize,
    cancel: &CancelToken,
    action: impl FnOnce() -> Result<(), Error>,
) -> Result<String, Error> {
    let directory = crate::cleanup::folder_guard::check(directory).map_err(Error::other)?;
    let root = Path::new(&directory);
    let _locks = lock_local_folder(root)?;
    check_free_space(&directory, 4096)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Error::other("Giờ hệ thống không hợp lệ."))?
        .as_nanos();
    cancel.check()?;
    let path = root.join(format!("pctool-ref-{stamp}"));
    fs::create_dir(&path).map_err(local_error)?;
    let mut backup = PendingBackup {
        path,
        created: Vec::new(),
        committed: false,
    };
    let _lock = lock_directory(&backup.path)?;
    let contents = serde_json::to_vec_pretty(record)
        .map_err(|_| Error::other("Không tạo được dữ liệu ref."))?;
    let file_path = backup.path.join("ref.json");
    let mut output = backup.create("ref.json")?;
    output.write_all(&contents).map_err(local_error)?;
    output.sync_all().map_err(local_error)?;
    drop(output);
    let mut file = open_local_file(&file_path).map_err(local_error)?;
    let mut readback = Vec::new();
    (&mut file)
        .take(contents.len() as u64 + 1)
        .read_to_end(&mut readback)
        .map_err(local_error)?;
    if readback != contents {
        return Err(Error::other("Bản sao ref không khớp dữ liệu đã xác minh."));
    }
    backup.committed = true;
    let path = file_path.to_string_lossy().into_owned();
    action().map_err(|error| match error {
        Error::Cancelled => Error::Cancelled,
        _ => Error::other(format!("{error}. Bản sao ref ở {path}")),
    })?;
    Ok(path)
}

fn recover_files(
    backup: &OpenBackup,
    destination_root: &Path,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<super::super::release_backup::BackupRecovery, Error> {
    use super::super::release_backup::{BackupRecovery, recovery_names};
    cancel.check()?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Error::other("Giờ hệ thống không hợp lệ."))?
        .as_millis();
    let path = destination_root.join(format!("pctool-recovered-{}-{stamp}", backup.index.id()));
    fs::create_dir(&path).map_err(local_error)?;
    let mut output = PendingBackup {
        path,
        created: Vec::new(),
        committed: false,
    };
    let _lock = lock_directory(&output.path)?;
    let names = recovery_names(&backup.index.assets);
    let mut renamed = 0;
    for (position, (asset, name)) in backup.index.assets.iter().zip(&names).enumerate() {
        cancel.check()?;
        progress(&format!(
            "Đang phục hồi tệp {}/{}…",
            position + 1,
            names.len()
        ));
        let mut source = open_local_file(&backup.root.join(&asset.path))
            .map_err(|_| Error::other(format!("Không đọc được tệp bản sao {}.", asset.path)))?;
        let mut target = output.create(name)?;
        let expected = AssetMetadata {
            id: asset.remote_id,
            name: asset.original_name.clone(),
            size: asset.size,
            digest: Some(asset.sha256.clone()),
        };
        copy_verified(&mut source, &mut target, &expected, cancel)?;
        target.sync_all().map_err(local_error)?;
        renamed += usize::from(asset.original_name != *name);
    }
    cancel.check()?;
    output.committed = true;
    Ok(BackupRecovery {
        path: output.path.to_string_lossy().into_owned(),
        files: names.len(),
        renamed,
    })
}

fn verify_files(
    root: &Path,
    index: super::super::release_backup::BackupIndex,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<super::super::release_backup::BackupVerification, Error> {
    use super::super::release_backup::{BackupFileVerification, BackupVerification};
    let mut verified = 0;
    let mut rows = Vec::with_capacity(index.assets.len());
    for (position, asset) in index.assets.iter().enumerate() {
        cancel.check()?;
        progress(&format!(
            "Đang kiểm tra tệp {}/{}…",
            position + 1,
            index.assets.len()
        ));
        let state = match open_local_file(&root.join(&asset.path)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => "Thiếu tệp",
            Err(_) => "Không đọc được hoặc tệp là liên kết",
            Ok(mut file) => match file.metadata() {
                Ok(info) if info.len() != asset.size => "Sai kích thước",
                Err(_) => "Không đọc được thông tin tệp",
                Ok(_) => {
                    let expected = AssetMetadata {
                        id: asset.remote_id,
                        name: asset.original_name.clone(),
                        size: asset.size,
                        digest: Some(asset.sha256.clone()),
                    };
                    match copy_verified(&mut file, &mut std::io::sink(), &expected, cancel) {
                        Ok(_) => {
                            verified += 1;
                            "Khớp manifest"
                        }
                        Err(Error::Cancelled) => return Err(Error::Cancelled),
                        Err(_) => "Sai SHA-256 hoặc lỗi đọc dữ liệu",
                    }
                }
            },
        };
        rows.push(BackupFileVerification {
            name: asset.original_name.clone(),
            path: asset.path.clone(),
            state,
        });
    }
    let title = index.title().to_owned();
    Ok(BackupVerification {
        repository: index.repository,
        tag: title,
        rows,
        verified,
    })
}

fn open_local_file(path: &Path) -> std::io::Result<File> {
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x00200000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(std::io::Error::other("Tệp không phải file thường."));
    }
    use std::os::windows::io::AsRawHandle;
    let mut info = std::mem::MaybeUninit::<FileInformation>::uninit();
    // Handle đang mở và hệ thống ghi đủ cấu trúc khi trả thành công.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if unsafe { info.assume_init() }.links != 1 {
        return Err(std::io::Error::other(
            "Tệp có liên kết cứng hoặc không xác định được liên kết.",
        ));
    }
    Ok(file)
}

fn download_release(
    root: &Path,
    directory: &str,
    base: &str,
    release_id: u64,
    token: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<ReleaseBackup, Error> {
    progress("Đang đọc metadata của bản phát hành…");
    let repo: Repository = serde_json::from_str(&get(base, token).map_err(Error::other)?.body)
        .map_err(|_| Error::other("GitHub trả metadata kho mã không hợp lệ."))?;
    cancel.check()?;
    let release: ReleaseMetadata = serde_json::from_str(
        &get(&format!("{base}/releases/{release_id}"), token)
            .map_err(Error::other)?
            .body,
    )
    .map_err(|_| Error::other("GitHub trả metadata bản phát hành không hợp lệ."))?;
    if release.id != release_id {
        return Err(Error::other("ID bản phát hành không khớp dữ liệu GitHub."));
    }
    let suffix = format!("releases/{release_id}/assets");
    let assets = scan_array(
        &format!("{base}/{suffix}"),
        &suffix,
        "tệp phát hành",
        token,
        progress,
        cancel,
        |asset: &AssetMetadata| asset.id,
    )
    .map_err(Error::other)?;
    let size = assets
        .iter()
        .try_fold(0u64, |total, asset| total.checked_add(asset.size))
        .ok_or_else(|| Error::other("Không thể xác định tổng dung lượng bản sao."))?;
    check_free_space(directory, size)?;
    cancel.check()?;
    let stamp = crate::hardware::unix_now();
    let path = root.join(format!("pctool-github-{}-{release_id}-{stamp}", repo.id));
    fs::create_dir(&path).map_err(local_error)?;
    let mut backup = PendingBackup {
        path,
        created: Vec::new(),
        committed: false,
    };
    let _lock = lock_directory(&backup.path)?;
    let mut saved = Vec::with_capacity(assets.len());
    for (index, asset) in assets.iter().enumerate() {
        cancel.check()?;
        progress(&format!(
            "Đang tải và xác minh tệp {}/{}…",
            index + 1,
            assets.len()
        ));
        let mut file = backup.create(&asset.local_name())?;
        let asset_url = format!("{base}/releases/assets/{}", asset.id);
        let output = download_asset(
            &asset_url,
            token,
            &mut file,
            asset,
            DownloadKind::Release,
            cancel,
        )?;
        file.sync_all().map_err(local_error)?;
        if file.metadata().map_err(local_error)?.len() != output.size {
            return Err(Error::other("Kích thước tệp đã lưu không khớp bản tải."));
        }
        saved.push(output);
    }
    cancel.check()?;
    let count = saved.len();
    let manifest = Manifest {
        schema_version: 1,
        repository_id: repo.id,
        repository: repo.full_name,
        downloaded_at_unix: stamp,
        release,
        assets: saved,
        recovery: PACKING_HINT,
    };
    backup.manifest(&manifest)?;
    Ok(ReleaseBackup {
        path: backup.path.to_string_lossy().into_owned(),
        assets: count,
        bytes: size,
    })
}

fn check_free_space(directory: &str, size: u64) -> Result<(), Error> {
    let mut available = 0;
    let wide_name = wide(directory);
    // Con trỏ UTF-16 và nơi nhận số byte sống tới hết lời gọi.
    if unsafe { GetDiskFreeSpaceExW(wide_name.as_ptr(), &mut available, null_mut(), null_mut()) }
        == 0
        || available < size.saturating_add(4 * 1024 * 1024)
    {
        return Err(Error::other(
            "Thư mục chọn không đủ dung lượng hoặc không đọc được dung lượng trống.",
        ));
    }
    Ok(())
}

pub(super) fn publish_manifest(source: &Path, target: &Path) -> Result<(), Error> {
    use std::os::windows::ffi::OsStrExt;
    let source = source
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let target = target
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    // Cùng một thư mục, MoveFileW đổi tên mà không thay tệp đích đã tồn tại.
    if unsafe { MoveFileW(source.as_ptr(), target.as_ptr()) } == 0 {
        return Err(local_error(std::io::Error::last_os_error()));
    }
    Ok(())
}

fn lock_directory(path: &Path) -> Result<File, Error> {
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x02000000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x00200000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let handle = OpenOptions::new()
        .access_mode(0)
        .share_mode(1)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(local_error)?;
    let info = handle.metadata().map_err(local_error)?;
    if !info.is_dir() || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Error::other(
            "Đường dẫn chứa liên kết hoặc thư mục chuyển hướng.",
        ));
    }
    Ok(handle)
}

fn local_error(error: std::io::Error) -> Error {
    Error::other(format!("Không thể tạo bản sao lưu cục bộ: {error}"))
}

struct PendingBackup {
    path: PathBuf,
    created: Vec<PathBuf>,
    committed: bool,
}

impl PendingBackup {
    fn manifest(&mut self, value: &impl serde::Serialize) -> Result<(), Error> {
        let mut file = self.create("manifest.json.tmp")?;
        serde_json::to_writer_pretty(&mut file, value)
            .map_err(|_| Error::other("Không ghi được manifest."))?;
        file.sync_all().map_err(local_error)?;
        drop(file);
        publish_manifest(
            &self.path.join("manifest.json.tmp"),
            &self.path.join("manifest.json"),
        )?;
        self.committed = true;
        Ok(())
    }

    fn create(&mut self, name: &str) -> Result<File, Error> {
        let path = self.path.join(name);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&path)
            .map_err(local_error)?;
        self.created.push(path);
        Ok(file)
    }
}

impl Drop for PendingBackup {
    fn drop(&mut self) {
        if !self.committed {
            for path in &self.created {
                let _ = fs::remove_file(path);
            }
            let _ = fs::remove_dir(&self.path);
        }
    }
}

#[derive(Clone, Copy)]
enum DownloadKind {
    Release,
    Artifact,
}

fn download_asset(
    url: &str,
    token: &str,
    file: &mut File,
    asset: &AssetMetadata,
    kind: DownloadKind,
    cancel: &CancelToken,
) -> Result<SavedAsset, Error> {
    let _request = REQUEST
        .try_lock()
        .map_err(|_| Error::other("Đang có yêu cầu GitHub khác."))?;
    if !super::valid_token(token) {
        return Err(Error::other("Token GitHub không đúng định dạng."));
    }
    let (mut reply, response) = AssetResponse::open(url, Some(token), kind)?;
    if response.status == 200 {
        return reply.save(file, asset, kind, cancel);
    }
    let redirect = response
        .location
        .filter(|target| {
            response.status == 302
                && match kind {
                    DownloadKind::Release => signed_release_url(target),
                    DownloadKind::Artifact => signed_artifact_url(target),
                }
        })
        .ok_or_else(|| {
            Error::other(format!(
                "Không tải được tệp sao lưu (HTTP {}).",
                response.status
            ))
        })?;
    drop(reply);
    cancel.check()?;
    let (mut reply, response) = AssetResponse::open(&redirect, None, kind)?;
    if response.status != 200 {
        return Err(Error::other(format!(
            "Máy chủ tệp sao lưu trả HTTP {}.",
            response.status
        )));
    }
    reply.save(file, asset, kind, cancel)
}

struct AssetResponse {
    process: Child,
    body: Option<BufReader<ChildStdout>>,
}

struct Headers {
    status: u16,
    location: Option<String>,
}

impl AssetResponse {
    fn open(url: &str, token: Option<&str>, kind: DownloadKind) -> Result<(Self, Headers), Error> {
        let process = Command::new(system_curl().map_err(Error::other)?)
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
                "1800",
                "--speed-time",
                "15",
                "--speed-limit",
                "1024",
                "--user-agent",
                "PCTool",
                "--config",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Error::other("Không mở được curl.exe của Windows."))?;
        let mut reply = Self {
            process,
            body: None,
        };
        let mut input = reply
            .process
            .stdin
            .take()
            .ok_or_else(|| Error::other("Không mở được yêu cầu tải tệp."))?;
        if let Some(token) = token {
            let accept = match kind {
                DownloadKind::Release => "application/octet-stream",
                DownloadKind::Artifact => "application/vnd.github+json",
            };
            writeln!(input, "header = \"Authorization: Bearer {token}\"\nheader = \"Accept: {accept}\"\nheader = \"X-GitHub-Api-Version: 2022-11-28\"")
                .map_err(|_| Error::other("Không gửi được yêu cầu tải tệp."))?;
        }
        writeln!(input, "url = \"{url}\"")
            .map_err(|_| Error::other("Không gửi được địa chỉ tải tệp."))?;
        drop(input);
        let stream = reply
            .process
            .stdout
            .take()
            .ok_or_else(|| Error::other("Không đọc được tệp tải."))?;
        let mut body = BufReader::new(stream);
        let headers = read_headers(&mut body)?;
        reply.body = Some(body);
        Ok((reply, headers))
    }

    fn save(
        &mut self,
        file: &mut File,
        asset: &AssetMetadata,
        kind: DownloadKind,
        cancel: &CancelToken,
    ) -> Result<SavedAsset, Error> {
        let mut body = self
            .body
            .take()
            .ok_or_else(|| Error::other("Không đọc được tệp tải."))?;
        let saved = match kind {
            DownloadKind::Release => copy_verified(&mut body, file, asset, cancel),
            DownloadKind::Artifact => copy_verified_zip(&mut body, file, asset, cancel),
        }?;
        let status = self
            .process
            .wait()
            .map_err(|_| Error::other("Không kiểm tra được tác vụ tải tệp."))?;
        if !status.success() {
            return Err(Error::other("Tác vụ tải tệp kết thúc với lỗi."));
        }
        Ok(saved)
    }
}

impl Drop for AssetResponse {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn read_headers(input: &mut impl BufRead) -> Result<Headers, Error> {
    let mut total = 0;
    let mut status = None;
    let mut location = None;
    loop {
        let mut line = String::new();
        let n = (&mut *input)
            .take(65536 - total)
            .read_line(&mut line)
            .map_err(|_| Error::other("Tiêu đề phản hồi tải tệp không hợp lệ."))?
            as u64;
        total += n;
        if total >= 65536 || !line.ends_with("\r\n") {
            return Err(Error::other(
                "Tiêu đề phản hồi tải tệp quá lớn hoặc bị thiếu.",
            ));
        }
        if status.is_none() {
            status = line
                .strip_prefix("HTTP/")
                .and_then(|line| line.split_ascii_whitespace().nth(1))
                .and_then(|code| code.parse::<u16>().ok());
            if status.is_none() {
                return Err(Error::other("Không đọc được trạng thái HTTP của tệp tải."));
            }
        } else if line == "\r\n" {
            break;
        } else if let Some((key, value)) = line.split_once(':') {
            if key.eq_ignore_ascii_case("location") {
                if location.is_some() {
                    return Err(Error::other("Phản hồi tải tệp có nhiều đích chuyển hướng."));
                }
                location = Some(value.trim().to_owned());
            }
        }
    }
    Ok(Headers {
        status: status.expect("đã kiểm tra trạng thái"),
        location,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_stream_header_without_consuming_binary_body() {
        let mut input = &b"HTTP/2 200 OK\r\nContent-Length: 3\r\n\r\n\xff\x00\xfe"[..];
        let response = read_headers(&mut input).unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(input, &[0xff, 0, 0xfe]);
    }

    #[test]
    fn rejects_ambiguous_signed_locations() {
        let mut input = &b"HTTP/2 302\r\nLocation: https://release-assets.githubusercontent.com/one\r\nLocation: two\r\n\r\n"[..];
        assert!(read_headers(&mut input).is_err());
    }

    #[test]
    fn local_verification_checks_missing_size_and_hash() {
        use super::super::super::release_backup::BackupIndex;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("pctool-verify-test-{}-{stamp}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let mut directory = PendingBackup {
            path,
            created: Vec::new(),
            committed: false,
        };
        let _lock = lock_directory(&directory.path).unwrap();
        let expected = crate::sha256::hex_of_bytes(b"old");
        let assets = (1..=4)
            .map(|id| {
                serde_json::json!({
                    "remote_id": id, "original_name": "file", "path": format!("asset-{id}.bin"),
                    "size": 3, "sha256": expected, "github_digest_verified": true,
                })
            })
            .collect::<Vec<_>>();
        for (id, bytes) in [(1, &b"old"[..]), (2, &b"new"[..]), (3, &b"x"[..])] {
            let filename = format!("asset-{id}.bin");
            directory
                .create(&filename)
                .unwrap()
                .write_all(bytes)
                .unwrap();
        }
        let index = BackupIndex::parse(
            &serde_json::to_vec(&serde_json::json!({
                "schema_version": 1, "repository_id": 1, "repository": "owner/repo",
                "release": { "id": 1, "tag_name": "v1" }, "assets": assets,
            }))
            .unwrap(),
        )
        .unwrap();
        let result =
            verify_files(&directory.path, index, &mut |_| {}, &CancelToken::new()).unwrap();
        assert_eq!(result.verified, 1);
        assert_eq!(
            result
                .rows
                .iter()
                .map(|entry| entry.state)
                .collect::<Vec<_>>(),
            [
                "Khớp manifest",
                "Sai SHA-256 hoặc lỗi đọc dữ liệu",
                "Sai kích thước",
                "Thiếu tệp"
            ]
        );
    }

    #[test]
    fn release_removal_requires_every_expected_attachment_to_match() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        // TEMP on Windows CI is under AppData, outside the supported backup locations.
        let path = std::env::current_dir().unwrap().join(format!(
            "pctool-release-verify-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        let mut fixture = PendingBackup {
            path,
            created: Vec::new(),
            committed: false,
        };
        let digest = crate::sha256::hex_of_bytes(b"log");
        let assets: Vec<_> = (1..=2)
            .map(|id| AssetMetadata {
                id,
                name: format!("build-{id}.log"),
                size: 3,
                digest: Some(digest.clone()),
            })
            .collect();
        let index: Vec<_> = assets
            .iter()
            .map(|asset| {
                serde_json::json!({
                    "remote_id": asset.id, "original_name": asset.name, "path": asset.local_name(),
                    "size": 3, "sha256": digest, "github_digest_verified": true
                })
            })
            .collect();
        serde_json::to_writer(
            fixture.create("manifest.json").unwrap(),
            &serde_json::json!({
                "schema_version": 1, "repository_id": 1, "repository": "owner/repo",
                "release": { "id": 5, "tag_name": "v1" }, "assets": index,
            }),
        )
        .unwrap();
        fixture
            .create(&assets[0].local_name())
            .unwrap()
            .write_all(b"log")
            .unwrap();
        fixture
            .create(&assets[1].local_name())
            .unwrap()
            .write_all(b"bad")
            .unwrap();
        let cancel = CancelToken::new();
        assert!(
            with_verified_release(
                &fixture.path,
                (1, 5, "v1"),
                &assets,
                true,
                &cancel,
                || panic!("Không được xóa khi tệp thứ hai sai SHA-256")
            )
            .is_err()
        );
        fs::write(fixture.path.join(assets[1].local_name()), b"log").unwrap();
        assert!(
            with_verified_release(
                &fixture.path,
                (1, 5, "v1"),
                &assets[..1],
                true,
                &cancel,
                || panic!("Không được xóa khi số lượng tệp không khớp")
            )
            .is_err()
        );
        let mut called = false;
        with_verified_release(&fixture.path, (1, 5, "v1"), &assets, true, &cancel, || {
            called = true;
            Ok(())
        })
        .unwrap();
        assert!(called);
    }

    #[test]
    fn local_recovery_copies_verified_asset_and_rejects_hardlinks() {
        use super::super::super::release_backup::BackupIndex;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "pctool-recover-test-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        let mut fixture = PendingBackup {
            path,
            created: Vec::new(),
            committed: false,
        };
        let _lock = lock_directory(&fixture.path).unwrap();
        fixture
            .create("asset-1.bin")
            .unwrap()
            .write_all(b"old")
            .unwrap();
        let index = BackupIndex::parse(&serde_json::to_vec(&serde_json::json!({
            "schema_version": 1, "repository_id": 1, "repository": "owner/repo",
            "release": { "id": 1, "tag_name": "v1" },
            "assets": [{ "remote_id": 1, "original_name": "setup.exe", "path": "asset-1.bin",
                "size": 3, "sha256": crate::sha256::hex_of_bytes(b"old"), "github_digest_verified": true }],
        })).unwrap()).unwrap();
        let backup = OpenBackup {
            root: fixture.path.clone(),
            _locks: vec![],
            _manifest: None,
            index,
        };
        let outcome =
            recover_files(&backup, &fixture.path, &mut |_| {}, &CancelToken::new()).unwrap();
        let recovered = PathBuf::from(outcome.path);
        assert_eq!(fs::read(recovered.join("setup.exe")).unwrap(), b"old");
        fs::remove_file(recovered.join("setup.exe")).unwrap();
        fs::remove_dir(recovered).unwrap();
        let alias = fixture.path.join("alias");
        if fs::hard_link(fixture.path.join("asset-1.bin"), &alias).is_ok() {
            fixture.created.push(alias.clone());
            assert!(open_local_file(&alias).is_err());
        }
    }

    #[test]
    fn creates_and_publishes_under_a_locked_directory_without_overwrite() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("pctool-backup-test-{}-{stamp}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let mut pending = PendingBackup {
            path,
            created: Vec::new(),
            committed: false,
        };
        let _lock = lock_directory(&pending.path).unwrap();
        {
            let mut handle = pending.create("manifest.json.tmp").unwrap();
            handle.write_all(b"new").unwrap();
        }
        {
            let mut handle = pending.create("manifest.json").unwrap();
            handle.write_all(b"existing").unwrap();
        }
        let source = pending.path.join("manifest.json.tmp");
        let target = pending.path.join("manifest.json");
        assert!(publish_manifest(&source, &target).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"existing");
        fs::remove_file(&target).unwrap();
        publish_manifest(&source, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
    }
}
