//! Tự cập nhật PCTool từ GitHub Releases của repo PC-Tool-Rust (CLAUDE.md quy tắc 5).
//!
//! - Chỉ tải từ github.com của đúng repo; sau chuyển hướng chỉ nhận github.com / *.githubusercontent.com.
//! - Bắt buộc SHA256: lấy từ file mô tả `pctool-update.json` do CI tạo cùng Release.
//! - Thay file exe là một [`Fix`] (đi qua FixExecutor: xác nhận, chạy thử, Chế độ an toàn, nhật ký).
//!   File đang chạy được đổi tên thành `.old-<giờ>` (Windows cho phép), bản mới đặt vào chỗ cũ.
//!
//! Viết lại từ C# `UpdateValidator` + `UpdateService`. Khác C#: không gọi api.github.com
//! (luật chỉ cho github.com) nên đọc file mô tả qua `releases/latest/download/`.

use std::cmp::Ordering;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::framework::{CancelToken, Error, Fix, FixResult, logger};
use crate::ocr::download::{CurlDownloader, Downloader};
use crate::sha256;
use crate::system::process::windows_path;
use crate::system::{ProcessRunner, SystemProcessRunner};

pub const OWNER: &str = "Zinit-mid";
pub const REPO: &str = "PC-Tool-Rust";
/// Tên file exe trong Release (và tên file phải có khi tự cập nhật).
pub const ASSET: &str = "pctool.exe";
pub const MANIFEST_URL: &str =
    "https://github.com/Zinit-mid/PC-Tool-Rust/releases/latest/download/pctool-update.json";
pub const MAX_MANIFEST_BYTES: u64 = 65_536;
pub const MIN_EXE_BYTES: u64 = 1_000_000;
pub const MAX_EXE_BYTES: u64 = 300_000_000;
const MAX_NOTES_CHARS: usize = 2000;

// ---------------------------------------------------------------- Phiên bản

/// Phiên bản dạng `a.b.c`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// Đọc "0.1.25" hoặc "v0.1.25". Sai dạng thì `None`.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
        let mut it = s.split('.');
        let mut part = || -> Option<u32> {
            let p = it.next()?;
            if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            p.parse().ok()
        };
        let v = Version(part()?, part()?, part()?);
        if it.next().is_some() {
            return None;
        }
        Some(v)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// Bản build tay (không qua CI) mang số này và không bao giờ tự cập nhật đè lên.
pub const DEV_VERSION: Version = Version(0, 1, 0);

/// Phiên bản đang chạy. CI đặt biến `PCTOOL_VERSION` lúc build (0.1.<số lần chạy>);
/// build tay thì là số trong Cargo.toml (0.1.0).
pub fn current_version() -> Version {
    let text = option_env!("PCTOOL_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"));
    Version::parse(text).unwrap_or(DEV_VERSION)
}

// ---------------------------------------------------------------- Kiểm tra link

fn https_parts(url: &str) -> Option<(String, &str)> {
    if url.is_empty()
        || url.len() > 2048
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let rest = url.strip_prefix("https://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    if host.is_empty() || host.contains('@') || host.contains(':') {
        return None;
    }
    Some((host.to_ascii_lowercase(), path))
}

/// Link tải exe ban đầu: https, đúng github.com, đúng `/<owner>/<repo>/releases/download/`.
pub fn is_allowed_initial_url(url: &str, owner: &str, repo: &str) -> bool {
    let Some((host, path)) = https_parts(url) else {
        return false;
    };
    let prefix = format!("/{owner}/{repo}/releases/download/").to_ascii_lowercase();
    host == "github.com"
        && path.to_ascii_lowercase().starts_with(&prefix)
        && !path.contains("..")
        && !path.contains(['?', '#'])
}

/// Địa chỉ sau khi GitHub chuyển hướng: chỉ github.com hoặc *.githubusercontent.com qua https.
pub fn is_allowed_final_url(url: &str) -> bool {
    https_parts(url)
        .is_some_and(|(h, _)| h == "github.com" || h.ends_with(".githubusercontent.com"))
}

/// Đọc mã SHA256: "sha256:<64 hex>" hoặc 64 hex. Trả chữ thường; sai dạng thì `None`.
pub fn parse_sha256(s: &str) -> Option<String> {
    let s = s.trim();
    let h = match s.get(..7) {
        Some(p) if p.eq_ignore_ascii_case("sha256:") => &s[7..],
        _ if s.contains(':') => return None,
        _ => s,
    };
    (h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())).then(|| h.to_ascii_lowercase())
}

// ---------------------------------------------------------------- File mô tả bản mới

/// Bản mới trên GitHub (đã kiểm tra).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: Version,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub notes: String,
}

#[derive(Deserialize)]
struct ManifestFile {
    version: String,
    url: String,
    size: u64,
    sha256: String,
    #[serde(default)]
    notes: String,
}

/// Đọc + kiểm tra `pctool-update.json`.
pub fn parse_manifest(text: &str) -> Result<UpdateInfo, String> {
    if text.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("File mô tả bản mới quá lớn.".into());
    }
    let m: ManifestFile = serde_json::from_str(text.trim_start_matches('\u{FEFF}'))
        .map_err(|_| "File mô tả bản mới không đúng định dạng.".to_string())?;
    let version =
        Version::parse(&m.version).ok_or("Số phiên bản trong file mô tả không hợp lệ.")?;
    if !is_allowed_initial_url(&m.url, OWNER, REPO)
        || !m.url.to_ascii_lowercase().ends_with(&format!("/{ASSET}"))
    {
        return Err("Đường dẫn tải không hợp lệ (không phải từ GitHub của Tool PC).".into());
    }
    let sha256 = parse_sha256(&m.sha256).ok_or(
        "Bản mới không có mã SHA256 hợp lệ nên app từ chối tự cập nhật. Hãy tải bản mới thủ công.",
    )?;
    if !(MIN_EXE_BYTES..=MAX_EXE_BYTES).contains(&m.size) {
        return Err("Kích thước bản mới không hợp lệ.".into());
    }
    let notes: String = m
        .notes
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(MAX_NOTES_CHARS)
        .collect();
    Ok(UpdateInfo {
        version,
        url: m.url,
        size: m.size,
        sha256,
        notes: notes.trim().to_string(),
    })
}

/// Bản trên GitHub có mới hơn bản đang chạy không.
pub fn is_newer(remote: Version, current: Version) -> bool {
    remote.cmp(&current) == Ordering::Greater
}

/// Kiểm tra file đã tải. `sha256` là bắt buộc (giống C# `VerifyFileAsync`).
pub fn verify_file(path: &Path, expected_size: u64, sha256: &str) -> Result<(), String> {
    if parse_sha256(sha256).is_none() {
        return Err(
            "Không có mã SHA256 cho bản này nên app từ chối tự cập nhật. Hãy tải bản mới thủ công."
                .into(),
        );
    }
    let len = std::fs::metadata(path)
        .map_err(|e| format!("Không đọc được file tải về: {e}"))?
        .len();
    if len < MIN_EXE_BYTES {
        return Err("File tải về quá nhỏ, có thể bị lỗi.".into());
    }
    if expected_size > 0 && len != expected_size {
        return Err("File tải về không đủ dung lượng.".into());
    }
    let mut head = [0u8; 2];
    use std::io::Read;
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .map_err(|_| "File tải về không phải file chạy của Windows.".to_string())?;
    if &head != b"MZ" {
        return Err("File tải về không phải file chạy của Windows.".into());
    }
    let hash = sha256::hex_of_file(path).map_err(|e| format!("Không đọc được file tải về: {e}"))?;
    if !hash.eq_ignore_ascii_case(sha256.trim_start_matches("sha256:")) {
        return Err("Mã kiểm tra (SHA256) không khớp, đã hủy cập nhật.".into());
    }
    Ok(())
}

// ---------------------------------------------------------------- Tải

/// Tải bằng curl.exe có sẵn trong Windows, chặt hơn bộ tải OCR: link đầu phải là file mô tả
/// hoặc link Release của đúng repo; link sau chuyển hướng chỉ github.com / *.githubusercontent.com.
pub struct UpdateDownloader {
    pub runner: Box<dyn ProcessRunner>,
    pub curl: PathBuf,
}

impl Default for UpdateDownloader {
    fn default() -> Self {
        Self {
            runner: Box::new(SystemProcessRunner),
            curl: windows_path(r"System32\curl.exe"),
        }
    }
}

impl Downloader for UpdateDownloader {
    fn download(
        &self,
        url: &str,
        dest: &Path,
        max_bytes: u64,
        cancel: &CancelToken,
    ) -> Result<(), Error> {
        if url != MANIFEST_URL && !is_allowed_initial_url(url, OWNER, REPO) {
            return Err(Error::other("Địa chỉ tải không được phép."));
        }
        let args = CurlDownloader::args(url, dest, max_bytes);
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let r = self.runner.run(
            &self.curl.to_string_lossy(),
            &refs,
            Duration::from_secs(20 * 60),
            cancel,
        )?;
        if r.timed_out {
            return Err(Error::other("Tải quá lâu nên đã dừng."));
        }
        if r.exit_code != 0 {
            return Err(Error::other(format!(
                "Không tải được (curl mã {}): {}",
                r.exit_code,
                r.error.trim()
            )));
        }
        if !is_allowed_final_url(r.output.trim()) {
            let _ = std::fs::remove_file(dest);
            return Err(Error::other(
                "Máy chủ tải về không nằm trong danh sách cho phép, đã hủy.",
            ));
        }
        Ok(())
    }
}

/// Đọc file mô tả trên GitHub và so với bản đang chạy. `Ok(None)`: đang dùng bản mới nhất.
/// `work_dir`: nơi để file tạm (tự xóa).
pub fn check(
    downloader: &dyn Downloader,
    current: Version,
    work_dir: &Path,
    cancel: &CancelToken,
) -> Result<Option<UpdateInfo>, Error> {
    std::fs::create_dir_all(work_dir)
        .map_err(|e| Error::other(format!("Không tạo được thư mục tạm: {e}")))?;
    let tmp = work_dir.join(format!("pctool-update-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let result = (|| {
        downloader.download(MANIFEST_URL, &tmp, MAX_MANIFEST_BYTES, cancel)?;
        let len = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
        if len > MAX_MANIFEST_BYTES {
            return Err(Error::other("File mô tả bản mới quá lớn."));
        }
        let text = std::fs::read_to_string(&tmp)
            .map_err(|_| Error::other("File mô tả bản mới không đọc được."))?;
        let info = parse_manifest(&text).map_err(Error::other)?;
        Ok(is_newer(info.version, current).then_some(info))
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

// ---------------------------------------------------------------- Thay file exe

fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let mut s = exe.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Lý do không tự cập nhật được (None = được).
pub fn blocker(exe: &Path, current: Version) -> Option<String> {
    if current == DEV_VERSION {
        return Some("Đây là bản thử (0.1.0, không build từ GitHub) nên không tự cập nhật.".into());
    }
    // Người dùng hay đổi tên file (ví dụ "Tool PC.exe"): chỉ cần là file .exe, vì ta thay
    // đúng file đang chạy theo đường dẫn. Bản tải về vẫn bắt buộc khớp SHA256 và đúng link GitHub.
    let is_exe = exe
        .extension()
        .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("exe"));
    if !is_exe {
        return Some(format!(
            "Chỉ tự cập nhật được khi chạy file .exe (đang chạy: {}).",
            exe.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        ));
    }
    None
}

/// Cập nhật PCTool: tải bản mới, kiểm tra, thay file exe đang chạy (giữ bản cũ `.old-<giờ>`).
/// App tự mở lại bản mới sau khi việc này thành công.
pub struct UpdateFix {
    exe: PathBuf,
    info: UpdateInfo,
    stamp: String,
    title: String,
    downloader: Box<dyn Downloader>,
    startup_probe: Option<Box<dyn ProcessRunner>>,
}

impl UpdateFix {
    /// `stamp`: giờ dạng yyyyMMddHHmmss, cho tên bản cũ.
    pub fn new(
        exe: &Path,
        info: UpdateInfo,
        current: Version,
        stamp: &str,
        downloader: Box<dyn Downloader>,
    ) -> Result<Self, String> {
        if let Some(b) = blocker(exe, current) {
            return Err(b);
        }
        if !is_newer(info.version, current) {
            return Err("Đang dùng bản mới nhất.".into());
        }
        if !is_allowed_initial_url(&info.url, OWNER, REPO) || parse_sha256(&info.sha256).is_none() {
            return Err("Thông tin bản mới không hợp lệ.".into());
        }
        if stamp.is_empty() || !stamp.bytes().all(|b| b.is_ascii_digit()) {
            return Err("Giờ không hợp lệ.".into());
        }
        Ok(Self {
            exe: exe.to_path_buf(),
            title: format!("Cập nhật Tool PC lên bản {}", info.version),
            info,
            stamp: stamp.into(),
            downloader,
            startup_probe: None,
        })
    }

    pub fn with_startup_probe(mut self, runner: Box<dyn ProcessRunner>) -> Self {
        self.startup_probe = Some(runner);
        self
    }

    pub fn exe(&self) -> &Path {
        &self.exe
    }

    fn new_path(&self) -> PathBuf {
        sibling(&self.exe, ".new")
    }

    fn old_path(&self) -> PathBuf {
        sibling(&self.exe, &format!(".old-{}", self.stamp))
    }
}

impl Fix for UpdateFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        vec![
            format!(
                "Tải bản {} ({:.1} MB) từ GitHub của Tool PC: {}",
                self.info.version,
                self.info.size as f64 / 1_048_576.0,
                self.info.url
            ),
            format!(
                "Kiểm tra mã SHA256 {} (sai là hủy, không thay gì)",
                self.info.sha256
            ),
            format!(
                "Đổi tên file đang chạy {} thành {}",
                self.exe.display(),
                self.old_path().display()
            ),
            "Đặt bản mới vào chỗ cũ (lỗi thì trả lại bản cũ), rồi mở lại Tool PC".into(),
        ]
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        // Bản cũ còn giữ ở file .old cho tới lần mở app sau.
        true
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        let new = self.new_path();
        let old = self.old_path();
        let _ = std::fs::remove_file(&new);
        progress(&format!("Đang tải bản {}...", self.info.version));
        let fetched = self
            .downloader
            .download(&self.info.url, &new, MAX_EXE_BYTES, cancel)
            .and_then(|()| {
                progress("Đang kiểm tra mã SHA256...");
                verify_file(&new, self.info.size, &self.info.sha256).map_err(Error::other)
            })
            .and_then(|()| cancel.check());
        if let Err(e) = fetched {
            let _ = std::fs::remove_file(&new);
            return Err(e);
        }
        if old.exists() {
            let _ = std::fs::remove_file(&new);
            return Ok(FixResult::failed(
                "Đã có bản sao lưu cùng tên. Hãy thử lại sau.",
            ));
        }
        progress("Đang thay file...");
        if let Err(e) = std::fs::rename(&self.exe, &old) {
            let _ = std::fs::remove_file(&new);
            return Ok(FixResult::failed(format!(
                "Không đổi tên được file đang chạy ({e}). Hãy đóng hẳn mọi cửa sổ Tool PC, mở lại rồi cập nhật lần nữa."
            )));
        }
        if let Err(e) = std::fs::rename(&new, &self.exe) {
            let back = std::fs::rename(&old, &self.exe);
            let _ = std::fs::remove_file(&new);
            return Ok(FixResult::failed(match back {
                Ok(()) => format!("Không đặt được bản mới ({e}). Đã trả lại bản cũ."),
                Err(b) => format!(
                    "Không đặt được bản mới ({e}) và không trả lại được bản cũ ({b}). Bản cũ nằm ở {}.",
                    old.display()
                ),
            }));
        }
        if let Some(probe) = &self.startup_probe {
            progress("Đang tự kiểm tra giao diện bản mới. Bản cũ vẫn được giữ lại…");
            let check = verify_file(&self.exe, self.info.size, &self.info.sha256)
                .map_err(Error::other)
                .and_then(|()| {
                    probe.run(
                        &self.exe.to_string_lossy(),
                        &["--tu-kiem"],
                        Duration::from_secs(135),
                        cancel,
                    )
                })
                .and_then(|r| {
                    if r.timed_out || r.exit_code != 0 {
                        Err(Error::other(format!(
                            "Bản mới không vượt qua tự kiểm tra (mã {}).",
                            r.exit_code
                        )))
                    } else {
                        cancel.check()?;
                        verify_file(&self.exe, self.info.size, &self.info.sha256)
                            .map_err(Error::other)
                    }
                });
            if let Err(reason) = check {
                progress("Đang khôi phục bản cũ…");
                // Thay thế trực tiếp để không bỏ trống đường dẫn nếu bản mới còn bị khóa.
                if let Err(e) = std::fs::rename(&old, &self.exe) {
                    return Ok(FixResult::failed(format!(
                        "Tự kiểm tra thất bại. Không tự khôi phục được ({e}). Bản cũ nằm tại {}",
                        old.display()
                    )));
                }
                logger::info("Đã khôi phục bản cũ sau khi tự kiểm tra thất bại hoặc bị dừng.");
                return match reason {
                    Error::Cancelled => Err(Error::Cancelled),
                    Error::Other(m) => Ok(FixResult::failed(format!("{m} Đã khôi phục bản cũ."))),
                };
            }
        }
        logger::info(&format!(
            "Đã cập nhật Tool PC lên bản {} (bản cũ: {}).",
            self.info.version,
            old.display()
        ));
        Ok(FixResult::succeeded(format!(
            "Đã cập nhật lên bản {}. Tool PC sẽ mở lại.",
            self.info.version
        )))
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(sha256::hex_of_file(&self.exe).is_ok_and(|h| h.eq_ignore_ascii_case(&self.info.sha256)))
    }
}

/// Dọn file `.new` / `.old-*` còn sót từ lần cập nhật trước (file còn khóa thì để lần sau).
/// Trả số file đã xóa.
pub fn cleanup_leftovers(exe: &Path) -> usize {
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name()) else {
        return 0;
    };
    let name = name.to_string_lossy().to_ascii_lowercase();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut n = 0;
    for e in rd.flatten() {
        let f = e.file_name().to_string_lossy().to_ascii_lowercase();
        let Some(rest) = f.strip_prefix(&name) else {
            continue;
        };
        let ok = rest == ".new"
            || rest
                .strip_prefix(".old-")
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
        if ok && e.file_type().is_ok_and(|t| t.is_file()) && std::fs::remove_file(e.path()).is_ok()
        {
            n += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use std::sync::{Arc, Mutex};

    const O: &str = "Zinit-mid";
    const R: &str = "PC-Tool-Rust";

    #[test]
    fn initial_url() {
        let cases = [
            (
                "https://github.com/Zinit-mid/PC-Tool-Rust/releases/download/v0.1.23/pctool.exe",
                true,
            ),
            (
                "https://github.com/zinit-mid/pc-tool-rust/releases/download/v1/pctool.exe",
                true,
            ),
            (
                "http://github.com/Zinit-mid/PC-Tool-Rust/releases/download/v1/pctool.exe",
                false,
            ),
            (
                "https://evil.com/Zinit-mid/PC-Tool-Rust/releases/download/v1/pctool.exe",
                false,
            ),
            (
                "https://github.com.evil.com/Zinit-mid/PC-Tool-Rust/releases/download/v1/pctool.exe",
                false,
            ),
            (
                "https://user@github.com/Zinit-mid/PC-Tool-Rust/releases/download/v1/pctool.exe",
                false,
            ),
            (
                "https://github.com:444/Zinit-mid/PC-Tool-Rust/releases/download/v1/pctool.exe",
                false,
            ),
            (
                "https://github.com/other/repo/releases/download/v1/pctool.exe",
                false,
            ),
            (
                "https://github.com/Zinit-mid/PC-Tool-Rust/archive/main.zip",
                false,
            ),
            (
                "https://github.com/Zinit-mid/PC-Tool-Rust/releases/download/../../x/pctool.exe",
                false,
            ),
            ("", false),
            ("https://github.com/Zinit-mid/x y", false),
        ];
        for (url, ok) in cases {
            assert_eq!(is_allowed_initial_url(url, O, R), ok, "{url}");
        }
    }

    #[test]
    fn final_url() {
        let cases = [
            ("https://github.com/a/b", true),
            ("https://release-assets.githubusercontent.com/x", true),
            ("https://objects.githubusercontent.com/x", true),
            ("https://githubusercontent.com.evil.com/x", false),
            ("https://evilgithubusercontent.com/x", false),
            ("http://objects.githubusercontent.com/x", false),
            ("https://evil.com/x", false),
            ("", false),
        ];
        for (url, ok) in cases {
            assert_eq!(is_allowed_final_url(url), ok, "{url}");
        }
    }

    #[test]
    fn sha256_parse() {
        let h = "A".repeat(64);
        assert_eq!(parse_sha256(&format!("sha256:{h}")), Some("a".repeat(64)));
        assert_eq!(parse_sha256(&h), Some("a".repeat(64)));
        assert_eq!(parse_sha256(""), None);
        assert_eq!(parse_sha256(&format!("sha1:{h}")), None);
        assert_eq!(parse_sha256("sha256:abc"), None);
        assert_eq!(parse_sha256(&format!("sha256:{}", "g".repeat(64))), None);
    }

    #[test]
    fn versions() {
        assert_eq!(Version::parse("v0.1.25"), Some(Version(0, 1, 25)));
        assert_eq!(Version::parse("1.2.3").unwrap().to_string(), "1.2.3");
        for bad in ["", "1.2", "1.2.3.4", "1.x.3", "-1.2.3", "1..3"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert!(is_newer(Version(0, 1, 10), Version(0, 1, 9)));
        assert!(!is_newer(Version(0, 1, 9), Version(0, 1, 9)));
        assert!(!is_newer(Version(0, 1, 8), Version(0, 1, 9)));
        assert!(Version::parse(&current_version().to_string()).is_some());
    }

    fn exe_bytes(size: usize) -> Vec<u8> {
        let mut b: Vec<u8> = (0..size).map(|i| (i * 7 % 251) as u8).collect();
        b[0] = b'M';
        b[1] = b'Z';
        b
    }

    fn manifest(version: &str, data: &[u8]) -> String {
        serde_json::json!({
            "version": version,
            "url": format!("https://github.com/Zinit-mid/PC-Tool-Rust/releases/download/v{version}/pctool.exe"),
            "size": data.len(),
            "sha256": sha256::hex_of_bytes(data),
            "notes": "Bước 6\u{0007}: tự cập nhật",
        })
        .to_string()
    }

    #[test]
    fn manifest_checked() {
        let data = exe_bytes(1_200_000);
        let info = parse_manifest(&manifest("0.1.30", &data)).unwrap();
        assert_eq!(info.version, Version(0, 1, 30));
        assert_eq!(info.sha256, sha256::hex_of_bytes(&data).to_lowercase());
        assert_eq!(info.notes, "Bước 6: tự cập nhật", "bỏ ký tự điều khiển");

        let bad = |f: &dyn Fn(&mut serde_json::Value)| {
            let mut v: serde_json::Value =
                serde_json::from_str(&manifest("0.1.30", &data)).unwrap();
            f(&mut v);
            parse_manifest(&v.to_string()).is_err()
        };
        assert!(bad(&|v| v["sha256"] = "".into()));
        assert!(bad(&|v| v["sha256"] = "abc".into()));
        assert!(bad(&|v| v["version"] = "0.1".into()));
        assert!(bad(&|v| {
            v["url"] =
                "https://evil.com/Zinit-mid/PC-Tool-Rust/releases/download/v1/pctool.exe".into()
        }));
        assert!(bad(&|v| {
            v["url"] =
                "https://github.com/Zinit-mid/PC-Tool-Rust/releases/download/v1/other.exe".into()
        }));
        assert!(bad(&|v| v["size"] = 10.into()));
        assert!(parse_manifest("không phải json").is_err());
        assert!(parse_manifest(&" ".repeat(70_000)).is_err());
    }

    #[test]
    fn verify_downloaded_file() {
        let t = TestDir::new("upd-verify");
        let data = exe_bytes(1_200_000);
        let p = t.path.join("a.exe");
        std::fs::write(&p, &data).unwrap();
        let sha = sha256::hex_of_bytes(&data);
        assert!(verify_file(&p, data.len() as u64, &sha).is_ok());
        assert!(
            verify_file(&p, 0, &sha).is_ok(),
            "không biết kích thước thì bỏ qua so kích thước"
        );
        assert!(verify_file(&p, data.len() as u64, "").is_err(), "thiếu mã");
        assert!(
            verify_file(&p, data.len() as u64, &"0".repeat(64)).is_err(),
            "sai mã"
        );
        assert!(
            verify_file(&p, data.len() as u64 + 1, &sha).is_err(),
            "sai kích thước"
        );

        let mut not_exe = data.clone();
        not_exe[0] = b'X';
        std::fs::write(&p, &not_exe).unwrap();
        assert!(verify_file(&p, data.len() as u64, &sha256::hex_of_bytes(&not_exe)).is_err());

        let small = exe_bytes(1000);
        std::fs::write(&p, &small).unwrap();
        assert!(
            verify_file(&p, 1000, &sha256::hex_of_bytes(&small)).is_err(),
            "quá nhỏ"
        );
    }

    /// Bộ tải giả: trả nội dung theo link.
    struct Fake {
        files: Vec<(String, Vec<u8>)>,
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl Downloader for Fake {
        fn download(
            &self,
            url: &str,
            dest: &Path,
            max: u64,
            cancel: &CancelToken,
        ) -> Result<(), Error> {
            cancel.check()?;
            self.calls.lock().unwrap().push(url.into());
            let (_, data) = self
                .files
                .iter()
                .find(|(u, _)| u == url)
                .ok_or_else(|| Error::other("404"))?;
            assert!(data.len() as u64 <= max);
            std::fs::write(dest, data).unwrap();
            Ok(())
        }
    }

    fn fake(files: Vec<(String, Vec<u8>)>) -> (Box<Fake>, Arc<Mutex<Vec<String>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        (
            Box::new(Fake {
                files,
                calls: calls.clone(),
            }),
            calls,
        )
    }

    #[test]
    fn check_reads_manifest_and_compares() {
        let t = TestDir::new("upd-check");
        let data = exe_bytes(1_100_000);
        let (d, calls) = fake(vec![(
            MANIFEST_URL.into(),
            manifest("0.1.30", &data).into_bytes(),
        )]);
        let c = CancelToken::new();
        let info = check(d.as_ref(), Version(0, 1, 29), &t.path, &c)
            .unwrap()
            .unwrap();
        assert_eq!(info.version, Version(0, 1, 30));
        assert!(
            check(d.as_ref(), Version(0, 1, 30), &t.path, &c)
                .unwrap()
                .is_none()
        );
        assert_eq!(calls.lock().unwrap()[0], MANIFEST_URL);
        assert_eq!(
            std::fs::read_dir(&t.path).unwrap().count(),
            0,
            "xóa file tạm"
        );

        let (d, _) = fake(vec![(MANIFEST_URL.into(), b"{}".to_vec())]);
        assert!(check(d.as_ref(), Version(0, 1, 1), &t.path, &c).is_err());
        let (d, _) = fake(vec![]);
        assert!(
            check(d.as_ref(), Version(0, 1, 1), &t.path, &c).is_err(),
            "không có mạng"
        );
    }

    fn setup(t: &TestDir, data: &[u8], version: &str) -> (PathBuf, UpdateInfo) {
        let exe = t.path.join("pctool.exe");
        std::fs::write(&exe, exe_bytes(1_000_500)).unwrap();
        (exe, parse_manifest(&manifest(version, data)).unwrap())
    }

    #[test]
    fn update_fix_replaces_exe_and_keeps_old() {
        let t = TestDir::new("upd-fix");
        let data = exe_bytes(1_300_000);
        let (exe, info) = setup(&t, &data, "0.1.30");
        let old_bytes = std::fs::read(&exe).unwrap();
        let (d, calls) = fake(vec![(info.url.clone(), data.clone())]);
        let fix =
            UpdateFix::new(&exe, info.clone(), Version(0, 1, 29), "20261129101500", d).unwrap();
        assert!(fix.actions().iter().any(|a| a.contains(&info.sha256)));
        let c = CancelToken::new();
        let r = fix.execute(&mut |_| {}, &c).unwrap();
        assert!(r.is_success(), "{}", r.message);
        assert_eq!(std::fs::read(&exe).unwrap(), data);
        let old = t.path.join("pctool.exe.old-20261129101500");
        assert_eq!(std::fs::read(&old).unwrap(), old_bytes);
        assert!(fix.verify(&c).unwrap());
        assert_eq!(calls.lock().unwrap().len(), 1);

        // Lần mở sau dọn bản cũ; file khác không bị đụng.
        std::fs::write(t.path.join("pctool.exe.new"), b"x").unwrap();
        std::fs::write(t.path.join("pctool.exe.old-abc"), b"x").unwrap();
        std::fs::write(t.path.join("ghi-chu.txt"), b"x").unwrap();
        assert_eq!(cleanup_leftovers(&exe), 2);
        assert!(!old.exists());
        assert!(t.path.join("pctool.exe.old-abc").exists());
        assert!(t.path.join("ghi-chu.txt").exists());
        assert!(exe.exists());
    }

    #[test]
    fn failed_startup_restores_previous_binary() {
        let t = TestDir::new("upd-rollback");
        let data = exe_bytes(1_300_000);
        let (exe, info) = setup(&t, &data, "0.1.30");
        let old = std::fs::read(&exe).unwrap();
        let (d, _) = fake(vec![(info.url.clone(), data)]);
        let probe = crate::system::test_doubles::FakeProcessRunner::returning(Err(Error::other(
            "Lỗi khởi động",
        )));
        let fix = UpdateFix::new(&exe, info, Version(0, 1, 29), "20261213140000", d)
            .unwrap()
            .with_startup_probe(Box::new(probe));
        let result = fix.execute(&mut |_| {}, &CancelToken::new()).unwrap();
        assert!(!result.is_success());
        assert!(result.message.contains("Đã khôi phục"));
        assert_eq!(std::fs::read(exe).unwrap(), old);
    }

    #[test]
    fn update_fix_refuses_bad_download_and_keeps_exe() {
        let t = TestDir::new("upd-bad");
        let data = exe_bytes(1_300_000);
        let (exe, info) = setup(&t, &data, "0.1.30");
        let before = std::fs::read(&exe).unwrap();
        let mut tampered = data.clone();
        tampered[100] ^= 1;
        let (d, _) = fake(vec![(info.url.clone(), tampered)]);
        let fix = UpdateFix::new(&exe, info, Version(0, 1, 29), "20261129101500", d).unwrap();
        let e = fix.execute(&mut |_| {}, &CancelToken::new()).unwrap_err();
        assert!(e.to_string().contains("SHA256"), "{e}");
        assert_eq!(std::fs::read(&exe).unwrap(), before, "giữ nguyên bản cũ");
        assert_eq!(
            std::fs::read_dir(&t.path).unwrap().count(),
            1,
            "không để lại file .new"
        );

        // Bấm Dừng: không thay gì.
        let (exe2, info2) = setup(&TestDir::new("upd-cancel"), &data, "0.1.30");
        let (d, _) = fake(vec![(info2.url.clone(), data.clone())]);
        let fix = UpdateFix::new(&exe2, info2, Version(0, 1, 29), "1", d).unwrap();
        let c = CancelToken::new();
        c.cancel();
        assert!(fix.execute(&mut |_| {}, &c).is_err());
        assert!(!sibling(&exe2, ".new").exists());
    }

    #[test]
    fn update_fix_blocked_cases() {
        let t = TestDir::new("upd-block");
        let data = exe_bytes(1_300_000);
        let (exe, info) = setup(&t, &data, "0.1.30");
        let mk = |exe: &Path, cur: Version, stamp: &str| {
            let (d, _) = fake(vec![]);
            UpdateFix::new(exe, info.clone(), cur, stamp, d).err()
        };
        assert!(mk(&exe, DEV_VERSION, "1").unwrap().contains("bản thử"));
        assert!(
            mk(&t.path.join("khac.txt"), Version(0, 1, 2), "1")
                .unwrap()
                .contains(".exe")
        );
        // Đổi tên file .exe vẫn được.
        assert!(mk(&t.path.join("Tool PC.exe"), Version(0, 1, 2), "1").is_none());
        assert!(
            mk(&exe, Version(0, 1, 30), "1")
                .unwrap()
                .contains("mới nhất")
        );
        assert!(mk(&exe, Version(0, 1, 2), "../x").is_some());
        let mut bad = info.clone();
        bad.url = "https://evil.com/x/pctool.exe".into();
        let (d, _) = fake(vec![]);
        assert!(UpdateFix::new(&exe, bad, Version(0, 1, 2), "1", d).is_err());
    }

    #[test]
    fn real_downloader_refuses_other_links() {
        let d = UpdateDownloader::default();
        let c = CancelToken::new();
        let t = TestDir::new("upd-real");
        for url in [
            "https://evil.com/pctool-update.json",
            "https://github.com/other/repo/releases/download/v1/pctool.exe",
            "http://github.com/Zinit-mid/PC-Tool-Rust/releases/download/v1/pctool.exe",
        ] {
            assert!(d.download(url, &t.path.join("x"), 10, &c).is_err(), "{url}");
        }
    }
}
