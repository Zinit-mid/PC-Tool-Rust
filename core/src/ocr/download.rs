//! Tải các file cần cho OCR: dữ liệu ngôn ngữ của Tesseract và thư viện pdfium.dll.
//! Mỗi file có địa chỉ CỐ ĐỊNH (ghim theo phiên bản) và mã SHA256 ghim sẵn: tải về sai mã là bỏ.
//! Tải bằng curl.exe có sẵn trong Windows 10/11 (không thêm thư viện), chỉ https, chỉ github.com
//! và githubusercontent.com. Mọi việc ghi file đi qua FixExecutor (là một [`Fix`]).
//! Cải tiến so với C# (TesseractDataFix chỉ kiểm tra kích thước): bắt buộc SHA256.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::framework::{CancelToken, Error, Fix, FixResult, logger};
use crate::sha256;
use crate::system::process::windows_path;
use crate::system::{ProcessRunner, SystemProcessRunner};

use super::tesseract::{LANG_CODES, data_file, tessdata_dir};

/// Một file tải về với địa chỉ và mã SHA256 cố định.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedFile {
    pub url: String,
    pub sha256: String,
    pub min_bytes: u64,
    pub max_bytes: u64,
}

/// Bản ghim của kho tessdata_fast (dự án Tesseract chính thức), commit 8741641 trên nhánh main.
const TESSDATA_BASE: &str = "https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/87416418657359cb625c412a48b6e1d6d41c29bd/";

/// File dữ liệu ngôn ngữ đã ghim. Mã SHA256 đo ngày 28/11/2026 từ đúng địa chỉ trên.
pub fn tessdata_pin(code: &str) -> Option<PinnedFile> {
    let sha = match code {
        "vie" => "79df64caf7bcfb2a27df5042ecb6121e196eada34da774956995747636d5bfa1",
        "eng" => "7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2",
        _ => return None,
    };
    Some(PinnedFile {
        url: format!("{TESSDATA_BASE}{code}.traineddata"),
        sha256: sha.into(),
        min_bytes: TESSDATA_MIN_BYTES,
        max_bytes: 60_000_000,
    })
}

/// Giống `TesseractDataFix.MinBytes` của C#: file nhỏ hơn coi như hỏng.
pub const TESSDATA_MIN_BYTES: u64 = 100_000;

/// Bản PDFium dựng sẵn cho Windows 64-bit, dự án bblanchon/pdfium-binaries, phiên bản chromium/8125
/// (khớp tính năng `pdfium_8125` của crate pdfium-render). Mã SHA256 đo ngày 28/11/2026.
pub const PDFIUM_VERSION: &str = "chromium/8125";
pub fn pdfium_archive_pin() -> PinnedFile {
    PinnedFile {
        url: "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium/8125/pdfium-win-x64.tgz"
            .into(),
        sha256: "9a964261760cff52570aabf038ab346d3a5034dd8b30d0d5fe8861235d356b8b".into(),
        min_bytes: 1_000_000,
        max_bytes: 30_000_000,
    }
}
/// SHA256 của `bin/pdfium.dll` trong gói trên. PCTool kiểm tra mã này MỖI LẦN trước khi nạp dll.
pub const PDFIUM_DLL_SHA256: &str =
    "4b0dec92555d69437bef0df37be630181ab3e83a6823ca264ede355a4f2ef994";

/// Địa chỉ có được phép tải không: chỉ https và chỉ github.com / *.githubusercontent.com.
pub fn host_allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host_port = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host_port.contains('@') {
        return false;
    }
    let host = host_port
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    host == "github.com"
        || host == "githubusercontent.com"
        || host.ends_with(".githubusercontent.com")
}

/// So mã SHA256 của file với mã ghim (không phân biệt hoa thường).
pub fn file_matches(path: &Path, sha: &str) -> bool {
    sha256::hex_of_file(path).is_ok_and(|h| h.eq_ignore_ascii_case(sha))
}

/// Cách tải một file. Bản thật là [`CurlDownloader`]; kiểm thử dùng bản giả.
pub trait Downloader: Send + Sync {
    /// Tải `url` vào `dest` (file chưa có). Không được ghi quá `max_bytes`.
    fn download(
        &self,
        url: &str,
        dest: &Path,
        max_bytes: u64,
        cancel: &CancelToken,
    ) -> Result<(), Error>;
}

/// Tải bằng `%SystemRoot%\System32\curl.exe` (có sẵn từ Windows 10 bản 1803).
pub struct CurlDownloader {
    pub runner: Box<dyn ProcessRunner>,
    pub curl: PathBuf,
}

impl Default for CurlDownloader {
    fn default() -> Self {
        Self {
            runner: Box::new(SystemProcessRunner),
            curl: windows_path(r"System32\curl.exe"),
        }
    }
}

impl CurlDownloader {
    pub fn args(url: &str, dest: &Path, max_bytes: u64) -> Vec<String> {
        vec![
            "--fail".into(),
            "--location".into(),
            "--silent".into(),
            "--show-error".into(),
            "--proto".into(),
            "=https".into(),
            "--proto-redir".into(),
            "=https".into(),
            "--max-redirs".into(),
            "5".into(),
            "--max-filesize".into(),
            max_bytes.to_string(),
            "--connect-timeout".into(),
            "30".into(),
            "--max-time".into(),
            "900".into(),
            "--output".into(),
            dest.to_string_lossy().into_owned(),
            "--write-out".into(),
            "%{url_effective}".into(),
            url.into(),
        ]
    }
}

impl Downloader for CurlDownloader {
    fn download(
        &self,
        url: &str,
        dest: &Path,
        max_bytes: u64,
        cancel: &CancelToken,
    ) -> Result<(), Error> {
        if !host_allowed(url) {
            return Err(Error::other("Địa chỉ tải không được phép."));
        }
        let args = Self::args(url, dest, max_bytes);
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
                "curl báo lỗi (mã {}): {}",
                r.exit_code,
                r.error.trim()
            )));
        }
        let final_url = r.output.trim();
        if !host_allowed(final_url) {
            return Err(Error::other("Địa chỉ sau chuyển hướng không được phép."));
        }
        Ok(())
    }
}

/// Tải một file đã ghim vào `target`: tải ra `target.part`, kiểm tra kích thước + SHA256,
/// rồi mới đổi tên. Lỗi hay dừng thì xóa file `.part` của chính lần này.
fn fetch_pinned(
    d: &dyn Downloader,
    pin: &PinnedFile,
    target: &Path,
    cancel: &CancelToken,
) -> Result<(), Error> {
    let mut part = target.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let _ = std::fs::remove_file(&part);
    let result = (|| {
        d.download(&pin.url, &part, pin.max_bytes, cancel)?;
        let size = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if size < pin.min_bytes || size > pin.max_bytes {
            return Err(Error::other(format!(
                "File tải về có kích thước lạ ({size} byte), đã bỏ."
            )));
        }
        if !file_matches(&part, &pin.sha256) {
            return Err(Error::other("Mã SHA256 của file tải về không khớp, đã bỏ."));
        }
        std::fs::rename(&part, target)
            .map_err(|e| Error::other(format!("Không chép được file: {e}")))
    })();
    let _ = std::fs::remove_file(&part);
    result
}

/// Tải dữ liệu ngôn ngữ (tiếng Việt/Anh) vào thư mục tessdata của Tesseract.
pub struct TesseractDataFix {
    exe: PathBuf,
    pins: Vec<(String, PinnedFile)>,
    downloader: Box<dyn Downloader>,
}

impl TesseractDataFix {
    /// Chỉ nhận mã trong [`LANG_CODES`].
    pub fn new(
        exe: &Path,
        codes: &[&str],
        downloader: Box<dyn Downloader>,
    ) -> Result<Self, String> {
        let mut pins = Vec::new();
        for c in codes {
            if !LANG_CODES.contains(c) {
                return Err("Ngôn ngữ không có trong danh sách.".into());
            }
            if pins.iter().any(|(x, _)| x == c) {
                continue;
            }
            pins.push((
                c.to_string(),
                tessdata_pin(c).ok_or("Ngôn ngữ không có trong danh sách.")?,
            ));
        }
        if pins.is_empty() {
            return Err("Chưa chọn ngôn ngữ.".into());
        }
        Ok(Self {
            exe: exe.to_path_buf(),
            pins,
            downloader,
        })
    }

    pub fn for_this_pc(exe: &Path) -> Result<Self, String> {
        Self::new(exe, LANG_CODES, Box::new(CurlDownloader::default()))
    }

    #[cfg(test)]
    pub(crate) fn with_pins(
        exe: &Path,
        pins: Vec<(String, PinnedFile)>,
        downloader: Box<dyn Downloader>,
    ) -> Self {
        Self {
            exe: exe.to_path_buf(),
            pins,
            downloader,
        }
    }

    fn codes(&self) -> Vec<&str> {
        self.pins.iter().map(|(c, _)| c.as_str()).collect()
    }
}

impl Fix for TesseractDataFix {
    fn title(&self) -> &str {
        "Tải dữ liệu ngôn ngữ cho Tesseract"
    }

    fn actions(&self) -> Vec<String> {
        let files: Vec<String> = self
            .codes()
            .iter()
            .map(|c| format!("{c}.traineddata"))
            .collect();
        vec![
            format!(
                "Tải {} từ kho tessdata_fast của dự án Tesseract chính thức (bản ghim cố định)",
                files.join(", ")
            ),
            format!(
                "Chép vào {}; file đã có thì giữ nguyên, không ghi đè",
                tessdata_dir(&self.exe).display()
            ),
            "Đối chiếu mã SHA256 ghim sẵn, sai là bỏ file; cần Internet".into(),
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
        let dir = tessdata_dir(&self.exe);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return Ok(FixResult::failed(format!(
                "Không tạo được thư mục {}: {e}",
                dir.display()
            )));
        }
        for (code, pin) in &self.pins {
            cancel.check()?;
            let target = data_file(&self.exe, code);
            if target.exists() {
                continue;
            }
            progress(&format!("Đang tải {code}.traineddata..."));
            match fetch_pinned(self.downloader.as_ref(), pin, &target, cancel) {
                Ok(()) => logger::info(&format!("Đã tải {}", target.display())),
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(e) => {
                    return Ok(FixResult::failed(format!(
                        "Không tải được dữ liệu ngôn ngữ {code}: {e}"
                    )));
                }
            }
        }
        Ok(FixResult::succeeded(format!(
            "Đã có dữ liệu ngôn ngữ: {}",
            self.codes().join(", ")
        )))
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(self.pins.iter().all(|(c, _)| {
            std::fs::metadata(data_file(&self.exe, c)).is_ok_and(|m| m.len() >= TESSDATA_MIN_BYTES)
        }))
    }
}

/// Cách giải nén `bin/pdfium.dll` từ gói .tgz vào một thư mục.
pub type Extractor = Box<dyn Fn(&Path, &Path, &CancelToken) -> Result<(), Error> + Send + Sync>;

/// Giải nén bằng `%SystemRoot%\System32\tar.exe` (có sẵn từ Windows 10 bản 1803), chỉ lấy đúng một file.
pub fn tar_extractor() -> Extractor {
    Box::new(|archive, out_dir, cancel| {
        let tar = windows_path(r"System32\tar.exe");
        let a = archive.to_string_lossy();
        let o = out_dir.to_string_lossy();
        let r = SystemProcessRunner.run(
            &tar.to_string_lossy(),
            &["-x", "-z", "-f", &a, "-C", &o, "bin/pdfium.dll"],
            Duration::from_secs(300),
            cancel,
        )?;
        if r.exit_code != 0 || r.timed_out {
            return Err(Error::other(format!(
                "Không giải nén được: {}",
                r.error.trim()
            )));
        }
        Ok(())
    })
}

/// Thư mục đặt pdfium.dll do PCTool tải: `%ProgramData%\PCTool\pdfium`.
pub fn pdfium_install_dir() -> PathBuf {
    crate::framework::paths::data_dir().join("pdfium")
}

/// Tải và cài pdfium.dll (thư viện đọc PDF) vào `%ProgramData%\PCTool\pdfium`.
pub struct PdfiumFix {
    dir: PathBuf,
    archive: PinnedFile,
    dll_sha256: String,
    downloader: Box<dyn Downloader>,
    extract: Extractor,
}

impl PdfiumFix {
    pub fn new(dir: &Path, downloader: Box<dyn Downloader>, extract: Extractor) -> Self {
        Self {
            dir: dir.to_path_buf(),
            archive: pdfium_archive_pin(),
            dll_sha256: PDFIUM_DLL_SHA256.into(),
            downloader,
            extract,
        }
    }

    pub fn for_this_pc() -> Self {
        Self::new(
            &pdfium_install_dir(),
            Box::new(CurlDownloader::default()),
            tar_extractor(),
        )
    }

    #[cfg(test)]
    pub(crate) fn with_pins(mut self, archive: PinnedFile, dll_sha256: &str) -> Self {
        self.archive = archive;
        self.dll_sha256 = dll_sha256.into();
        self
    }

    pub fn target(&self) -> PathBuf {
        self.dir.join("pdfium.dll")
    }

    fn install(&self, work: &Path, cancel: &CancelToken) -> Result<(), Error> {
        let archive = work.join("pdfium-win-x64.tgz");
        fetch_pinned(self.downloader.as_ref(), &self.archive, &archive, cancel)?;
        cancel.check()?;
        (self.extract)(&archive, work, cancel)?;
        let dll = work.join("bin").join("pdfium.dll");
        if !file_matches(&dll, &self.dll_sha256) {
            return Err(Error::other(
                "Mã SHA256 của pdfium.dll trong gói không khớp, đã bỏ.",
            ));
        }
        let target = self.target();
        if target.exists() {
            // File cũ sai mã: đổi tên giữ lại để xem, không xóa thẳng.
            let keep = crate::video::info::unique_path(&self.dir, "pdfium.dll.sai-ma", ".bak");
            std::fs::rename(&target, &keep)
                .map_err(|e| Error::other(format!("Không đổi tên được pdfium.dll cũ: {e}")))?;
            logger::warn(&format!(
                "pdfium.dll cũ sai mã, đã đổi tên thành {}",
                keep.display()
            ));
        }
        std::fs::rename(&dll, &target)
            .map_err(|e| Error::other(format!("Không chép được pdfium.dll: {e}")))
    }
}

impl Fix for PdfiumFix {
    fn title(&self) -> &str {
        "Tải thư viện đọc PDF (PDFium)"
    }

    fn actions(&self) -> Vec<String> {
        vec![
            format!(
                "Tải gói pdfium-win-x64.tgz bản {PDFIUM_VERSION} từ github.com/bblanchon/pdfium-binaries (khoảng 4 MB)"
            ),
            "Đối chiếu mã SHA256 của gói và của pdfium.dll với mã ghim sẵn; sai là bỏ".into(),
            format!(
                "Giải nén bằng tar.exe có sẵn của Windows, chỉ lấy pdfium.dll, chép vào {}",
                self.dir.display()
            ),
            "Đã có pdfium.dll đúng mã thì không làm gì; cần Internet".into(),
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
        if file_matches(&self.target(), &self.dll_sha256) {
            return Ok(FixResult::succeeded("Đã có pdfium.dll đúng phiên bản."));
        }
        if let Err(e) = std::fs::create_dir_all(&self.dir) {
            return Ok(FixResult::failed(format!(
                "Không tạo được thư mục {}: {e}",
                self.dir.display()
            )));
        }
        let work = crate::video::info::unique_path(&self.dir, ".pctool-dang-tai", "");
        if let Err(e) = std::fs::create_dir(&work) {
            return Ok(FixResult::failed(format!(
                "Không tạo được thư mục tạm: {e}"
            )));
        }
        progress("Đang tải thư viện đọc PDF...");
        let r = self.install(&work, cancel);
        let _ = std::fs::remove_dir_all(&work);
        match r {
            Ok(()) => Ok(FixResult::succeeded(format!(
                "Đã cài {}",
                self.target().display()
            ))),
            Err(Error::Cancelled) => Err(Error::Cancelled),
            Err(e) => Ok(FixResult::failed(format!("Không cài được pdfium.dll: {e}"))),
        }
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(file_matches(&self.target(), &self.dll_sha256))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::system::test_doubles::FakeProcessRunner;
    use std::sync::{Arc, Mutex};

    /// Bộ tải giả: ghi `bytes` vào file đích, nhớ các địa chỉ đã tải.
    struct FakeDownloader {
        bytes: Vec<u8>,
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl Downloader for FakeDownloader {
        fn download(
            &self,
            url: &str,
            dest: &Path,
            _max: u64,
            cancel: &CancelToken,
        ) -> Result<(), Error> {
            cancel.check()?;
            self.calls.lock().unwrap().push(url.into());
            std::fs::write(dest, &self.bytes).unwrap();
            Ok(())
        }
    }

    fn fake(bytes: Vec<u8>) -> (Box<FakeDownloader>, Arc<Mutex<Vec<String>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        (
            Box::new(FakeDownloader {
                bytes,
                calls: calls.clone(),
            }),
            calls,
        )
    }

    fn pin_for(bytes: &[u8], url: &str) -> PinnedFile {
        PinnedFile {
            url: url.into(),
            sha256: sha256::hex_of_bytes(bytes),
            min_bytes: TESSDATA_MIN_BYTES,
            max_bytes: 60_000_000,
        }
    }

    // Tương đương OcrTests.Tesseract_DataUrl_OnlyKnownCodes_FromOfficialRepo.
    #[test]
    fn data_url_only_known_codes_from_official_repo() {
        let vie = tessdata_pin("vie").unwrap();
        assert!(
            vie.url
                .starts_with("https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/")
        );
        assert!(vie.url.ends_with("/vie.traineddata"));
        assert_eq!(vie.sha256.len(), 64);
        assert!(tessdata_pin("../x").is_none());
        assert!(host_allowed("https://raw.githubusercontent.com/a/b"));
        assert!(host_allowed("https://github.com/a"));
        assert!(!host_allowed("https://evilgithub.com/a"));
        assert!(!host_allowed("http://github.com/a"));
        assert!(!host_allowed("https://github.com.evil.com/a"));
        assert!(!host_allowed("https://user@evil.com/@github.com"));
        assert!(host_allowed(&pdfium_archive_pin().url));
    }

    // Tương đương OcrTests.DataFix_DownloadsMissing_SkipsExisting_RejectsTinyFile, thêm: sai SHA256 thì bỏ.
    #[test]
    fn data_fix_downloads_missing_skips_existing_rejects_tiny_and_wrong_hash() {
        let dir = TestDir::new("ocr-tessdata");
        let exe = dir.join("tesseract.exe");
        assert!(TesseractDataFix::new(&exe, &["xx"], fake(vec![]).0).is_err());

        let good = vec![7u8; 200_000];
        let (d, calls) = fake(good.clone());
        let pins = vec![
            (
                "vie".to_string(),
                pin_for(&good, "https://raw.githubusercontent.com/x/vie.traineddata"),
            ),
            (
                "eng".to_string(),
                pin_for(&good, "https://raw.githubusercontent.com/x/eng.traineddata"),
            ),
        ];
        let fix = TesseractDataFix::with_pins(&exe, pins.clone(), d);
        std::fs::create_dir_all(tessdata_dir(&exe)).unwrap();
        std::fs::write(data_file(&exe, "eng"), vec![1u8; 200_000]).unwrap();

        let res = fix.execute(&mut |_| {}, &CancelToken::new()).unwrap();
        assert!(res.is_success(), "{res:?}");
        let c = calls.lock().unwrap().clone();
        assert_eq!(c.len(), 1);
        assert!(c[0].ends_with("vie.traineddata"));
        assert!(fix.verify(&CancelToken::new()).unwrap());
        assert!(!dir.join("tessdata/vie.traineddata.part").exists());
        // File đã có không bị ghi đè.
        assert_eq!(
            std::fs::read(data_file(&exe, "eng")).unwrap(),
            vec![1u8; 200_000]
        );

        // File quá nhỏ: bỏ.
        std::fs::remove_file(data_file(&exe, "vie")).unwrap();
        let tiny = vec![1u8; 10];
        let pin_tiny = vec![("vie".to_string(), pin_for(&tiny, "https://github.com/x"))];
        let bad = TesseractDataFix::with_pins(&exe, pin_tiny, fake(tiny).0)
            .execute(&mut |_| {}, &CancelToken::new())
            .unwrap();
        assert!(!bad.is_success());
        assert!(!data_file(&exe, "vie").exists());

        // Đúng kích thước nhưng sai SHA256: bỏ.
        let wrong = TesseractDataFix::with_pins(&exe, pins, fake(vec![9u8; 200_000]).0)
            .execute(&mut |_| {}, &CancelToken::new())
            .unwrap();
        assert!(!wrong.is_success());
        assert!(wrong.message.contains("SHA256"), "{}", wrong.message);
        assert!(!data_file(&exe, "vie").exists());
        assert!(!dir.join("tessdata/vie.traineddata.part").exists());
    }

    #[test]
    fn data_fix_cancel_stops_and_leaves_no_part() {
        let dir = TestDir::new("ocr-tessdata-cancel");
        let exe = dir.join("tesseract.exe");
        let fix = TesseractDataFix::new(&exe, &["vie"], fake(vec![1; 200_000]).0).unwrap();
        let c = CancelToken::new();
        c.cancel();
        assert_eq!(fix.execute(&mut |_| {}, &c).unwrap_err(), Error::Cancelled);
        assert!(!data_file(&exe, "vie").exists());
    }

    #[test]
    fn curl_args_https_only_and_size_limited() {
        let a = CurlDownloader::args("https://github.com/x", Path::new(r"C:\t\a.part"), 1234);
        let s = a.join(" ");
        assert!(s.contains("--proto =https"));
        assert!(s.contains("--proto-redir =https"));
        assert!(s.contains("--max-filesize 1234"));
        assert_eq!(a.last().unwrap(), "https://github.com/x");
    }

    #[test]
    fn curl_rejects_bad_host_and_bad_redirect() {
        let run = FakeProcessRunner::ok("https://evil.example/x");
        let d = CurlDownloader {
            runner: Box::new(run),
            curl: PathBuf::from("curl.exe"),
        };
        let dir = TestDir::new("ocr-curl");
        let e = d
            .download(
                "https://github.com/x",
                &dir.join("a"),
                10,
                &CancelToken::new(),
            )
            .unwrap_err();
        assert!(e.to_string().contains("chuyển hướng"));
        let e = d
            .download(
                "http://github.com/x",
                &dir.join("a"),
                10,
                &CancelToken::new(),
            )
            .unwrap_err();
        assert!(e.to_string().contains("không được phép"));
    }

    fn fake_extractor(dll: Vec<u8>) -> Extractor {
        Box::new(move |_a, out, _c| {
            std::fs::create_dir_all(out.join("bin")).unwrap();
            std::fs::write(out.join("bin").join("pdfium.dll"), &dll).unwrap();
            Ok(())
        })
    }

    #[test]
    fn pdfium_fix_checks_both_hashes_and_cleans_up() {
        let dir = TestDir::new("ocr-pdfium");
        let archive = vec![3u8; 2_000_000];
        let dll = vec![4u8; 1000];
        let pin = PinnedFile {
            url: "https://github.com/x.tgz".into(),
            sha256: sha256::hex_of_bytes(&archive),
            min_bytes: 1,
            max_bytes: 30_000_000,
        };
        let dll_sha = sha256::hex_of_bytes(&dll);

        let fix = PdfiumFix::new(
            &dir.path,
            fake(archive.clone()).0,
            fake_extractor(dll.clone()),
        )
        .with_pins(pin.clone(), &dll_sha);
        assert!(!fix.verify(&CancelToken::new()).unwrap());
        let r = fix.execute(&mut |_| {}, &CancelToken::new()).unwrap();
        assert!(r.is_success(), "{r:?}");
        assert!(fix.verify(&CancelToken::new()).unwrap());
        // Không còn thư mục tạm.
        let left: Vec<_> = std::fs::read_dir(&dir.path)
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");

        // dll trong gói sai mã: không cài, không để lại gì.
        let dir2 = TestDir::new("ocr-pdfium-bad");
        let bad = PdfiumFix::new(
            &dir2.path,
            fake(archive.clone()).0,
            fake_extractor(vec![5u8; 1000]),
        )
        .with_pins(pin.clone(), &dll_sha);
        let r = bad.execute(&mut |_| {}, &CancelToken::new()).unwrap();
        assert!(!r.is_success());
        assert!(!bad.target().exists());
        assert_eq!(std::fs::read_dir(&dir2.path).unwrap().count(), 0);

        // Gói sai mã: không giải nén.
        let wrong = PdfiumFix::new(
            &dir2.path,
            fake(vec![1u8; 2_000_000]).0,
            Box::new(|_, _, _| panic!("không được giải nén")),
        )
        .with_pins(pin, &dll_sha);
        assert!(
            !wrong
                .execute(&mut |_| {}, &CancelToken::new())
                .unwrap()
                .is_success()
        );
    }

    #[test]
    fn pdfium_fix_keeps_old_wrong_dll_renamed() {
        let dir = TestDir::new("ocr-pdfium-old");
        std::fs::write(dir.join("pdfium.dll"), b"cu").unwrap();
        let archive = vec![3u8; 10];
        let dll = vec![4u8; 10];
        let pin = PinnedFile {
            url: "https://github.com/x.tgz".into(),
            sha256: sha256::hex_of_bytes(&archive),
            min_bytes: 1,
            max_bytes: 100,
        };
        let fix = PdfiumFix::new(&dir.path, fake(archive).0, fake_extractor(dll.clone()))
            .with_pins(pin, &sha256::hex_of_bytes(&dll));
        assert!(
            fix.execute(&mut |_| {}, &CancelToken::new())
                .unwrap()
                .is_success()
        );
        assert_eq!(std::fs::read(dir.join("pdfium.dll")).unwrap(), dll);
        assert_eq!(
            std::fs::read(dir.join("pdfium.dll.sai-ma.bak")).unwrap(),
            b"cu"
        );
    }
}
