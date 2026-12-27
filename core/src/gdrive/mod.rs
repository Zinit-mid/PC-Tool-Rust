//! Tải lên / tải về file lớn Google Drive qua `rclone.exe`.
//!
//! - Gọi `rclone.exe` bằng danh sách tham số riêng lẻ (không qua shell, không ghép chuỗi lệnh).
//! - Upload và Download đi qua [`crate::framework::FixExecutor`] để đảm bảo Chế độ an toàn,
//!   xem trước, xác nhận, tiến độ, nút Dừng và nhật ký.
//! - Dùng `--drive-chunk-size 64M` khi upload để tối ưu tốc độ cho file lớn.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::framework::{CancelToken, Error, Fix, FixResult, logger, paths};
use crate::system::{ProcessRunner, SystemProcessRunner};

const QUICK_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

// ---------------------------------------------------------------- Kiểu dữ liệu

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RcloneStatus {
    pub installed: bool,
    pub executable: Option<String>,
    pub version: Option<String>,
    pub remotes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DriveEntry {
    pub path: String,
    pub name: String,
    pub size: i64,
    pub mime_type: String,
    pub mod_time: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferDirection {
    Upload,
    Download,
}

// ---------------------------------------------------------------- Kiểm tra đầu vào

/// Tên remote rclone (không gồm dấu `:`): chỉ chữ, số, `-`, `_`, `.`, độ dài 1..=64.
pub fn validate_remote_name(remote: &str) -> Result<String, Error> {
    let trimmed = remote.trim().trim_end_matches(':');
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(Error::Other(
            "Tên remote Google Drive không hợp lệ (1–64 ký tự).".to_string(),
        ));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(Error::Other(
            "Tên remote chỉ được chứa chữ, số, '-', '_', '.'.".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Đường dẫn tương đối trên Google Drive (rỗng = thư mục gốc). Chặn `..` và ký tự điều khiển.
pub fn validate_remote_path(path: &str) -> Result<String, Error> {
    let clean = path.trim().replace('\\', "/");
    let clean = clean.trim_matches('/').to_string();
    if clean.len() > 512 {
        return Err(Error::Other(
            "Đường dẫn trên Google Drive quá dài (tối đa 512 ký tự).".to_string(),
        ));
    }
    if clean.chars().any(|c| c.is_control()) {
        return Err(Error::Other(
            "Đường dẫn trên Google Drive chứa ký tự điều khiển.".to_string(),
        ));
    }
    if clean.split('/').any(|seg| seg == "..") {
        return Err(Error::Other(
            "Đường dẫn trên Google Drive không được chứa '..'.".to_string(),
        ));
    }
    Ok(clean)
}

/// Ghép `<remote>:<path>` an toàn sau khi đã kiểm tra.
pub fn remote_spec(remote: &str, remote_path: &str) -> Result<String, Error> {
    let r = validate_remote_name(remote)?;
    let p = validate_remote_path(remote_path)?;
    if p.is_empty() {
        Ok(format!("{r}:"))
    } else {
        Ok(format!("{r}:{p}"))
    }
}

// ---------------------------------------------------------------- Tìm rclone & trạng thái

/// Tìm đường dẫn `rclone.exe` (ưu tiên thư mục riêng của PCTool, sau đó đến PATH và vị trí winget).
pub fn find_rclone_executable() -> String {
    let mut candidates = Vec::new();
    let exe_name = if cfg!(windows) {
        "rclone.exe"
    } else {
        "rclone"
    };
    candidates.push(paths::data_dir().join("rclone").join(exe_name));

    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            candidates.push(
                PathBuf::from(&local)
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links")
                    .join("rclone.exe"),
            );
        }
        candidates.push(PathBuf::from(r"C:\Program Files\rclone\rclone.exe"));
    }

    for p in candidates {
        if p.is_file() {
            return p.to_string_lossy().into_owned();
        }
    }
    exe_name.to_string()
}

pub fn check_status(runner: &dyn ProcessRunner, cancel: &CancelToken) -> RcloneStatus {
    let exe = find_rclone_executable();
    let ver_out = runner.run(&exe, &["version"], QUICK_TIMEOUT, cancel);
    let Ok(out) = ver_out else {
        return RcloneStatus {
            installed: false,
            executable: None,
            version: None,
            remotes: Vec::new(),
        };
    };
    if out.timed_out || out.exit_code != 0 {
        return RcloneStatus {
            installed: false,
            executable: None,
            version: None,
            remotes: Vec::new(),
        };
    }

    let version = out
        .output
        .lines()
        .next()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let remotes = match runner.run(&exe, &["listremotes"], QUICK_TIMEOUT, cancel) {
        Ok(r) if !r.timed_out && r.exit_code == 0 => parse_remotes_output(&r.output),
        _ => Vec::new(),
    };

    RcloneStatus {
        installed: true,
        executable: Some(exe),
        version,
        remotes,
    }
}

pub fn parse_remotes_output(raw: &str) -> Vec<String> {
    raw.lines()
        .map(|l| l.trim().trim_end_matches(':'))
        .filter(|l| !l.is_empty())
        .map(|l| l.to_string())
        .collect()
}

// ---------------------------------------------------------------- Duyệt file trên Google Drive

#[derive(Deserialize)]
struct RawLsJsonEntry {
    #[serde(rename = "Path", default)]
    path: String,
    #[serde(rename = "Name", default)]
    name: String,
    #[serde(rename = "Size", default)]
    size: i64,
    #[serde(rename = "MimeType", default)]
    mime_type: String,
    #[serde(rename = "ModTime", default)]
    mod_time: String,
    #[serde(rename = "IsDir", default)]
    is_dir: bool,
}

pub fn parse_lsjson_output(raw: &str) -> Result<Vec<DriveEntry>, Error> {
    let items: Vec<RawLsJsonEntry> = serde_json::from_str(raw)
        .map_err(|e| Error::Other(format!("Không đọc được danh sách file từ rclone: {e}")))?;
    let mut entries: Vec<DriveEntry> = items
        .into_iter()
        .map(|i| DriveEntry {
            path: i.path,
            name: i.name,
            size: i.size,
            mime_type: i.mime_type,
            mod_time: i.mod_time,
            is_dir: i.is_dir,
        })
        .collect();
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

pub fn list_remote_files(
    runner: &dyn ProcessRunner,
    remote: &str,
    remote_path: &str,
    cancel: &CancelToken,
) -> Result<Vec<DriveEntry>, Error> {
    let spec = remote_spec(remote, remote_path)?;
    let exe = find_rclone_executable();
    let out = runner.run(
        &exe,
        &["lsjson", "--bind", "0.0.0.0", &spec],
        Duration::from_secs(60),
        cancel,
    )?;
    if out.timed_out {
        return Err(Error::Other(
            "Quá thời gian chờ khi đọc danh sách Google Drive.".to_string(),
        ));
    }
    if out.exit_code != 0 {
        let err = out.error.trim();
        if err.contains("directory not found") {
            return Err(Error::Other(format!(
                "Không tìm thấy thư mục '{spec}' trên Google Drive. Hãy bấm 'Về thư mục gốc' hoặc tạo thư mục mới."
            )));
        }
        return Err(Error::Other(if err.is_empty() {
            format!("rclone thoát với mã lỗi {}.", out.exit_code)
        } else {
            format!("Lỗi rclone: {err}")
        }));
    }
    parse_lsjson_output(&out.output)
}

/// Tạo kết nối Google Drive trực tiếp trong rclone (tự mở trình duyệt đăng nhập Google, không cần mở Terminal/PowerShell).
pub fn connect_google_drive(
    runner: &dyn ProcessRunner,
    remote_name: &str,
    client_id: Option<&str>,
    client_secret: Option<&str>,
    cancel: &CancelToken,
) -> Result<String, Error> {
    let raw_name = remote_name.trim();
    let clean_name = if raw_name.is_empty() {
        "gdrive".to_string()
    } else {
        validate_remote_name(raw_name)?
    };
    let clean_cid = client_id.map(str::trim).filter(|s| !s.is_empty());
    let clean_csec = client_secret.map(str::trim).filter(|s| !s.is_empty());
    if let Some(cid) = clean_cid {
        if cid.len() > 256 || cid.chars().any(char::is_control) {
            return Err(Error::Other("Google Client ID không hợp lệ.".to_string()));
        }
    }
    if let Some(csec) = clean_csec {
        if csec.len() > 256 || csec.chars().any(char::is_control) {
            return Err(Error::Other("Google Client Secret không hợp lệ.".to_string()));
        }
    }

    let exe = find_rclone_executable();
    let mut args: Vec<&str> = vec![
        "config",
        "create",
        &clean_name,
        "drive",
        "scope",
        "drive",
        "config_is_local",
        "true",
    ];
    if let (Some(cid), Some(csec)) = (clean_cid, clean_csec) {
        args.push("client_id");
        args.push(cid);
        args.push("client_secret");
        args.push(csec);
    }

    let out = runner.run(&exe, &args, Duration::from_secs(180), cancel)?;
    if out.timed_out {
        return Err(Error::Other(
            "Quá thời gian chờ đăng nhập Google Drive trong trình duyệt (3 phút). Hãy bấm kết nối lại và xác nhận trên trình duyệt."
                .to_string(),
        ));
    }
    if out.exit_code != 0 {
        let err = out.error.trim();
        let msg = if err.is_empty() {
            out.output.trim()
        } else {
            err
        };
        return Err(Error::Other(if msg.is_empty() {
            format!(
                "Không tạo được kết nối Google Drive (rclone mã thoát {}).",
                out.exit_code
            )
        } else {
            format!("Không kết nối được Google Drive: {msg}")
        }));
    }
    Ok(clean_name)
}

// ---------------------------------------------------------------- Fix: Cài rclone qua winget

pub struct InstallRcloneFix {
    runner: Arc<dyn ProcessRunner>,
}

impl InstallRcloneFix {
    pub fn new(runner: Arc<dyn ProcessRunner>) -> Self {
        Self { runner }
    }

    pub fn system() -> Self {
        Self::new(Arc::new(SystemProcessRunner))
    }
}

impl Fix for InstallRcloneFix {
    fn title(&self) -> &str {
        "Cài đặt rclone qua winget"
    }

    fn actions(&self) -> Vec<String> {
        vec![
            "Cài đặt công cụ rclone (mã gói winget: Rclone.Rclone) để đồng bộ/tải file lớn Google Drive."
                .to_string(),
        ]
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        true
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress("Đang cài đặt rclone qua winget...");
        let out = self.runner.run(
            "winget",
            &[
                "install",
                "--id",
                "Rclone.Rclone",
                "-e",
                "--accept-package-agreements",
                "--accept-source-agreements",
            ],
            Duration::from_secs(300),
            cancel,
        )?;
        if out.timed_out {
            return Ok(FixResult::failed("Quá thời gian chờ khi cài rclone."));
        }
        if out.exit_code == 0 {
            Ok(FixResult::succeeded(
                "Đã cài đặt rclone thành công. Bấm 'Kết nối Google Drive ngay (mở trình duyệt)' để đăng nhập trực tiếp.",
            ))
        } else {
            let detail = out.error.trim();
            Ok(FixResult::failed(if detail.is_empty() {
                format!("Cài rclone thất bại (mã thoát {}).", out.exit_code)
            } else {
                format!("Cài rclone thất bại: {detail}")
            }))
        }
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        Ok(check_status(self.runner.as_ref(), cancel).installed)
    }
}

// ---------------------------------------------------------------- Fix: Tạo thư mục trên Google Drive

pub struct CreateDirFix {
    remote_spec: String,
    exe: String,
    runner: Arc<dyn ProcessRunner>,
    title_text: String,
}

impl CreateDirFix {
    pub fn new(
        remote: &str,
        remote_path: &str,
        runner: Arc<dyn ProcessRunner>,
    ) -> Result<Self, Error> {
        let clean = validate_remote_path(remote_path)?;
        if clean.is_empty() {
            return Err(Error::Other(
                "Vui lòng nhập tên thư mục cần tạo trên Google Drive.".to_string(),
            ));
        }
        let spec = remote_spec(remote, &clean)?;
        let title_text = format!("Tạo thư mục trên Google Drive ({spec})");
        Ok(Self {
            remote_spec: spec,
            exe: find_rclone_executable(),
            runner,
            title_text,
        })
    }
}

impl Fix for CreateDirFix {
    fn title(&self) -> &str {
        &self.title_text
    }

    fn actions(&self) -> Vec<String> {
        vec![format!(
            "Tạo thư mục mới trên Google Drive: {}",
            self.remote_spec
        )]
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        true
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress(&format!("Đang tạo thư mục {}...", self.remote_spec));
        let out = self.runner.run(
            &self.exe,
            &["mkdir", &self.remote_spec],
            QUICK_TIMEOUT,
            cancel,
        )?;
        if out.timed_out {
            return Ok(FixResult::failed("Quá thời gian chờ khi tạo thư mục."));
        }
        if out.exit_code == 0 {
            Ok(FixResult::succeeded(format!(
                "Đã tạo thư mục {} trên Google Drive.",
                self.remote_spec
            )))
        } else {
            let err = out.error.trim();
            Ok(FixResult::failed(if err.is_empty() {
                format!(
                    "Không tạo được thư mục (rclone mã thoát {}).",
                    out.exit_code
                )
            } else {
                format!("Không tạo được thư mục: {err}")
            }))
        }
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(true)
    }
}

// ---------------------------------------------------------------- Fix: Xóa file/thư mục & Dọn Thùng rác Google Drive

pub struct DeleteEntryFix {
    remote_spec: String,
    is_dir: bool,
    exe: String,
    runner: Arc<dyn ProcessRunner>,
    title_text: String,
}

impl DeleteEntryFix {
    pub fn new(
        remote: &str,
        remote_path: &str,
        is_dir: bool,
        runner: Arc<dyn ProcessRunner>,
    ) -> Result<Self, Error> {
        let clean = validate_remote_path(remote_path)?;
        if clean.is_empty() {
            return Err(Error::Other(
                "Không được phép xóa thư mục gốc Google Drive.".to_string(),
            ));
        }
        let spec = remote_spec(remote, &clean)?;
        let kind = if is_dir { "thư mục" } else { "file" };
        let title_text = format!("Xóa {kind} trên Google Drive ({spec})");
        Ok(Self {
            remote_spec: spec,
            is_dir,
            exe: find_rclone_executable(),
            runner,
            title_text,
        })
    }
}

impl Fix for DeleteEntryFix {
    fn title(&self) -> &str {
        &self.title_text
    }

    fn actions(&self) -> Vec<String> {
        let kind = if self.is_dir {
            "thư mục (và toàn bộ nội dung bên trong)"
        } else {
            "file"
        };
        vec![
            format!("Chuyển {kind} vào Thùng rác Google Drive: {}", self.remote_spec),
            "Mặc định Google Drive giữ trong Thùng rác 30 ngày (trừ khi bạn bấm Dọn sạch Thùng rác)."
                .to_string(),
        ]
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        true
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        let subcmd = if self.is_dir { "purge" } else { "deletefile" };
        progress(&format!("Đang xóa {}...", self.remote_spec));
        let out = self.runner.run(
            &self.exe,
            &[subcmd, &self.remote_spec],
            Duration::from_secs(120),
            cancel,
        )?;
        if out.timed_out {
            return Ok(FixResult::failed(
                "Quá thời gian chờ khi xóa trên Google Drive.",
            ));
        }
        if out.exit_code == 0 {
            Ok(FixResult::succeeded(format!(
                "Đã chuyển {} vào Thùng rác Google Drive.",
                self.remote_spec
            )))
        } else {
            let err = out.error.trim();
            Ok(FixResult::failed(if err.is_empty() {
                format!("Không xóa được (rclone mã thoát {}).", out.exit_code)
            } else {
                format!("Không xóa được: {err}")
            }))
        }
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(true)
    }
}

pub struct CleanupTrashFix {
    remote_root: String,
    exe: String,
    runner: Arc<dyn ProcessRunner>,
    title_text: String,
}

impl CleanupTrashFix {
    pub fn new(remote: &str, runner: Arc<dyn ProcessRunner>) -> Result<Self, Error> {
        let spec = remote_spec(remote, "")?;
        let title_text = format!("Dọn sạch Thùng rác Google Drive ({spec})");
        Ok(Self {
            remote_root: spec,
            exe: find_rclone_executable(),
            runner,
            title_text,
        })
    }
}

impl Fix for CleanupTrashFix {
    fn title(&self) -> &str {
        &self.title_text
    }

    fn actions(&self) -> Vec<String> {
        vec![
            format!(
                "Xóa VĨNH VIỄN toàn bộ file/thư mục đang nằm trong Thùng rác của {} để giải phóng dung lượng ngay.",
                self.remote_root
            ),
            "Lưu ý: Không thể khôi phục sau khi đã dọn sạch Thùng rác.".to_string(),
        ]
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        false
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress(&format!(
            "Đang dọn sạch Thùng rác của {}...",
            self.remote_root
        ));
        let out = self.runner.run(
            &self.exe,
            &["cleanup", &self.remote_root],
            Duration::from_secs(120),
            cancel,
        )?;
        if out.timed_out {
            return Ok(FixResult::failed(
                "Quá thời gian chờ khi dọn Thùng rác Google Drive.",
            ));
        }
        if out.exit_code == 0 {
            Ok(FixResult::succeeded(format!(
                "Đã dọn sạch Thùng rác Google Drive ({}).",
                self.remote_root
            )))
        } else {
            let err = out.error.trim();
            Ok(FixResult::failed(if err.is_empty() {
                format!(
                    "Không dọn được Thùng rác (rclone mã thoát {}).",
                    out.exit_code
                )
            } else {
                format!("Không dọn được Thùng rác: {err}")
            }))
        }
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(true)
    }
}

// ---------------------------------------------------------------- Fix: Upload / Download file lớn

/// Giao diện chạy lệnh truyền file rclone (cho phép giả lập trong unit test).
pub trait RcloneTransferRunner: Send + Sync {
    fn run_transfer(
        &self,
        exe: &str,
        args: &[String],
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<(i32, String), Error>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemRcloneTransferRunner;

impl RcloneTransferRunner for SystemRcloneTransferRunner {
    fn run_transfer(
        &self,
        exe: &str,
        args: &[String],
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<(i32, String), Error> {
        cancel.check()?;
        let mut cmd = Command::new(exe);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| Error::Other(format!("Không chạy được rclone: {e}")))?;

        let (tx, rx) = mpsc::channel::<String>();
        spawn_line_reader(child.stdout.take(), tx.clone());
        spawn_line_reader(child.stderr.take(), tx);

        let mut last_error = String::new();
        let started = Instant::now();
        // Cho phép tối đa 12 giờ cho file rất lớn.
        let max_wait = Duration::from_secs(12 * 3600);

        let status = loop {
            while let Ok(line) = rx.try_recv() {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    if trimmed.contains("ERROR") || trimmed.contains("Failed") {
                        last_error = trimmed.to_string();
                    }
                    progress(trimmed);
                }
            }

            if cancel.is_cancelled() {
                kill_child(&mut child);
                return Err(Error::Cancelled);
            }
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) => {
                    if started.elapsed() >= max_wait {
                        kill_child(&mut child);
                        return Err(Error::Other(
                            "Quá thời gian truyền file tối đa (12 giờ).".to_string(),
                        ));
                    }
                    thread::sleep(POLL_INTERVAL);
                }
                Err(e) => {
                    kill_child(&mut child);
                    return Err(Error::Other(format!("Lỗi khi chờ rclone: {e}")));
                }
            }
        };

        // Đọc nốt các dòng còn lại.
        while let Ok(line) = rx.try_recv() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                if trimmed.contains("ERROR") || trimmed.contains("Failed") {
                    last_error = trimmed.to_string();
                }
                progress(trimmed);
            }
        }

        Ok((status.code().unwrap_or(-1), last_error))
    }
}

fn spawn_line_reader(pipe: Option<impl std::io::Read + Send + 'static>, tx: mpsc::Sender<String>) {
    thread::spawn(move || {
        if let Some(r) = pipe {
            let reader = BufReader::new(r);
            for line in reader.lines().map_while(Result::ok) {
                let _ = tx.send(line);
            }
        }
    });
}

fn kill_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

pub struct DriveTransferFix {
    direction: TransferDirection,
    local_path: PathBuf,
    remote_spec: String,
    exe: String,
    runner: Arc<dyn RcloneTransferRunner>,
    title_text: String,
}

impl DriveTransferFix {
    pub fn upload(
        local_path: PathBuf,
        remote: &str,
        remote_dir: &str,
        runner: Arc<dyn RcloneTransferRunner>,
    ) -> Result<Self, Error> {
        if !local_path.exists() {
            return Err(Error::Other(format!(
                "Không tìm thấy file hoặc thư mục: {}",
                local_path.display()
            )));
        }
        let spec = remote_spec(remote, remote_dir)?;
        let title_text = format!("Upload lên Google Drive ({spec})");
        Ok(Self {
            direction: TransferDirection::Upload,
            local_path,
            remote_spec: spec,
            exe: find_rclone_executable(),
            runner,
            title_text,
        })
    }

    pub fn download(
        remote: &str,
        remote_path: &str,
        local_dir: PathBuf,
        is_dir: bool,
        runner: Arc<dyn RcloneTransferRunner>,
    ) -> Result<Self, Error> {
        if !local_dir.is_dir() {
            return Err(Error::Other(format!(
                "Thư mục lưu không tồn tại: {}",
                local_dir.display()
            )));
        }
        let clean_path = validate_remote_path(remote_path)?;
        let spec = remote_spec(remote, &clean_path)?;
        let target_local = if is_dir {
            if let Some(folder_name) = clean_path.rsplit('/').next().filter(|s| !s.is_empty()) {
                local_dir.join(folder_name)
            } else {
                local_dir
            }
        } else {
            local_dir
        };
        let title_text = format!("Tải về từ Google Drive ({spec})");
        Ok(Self {
            direction: TransferDirection::Download,
            local_path: target_local,
            remote_spec: spec,
            exe: find_rclone_executable(),
            runner,
            title_text,
        })
    }

    pub fn build_args(&self) -> Vec<String> {
        let local = self.local_path.to_string_lossy().into_owned();
        match self.direction {
            TransferDirection::Upload => {
                let mut args = vec![
                    "copy".into(),
                    local,
                    self.remote_spec.clone(),
                    "--bind".into(),
                    "0.0.0.0".into(),
                    "--stats".into(),
                    "2s".into(),
                    "--stats-one-line".into(),
                    "--transfers".into(),
                    "8".into(),
                    "--checkers".into(),
                    "8".into(),
                    "--drive-chunk-size".into(),
                    "64M".into(),
                    "--drive-upload-cutoff".into(),
                    "16M".into(),
                ];
                if self.local_path.is_file() {
                    args.push("--no-traverse".into());
                }
                args
            }
            TransferDirection::Download => vec![
                "copy".into(),
                self.remote_spec.clone(),
                local,
                "--bind".into(),
                "0.0.0.0".into(),
                "--stats".into(),
                "2s".into(),
                "--stats-one-line".into(),
                "--transfers".into(),
                "8".into(),
                "--checkers".into(),
                "8".into(),
                "--multi-thread-streams".into(),
                "4".into(),
            ],
        }
    }
}

impl Fix for DriveTransferFix {
    fn title(&self) -> &str {
        &self.title_text
    }

    fn actions(&self) -> Vec<String> {
        match self.direction {
            TransferDirection::Upload => vec![
                format!("Nguồn trên máy: {}", self.local_path.display()),
                format!("Đích Google Drive: {}", self.remote_spec),
                "Dùng rclone copy (--drive-chunk-size 64M), không xóa file cũ trên Drive."
                    .to_string(),
            ],
            TransferDirection::Download => vec![
                format!("Nguồn Google Drive: {}", self.remote_spec),
                format!("Thư mục lưu trên máy: {}", self.local_path.display()),
                "Dùng rclone copy để tải về máy.".to_string(),
            ],
        }
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        true
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        let args = self.build_args();
        let action_label = match self.direction {
            TransferDirection::Upload => "Upload lên Google Drive",
            TransferDirection::Download => "Tải về từ Google Drive",
        };
        logger::info(&format!("{action_label}: {}", self.remote_spec));
        progress(&format!("Đang bắt đầu {action_label}..."));

        let (code, last_err) = self
            .runner
            .run_transfer(&self.exe, &args, progress, cancel)?;

        if code == 0 {
            Ok(FixResult::succeeded(format!(
                "Đã hoàn tất {action_label} ({}).",
                self.remote_spec
            )))
        } else {
            Ok(FixResult::failed(if last_err.is_empty() {
                format!("{action_label} thất bại (rclone mã thoát {code}).")
            } else {
                format!("{action_label} thất bại: {last_err}")
            }))
        }
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(true)
    }
}

/// Kiểm tra nhanh đường dẫn cục bộ hợp lệ cho upload/download.
pub fn is_existing_path(p: &Path) -> bool {
    p.exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framework::restore_point::{RestorePointStatus, RestorePoints};
    use crate::framework::{FixExecutor, FixOptions, FixOutcome, RestorePointResult};
    use std::sync::Mutex;

    struct FakeTransfer {
        calls: Mutex<Vec<Vec<String>>>,
        exit_code: i32,
    }

    impl RcloneTransferRunner for FakeTransfer {
        fn run_transfer(
            &self,
            _exe: &str,
            args: &[String],
            progress: &mut dyn FnMut(&str),
            cancel: &CancelToken,
        ) -> Result<(i32, String), Error> {
            cancel.check()?;
            self.calls.lock().unwrap().push(args.to_vec());
            progress("50% · 12.5 MiB/s");
            Ok((self.exit_code, String::new()))
        }
    }

    struct NoopRestore;
    impl RestorePoints for NoopRestore {
        fn create(&self, _: &str, _: &CancelToken) -> Result<RestorePointResult, Error> {
            Ok(RestorePointResult::new(RestorePointStatus::Skipped, "test"))
        }
    }

    #[test]
    fn validates_remote_name_and_path() {
        assert_eq!(validate_remote_name("gdrive:").unwrap(), "gdrive");
        assert_eq!(validate_remote_name("my_drive-1").unwrap(), "my_drive-1");
        assert!(validate_remote_name("").is_err());
        assert!(validate_remote_name("bad name").is_err());

        assert_eq!(
            validate_remote_path("/Backup/2026/").unwrap(),
            "Backup/2026"
        );
        assert_eq!(validate_remote_path("").unwrap(), "");
        assert!(validate_remote_path("../secret").is_err());
        assert!(validate_remote_path("a\nb").is_err());

        assert_eq!(remote_spec("gdrive", "").unwrap(), "gdrive:");
        assert_eq!(remote_spec("gdrive", "Backup").unwrap(), "gdrive:Backup");
    }

    #[test]
    fn parses_remotes_and_lsjson() {
        assert_eq!(
            parse_remotes_output("gdrive:\nbackup:\n\n"),
            vec!["gdrive", "backup"]
        );

        let raw = r#"[
            {"Path":"z.zip","Name":"z.zip","Size":1024,"MimeType":"application/zip","ModTime":"2026-01-01T00:00:00Z","IsDir":false},
            {"Path":"Docs","Name":"Docs","Size":-1,"MimeType":"inode/directory","ModTime":"2026-01-02T00:00:00Z","IsDir":true}
        ]"#;
        let entries = parse_lsjson_output(raw).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries[0].is_dir);
        assert_eq!(entries[0].name, "Docs");
        assert_eq!(entries[1].name, "z.zip");
    }

    #[test]
    fn upload_fix_goes_through_executor_with_chunk_size_and_safe_mode() {
        let dir = std::env::temp_dir();
        let runner = Arc::new(FakeTransfer {
            calls: Mutex::new(Vec::new()),
            exit_code: 0,
        });
        let fix = DriveTransferFix::upload(dir, "gdrive", "Backup", runner.clone()).unwrap();
        let exec = FixExecutor::new(Arc::new(NoopRestore));
        let cancel = CancelToken::new();

        // Chế độ an toàn -> chặn
        let blocked = exec.run(
            &fix,
            FixOptions {
                dry_run: false,
                safe_mode: true,
                create_restore_point: false,
            },
            &mut |_| {},
            &cancel,
        );
        assert_eq!(blocked.outcome, FixOutcome::Blocked);
        assert!(runner.calls.lock().unwrap().is_empty());

        // Chạy thật -> gọi rclone copy với --drive-chunk-size 64M
        let real = exec.run(
            &fix,
            FixOptions {
                dry_run: false,
                safe_mode: false,
                create_restore_point: false,
            },
            &mut |_| {},
            &cancel,
        );
        assert_eq!(real.outcome, FixOutcome::Succeeded);
        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0][0], "copy");
        assert!(calls[0].contains(&"--drive-chunk-size".to_string()));
        assert!(calls[0].contains(&"64M".to_string()));
    }

    #[test]
    fn connect_google_drive_passes_discrete_oauth_args() {
        use crate::system::ProcessOutput;

        struct RecordingRunner {
            calls: Mutex<Vec<Vec<String>>>,
        }
        impl ProcessRunner for RecordingRunner {
            fn run(
                &self,
                _program: &str,
                args: &[&str],
                _timeout: Duration,
                _cancel: &CancelToken,
            ) -> Result<ProcessOutput, Error> {
                self.calls
                    .lock()
                    .unwrap()
                    .push(args.iter().map(|s| (*s).to_string()).collect());
                Ok(ProcessOutput {
                    exit_code: 0,
                    output: "OK".into(),
                    error: String::new(),
                    timed_out: false,
                })
            }
            fn run_in(
                &self,
                program: &str,
                args: &[&str],
                _dir: &Path,
                timeout: Duration,
                cancel: &CancelToken,
            ) -> Result<ProcessOutput, Error> {
                self.run(program, args, timeout, cancel)
            }
        }

        let runner = RecordingRunner {
            calls: Mutex::new(Vec::new()),
        };
        let cancel = CancelToken::new();
        assert!(connect_google_drive(&runner, "bad name!", None, None, &cancel).is_err());

        let name = connect_google_drive(&runner, "", None, None, &cancel).unwrap();
        assert_eq!(name, "gdrive");

        let custom = connect_google_drive(
            &runner,
            "drive_congviec",
            Some("cid-123"),
            Some("sec-456"),
            &cancel,
        )
        .unwrap();
        assert_eq!(custom, "drive_congviec");

        let calls = runner.calls.lock().unwrap();
        assert_eq!(
            calls[0],
            vec![
                "config",
                "create",
                "gdrive",
                "drive",
                "scope",
                "drive",
                "config_is_local",
                "true"
            ]
        );
        assert_eq!(
            calls[1],
            vec![
                "config",
                "create",
                "drive_congviec",
                "drive",
                "scope",
                "drive",
                "config_is_local",
                "true",
                "client_id",
                "cid-123",
                "client_secret",
                "sec-456"
            ]
        );
    }
}
