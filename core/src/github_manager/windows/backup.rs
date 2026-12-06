//! Tải tài sản release vào thư mục mới trên ổ cục bộ và ghi manifest sau khi xác minh.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::ptr::null_mut;

use super::super::{
    Repository,
    release_backup::{
        AssetMetadata, Manifest, ReleaseBackup, ReleaseMetadata, SavedAsset, copy_verified,
        signed_release_url,
    },
};
use super::{REQUEST, get, scan_array, system_curl, valid_repository, wide, with_token};
use crate::framework::{CancelToken, Error};

const PACKING_HINT: &str = "Dùng original_name và SHA-256 để kiểm tra và tải lại tệp vào release khi có quyền. Bản sao gồm metadata release và tệp đính kèm, không chứa Git refs, mã nguồn hoặc lịch sử tải.";

#[link(name = "kernel32")]
unsafe extern "system" {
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

    let _locks = ancestors
        .into_iter()
        .map(lock_directory)
        .collect::<Result<Vec<_>, _>>()?;
    let base = format!("https://api.github.com/repos/{repository}");
    let result = with_token(account, |token| {
        let result = download_release(root, &directory, &base, release_id, token, progress, cancel);
        result.map_err(|error| error.to_string())
    });
    match result {
        Ok(backup) => Ok(backup),
        Err(_) if cancel.is_cancelled() => Err(Error::Cancelled),
        Err(error) => Err(Error::other(error)),
    }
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
        let output = download_asset(&asset_url, token, &mut file, asset, cancel)?;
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
    let final_manifest = backup.path.join("manifest.json");
    let temp_manifest = backup.path.join("manifest.json.tmp");
    let mut file = backup.create("manifest.json.tmp")?;
    serde_json::to_writer_pretty(&mut file, &manifest)
        .map_err(|_| Error::other("Không ghi được manifest."))?;
    file.sync_all().map_err(local_error)?;
    drop(file);
    publish_manifest(&temp_manifest, &final_manifest)?;
    backup.committed = true;
    Ok(ReleaseBackup {
        path: backup.path.to_string_lossy().into_owned(),
        assets: count,
        bytes: size,
    })
}

fn publish_manifest(source: &Path, target: &Path) -> Result<(), Error> {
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

fn download_asset(
    url: &str,
    token: &str,
    file: &mut File,
    asset: &AssetMetadata,
    cancel: &CancelToken,
) -> Result<SavedAsset, Error> {
    let _request = REQUEST
        .try_lock()
        .map_err(|_| Error::other("Đang có yêu cầu GitHub khác."))?;
    if !super::valid_token(token) {
        return Err(Error::other("Token GitHub không đúng định dạng."));
    }
    let (mut reply, response) = AssetResponse::open(url, Some(token))?;
    if response.status == 200 {
        return reply.save(file, asset, cancel);
    }
    let redirect = response
        .location
        .filter(|target| response.status == 302 && signed_release_url(target))
        .ok_or_else(|| {
            Error::other(format!(
                "Không tải được tệp phát hành (HTTP {}).",
                response.status
            ))
        })?;
    drop(reply);
    cancel.check()?;
    let (mut reply, response) = AssetResponse::open(&redirect, None)?;
    if response.status != 200 {
        return Err(Error::other(format!(
            "Máy chủ tệp phát hành trả HTTP {}.",
            response.status
        )));
    }
    reply.save(file, asset, cancel)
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
    fn open(url: &str, token: Option<&str>) -> Result<(Self, Headers), Error> {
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
            writeln!(input, "header = \"Authorization: Bearer {token}\"\nheader = \"Accept: application/octet-stream\"\nheader = \"X-GitHub-Api-Version: 2022-11-28\"")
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
        cancel: &CancelToken,
    ) -> Result<SavedAsset, Error> {
        let mut body = self
            .body
            .take()
            .ok_or_else(|| Error::other("Không đọc được tệp tải."))?;
        let saved = copy_verified(&mut body, file, asset, cancel)?;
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
