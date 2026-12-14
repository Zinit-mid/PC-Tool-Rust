use serde::{Deserialize, Serialize};
use std::fmt;

/// Tên dùng trên dây và đuôi file giống nhau (không có dấu chấm).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetFormat {
    #[default]
    Mp4,
    Mkv,
    Mov,
    Webm,
    Avi,
    #[serde(rename = "mp3")]
    Mp3AudioOnly,
}

impl TargetFormat {
    pub const fn all() -> &'static [Self] {
        &[
            Self::Mp4,
            Self::Mkv,
            Self::Mov,
            Self::Webm,
            Self::Avi,
            Self::Mp3AudioOnly,
        ]
    }
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
            Self::Mov => "mov",
            Self::Webm => "webm",
            Self::Avi => "avi",
            Self::Mp3AudioOnly => "mp3",
        }
    }

    pub fn supports_nvenc(self) -> bool {
        matches!(self, Self::Mp4 | Self::Mov | Self::Mkv)
    }
}

impl AsRef<str> for TargetFormat {
    fn as_ref(&self) -> &str {
        self.extension()
    }
}
impl fmt::Display for TargetFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Mp4 => "MP4",
            Self::Mkv => "MKV",
            Self::Mov => "MOV",
            Self::Webm => "WebM",
            Self::Avi => "AVI",
            Self::Mp3AudioOnly => "MP3 (chỉ âm thanh)",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoMetadata {
    pub container: String,
    pub video_codec: String,
    pub audio_codec: Option<String>,
    /// Bằng 0 khi đầu ghi không cung cấp thời lượng.
    pub duration_secs: f64,
    pub resolution: (u32, u32),
}

impl TryFrom<&super::super::MediaInfo> for VideoMetadata {
    type Error = super::ConversionError;
    fn try_from(info: &super::super::MediaInfo) -> Result<Self, Self::Error> {
        let v = info.video.as_ref().ok_or(Self::Error::NoVideo)?;
        if v.width == 0 || v.height == 0 || v.codec.is_empty() {
            return Err(Self::Error::NoVideo);
        }
        Ok(Self {
            container: info.container.clone(),
            video_codec: v.codec.clone(),
            audio_codec: info.audio.as_ref().map(|a| a.codec.clone()),
            duration_secs: info.duration,
            resolution: (v.width, v.height),
        })
    }
}

/// Chỉ xét luồng hình chính và luồng tiếng đầu tiên. Không sao chép phụ đề, ảnh bìa hay dữ liệu phụ.
/// Danh sách bảo thủ: nếu muxer thực tế từ chối một cấu hình cụ thể, thử mã hóa lại.
pub fn can_remux(src: &VideoMetadata, target: TargetFormat) -> bool {
    use TargetFormat::*;
    let v = src.video_codec.as_str();
    let a = src.audio_codec.as_deref();
    // Giữ khả năng phát của mục DAV → MP4 cũ trên máy Windows thiếu HEVC.
    if src.container == "dav" && target == Mp4 && v != "h264" {
        return false;
    }
    match target {
        Mp4 => {
            matches!(v, "h264" | "hevc" | "av1")
                && matches!(a, None | Some("aac" | "mp3" | "alac" | "ac3" | "eac3"))
        }
        Mov => {
            matches!(v, "h264" | "hevc" | "prores" | "mjpeg" | "mpeg4")
                && matches!(
                    a,
                    None | Some("aac" | "alac" | "mp3" | "pcm_s16le" | "pcm_s24le")
                )
        }
        Mkv => {
            matches!(
                v,
                "h264"
                    | "hevc"
                    | "vp8"
                    | "vp9"
                    | "av1"
                    | "mpeg4"
                    | "mpeg2video"
                    | "mjpeg"
                    | "theora"
                    | "prores"
            ) && matches!(
                a,
                None | Some(
                    "aac"
                        | "mp3"
                        | "ac3"
                        | "eac3"
                        | "opus"
                        | "vorbis"
                        | "flac"
                        | "dts"
                        | "alac"
                        | "pcm_s16le"
                        | "pcm_s24le"
                )
            )
        }
        Webm => matches!(v, "vp8" | "vp9" | "av1") && matches!(a, None | Some("opus" | "vorbis")),
        Avi => {
            matches!(v, "mpeg4" | "msmpeg4v3" | "mjpeg" | "huffyuv")
                && matches!(a, None | Some("mp3" | "pcm_s16le"))
        }
        Mp3AudioOnly => a == Some("mp3"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversionMode {
    Remux,
    /// Đầu ghi DAV hay dùng G.711. Giữ hình H.264 và chỉ đổi tiếng sang AAC.
    CopyVideo,
    Nvenc,
    Software,
}

pub(super) fn modes(
    src: &VideoMetadata,
    target: TargetFormat,
    prefer_remux: bool,
    use_hw_accel: bool,
) -> Vec<ConversionMode> {
    use ConversionMode::*;
    let mut modes = Vec::with_capacity(3);
    if prefer_remux && can_remux(src, target) {
        modes.push(Remux);
    } else if prefer_remux
        && src.container == "dav"
        && src.video_codec == "h264"
        && target.supports_nvenc()
    {
        modes.push(CopyVideo);
    }
    if use_hw_accel && target.supports_nvenc() {
        modes.push(Nvenc);
    }
    modes.push(Software);
    modes
}

pub(super) fn codec_args(target: TargetFormat, mode: ConversionMode) -> Vec<&'static str> {
    use ConversionMode::*;
    use TargetFormat::*;
    let mut args = match (mode, target) {
        (Remux, _) => vec!["-c", "copy"],
        (CopyVideo, _) => vec!["-c:v", "copy", "-c:a", "aac", "-b:a", "160k"],
        (_, Mp3AudioOnly) => vec!["-c:a", "libmp3lame", "-q:a", "2", "-ac", "2"],
        (_, Webm) => vec![
            "-c:v",
            "libvpx-vp9",
            "-crf",
            "30",
            "-b:v",
            "0",
            "-row-mt",
            "1",
            "-cpu-used",
            "4",
            "-c:a",
            "libopus",
            "-b:a",
            "128k",
        ],
        (_, Avi) => vec![
            "-c:v",
            "mpeg4",
            "-q:v",
            "3",
            "-c:a",
            "libmp3lame",
            "-q:a",
            "2",
            "-ac",
            "2",
        ],
        (Nvenc, _) => vec![
            "-c:v",
            "h264_nvenc",
            "-preset",
            "p4",
            "-rc",
            "vbr",
            "-cq",
            "21",
            "-b:v",
            "0",
            "-c:a",
            "aac",
            "-b:a",
            "160k",
        ],
        (Software, _) => vec![
            "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-c:a", "aac", "-b:a", "160k",
        ],
    };
    if matches!(mode, Software | Nvenc) && target != Mp3AudioOnly {
        args.extend([
            "-vf",
            "pad=ceil(iw/2)*2:ceil(ih/2)*2",
            "-pix_fmt",
            "yuv420p",
        ]);
        if target != Avi {
            args.extend(["-fps_mode", "vfr"]);
        }
    }
    if matches!(target, Mp4 | Mov) {
        args.extend(["-movflags", "+faststart"]);
    }
    args
}
