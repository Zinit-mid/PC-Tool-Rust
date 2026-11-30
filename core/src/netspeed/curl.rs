//! Gọi máy chủ đo bằng `%SystemRoot%\System32\curl.exe` (có sẵn từ Windows 10 bản 1803).
//! Danh sách tham số riêng từng cái, không qua shell. Chỉ https, không cho chuyển hướng.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{DOWN_URL, PingSample, SpeedProbe, Transfer, UP_URL, url_allowed};
use crate::framework::{CancelToken, Error};
use crate::system::process::windows_path;
use crate::system::{ProcessOutput, ProcessRunner, SystemProcessRunner};

/// Mã thoát của curl khi hết thời gian `--max-time`.
pub const CURL_TIMEOUT: i32 = 28;
/// Dấu đầu dòng số liệu curl in ra cuối cùng (`--write-out`).
const MARK: &str = "PCTOOL ";
/// Chỉ dùng biến có từ curl rất cũ (Windows 10 bản đầu có curl 7.55).
const WRITE_OUT: &str = "\\nPCTOOL %{http_code} %{size_download} %{size_upload} %{time_total} %{time_namelookup} %{time_connect}\\n";
/// Thời gian chờ kết nối.
const CONNECT_TIMEOUT_SECS: u64 = 5;
/// Ping: mỗi lần tối đa bấy nhiêu giây.
const PING_MAX_SECS: u64 = 5;

/// Nơi bỏ dữ liệu tải về (không ghi ra ổ đĩa).
#[cfg(windows)]
const NULL_DEVICE: &str = "NUL";
#[cfg(not(windows))]
const NULL_DEVICE: &str = "/dev/null";

/// Số liệu curl in ra sau mỗi lần gọi.
#[derive(Debug, Clone, PartialEq)]
pub struct CurlStats {
    pub http_code: u16,
    pub size_download: u64,
    pub size_upload: u64,
    pub time_total: f64,
    pub time_namelookup: f64,
    pub time_connect: f64,
}

fn number(s: &str) -> Option<f64> {
    let v: f64 = s.replace(',', ".").parse().ok()?;
    (v.is_finite() && v >= 0.0).then_some(v)
}

/// Đọc dòng số liệu cuối cùng (bắt đầu bằng "PCTOOL ").
pub fn parse_stats(output: &str) -> Option<CurlStats> {
    let line = output
        .lines()
        .rev()
        .find_map(|l| l.trim().strip_prefix(MARK.trim_end()))?;
    let f: Vec<&str> = line.split_whitespace().collect();
    if f.len() != 6 {
        return None;
    }
    Some(CurlStats {
        http_code: f[0].parse().ok()?,
        size_download: number(f[1])? as u64,
        size_upload: number(f[2])? as u64,
        time_total: number(f[3])?,
        time_namelookup: number(f[4])?,
        time_connect: number(f[5])?,
    })
}

/// Mã trạm Cloudflare trong tiêu đề trả về: `cf-meta-colo: HAN`, hoặc đuôi `cf-ray: 8a1b...-HAN`.
pub fn parse_colo(headers: &str) -> Option<String> {
    let valid = |c: &str| {
        let c = c.trim();
        (c.len() == 3 && c.bytes().all(|b| b.is_ascii_uppercase())).then(|| c.to_string())
    };
    let header = |name: &str| {
        headers.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().to_string())
        })
    };
    header("cf-meta-colo")
        .and_then(|v| valid(&v))
        .or_else(|| header("cf-ray").and_then(|v| v.rsplit('-').next().and_then(valid)))
}

/// Câu lỗi dễ hiểu theo mã thoát của curl.
pub fn curl_error(code: i32, stderr: &str) -> Error {
    let what = match code {
        6 => "Không tìm thấy máy chủ đo (máy chưa có Internet hoặc lỗi DNS).".to_string(),
        7 => "Không kết nối được tới máy chủ đo.".to_string(),
        35 | 60 => "Lỗi kết nối bảo mật (https) tới máy chủ đo.".to_string(),
        CURL_TIMEOUT => "Máy chủ đo không trả lời kịp.".to_string(),
        _ => format!("curl báo lỗi (mã {code}): {}", stderr.trim()),
    };
    Error::other(what)
}

pub struct CurlProbe {
    pub runner: Box<dyn ProcessRunner>,
    pub curl: PathBuf,
}

impl Default for CurlProbe {
    fn default() -> Self {
        Self {
            runner: Box::new(SystemProcessRunner),
            curl: windows_path(r"System32\curl.exe"),
        }
    }
}

/// Tham số chung: chỉ https, không chuyển hướng, có giới hạn thời gian, bỏ dữ liệu nhận được.
pub fn base_args(max_secs: u64) -> Vec<String> {
    [
        "--silent",
        "--show-error",
        "--proto",
        "=https",
        "--max-redirs",
        "0",
        "--connect-timeout",
        &CONNECT_TIMEOUT_SECS.to_string(),
        "--max-time",
        &max_secs.max(1).to_string(),
        "--output",
        NULL_DEVICE,
        "--write-out",
        WRITE_OUT,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

pub fn ping_args() -> Vec<String> {
    let mut a = base_args(PING_MAX_SECS);
    a.extend(["--dump-header".into(), "-".into(), format!("{DOWN_URL}0")]);
    a
}

pub fn download_args(bytes: u64, max_secs: u64) -> Vec<String> {
    let mut a = base_args(max_secs);
    a.push(format!("{DOWN_URL}{bytes}"));
    a
}

pub fn upload_args(file: &Path, max_secs: u64) -> Vec<String> {
    let mut a = base_args(max_secs);
    a.extend([
        "--header".into(),
        "Content-Type: application/octet-stream".into(),
        "--data-binary".into(),
        format!("@{}", file.to_string_lossy()),
        UP_URL.into(),
    ]);
    a
}

impl CurlProbe {
    fn call(
        &self,
        args: &[String],
        max_secs: u64,
        cancel: &CancelToken,
    ) -> Result<ProcessOutput, Error> {
        let url = args.last().map(String::as_str).unwrap_or_default();
        if !url_allowed(url) {
            return Err(Error::other("Địa chỉ đo không được phép."));
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = self.runner.run(
            &self.curl.to_string_lossy(),
            &refs,
            Duration::from_secs(max_secs + CONNECT_TIMEOUT_SECS + 15),
            cancel,
        )?;
        if out.timed_out {
            return Err(Error::other("curl chạy quá lâu nên đã dừng."));
        }
        Ok(out)
    }

    /// Đổi kết quả curl ra [`Transfer`]. Hết giờ giữa chừng (mã 28) vẫn có số liệu thì không lỗi.
    fn transfer(out: &ProcessOutput, upload: bool) -> Result<Transfer, Error> {
        let stats = parse_stats(&out.output);
        let completed = out.exit_code == 0;
        match stats {
            Some(s) if completed || out.exit_code == CURL_TIMEOUT => {
                if completed && s.http_code != 200 {
                    return Err(Error::other(format!(
                        "Máy chủ đo trả lỗi HTTP {}.",
                        s.http_code
                    )));
                }
                let bytes = if upload {
                    s.size_upload
                } else {
                    s.size_download
                };
                if out.exit_code == CURL_TIMEOUT && bytes == 0 {
                    return Err(curl_error(CURL_TIMEOUT, &out.error));
                }
                Ok(Transfer {
                    bytes,
                    secs: s.time_total,
                    completed,
                })
            }
            _ if out.exit_code != 0 => Err(curl_error(out.exit_code, &out.error)),
            _ => Err(Error::other("Không đọc được số liệu curl trả về.")),
        }
    }
}

impl SpeedProbe for CurlProbe {
    fn ping(&self, cancel: &CancelToken) -> Result<PingSample, Error> {
        let out = self.call(&ping_args(), PING_MAX_SECS, cancel)?;
        if out.exit_code != 0 {
            return Err(curl_error(out.exit_code, &out.error));
        }
        let s = parse_stats(&out.output)
            .ok_or_else(|| Error::other("Không đọc được số liệu curl trả về."))?;
        if s.http_code != 200 {
            return Err(Error::other(format!(
                "Máy chủ đo trả lỗi HTTP {}.",
                s.http_code
            )));
        }
        // Thời gian bắt tay TCP (một vòng đi - về), không tính thời gian hỏi DNS.
        let rtt = (s.time_connect - s.time_namelookup).max(0.0) * 1000.0;
        Ok(PingSample {
            rtt_ms: rtt,
            colo: parse_colo(&out.output),
        })
    }

    fn download(&self, bytes: u64, max_secs: u64, cancel: &CancelToken) -> Result<Transfer, Error> {
        let out = self.call(&download_args(bytes, max_secs), max_secs, cancel)?;
        Self::transfer(&out, false)
    }

    fn upload(&self, file: &Path, max_secs: u64, cancel: &CancelToken) -> Result<Transfer, Error> {
        let out = self.call(&upload_args(file, max_secs), max_secs, cancel)?;
        Self::transfer(&out, true)
    }
}
