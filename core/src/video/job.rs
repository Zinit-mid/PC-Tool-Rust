//! Chạy ffmpeg an toàn cho cắt/ghép: ghi vào file tạm của PCTool, báo % tiến độ, dừng được,
//! lỗi/dừng thì dọn file tạm và file dở của chính lần chạy này, kiểm tra kết quả bằng ffprobe
//! rồi mới đổi sang tên thật (không ghi đè file nào).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::framework::{CancelToken, Error, logger};
use crate::system::{ProcessOutput, ProcessRunner};

use super::info::{extension_of, fmt_seconds, human_duration, path_taken, stem, unique_path};
use super::probe::{MediaInfo, probe};

/// Đường dẫn ffmpeg và ffprobe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfmpegTools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

impl FfmpegTools {
    /// Tìm trên máy này. `None` = chưa cài (hoặc thiếu ffprobe).
    pub fn find() -> Option<Self> {
        let ffmpeg = super::info::find_ffmpeg()?;
        let ffprobe = super::info::ffprobe_next_to(&ffmpeg, &|p| p.is_file())?;
        Some(Self { ffmpeg, ffprobe })
    }
}

/// Thời gian chờ tối thiểu (giống bản C#: 2 giờ).
pub const MIN_TIMEOUT: Duration = Duration::from_secs(2 * 3600);
/// Thời gian chờ tối đa.
pub const MAX_TIMEOUT: Duration = Duration::from_secs(48 * 3600);

/// Thời gian chờ theo độ dài video: gấp 10 lần độ dài, ít nhất 2 giờ, nhiều nhất 48 giờ.
pub fn timeout_for(media_seconds: f64) -> Duration {
    let secs = (media_seconds.max(0.0) * 10.0).min(MAX_TIMEOUT.as_secs_f64());
    Duration::from_secs_f64(secs).clamp(MIN_TIMEOUT, MAX_TIMEOUT)
}

/// 400 ký tự cuối của lỗi ffmpeg (giống FfmpegTail của C#).
pub fn tail(error: &str, output: &str) -> String {
    let t = if error.trim().is_empty() {
        output
    } else {
        error
    }
    .trim();
    let n = t.chars().count();
    if n > 400 {
        t.chars().skip(n - 400).collect()
    } else {
        t.to_string()
    }
}

pub(crate) fn ffmpeg_error(r: &ProcessOutput) -> String {
    if r.timed_out {
        return format!("FFmpeg chạy quá lâu nên đã bị dừng. {}", r.error.trim());
    }
    format!(
        "FFmpeg báo lỗi (mã {}). {}",
        r.exit_code,
        tail(&r.error, &r.output)
    )
}

/// File tạm cạnh file kết quả: `tên.pctool-dang-lam.mp4` (đuôi giữ nguyên để ffmpeg biết định dạng).
pub fn temp_output_for(final_path: &Path) -> PathBuf {
    let dir = final_path.parent().unwrap_or(Path::new("."));
    unique_path(
        dir,
        &format!("{}.pctool-dang-lam", stem(final_path)),
        &extension_of(final_path),
    )
}

/// File trong thư mục tạm của Windows, tên riêng cho lần chạy này.
pub(crate) fn temp_file(prefix: &str, ext: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "{prefix}-{}-{}-{nanos}{ext}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ))
}

/// Xóa file do PCTool tạo. ffmpeg vừa bị dừng có thể còn giữ file một lúc nên thử lại vài lần.
/// Trả `false` nếu vẫn không xóa được (đã ghi nhật ký).
pub(crate) fn remove_own_file(p: &Path) -> bool {
    for attempt in 0..20 {
        if !path_taken(p) {
            return true;
        }
        match std::fs::remove_file(p) {
            Ok(()) => return true,
            Err(_) if attempt < 19 => std::thread::sleep(Duration::from_millis(250)),
            Err(e) => {
                logger::warn(&format!("Không xóa được file tạm {}: {e}", p.display()));
                return false;
            }
        }
    }
    !path_taken(p)
}

/// Đọc % từ file `-progress` của ffmpeg (dòng `out_time_us=` cuối cùng).
pub fn progress_percent(text: &str, total_seconds: f64) -> Option<u32> {
    if total_seconds <= 0.0 {
        return None;
    }
    let us = text.lines().rev().find_map(|l| {
        l.strip_prefix("out_time_us=")
            .or_else(|| l.strip_prefix("out_time_ms="))
            .and_then(|v| v.trim().parse::<i64>().ok())
    })?;
    let pct = (us.max(0) as f64 / 1_000_000.0) / total_seconds * 100.0;
    Some(pct.clamp(0.0, 99.0) as u32)
}

/// Một lần chạy ffmpeg.
pub(crate) struct FfmpegRun<'a> {
    pub runner: &'a dyn ProcessRunner,
    pub ffmpeg: &'a Path,
    /// Tham số, CHƯA gồm file kết quả.
    pub args: Vec<String>,
    /// File kết quả (file tạm của PCTool).
    pub output: &'a Path,
    /// Độ dài video sẽ tạo ra (giây), để tính % và thời gian chờ.
    pub media_seconds: f64,
    /// Ví dụ "Đang ghép video".
    pub label: &'a str,
    /// Đang dùng bộ mã hóa phần cứng: tham số bằng CPU để tự chạy lại nếu lần đầu lỗi
    /// (driver card cũ, card bận...). CHƯA gồm file kết quả.
    pub cpu_fallback: Option<Vec<String>>,
}

impl FfmpegRun<'_> {
    /// Chạy. `Ok(Ok)` = ffmpeg xong mã 0; `Ok(Err(lý do))` = lỗi/quá giờ; `Err(Cancelled)` = bấm Dừng.
    /// Lỗi hoặc dừng: file kết quả dở bị xóa.
    pub fn run(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<Result<(), String>, Error> {
        let first = self.run_with(&self.args, progress, cancel)?;
        match (&first, &self.cpu_fallback) {
            (Err(msg), Some(cpu)) => {
                logger::warn(&format!(
                    "Mã hóa bằng card đồ họa lỗi, chạy lại bằng CPU. Lỗi: {msg}"
                ));
                progress("Mã hóa bằng card đồ họa lỗi, đang chạy lại bằng CPU...");
                self.run_with(cpu, progress, cancel)
            }
            _ => Ok(first),
        }
    }

    fn run_with(
        &self,
        base_args: &[String],
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<Result<(), String>, Error> {
        if path_taken(self.output) {
            // Không bao giờ ghi vào file đã có (ffmpeg -n cũng chặn).
            return Ok(Err(format!(
                "File {} đã có, không ghi đè.",
                self.output.display()
            )));
        }
        let progress_file = temp_file("PCTool-tien-do", ".txt");
        let mut args = base_args.to_vec();
        args.extend([
            "-progress".to_string(),
            progress_file.to_string_lossy().into_owned(),
            "-nostats".to_string(),
            self.output.to_string_lossy().into_owned(),
        ]);
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let program = self.ffmpeg.to_string_lossy().into_owned();
        let timeout = timeout_for(self.media_seconds);
        logger::info(&format!("Chạy ffmpeg: {program} {}", args.join(" ")));

        let result = std::thread::scope(|s| {
            let handle = s.spawn(|| self.runner.run(&program, &refs, timeout, cancel));
            let mut last = None;
            while !handle.is_finished() {
                let now = std::fs::read_to_string(&progress_file)
                    .ok()
                    .and_then(|t| progress_percent(&t, self.media_seconds));
                if now.is_some() && now != last {
                    last = now;
                    progress(&format!("{}: {}%", self.label, now.unwrap_or(0)));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            handle.join()
        });
        let _ = std::fs::remove_file(&progress_file);

        let result = match result {
            Ok(r) => r,
            Err(_) => Err(Error::other("Lỗi bất ngờ khi chạy ffmpeg.")),
        };
        match result {
            Ok(r) if r.exit_code == 0 && !r.timed_out => Ok(Ok(())),
            Ok(r) => {
                self.clean(progress);
                Ok(Err(ffmpeg_error(&r)))
            }
            Err(e) => {
                self.clean(progress);
                Err(e)
            }
        }
    }

    fn clean(&self, progress: &mut dyn FnMut(&str)) {
        if path_taken(self.output) {
            if remove_own_file(self.output) {
                progress("Đã xóa file làm dở.");
            } else {
                progress(&format!(
                    "Chưa xóa được file làm dở, bạn tự xóa giúp: {}",
                    self.output.display()
                ));
            }
        }
    }
}

/// Điều kiện file kết quả phải đạt.
#[derive(Debug, Clone, PartialEq)]
pub struct Expect {
    /// Thời lượng mong đợi (giây) và sai số cho phép (giây).
    pub duration: f64,
    pub tolerance: f64,
    pub need_audio: bool,
    /// Kích thước khi xem (đã tính cờ xoay), nếu cần kiểm tra.
    pub size: Option<(u32, u32)>,
}

/// Sai số thời lượng: 1 giây hoặc 1%, lấy số lớn hơn.
pub fn base_tolerance(duration: f64) -> f64 {
    (duration * 0.01).max(1.0)
}

/// So file kết quả với điều kiện. Rỗng = đạt.
pub fn check_output(info: &MediaInfo, e: &Expect) -> Vec<String> {
    let mut out = Vec::new();
    match &info.video {
        None => out.push("File kết quả không có hình.".to_string()),
        Some(v) => {
            if let Some((w, h)) = e.size {
                let got = v.display_size();
                if got != (w, h) {
                    out.push(format!(
                        "File kết quả có kích thước {}x{}, cần {w}x{h}.",
                        got.0, got.1
                    ));
                }
            }
        }
    }
    if e.need_audio && info.audio.is_none() {
        out.push("File kết quả không có tiếng.".to_string());
    }
    let diff = (info.duration - e.duration).abs();
    if diff > e.tolerance {
        out.push(format!(
            "File kết quả dài {} ({} giây), cần khoảng {} ({} giây), lệch {} giây (cho phép {} giây).",
            human_duration(info.duration),
            fmt_seconds(info.duration),
            human_duration(e.duration),
            fmt_seconds(e.duration),
            fmt_seconds(diff),
            fmt_seconds(e.tolerance)
        ));
    }
    out
}

/// Đọc file kết quả bằng ffprobe và kiểm tra. Không đạt thì xóa file tạm đó.
pub(crate) fn verify_temp(
    runner: &dyn ProcessRunner,
    ffprobe: &Path,
    temp: &Path,
    expect: &Expect,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<Result<(), String>, Error> {
    verify_temp_with(
        runner,
        ffprobe,
        temp,
        |info| check_output(info, expect),
        progress,
        cancel,
    )
}

/// Đổi định dạng có thể thiếu thời lượng nguồn và cần kiểm tra cả codec đầu ra.
pub(super) fn verify_temp_with(
    runner: &dyn ProcessRunner,
    ffprobe: &Path,
    temp: &Path,
    check: impl FnOnce(&MediaInfo) -> Vec<String>,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<Result<(), String>, Error> {
    progress("Đang kiểm tra file kết quả...");
    if !temp.is_file() {
        return Ok(Err("FFmpeg báo xong nhưng không thấy file kết quả.".into()));
    }
    let problems = match probe(runner, ffprobe, temp, cancel) {
        Ok(info) => check(&info),
        Err(Error::Cancelled) => {
            remove_own_file(temp);
            return Err(Error::Cancelled);
        }
        Err(Error::Other(m)) => vec![m],
    };
    if problems.is_empty() {
        return Ok(Ok(()));
    }
    remove_own_file(temp);
    Ok(Err(format!(
        "File tạo ra không đạt nên đã xóa:\n- {}",
        problems.join("\n- ")
    )))
}

/// Đổi file tạm sang tên thật, KHÔNG ghi đè: nếu tên đã có (vừa xuất hiện) thì lấy tên "(2)", "(3)"...
/// Dùng hard link (báo lỗi nếu tên đã có, không thể ghi đè); ổ không hỗ trợ (FAT32/exFAT) thì
/// kiểm tra rồi đổi tên.
pub(crate) fn finalize(temp: &Path, wanted: &Path) -> Result<PathBuf, String> {
    let dir = wanted.parent().unwrap_or(Path::new("."));
    let (base, ext) = (stem(wanted), extension_of(wanted));
    for _ in 0..20 {
        let target = if path_taken(wanted) {
            unique_path(dir, &base, &ext)
        } else {
            wanted.to_path_buf()
        };
        match std::fs::hard_link(temp, &target) {
            Ok(()) => {
                remove_own_file(temp);
                return Ok(target);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => {
                if path_taken(&target) {
                    continue;
                }
                return std::fs::rename(temp, &target)
                    .map(|()| target.clone())
                    .map_err(|e| {
                        format!(
                            "Không đổi được tên file kết quả: {e}. File đang ở: {}",
                            temp.display()
                        )
                    });
            }
        }
    }
    Err(format!(
        "Không tìm được tên trống cho file kết quả. File đang ở: {}",
        temp.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ffmpeg giả cho chạy lại bằng CPU: lệnh có `h264_nvenc` thì lỗi; lệnh khác tạo file kết quả.
    struct HwFailRunner {
        calls: std::sync::Mutex<Vec<Vec<String>>>,
    }

    impl ProcessRunner for HwFailRunner {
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
                .push(args.iter().map(|s| s.to_string()).collect());
            let hw = args.contains(&"h264_nvenc");
            if !hw {
                std::fs::write(args.last().unwrap(), b"video").unwrap();
            }
            Ok(ProcessOutput {
                exit_code: if hw { 1 } else { 0 },
                output: String::new(),
                error: if hw {
                    "No NVENC capable devices found".into()
                } else {
                    String::new()
                },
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

    #[test]
    fn hardware_failure_retries_with_cpu() {
        let dir = std::env::temp_dir().join(format!("pctool-hwfb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("ket-qua.mp4");
        let _ = std::fs::remove_file(&out);
        let r = HwFailRunner {
            calls: std::sync::Mutex::new(Vec::new()),
        };
        let s = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let run = FfmpegRun {
            runner: &r,
            ffmpeg: Path::new("ffmpeg"),
            args: s(&["-i", "a.mp4", "-c:v", "h264_nvenc"]),
            output: &out,
            media_seconds: 1.0,
            label: "Đang cắt video",
            cpu_fallback: Some(s(&["-i", "a.mp4", "-c:v", "libx264"])),
        };
        let mut seen = Vec::new();
        let res = run
            .run(&mut |t: &str| seen.push(t.to_string()), &CancelToken::new())
            .unwrap();
        assert_eq!(res, Ok(()));
        let calls = r.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(calls[1].contains(&"libx264".to_string()));
        assert!(
            seen.iter().any(|t| t.contains("chạy lại bằng CPU")),
            "{seen:?}"
        );
        assert!(out.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::video::test_support::{ProbeJson, info};

    #[test]
    fn timeout_grows_with_length() {
        assert_eq!(timeout_for(10.0), MIN_TIMEOUT);
        assert_eq!(timeout_for(3600.0), Duration::from_secs(36_000));
        assert_eq!(timeout_for(1e9), MAX_TIMEOUT);
    }

    #[test]
    fn progress_is_read_from_last_block() {
        let t = "frame=1\nout_time_us=1000000\nprogress=continue\nframe=2\nout_time_us=5000000\nprogress=continue\n";
        assert_eq!(progress_percent(t, 10.0), Some(50));
        assert_eq!(progress_percent("out_time_us=999000000\n", 10.0), Some(99));
        assert_eq!(progress_percent("out_time_us=N/A\n", 10.0), None);
        assert_eq!(progress_percent("", 10.0), None);
    }

    #[test]
    fn tail_keeps_last_400_chars() {
        let long = "ồ".repeat(500);
        assert_eq!(tail(&long, "").chars().count(), 400);
        assert_eq!(tail("  ", "out"), "out");
    }

    #[test]
    fn temp_name_keeps_extension_and_is_unique() {
        let d = TestDir::new("video-temp");
        let wanted = d.join("phim-ghep.mp4");
        assert_eq!(
            temp_output_for(&wanted),
            d.join("phim-ghep.pctool-dang-lam.mp4")
        );
        d.file("phim-ghep.pctool-dang-lam.mp4", 1, b'x');
        assert_eq!(
            temp_output_for(&wanted),
            d.join("phim-ghep.pctool-dang-lam (2).mp4")
        );
    }

    #[test]
    fn output_check_duration_streams_and_size() {
        let ok = info(&ProbeJson {
            duration: 20.4,
            ..ProbeJson::default()
        });
        let e = Expect {
            duration: 20.0,
            tolerance: base_tolerance(20.0),
            need_audio: true,
            size: Some((1920, 1080)),
        };
        assert!(check_output(&ok, &e).is_empty());

        let long = info(&ProbeJson {
            duration: 24.8,
            ..ProbeJson::default()
        });
        let p = check_output(&long, &e);
        assert_eq!(p.len(), 1);
        assert!(p[0].contains("lệch 4.8 giây"), "{p:?}");

        let silent = info(&ProbeJson {
            audio: false,
            duration: 20.0,
            ..ProbeJson::default()
        });
        assert_eq!(check_output(&silent, &e), ["File kết quả không có tiếng."]);

        let vertical = info(&ProbeJson {
            width: 1080,
            height: 1920,
            duration: 20.0,
            ..ProbeJson::default()
        });
        assert!(check_output(&vertical, &e)[0].contains("1080x1920"));
        assert!(base_tolerance(3600.0) > 35.0);
    }

    #[test]
    fn finalize_never_overwrites() {
        let d = TestDir::new("video-final");
        let temp = d.file("a.pctool-dang-lam.mp4", 3, b'n');
        let existing = d.file("a.mp4", 1, b'o');
        let got = finalize(&temp, &existing).unwrap();
        assert_eq!(got, d.join("a (2).mp4"));
        assert_eq!(std::fs::read(&existing).unwrap(), b"o");
        assert_eq!(std::fs::read(&got).unwrap(), b"nnn");
        assert!(!temp.exists());
    }

    #[test]
    fn remove_own_file_handles_missing_file() {
        let d = TestDir::new("video-rm");
        let f = d.file("x.mp4", 1, b'x');
        assert!(remove_own_file(&f));
        assert!(!f.exists());
        assert!(remove_own_file(&f));
    }
}
