//! Đo tốc độ mạng Internet: ping, tải về, tải lên. Máy chủ đo: Cloudflare (speed.cloudflare.com).
//!
//! CHỈ ĐỌC: không thay đổi gì trên máy nên không đi qua FixExecutor. Không thêm thư viện:
//! dùng `curl.exe` có sẵn trong Windows 10/11 (xem [`curl::CurlProbe`]).
//!
//! Kết quả chỉ là ước lượng: phụ thuộc máy chủ, giờ cao điểm, Wi-Fi, máy khác đang dùng mạng.

pub mod curl;
pub mod history;

#[cfg(test)]
mod real_tests;
#[cfg(test)]
mod tests;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;

use serde::Serialize;

use crate::framework::{CancelToken, Error};

pub use curl::CurlProbe;
pub use history::{HistoryEntry, HistoryStore};

/// Máy chủ đo duy nhất được phép.
pub const HOST: &str = "speed.cloudflare.com";
/// Tải về: thêm số byte muốn tải vào cuối.
pub const DOWN_URL: &str = "https://speed.cloudflare.com/__down?bytes=";
/// Tải lên: gửi dữ liệu bằng POST.
pub const UP_URL: &str = "https://speed.cloudflare.com/__up";

pub const MB: u64 = 1_000_000;
/// Gói tải về nhỏ nhất / lớn nhất mỗi lần gọi curl.
pub const MIN_CHUNK: u64 = MB;
pub const MAX_CHUNK: u64 = 25 * MB;
/// Cỡ các file tạm dùng để tải lên (chọn file hợp với tốc độ mạng).
pub const UPLOAD_SIZES: [u64; 3] = [MB, 4 * MB, 16 * MB];
/// Mỗi lần gọi curl nên kéo dài khoảng bấy nhiêu giây (để số tạm tính nhảy đều).
const TARGET_CALL_SECS: f64 = 2.0;
/// Chặn vòng lặp vô hạn nếu curl báo thời gian 0.
const MAX_CALLS_PER_STREAM: usize = 200;

/// Một lần đo thời gian phản hồi.
#[derive(Debug, Clone, PartialEq)]
pub struct PingSample {
    pub rtt_ms: f64,
    /// Mã trạm Cloudflare trả lời (ví dụ "HAN"), nếu đọc được.
    pub colo: Option<String>,
}

/// Một lần tải về / tải lên.
#[derive(Debug, Clone, PartialEq)]
pub struct Transfer {
    pub bytes: u64,
    pub secs: f64,
    /// `false` khi bị cắt vì hết giờ (vẫn tính số byte đã nhận được khi tải về).
    pub completed: bool,
}

/// Cách gửi yêu cầu tới máy chủ đo. Bản thật là [`CurlProbe`], test dùng bản giả.
pub trait SpeedProbe: Send + Sync {
    fn ping(&self, cancel: &CancelToken) -> Result<PingSample, Error>;
    /// Tải `bytes` byte (bỏ đi ngay, không ghi ổ đĩa), tối đa `max_secs` giây.
    fn download(&self, bytes: u64, max_secs: u64, cancel: &CancelToken) -> Result<Transfer, Error>;
    /// Gửi nội dung `file` lên, tối đa `max_secs` giây.
    fn upload(&self, file: &Path, max_secs: u64, cancel: &CancelToken) -> Result<Transfer, Error>;
}

/// Cấu hình một lần đo.
#[derive(Debug, Clone)]
pub struct SpeedConfig {
    /// Số luồng chạy cùng lúc (một luồng không đủ để đo mạng nhanh).
    pub streams: usize,
    /// Thời gian đo mỗi phần (tải về, tải lên).
    pub phase_secs: f64,
    pub ping_count: usize,
    /// Giới hạn dữ liệu mỗi phần, dù mạng nhanh đến đâu.
    pub max_phase_bytes: u64,
}

impl Default for SpeedConfig {
    fn default() -> Self {
        Self {
            streams: 4,
            phase_secs: 10.0,
            ping_count: 10,
            max_phase_bytes: 1_000 * MB,
        }
    }
}

/// Kết quả một lần đo.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedResult {
    pub ping_ms: f64,
    /// Mức dao động trung bình giữa các lần ping.
    pub jitter_ms: f64,
    pub download_mbps: f64,
    pub upload_mbps: f64,
    /// Ví dụ "Cloudflare, Hà Nội (HAN)".
    pub server: String,
    pub download_bytes: u64,
    pub upload_bytes: u64,
    /// Câu đánh giá đơn giản theo tốc độ tải về.
    pub rating: String,
}

/// Megabit mỗi giây.
pub fn mbps(bytes: u64, secs: f64) -> f64 {
    if secs <= 0.0 {
        return 0.0;
    }
    bytes as f64 * 8.0 / secs / 1_000_000.0
}

/// Số ở giữa (bỏ được lần đo bất thường). Danh sách rỗng: 0.
pub fn median(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut v = values.to_vec();
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// Mức chênh trung bình giữa hai lần đo liền nhau.
pub fn jitter(values: &[f64]) -> f64 {
    if values.len() < 2 {
        return 0.0;
    }
    let sum: f64 = values.windows(2).map(|w| (w[1] - w[0]).abs()).sum();
    sum / (values.len() - 1) as f64
}

/// Câu đánh giá theo tốc độ tải về.
pub fn rating(download_mbps: f64) -> &'static str {
    if download_mbps < 10.0 {
        "Chậm: xem video HD có thể bị giật, tải file lớn lâu."
    } else if download_mbps < 50.0 {
        "Khá: đủ học / làm việc online, xem video HD."
    } else if download_mbps < 200.0 {
        "Tốt: xem video 4K, họp trực tuyến thoải mái."
    } else {
        "Rất nhanh: tải file lớn, nhiều máy dùng cùng lúc vẫn ổn."
    }
}

/// Tên dễ đọc của trạm Cloudflare.
pub fn server_name(colo: Option<&str>) -> String {
    let Some(code) = colo else {
        return "Cloudflare".to_string();
    };
    let city = match code {
        "HAN" => Some("Hà Nội"),
        "SGN" => Some("TP. Hồ Chí Minh"),
        "DAD" => Some("Đà Nẵng"),
        "HKG" => Some("Hồng Kông"),
        "SIN" => Some("Singapore"),
        "BKK" => Some("Bangkok"),
        "TPE" => Some("Đài Bắc"),
        "NRT" => Some("Tokyo"),
        "KIX" => Some("Osaka"),
        "ICN" => Some("Seoul"),
        _ => None,
    };
    match city {
        Some(c) => format!("Cloudflare, {c} ({code})"),
        None => format!("Cloudflare ({code})"),
    }
}

/// Số kiểu Việt Nam: 95,3.
pub fn format_number(v: f64) -> String {
    format!("{v:.1}").replace('.', ",")
}

/// Địa chỉ có được phép gọi không: chỉ https tới máy chủ đo.
pub fn url_allowed(url: &str) -> bool {
    url.strip_prefix("https://")
        .and_then(|rest| rest.strip_prefix(HOST))
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Gói tải về tiếp theo: đủ cho khoảng 2 giây với tốc độ vừa đo, trong khoảng 1-25 MB.
pub fn next_chunk(last: &Transfer) -> u64 {
    if last.secs <= 0.0 {
        return MAX_CHUNK;
    }
    let want = (last.bytes as f64 / last.secs * TARGET_CALL_SECS) as u64;
    want.clamp(MIN_CHUNK, MAX_CHUNK)
}

/// File tải lên lớn nhất không vượt `want` byte (không có thì file nhỏ nhất).
pub fn pick_upload(files: &[(u64, PathBuf)], want: u64) -> Option<&(u64, PathBuf)> {
    files
        .iter()
        .filter(|(size, _)| *size <= want)
        .max_by_key(|(size, _)| *size)
        .or_else(|| files.iter().min_by_key(|(size, _)| *size))
}

/// Các file tạm để tải lên. Tự xóa khi bỏ đi (kể cả khi lỗi / bấm Dừng).
pub struct UploadFiles {
    pub files: Vec<(u64, PathBuf)>,
}

impl UploadFiles {
    /// Tạo các file [`UPLOAD_SIZES`] trong `dir`. Nội dung giả ngẫu nhiên (không nén được).
    pub fn create(dir: &Path) -> std::io::Result<Self> {
        Self::create_sizes(dir, &UPLOAD_SIZES)
    }

    pub fn create_sizes(dir: &Path, sizes: &[u64]) -> std::io::Result<Self> {
        fs::create_dir_all(dir)?;
        let mut me = Self { files: Vec::new() };
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        for size in sizes {
            let path = dir.join(format!("tai-len-{size}.bin"));
            let mut f = fs::File::create(&path)?;
            me.files.push((*size, path));
            let mut left = *size;
            let mut buf = vec![0u8; 64 * 1024];
            while left > 0 {
                for chunk in buf.chunks_mut(8) {
                    // xorshift64: đủ "ngẫu nhiên" để không nén được, không cần thư viện.
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    let bytes = seed.to_le_bytes();
                    chunk.copy_from_slice(&bytes[..chunk.len()]);
                }
                let n = left.min(buf.len() as u64) as usize;
                f.write_all(&buf[..n])?;
                left -= n as u64;
            }
            f.sync_all()?;
        }
        Ok(me)
    }
}

impl Drop for UploadFiles {
    fn drop(&mut self) {
        for (_, p) in &self.files {
            let _ = fs::remove_file(p);
        }
    }
}

/// Phần đang đo, kèm khoảng % tổng tiến độ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Download,
    Upload,
}

impl Phase {
    fn label(self) -> &'static str {
        match self {
            Phase::Download => "tải về",
            Phase::Upload => "tải lên",
        }
    }

    fn percent_range(self) -> (f64, f64) {
        match self {
            Phase::Download => (10.0, 55.0),
            Phase::Upload => (55.0, 100.0),
        }
    }
}

/// Câu báo khi không gọi được máy chủ đo.
pub const NO_SERVER: &str =
    "Không kết nối được máy chủ đo (speed.cloudflare.com). Hãy kiểm tra Internet rồi thử lại.";

fn no_server(detail: Option<&Error>) -> Error {
    match detail {
        Some(Error::Other(d)) if !d.is_empty() => {
            Error::other(format!("{NO_SERVER}\nChi tiết: {d}"))
        }
        _ => Error::other(NO_SERVER),
    }
}

/// Đo ping: `count` lần, lấy số ở giữa. Lỗi hết thì báo không kết nối được.
fn measure_ping(
    probe: &dyn SpeedProbe,
    count: usize,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<(f64, f64, Option<String>), Error> {
    let mut samples = Vec::new();
    let mut colo = None;
    let mut first_err = None;
    for i in 0..count {
        cancel.check()?;
        match probe.ping(cancel) {
            Ok(s) => {
                samples.push(s.rtt_ms);
                if colo.is_none() {
                    colo = s.colo;
                }
            }
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => {
                first_err.get_or_insert(e);
                // Hai lần đầu đều lỗi: gần như chắc chắn không có mạng, khỏi đợi thêm.
                if samples.is_empty() && i >= 1 {
                    break;
                }
            }
        }
        let pct = ((i + 1) as f64 / count as f64 * 10.0).round();
        progress(&format!("Đang đo ping ({}/{count})... {pct}%", i + 1));
    }
    if samples.is_empty() {
        return Err(no_server(first_err.as_ref()));
    }
    Ok((median(&samples), jitter(&samples), colo))
}

/// Tin nhắn từ một luồng đo về luồng chính.
struct StreamUpdate {
    stream: usize,
    elapsed: f64,
}

struct StreamEnd {
    bytes: u64,
    elapsed: f64,
    error: Option<Error>,
}

#[allow(clippy::too_many_arguments)]
fn run_stream(
    probe: &dyn SpeedProbe,
    phase: Phase,
    cfg: &SpeedConfig,
    uploads: &[(u64, PathBuf)],
    total: &AtomicU64,
    stream: usize,
    tx: mpsc::Sender<StreamUpdate>,
    cancel: &CancelToken,
) -> StreamEnd {
    let mut end = StreamEnd {
        bytes: 0,
        elapsed: 0.0,
        error: None,
    };
    let mut want = MIN_CHUNK;
    for _ in 0..MAX_CALLS_PER_STREAM {
        if cancel.is_cancelled()
            || end.elapsed >= cfg.phase_secs
            || total.load(Ordering::SeqCst) >= cfg.max_phase_bytes
        {
            break;
        }
        let max_secs = (cfg.phase_secs - end.elapsed).ceil().max(1.0) as u64;
        let r = match phase {
            Phase::Download => probe.download(want, max_secs, cancel),
            Phase::Upload => match pick_upload(uploads, want) {
                Some((_, file)) => probe.upload(file, max_secs, cancel),
                None => Err(Error::other("Thiếu file tạm để tải lên.")),
            },
        };
        match r {
            Ok(t) => {
                // Tải lên bị cắt giữa chừng thì không biết máy chủ nhận được bao nhiêu: bỏ.
                if phase == Phase::Upload && !t.completed {
                    break;
                }
                end.elapsed += t.secs.max(0.0);
                end.bytes += t.bytes;
                total.fetch_add(t.bytes, Ordering::SeqCst);
                let _ = tx.send(StreamUpdate {
                    stream,
                    elapsed: end.elapsed,
                });
                if !t.completed {
                    break;
                }
                want = next_chunk(&t);
            }
            Err(e) => {
                end.error = Some(e);
                break;
            }
        }
    }
    end
}

/// Đo một phần (tải về hoặc tải lên) bằng nhiều luồng. Trả (Mbps, tổng byte).
fn measure_phase(
    probe: &dyn SpeedProbe,
    phase: Phase,
    cfg: &SpeedConfig,
    uploads: &[(u64, PathBuf)],
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<(f64, u64), Error> {
    let streams = cfg.streams.max(1);
    let total = AtomicU64::new(0);
    let (tx, rx) = mpsc::channel::<StreamUpdate>();
    let (lo, hi) = phase.percent_range();
    progress(&format!("Đang đo {}... {lo}%", phase.label()));

    let ends: Vec<StreamEnd> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..streams)
            .map(|i| {
                let tx = tx.clone();
                let total = &total;
                s.spawn(move || run_stream(probe, phase, cfg, uploads, total, i, tx, cancel))
            })
            .collect();
        drop(tx);
        let mut elapsed = vec![0.0f64; streams];
        for u in rx {
            elapsed[u.stream] = u.elapsed;
            let secs = elapsed.iter().cloned().fold(0.0, f64::max);
            let speed = mbps(total.load(Ordering::SeqCst), secs);
            let pct = (lo + (secs / cfg.phase_secs).min(1.0) * (hi - lo)).round();
            progress(&format!(
                "Đang đo {}: {} Mbps (tạm tính, {}/{} giây)... {pct}%",
                phase.label(),
                format_number(speed),
                secs.min(cfg.phase_secs).round(),
                cfg.phase_secs.round(),
            ));
        }
        handles
            .into_iter()
            .map(|h| {
                h.join().unwrap_or(StreamEnd {
                    bytes: 0,
                    elapsed: 0.0,
                    error: Some(Error::other("Luồng đo bị lỗi bất ngờ.")),
                })
            })
            .collect()
    });

    cancel.check()?;
    if ends.iter().any(|e| e.error == Some(Error::Cancelled)) {
        return Err(Error::Cancelled);
    }
    let bytes: u64 = ends.iter().map(|e| e.bytes).sum();
    // Các luồng chạy song song: thời gian của cả phần = luồng chạy lâu nhất.
    let secs = ends.iter().map(|e| e.elapsed).fold(0.0, f64::max);
    if bytes == 0 || secs <= 0.0 {
        let err = ends.iter().find_map(|e| e.error.as_ref());
        return Err(match err {
            Some(e) => no_server(Some(e)),
            None => Error::other(format!(
                "Không đo được tốc độ {} (máy chủ không gửi / nhận dữ liệu).",
                phase.label()
            )),
        });
    }
    Ok((mbps(bytes, secs), bytes))
}

/// Đo đủ 3 phần: ping, tải về, tải lên. `uploads`: file tạm để tải lên (xem [`UploadFiles`]).
pub fn run_test(
    probe: &dyn SpeedProbe,
    cfg: &SpeedConfig,
    uploads: &[(u64, PathBuf)],
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<SpeedResult, Error> {
    let (ping_ms, jitter_ms, colo) = measure_ping(probe, cfg.ping_count.max(1), progress, cancel)?;
    let (download_mbps, download_bytes) =
        measure_phase(probe, Phase::Download, cfg, uploads, progress, cancel)?;
    let (upload_mbps, upload_bytes) =
        measure_phase(probe, Phase::Upload, cfg, uploads, progress, cancel)?;
    progress("Đo xong. 100%");
    Ok(SpeedResult {
        ping_ms,
        jitter_ms,
        download_mbps,
        upload_mbps,
        server: server_name(colo.as_deref()),
        download_bytes,
        upload_bytes,
        rating: rating(download_mbps).to_string(),
    })
}

/// Một dòng cho nhật ký.
pub fn log_line(r: &SpeedResult) -> String {
    format!(
        "Đo tốc độ mạng ({}): ping {} ms, tải về {} Mbps, tải lên {} Mbps, dùng {} MB dữ liệu.",
        r.server,
        format_number(r.ping_ms),
        format_number(r.download_mbps),
        format_number(r.upload_mbps),
        (r.download_bytes + r.upload_bytes) / MB
    )
}
