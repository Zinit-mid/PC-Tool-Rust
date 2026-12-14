//! Đổi định dạng bất đồng bộ. Xem ví dụ trong `core/examples/convert_video.rs`.
//! Các hàm tự tìm FFmpeg trên máy. Dùng phương thức của [FfmpegTools] để truyền binary riêng.
mod adapter;
mod format;
mod process;
#[cfg(test)]
mod tests;

pub use super::FfmpegTools;
pub use crate::framework::CancelToken;
pub use adapter::VideoConvertFix;
pub use format::{ConversionMode, TargetFormat, VideoMetadata, can_remux};

use super::{
    MediaInfo,
    info::{chosen_output, full_path},
    job,
};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    process::ExitStatus,
};

#[derive(Debug, thiserror::Error)]
pub enum ConversionError {
    #[error("Không tìm thấy FFmpeg hoặc ffprobe. Hãy cài FFmpeg hoặc chỉ định đường dẫn.")]
    MissingTools,
    #[error("Không thể mở {tool}: {source}")]
    Spawn {
        tool: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("{tool} báo lỗi ({status}). {tail}")]
    Process {
        tool: &'static str,
        status: ExitStatus,
        tail: String,
    },
    #[error("Quá thời gian chờ {0}.")]
    Timeout(&'static str),
    #[error("Đã dừng chuyển đổi.")]
    Cancelled,
    #[error("Không đọc được luồng hình của video.")]
    NoVideo,
    #[error("Video không có âm thanh để trích xuất MP3.")]
    NoAudio,
    #[error("Lỗi đường dẫn: {0}")]
    Path(String),
    #[error("Không đọc được thông số: {0}")]
    Probe(String),
    #[error("Kết quả không hợp lệ: {0}")]
    Verification(String),
    #[error("Lỗi đọc hoặc ghi file: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversionOptions {
    pub target_format: TargetFormat,
    pub prefer_remux: bool,
    pub use_hw_accel: bool,
}
impl Default for ConversionOptions {
    fn default() -> Self {
        Self {
            target_format: TargetFormat::Mp4,
            prefer_remux: true,
            use_hw_accel: true,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ConversionProgress {
    /// 0..100, chỉ gửi 100 sau khi đã kiểm tra và lưu file. Không có thời lượng thì
    /// gửi số giây đã xử lý và để phần trăm ở 0 cho đến khi hoàn tất.
    pub percent: f64,
    pub processed_secs: f64,
    pub duration_secs: f64,
    pub mode: ConversionMode,
}

#[derive(Debug, Clone)]
pub struct ConversionResult {
    pub output_path: PathBuf,
    pub mode: ConversionMode,
}

type Result<T> = std::result::Result<T, ConversionError>;

fn system_tools() -> Result<FfmpegTools> {
    FfmpegTools::find().ok_or(ConversionError::MissingTools)
}

/// Đọc thông tin của file cục bộ, bỏ qua ảnh bìa.
pub async fn probe_video(input_path: impl AsRef<Path>) -> Result<VideoMetadata> {
    system_tools()?.probe_video(input_path).await
}

/// `output_path` là đường dẫn file hoặc thư mục đã tồn tại. Luôn tạo file mới.
/// Callback chạy trên task hiện tại, nên chuyển sự kiện nhanh sang UI.
pub async fn convert_video(
    input_path: impl AsRef<Path>,
    output_path: impl AsRef<Path>,
    target_format: TargetFormat,
    prefer_remux: bool,
    use_hw_accel: bool,
    cancel: &CancelToken,
    on_progress: impl FnMut(ConversionProgress),
) -> Result<ConversionResult> {
    system_tools()?
        .convert_video(
            input_path,
            output_path,
            ConversionOptions {
                target_format,
                prefer_remux,
                use_hw_accel,
            },
            cancel,
            on_progress,
        )
        .await
}

fn source_path(p: &Path) -> Result<PathBuf> {
    let p = full_path(p).ok_or_else(|| ConversionError::Path("Đường dẫn không hợp lệ.".into()))?;
    let text = p.to_string_lossy();
    if text.starts_with(r"\\") || text.chars().any(char::is_control) || !p.is_file() {
        return Err(ConversionError::Path(format!(
            "Hãy chọn file có sẵn trên máy: {text}"
        )));
    }
    Ok(p)
}

fn destination(input: &Path, output: &Path, target: TargetFormat) -> Result<PathBuf> {
    let wanted = if output.is_dir() {
        output.join(input.file_name().ok_or(ConversionError::NoVideo)?)
    } else {
        output.to_path_buf()
    };
    chosen_output(&wanted, &format!(".{}", target.extension())).map_err(ConversionError::Path)
}

// Tạo thư mục riêng cạnh đích để giữ chỗ và dọn cả khi future bị hủy.
// Không bao giờ xóa file có sẵn của người dùng.
struct PendingFile(PathBuf);
impl PendingFile {
    fn new(output: &Path, target: TargetFormat) -> Result<Self> {
        let unique = job::temp_file(".pctool-video", "");
        let dir = output.with_file_name(
            unique
                .file_name()
                .ok_or_else(|| ConversionError::Path("Không tạo được tên tạm.".into()))?,
        );
        std::fs::create_dir(&dir)?;
        Ok(Self(dir.join(format!("output.{}", target.extension()))))
    }

    fn cleanup(&self) -> std::io::Result<()> {
        if let Err(e) = std::fs::remove_file(&self.0) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(e);
            }
        }
        if let Some(dir) = self.0.parent() {
            std::fs::remove_dir(dir)?;
        }
        Ok(())
    }

    // Windows có thể giữ khóa file một lúc sau khi dừng tiến trình.
    #[cfg(windows)]
    async fn wait_for_cleanup(&self) {
        for ms in [20, 50, 100, 200, 400, 800] {
            if self.cleanup().is_ok() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
        }
    }
}
impl Drop for PendingFile {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

fn verify(
    src: &MediaInfo,
    out: &MediaInfo,
    target: TargetFormat,
    mode: ConversionMode,
) -> Result<()> {
    use ConversionError::Verification;
    if out.container != target.extension() || out.duration <= 0.0 {
        return Err(Verification(
            "Sai định dạng hoặc file không có thời lượng.".into(),
        ));
    }
    let audio_only = target == TargetFormat::Mp3AudioOnly;
    if audio_only {
        if out.video.is_some() || out.audio.as_ref().map(|a| a.codec.as_str()) != Some("mp3") {
            return Err(Verification("Thiếu âm thanh MP3.".into()));
        }
        // Luồng tiếng có thể ngắn hơn hình. Không ép MP3 dài bằng video.
        return Ok(());
    }
    let input = src.video.as_ref().ok_or(ConversionError::NoVideo)?;
    let encoded = matches!(mode, ConversionMode::Software | ConversionMode::Nvenc);
    let (w, h) = input.display_size();
    let size = if encoded {
        (w.next_multiple_of(2), h.next_multiple_of(2))
    } else {
        (w, h)
    };
    let expect = job::Expect {
        duration: if src.duration > 0.0 {
            src.duration
        } else {
            out.duration
        },
        tolerance: job::base_tolerance(src.duration).max(1.5),
        need_audio: src.audio.is_some(),
        size: Some(size),
    };
    let errors = job::check_output(out, &expect);
    if !errors.is_empty() {
        return Err(Verification(errors.join(" ")));
    }
    let video = if !encoded {
        input.codec.as_str()
    } else {
        match target {
            TargetFormat::Webm => "vp9",
            TargetFormat::Avi => "mpeg4",
            _ => "h264",
        }
    };
    let audio = src.audio.as_ref().map(|a| {
        if mode == ConversionMode::Remux {
            a.codec.as_str()
        } else {
            match target {
                TargetFormat::Webm => "opus",
                TargetFormat::Avi => "mp3",
                _ => "aac",
            }
        }
    });
    if out.video.as_ref().map(|v| v.codec.as_str()) != Some(video)
        || out.audio.as_ref().map(|a| a.codec.as_str()) != audio
    {
        return Err(Verification("Codec hình hoặc tiếng không đúng.".into()));
    }
    Ok(())
}

impl FfmpegTools {
    pub async fn probe_video(&self, input: impl AsRef<Path>) -> Result<VideoMetadata> {
        self.probe_video_cancellable(input, &CancelToken::new())
            .await
    }

    pub async fn probe_video_cancellable(
        &self,
        input: impl AsRef<Path>,
        token: &CancelToken,
    ) -> Result<VideoMetadata> {
        let src = process::inspect(&self.ffprobe, &source_path(input.as_ref())?, token).await?;
        VideoMetadata::try_from(&src)
    }

    /// Dùng đường dẫn tin cậy do ứng dụng cấu hình, không nhận lệnh shell từ giao diện.
    pub async fn convert_video(
        &self,
        input: impl AsRef<Path>,
        output: impl AsRef<Path>,
        options: ConversionOptions,
        token: &CancelToken,
        mut report: impl FnMut(ConversionProgress),
    ) -> Result<ConversionResult> {
        let input = source_path(input.as_ref())?;
        let target = options.target_format;
        let wanted = destination(&input, output.as_ref(), target)?;
        let src = process::inspect(&self.ffprobe, &input, token).await?;
        let meta = VideoMetadata::try_from(&src)?;
        let audio_only = target == TargetFormat::Mp3AudioOnly;
        if audio_only && src.audio.is_none() {
            return Err(ConversionError::NoAudio);
        }
        let mut last = 0.0_f64;
        for mode in format::modes(&meta, target, options.prefer_remux, options.use_hw_accel) {
            if token.is_cancelled() {
                return Err(ConversionError::Cancelled);
            }
            let temp = PendingFile::new(&wanted, target)?;
            let mut cmd = process::ffmpeg(&self.ffmpeg, &input);
            if audio_only {
                cmd.args(["-vn", "-map", "0:a:0"]);
            } else {
                cmd.args(["-map", "0:V:0", "-map", "0:a:0?"]);
            }
            cmd.args(format::codec_args(target, mode));
            let threads = crate::perf::current_plan().ffmpeg_threads;
            if threads > 0 && mode == ConversionMode::Software && !audio_only {
                cmd.arg("-threads:v").arg(threads.to_string());
            }
            cmd.arg(&temp.0);
            let mut event = ConversionProgress {
                percent: last,
                processed_secs: 0.0,
                duration_secs: src.duration,
                mode,
            };
            report(event);
            let result = async {
                process::encode(cmd, token, src.duration, |seconds| {
                    if src.duration > 0.0 {
                        last = last.max((seconds / src.duration * 100.0).clamp(0.0, 99.0));
                    }
                    event.percent = last;
                    event.processed_secs = seconds;
                    report(event);
                })
                .await?;
                let out = process::inspect(&self.ffprobe, &temp.0, token).await?;
                verify(&src, &out, target, mode)?;
                Ok(out.duration)
            }
            .await;
            #[cfg(windows)]
            if result.is_err() || token.is_cancelled() {
                temp.wait_for_cleanup().await;
            }
            let duration = match result {
                Ok(duration) => duration,
                Err(e @ (ConversionError::Process { .. } | ConversionError::Verification(_)))
                    if mode != ConversionMode::Software =>
                {
                    crate::framework::logger::warn(&format!(
                        "Chuyển video bằng {mode:?} lỗi, thử chế độ tiếp theo. {e}"
                    ));
                    continue;
                }
                Err(e) => return Err(e),
            };
            if token.is_cancelled() {
                return Err(ConversionError::Cancelled);
            }
            let output_path = job::finalize(&temp.0, &wanted).map_err(ConversionError::Path)?;
            report(ConversionProgress {
                percent: 100.0,
                processed_secs: duration,
                ..event
            });
            return Ok(ConversionResult { output_path, mode });
        }
        Err(ConversionError::Verification(
            "Không có phương án chuyển đổi phù hợp.".into(),
        ))
    }
}
