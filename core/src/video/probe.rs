//! Đọc thông số video bằng ffprobe (xuất JSON). Mới so với bản C#.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::framework::{CancelToken, Error};
use crate::system::ProcessRunner;

use super::info::file_name;

/// Luồng hình.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoStream {
    /// Số thứ tự luồng trong file (dùng cho `[i:index]` của ffmpeg).
    pub index: u32,
    pub codec: String,
    pub profile: String,
    /// Kích thước lưu trong file (chưa xoay).
    pub width: u32,
    pub height: u32,
    /// Góc xoay khi phát: 0, 90, 180 hoặc 270.
    pub rotation: u32,
    pub pix_fmt: String,
    /// Tốc độ khung hình dạng phân số, ví dụ (30000, 1001).
    pub r_frame_rate: Option<(u32, u32)>,
    pub avg_frame_rate: Option<(u32, u32)>,
    pub time_base: String,
}

impl VideoStream {
    /// Kích thước khi xem (đã tính cờ xoay của video quay điện thoại).
    pub fn display_size(&self) -> (u32, u32) {
        if self.rotation % 180 == 90 {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }

    pub fn is_portrait(&self) -> bool {
        let (w, h) = self.display_size();
        h > w
    }

    /// Tốc độ khung hình trung bình (hình/giây), ưu tiên avg_frame_rate.
    pub fn fps(&self) -> Option<f64> {
        [self.avg_frame_rate, self.r_frame_rate]
            .into_iter()
            .flatten()
            .map(|(n, d)| f64::from(n) / f64::from(d))
            .find(|f| (1.0..=240.0).contains(f))
    }
}

/// Luồng tiếng.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioStream {
    pub index: u32,
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u32,
}

/// Thông số một file video.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaInfo {
    pub container: String,
    /// Thời lượng (giây).
    pub duration: f64,
    /// Luồng hình đầu tiên KHÔNG phải ảnh bìa.
    pub video: Option<VideoStream>,
    /// Luồng tiếng đầu tiên.
    pub audio: Option<AudioStream>,
    /// Số luồng hình thật (không tính ảnh bìa) và số luồng tiếng.
    pub video_streams: usize,
    pub audio_streams: usize,
}

impl MediaInfo {
    /// Mô tả ngắn để hiện cho người dùng.
    pub fn summary(&self) -> String {
        let v = match &self.video {
            Some(v) => {
                let (w, h) = v.display_size();
                let fps = v
                    .fps()
                    .map(|f| format!(", {} hình/giây", round2(f)))
                    .unwrap_or_default();
                let dir = if v.is_portrait() { " (dọc)" } else { "" };
                format!("{} {w}x{h}{dir}{fps}", v.codec)
            }
            None => "không có hình".into(),
        };
        let a = match &self.audio {
            Some(a) => format!(
                "tiếng {} {} Hz, {} kênh",
                a.codec, a.sample_rate, a.channels
            ),
            None => "không có tiếng".into(),
        };
        format!("{v}; {a}")
    }
}

pub(crate) fn round2(f: f64) -> String {
    let s = format!("{:.2}", f);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn as_str(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn as_u32(v: &Value, key: &str) -> u32 {
    match v.get(key) {
        Some(Value::Number(n)) => n.as_u64().and_then(|x| u32::try_from(x).ok()).unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

fn as_f64(v: &Value, key: &str) -> Option<f64> {
    match v.get(key) {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|x: &f64| x.is_finite() && *x >= 0.0)
}

/// "30000/1001" → (30000, 1001). "0/0" hoặc sai → None.
pub fn parse_rate(s: &str) -> Option<(u32, u32)> {
    let (n, d) = s.split_once('/')?;
    let (n, d): (u32, u32) = (n.trim().parse().ok()?, d.trim().parse().ok()?);
    (n > 0 && d > 0).then_some((n, d))
}

/// Góc xoay: lấy từ side_data "Display Matrix" (ffmpeg mới) hoặc tag "rotate" (ffmpeg cũ).
fn rotation_of(stream: &Value) -> u32 {
    let mut deg: Option<f64> = None;
    if let Some(Value::Array(list)) = stream.get("side_data_list") {
        deg = list.iter().find_map(|sd| as_f64_signed(sd, "rotation"));
    }
    if deg.is_none() {
        deg = stream.get("tags").and_then(|t| as_f64_signed(t, "rotate"));
    }
    let d = deg.unwrap_or(0.0).round() as i64;
    // Làm tròn về bội số của 90.
    let d = ((d % 360) + 360) % 360;
    (((d + 45) / 90 % 4) * 90) as u32
}

fn as_f64_signed(v: &Value, key: &str) -> Option<f64> {
    match v.get(key) {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|x: &f64| x.is_finite())
}

// ffprobe dùng chung tên bộ đọc cho MP4/MOV và MKV/WebM. Chỉ dùng đuôi
// để phân biệt các thành viên cùng họ khi không có nhãn rõ ràng hơn.
fn container(format: &Value) -> String {
    let name = as_str(format, "format_name");
    let filename = as_str(format, "filename");
    let ext = Path::new(&filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match name.as_str() {
        "dhav" => "dav".into(),
        "asf" if ext == "wmv" => "wmv".into(),
        "matroska,webm" | "matroska" => if ext == "webm" { "webm" } else { "mkv" }.into(),
        "mpegts" => "ts".into(),
        n if n.split(',').any(|s| s == "mp4") => {
            let brand = as_str(&format["tags"], "major_brand");
            match brand.trim() {
                "qt" => "mov",
                "" if ext == "mov" => "mov",
                _ => "mp4",
            }
            .into()
        }
        "" => ext,
        other => other.split(',').next().unwrap_or_default().to_string(),
    }
}

/// Đọc kết quả JSON của `ffprobe -show_format -show_streams`.
pub fn parse_probe_json(json: &str) -> Result<MediaInfo, String> {
    let root: Value =
        serde_json::from_str(json).map_err(|e| format!("Kết quả ffprobe không đọc được: {e}"))?;
    let streams = match root.get("streams") {
        Some(Value::Array(s)) => s.as_slice(),
        _ => &[],
    };

    let mut video = None;
    let mut audio = None;
    let (mut nv, mut na) = (0, 0);
    let mut longest = 0.0f64;
    for s in streams {
        let kind = as_str(s, "codec_type");
        let attached = s
            .get("disposition")
            .is_some_and(|d| as_u32(d, "attached_pic") == 1);
        if let Some(d) = as_f64(s, "duration") {
            longest = longest.max(d);
        }
        if kind == "video" && !attached {
            nv += 1;
            if video.is_none() {
                video = Some(VideoStream {
                    index: as_u32(s, "index"),
                    codec: as_str(s, "codec_name"),
                    profile: as_str(s, "profile"),
                    width: as_u32(s, "width"),
                    height: as_u32(s, "height"),
                    rotation: rotation_of(s),
                    pix_fmt: as_str(s, "pix_fmt"),
                    r_frame_rate: parse_rate(&as_str(s, "r_frame_rate")),
                    avg_frame_rate: parse_rate(&as_str(s, "avg_frame_rate")),
                    time_base: as_str(s, "time_base"),
                });
            }
        } else if kind == "audio" {
            na += 1;
            if audio.is_none() {
                audio = Some(AudioStream {
                    index: as_u32(s, "index"),
                    codec: as_str(s, "codec_name"),
                    sample_rate: as_u32(s, "sample_rate"),
                    channels: as_u32(s, "channels"),
                });
            }
        }
    }

    let duration = root
        .get("format")
        .and_then(|f| as_f64(f, "duration"))
        .filter(|d| *d > 0.0)
        .unwrap_or(longest);
    if nv == 0 && na == 0 {
        return Err(
            "File không có luồng hình hay tiếng nào (có thể không phải video hoặc bị hỏng).".into(),
        );
    }
    Ok(MediaInfo {
        container: container(&root["format"]),
        duration,
        video,
        audio,
        video_streams: nv,
        audio_streams: na,
    })
}

/// Cả hai chương trình chỉ được mở file cục bộ khi đọc DAV. Nhận cả luồng
/// H.264/H.265 thô của đầu ghi, không mở danh sách phát hoặc URL trong file.
const DAV_OPTIONS: [&str; 4] = [
    "-protocol_whitelist",
    "file",
    "-format_whitelist",
    "dhav,h264,hevc,mpeg,mpegts",
];

pub(super) fn input_options(path: &Path) -> &'static [&'static str] {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dav"))
    {
        &DAV_OPTIONS
    } else {
        &["-protocol_whitelist", "file"]
    }
}

pub(super) const PROBE_OPTIONS: [&str; 6] = [
    "-v",
    "error",
    "-print_format",
    "json",
    "-show_format",
    "-show_streams",
];

/// Tham số ffprobe cho một file.
pub fn probe_args(path: &Path) -> Vec<String> {
    let mut args = Vec::from(PROBE_OPTIONS.map(String::from));
    args.extend(input_options(path).iter().map(|&arg| arg.to_string()));
    args.push(path.to_string_lossy().into_owned());
    args
}

/// Thời gian chờ ffprobe cho một file.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(120);

/// Chạy ffprobe đọc thông số một file.
pub fn probe(
    runner: &dyn ProcessRunner,
    ffprobe: &Path,
    path: &Path,
    cancel: &CancelToken,
) -> Result<MediaInfo, Error> {
    let args = probe_args(path);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = runner.run(&ffprobe.to_string_lossy(), &refs, PROBE_TIMEOUT, cancel)?;
    let name = file_name(path);
    if out.timed_out {
        return Err(Error::other(format!(
            "ffprobe đọc \"{name}\" quá lâu, đã dừng."
        )));
    }
    if out.exit_code != 0 {
        let tail = super::job::tail(&out.error, &out.output);
        return Err(Error::other(format!(
            "Không đọc được thông số \"{name}\" (file hỏng hoặc không phải video). {tail}"
        )));
    }
    parse_probe_json(&out.output).map_err(|e| Error::other(format!("\"{name}\": {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::test_support::{ProbeJson, probe_json};

    #[test]
    fn reads_landscape_h264_with_audio() {
        let info = parse_probe_json(&probe_json(&ProbeJson::default())).unwrap();
        let v = info.video.as_ref().unwrap();
        assert_eq!((v.codec.as_str(), v.width, v.height), ("h264", 1920, 1080));
        assert_eq!(v.r_frame_rate, Some((30, 1)));
        assert!(!v.is_portrait());
        let a = info.audio.as_ref().unwrap();
        assert_eq!(
            (a.codec.as_str(), a.sample_rate, a.channels),
            ("aac", 48000, 2)
        );
        assert!((info.duration - 10.0).abs() < 1e-9);
        assert!(info.summary().contains("1920x1080"));
    }

    #[test]
    fn phone_video_with_rotation_flag_is_portrait() {
        // Điện thoại lưu 1920x1080 + cờ xoay -90: khi xem là 1080x1920 (dọc).
        let info = parse_probe_json(&probe_json(&ProbeJson {
            rotation: Some(-90),
            ..ProbeJson::default()
        }))
        .unwrap();
        let v = info.video.unwrap();
        assert_eq!(v.rotation, 270);
        assert_eq!(v.display_size(), (1080, 1920));
        assert!(v.is_portrait());
    }

    #[test]
    fn old_rotate_tag_is_understood() {
        let json = r#"{"streams":[{"index":0,"codec_type":"video","codec_name":"h264",
            "width":1280,"height":720,"tags":{"rotate":"90"}}],"format":{"duration":"3.5"}}"#;
        let v = parse_probe_json(json).unwrap().video.unwrap();
        assert_eq!(v.display_size(), (720, 1280));
    }

    #[test]
    fn vertical_4k_and_no_audio() {
        let info = parse_probe_json(&probe_json(&ProbeJson {
            width: 2160,
            height: 3840,
            audio: false,
            ..ProbeJson::default()
        }))
        .unwrap();
        assert!(info.audio.is_none());
        assert!(info.video.as_ref().unwrap().is_portrait());
        assert!(info.summary().contains("không có tiếng"));
    }

    #[test]
    fn cover_art_is_not_taken_as_the_video() {
        let json = r#"{"streams":[
            {"index":0,"codec_type":"video","codec_name":"mjpeg","width":600,"height":600,"disposition":{"attached_pic":1}},
            {"index":1,"codec_type":"video","codec_name":"hevc","width":3840,"height":2160,"r_frame_rate":"60/1"},
            {"index":2,"codec_type":"audio","codec_name":"opus","sample_rate":"48000","channels":2}],
            "format":{"duration":"5.0"}}"#;
        let info = parse_probe_json(json).unwrap();
        let v = info.video.unwrap();
        assert_eq!((v.index, v.codec.as_str()), (1, "hevc"));
        assert_eq!(info.video_streams, 1);
        assert_eq!(info.audio.unwrap().index, 2);
    }

    #[test]
    fn bad_json_and_empty_files_are_errors() {
        assert!(parse_probe_json("không phải json").is_err());
        assert!(parse_probe_json(r#"{"streams":[],"format":{}}"#).is_err());
    }

    #[test]
    fn duration_falls_back_to_longest_stream() {
        let json = r#"{"streams":[{"index":0,"codec_type":"video","codec_name":"vp9","width":640,"height":360,"duration":"7.25"}],"format":{}}"#;
        assert!((parse_probe_json(json).unwrap().duration - 7.25).abs() < 1e-9);
    }

    #[test]
    fn rates_are_parsed_safely() {
        assert_eq!(parse_rate("30000/1001"), Some((30000, 1001)));
        assert_eq!(parse_rate("0/0"), None);
        assert_eq!(parse_rate("abc"), None);
    }
}
