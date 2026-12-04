//! Chọn kích thước/tốc độ khung hình khi mã hóa lại, dựng bộ lọc ghép, và kiểm tra
//! các file có ghép nhanh (không mã hóa lại) được không. Mới so với bản C#.

use std::fmt::Write as _;

use super::info::fmt_seconds;
use super::probe::{MediaInfo, round2};

/// Độ phân giải đầu ra. Chỉ chọn trong danh sách, không gõ tay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// Giữ kích thước của file đầu tiên.
    SameAsFirst,
    P720,
    P1080,
    P1440,
    /// 4K (3840x2160).
    P2160,
}

/// Chiều khung hình.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    /// Theo file đầu tiên (đã tính cờ xoay).
    Auto,
    Landscape,
    Portrait,
}

/// Tốc độ khung hình đầu ra.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameRate {
    SameAsFirst,
    F24,
    F25,
    F30,
    F50,
    F60,
}

/// Cài đặt mã hóa lại. Mặc định gần bản C# nhất: 1080p, 30 hình/giây, nhưng chiều
/// khung theo file đầu (video dọc ra khung dọc thay vì bị ép vào khung ngang).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodeSettings {
    pub resolution: Resolution,
    pub orientation: Orientation,
    pub frame_rate: FrameRate,
}

impl Default for EncodeSettings {
    fn default() -> Self {
        Self {
            resolution: Resolution::P1080,
            orientation: Orientation::Auto,
            frame_rate: FrameRate::F30,
        }
    }
}

/// Kích thước và tốc độ đầu ra đã tính xong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub width: u32,
    pub height: u32,
    /// Dạng phân số "30/1", "30000/1001" (chỉ chứa số, an toàn để đưa vào bộ lọc).
    pub fps: String,
}

impl Target {
    pub fn describe(&self) -> String {
        let fps = match self.fps.split_once('/') {
            Some((n, d)) => match (n.parse::<f64>(), d.parse::<f64>()) {
                (Ok(n), Ok(d)) if d > 0.0 => round2(n / d),
                _ => self.fps.clone(),
            },
            None => self.fps.clone(),
        };
        let dir = if self.height > self.width {
            " (dọc)"
        } else {
            ""
        };
        format!("{}x{}{dir}, {fps} hình/giây", self.width, self.height)
    }
}

/// Giới hạn kích thước khi "giữ như file đầu" (H.264 tối đa khoảng 8K).
const MAX_SIDE: u32 = 7680;

fn even(x: u32) -> u32 {
    (x.clamp(16, MAX_SIDE)) & !1
}

impl EncodeSettings {
    /// Mô tả để hiện trong danh sách việc sẽ làm (chưa cần đọc file).
    pub fn describe(&self) -> String {
        let r = match self.resolution {
            Resolution::SameAsFirst => "kích thước như file đầu".to_string(),
            Resolution::P720 => "720p".into(),
            Resolution::P1080 => "1080p".into(),
            Resolution::P1440 => "1440p".into(),
            Resolution::P2160 => "4K".into(),
        };
        let o = match self.orientation {
            Orientation::Auto => "khung ngang/dọc theo file đầu",
            Orientation::Landscape => "khung ngang",
            Orientation::Portrait => "khung dọc",
        };
        let f = match self.frame_rate {
            FrameRate::SameAsFirst => "tốc độ khung hình như file đầu".to_string(),
            FrameRate::F24 => "24 hình/giây".into(),
            FrameRate::F25 => "25 hình/giây".into(),
            FrameRate::F30 => "30 hình/giây".into(),
            FrameRate::F50 => "50 hình/giây".into(),
            FrameRate::F60 => "60 hình/giây".into(),
        };
        format!("{r}, {o}, {f}")
    }

    /// Tính kích thước/tốc độ đầu ra từ file đầu tiên.
    pub fn target(&self, first: &MediaInfo) -> Target {
        let (fw, fh) = first
            .video
            .as_ref()
            .map(|v| v.display_size())
            .filter(|(w, h)| *w > 0 && *h > 0)
            .unwrap_or((1920, 1080));
        let portrait = match self.orientation {
            Orientation::Auto => fh > fw,
            Orientation::Landscape => false,
            Orientation::Portrait => true,
        };
        let (long, short) = match self.resolution {
            Resolution::P720 => (1280, 720),
            Resolution::P1080 => (1920, 1080),
            Resolution::P1440 => (2560, 1440),
            Resolution::P2160 => (3840, 2160),
            Resolution::SameAsFirst => (fw.max(fh), fw.min(fh)),
        };
        let (width, height) = if portrait {
            (short, long)
        } else {
            (long, short)
        };

        let fps = match self.frame_rate {
            FrameRate::F24 => "24/1".into(),
            FrameRate::F25 => "25/1".into(),
            FrameRate::F30 => "30/1".into(),
            FrameRate::F50 => "50/1".into(),
            FrameRate::F60 => "60/1".into(),
            FrameRate::SameAsFirst => first
                .video
                .as_ref()
                .and_then(|v| {
                    [v.avg_frame_rate, v.r_frame_rate]
                        .into_iter()
                        .flatten()
                        .find(|(n, d)| (1.0..=120.0).contains(&(f64::from(*n) / f64::from(*d))))
                })
                .map(|(n, d)| format!("{n}/{d}"))
                .unwrap_or_else(|| "30/1".into()),
        };
        Target {
            width: even(width),
            height: even(height),
            fps,
        }
    }
}

/// Bộ lọc ghép có mã hóa lại. Mỗi file: thu/phóng giữ tỉ lệ, thêm viền đen cho vừa khung,
/// đổi tốc độ khung hình; tiếng đổi về 48 kHz stereo. File KHÔNG có tiếng thì chèn tiếng
/// im lặng đúng thời lượng của file đó. Luồng được chọn theo số thứ tự (không lấy nhầm ảnh bìa).
pub fn merge_filter(infos: &[MediaInfo], t: &Target) -> String {
    let (w, h, fps) = (t.width, t.height, &t.fps);
    let mut f = String::new();
    for (i, info) in infos.iter().enumerate() {
        let vi = info.video.as_ref().map(|v| v.index).unwrap_or(0);
        let _ = write!(
            f,
            "[{i}:{vi}]scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps},format=yuv420p[v{i}];"
        );
        match &info.audio {
            Some(a) => {
                let _ = write!(
                    f,
                    "[{i}:{}]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo[a{i}];",
                    a.index
                );
            }
            None => {
                let d = fmt_seconds(info.duration.max(0.001));
                let _ = write!(
                    f,
                    "anullsrc=r=48000:cl=stereo,atrim=duration={d},aformat=sample_fmts=fltp:channel_layouts=stereo[a{i}];"
                );
            }
        }
    }
    for i in 0..infos.len() {
        let _ = write!(f, "[v{i}][a{i}]");
    }
    let _ = write!(f, "concat=n={}:v=1:a=1[v][a]", infos.len());
    f
}

/// Bộ mã hóa video dùng khi PHẢI mã hóa lại. Tăng tốc phần cứng (card NVIDIA / Intel / AMD)
/// nhanh và nhẹ CPU hơn nhiều. Viết lại từ PCTool.Core/Video/VideoEncoder.cs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoEncoder {
    pub name: &'static str,
    /// Tên dễ hiểu, ví dụ "card NVIDIA (NVENC)".
    pub title: String,
    /// Tham số phần hình (bắt đầu bằng `-c:v`).
    pub video_args: Vec<String>,
    pub hardware: bool,
}

fn strings(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

impl VideoEncoder {
    /// Mã hóa bằng CPU (libx264, nhanh vừa phải). `threads` = 0 để FFmpeg tự chọn.
    pub fn software(threads: u32) -> Self {
        let mut a = strings(&["-c:v", "libx264", "-crf", "20", "-preset", "veryfast"]);
        if threads > 0 {
            a.push("-threads".into());
            a.push(threads.to_string());
        }
        a.extend(strings(&["-pix_fmt", "yuv420p"]));
        Self {
            name: "libx264",
            title: if threads > 0 {
                format!("CPU ({threads} luồng)")
            } else {
                "CPU".into()
            },
            video_args: a,
            hardware: false,
        }
    }

    /// Thứ tự thử: NVIDIA, Intel, AMD. Chất lượng đặt gần tương đương CRF 20 của libx264.
    pub fn hardware_candidates() -> Vec<Self> {
        let hw = |name, title: &str, args: &[&str]| Self {
            name,
            title: title.into(),
            video_args: strings(args),
            hardware: true,
        };
        vec![
            hw(
                "h264_nvenc",
                "card NVIDIA (NVENC)",
                &[
                    "-c:v",
                    "h264_nvenc",
                    "-preset",
                    "p4",
                    "-rc",
                    "vbr",
                    "-cq",
                    "23",
                    "-b:v",
                    "0",
                    "-pix_fmt",
                    "yuv420p",
                ],
            ),
            hw(
                "h264_qsv",
                "Intel Quick Sync",
                &[
                    "-c:v",
                    "h264_qsv",
                    "-global_quality",
                    "23",
                    "-pix_fmt",
                    "nv12",
                ],
            ),
            hw(
                "h264_amf",
                "card AMD (AMF)",
                &[
                    "-c:v", "h264_amf", "-quality", "balanced", "-rc", "cqp", "-qp_i", "22",
                    "-qp_p", "24", "-pix_fmt", "yuv420p",
                ],
            ),
        ]
    }
}

/// Câu hiện trong hộp xác nhận khi có thể dùng card đồ họa.
pub const HW_NOTE: &str = "Nếu card đồ họa (NVIDIA / Intel / AMD) mã hóa được thì dùng card cho nhanh và đỡ nặng CPU; card lỗi thì tự chạy lại bằng CPU";

/// Tham số mã hóa H.264/AAC (hình theo `enc`, tiếng AAC 160k, mp4 mở nhanh trên web).
pub fn encode_args(enc: &VideoEncoder) -> Vec<String> {
    let mut a = enc.video_args.clone();
    a.extend(strings(&[
        "-c:a",
        "aac",
        "-b:a",
        "160k",
        "-movflags",
        "+faststart",
    ]));
    a
}

/// Tham số mã hóa bằng CPU, số luồng theo Chế độ máy yếu (máy yếu chừa 1 luồng cho Windows).
pub fn h264_aac_args() -> Vec<String> {
    encode_args(&VideoEncoder::software(
        crate::perf::current_plan().ffmpeg_threads,
    ))
}

/// Tham số mã hóa thử 0,2 giây hình đen ra "null" (không ghi file nào).
pub fn probe_args(e: &VideoEncoder) -> Vec<String> {
    let mut a = strings(&[
        "-hide_banner",
        "-nostdin",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=256x256:d=0.2",
    ]);
    a.extend(e.video_args.iter().cloned());
    a.extend(strings(&["-frames:v", "5", "-f", "null", "-"]));
    a
}

static HW_CACHE: std::sync::Mutex<Vec<(std::path::PathBuf, Option<VideoEncoder>)>> =
    std::sync::Mutex::new(Vec::new());

/// Dò bộ mã hóa phần cứng dùng được THẬT trên máy (FFmpeg bản Gyan có sẵn cả 3 bộ, nhưng chỉ
/// chạy được khi có đúng card). Kết quả nhớ trong phiên. `None` = dùng CPU.
pub fn find_hardware(
    runner: &dyn crate::system::ProcessRunner,
    ffmpeg: &std::path::Path,
    cancel: &crate::framework::CancelToken,
) -> Result<Option<VideoEncoder>, crate::framework::Error> {
    let mut cache = HW_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, known)) = cache.iter().find(|(p, _)| p == ffmpeg) {
        return Ok(known.clone());
    }
    let mut found = None;
    for e in VideoEncoder::hardware_candidates() {
        let args = probe_args(&e);
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        match runner.run(
            &ffmpeg.to_string_lossy(),
            &refs,
            std::time::Duration::from_secs(20),
            cancel,
        ) {
            Ok(r) if r.exit_code == 0 && !r.timed_out => {
                found = Some(e);
                break;
            }
            Ok(_) => {}
            Err(crate::framework::Error::Cancelled) => {
                return Err(crate::framework::Error::Cancelled);
            }
            // Không chạy được ffmpeg: thôi dò, dùng CPU.
            Err(_) => break,
        }
    }
    cache.push((ffmpeg.to_path_buf(), found.clone()));
    Ok(found)
}

/// Chọn bộ mã hóa: phần cứng nếu có, không thì CPU với số luồng theo Chế độ máy yếu.
pub fn pick_encoder(
    runner: &dyn crate::system::ProcessRunner,
    ffmpeg: &std::path::Path,
    cancel: &crate::framework::CancelToken,
) -> Result<VideoEncoder, crate::framework::Error> {
    Ok(find_hardware(runner, ffmpeg, cancel)?
        .unwrap_or_else(|| VideoEncoder::software(crate::perf::current_plan().ffmpeg_threads)))
}

#[cfg(test)]
pub(crate) fn clear_hw_cache() {
    HW_CACHE.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// So từng file với file đầu: nếu khác thông số thì ghép nhanh sẽ lỗi hình/tiếng.
/// Trả danh sách lý do (rỗng = ghép nhanh được).
pub fn lossless_problems(files: &[(String, MediaInfo)]) -> Vec<String> {
    let mut out = Vec::new();
    let Some((first_name, first)) = files.first() else {
        return out;
    };
    let Some(fv) = &first.video else {
        out.push(format!("File 1 ({first_name}) không có hình."));
        return out;
    };
    for (n, (name, info)) in files.iter().enumerate().skip(1) {
        let label = format!("File {} ({name})", n + 1);
        let Some(v) = &info.video else {
            out.push(format!("{label} không có hình."));
            continue;
        };
        if v.codec != fv.codec {
            out.push(format!(
                "{label}: mã hình {}, file 1 là {}.",
                v.codec, fv.codec
            ));
        }
        if v.display_size() != fv.display_size() || v.rotation != fv.rotation {
            let (w, h) = v.display_size();
            let (w1, h1) = fv.display_size();
            let dir = |p: bool| if p { " (dọc)" } else { "" };
            out.push(format!(
                "{label}: kích thước {w}x{h}{}, file 1 là {w1}x{h1}{}.",
                dir(v.is_portrait()),
                dir(fv.is_portrait())
            ));
        }
        if v.pix_fmt != fv.pix_fmt {
            out.push(format!(
                "{label}: định dạng điểm ảnh {}, file 1 là {}.",
                v.pix_fmt, fv.pix_fmt
            ));
        }
        let rate = |v: &super::probe::VideoStream| v.r_frame_rate.or(v.avg_frame_rate);
        if rate(v) != rate(fv) {
            let show = |r: Option<(u32, u32)>| {
                r.map(|(n, d)| round2(f64::from(n) / f64::from(d)))
                    .unwrap_or_else(|| "không rõ".into())
            };
            out.push(format!(
                "{label}: {} hình/giây, file 1 là {} hình/giây.",
                show(rate(v)),
                show(rate(fv))
            ));
        } else if v.time_base != fv.time_base {
            out.push(format!(
                "{label}: thang thời gian {}, file 1 là {}.",
                v.time_base, fv.time_base
            ));
        }
        match (&info.audio, &first.audio) {
            (None, Some(_)) => out.push(format!("{label} không có tiếng, file 1 có tiếng.")),
            (Some(_), None) => out.push(format!("{label} có tiếng, file 1 không có tiếng.")),
            (Some(a), Some(a1)) => {
                if a.codec != a1.codec {
                    out.push(format!(
                        "{label}: mã tiếng {}, file 1 là {}.",
                        a.codec, a1.codec
                    ));
                }
                if a.sample_rate != a1.sample_rate {
                    out.push(format!(
                        "{label}: tiếng {} Hz, file 1 là {} Hz.",
                        a.sample_rate, a1.sample_rate
                    ));
                }
                if a.channels != a1.channels {
                    out.push(format!(
                        "{label}: tiếng {} kênh, file 1 là {} kênh.",
                        a.channels, a1.channels
                    ));
                }
            }
            (None, None) => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::test_support::{ProbeJson, info};

    fn named(list: Vec<MediaInfo>) -> Vec<(String, MediaInfo)> {
        list.into_iter()
            .enumerate()
            .map(|(i, m)| (format!("{}.mp4", i + 1), m))
            .collect()
    }

    #[test]
    fn default_is_1080p_30fps_landscape_like_the_old_version() {
        let t = EncodeSettings::default().target(&info(&ProbeJson::default()));
        assert_eq!(
            t,
            Target {
                width: 1920,
                height: 1080,
                fps: "30/1".into()
            }
        );
    }

    #[test]
    fn auto_orientation_follows_vertical_first_file() {
        let first = info(&ProbeJson {
            rotation: Some(90),
            ..ProbeJson::default()
        });
        let t = EncodeSettings::default().target(&first);
        assert_eq!((t.width, t.height), (1080, 1920));
        assert!(t.describe().contains("(dọc)"));
    }

    #[test]
    fn four_k_and_forced_orientation() {
        let first = info(&ProbeJson::default());
        let s = EncodeSettings {
            resolution: Resolution::P2160,
            orientation: Orientation::Portrait,
            frame_rate: FrameRate::F60,
        };
        assert_eq!(
            s.target(&first),
            Target {
                width: 2160,
                height: 3840,
                fps: "60/1".into()
            }
        );
        let s = EncodeSettings {
            orientation: Orientation::Landscape,
            ..s
        };
        assert_eq!(
            (s.target(&first).width, s.target(&first).height),
            (3840, 2160)
        );
    }

    #[test]
    fn same_as_first_keeps_size_and_rate_and_makes_sizes_even() {
        let first = info(&ProbeJson {
            width: 1279,
            height: 721,
            fps: "30000/1001",
            ..ProbeJson::default()
        });
        let s = EncodeSettings {
            resolution: Resolution::SameAsFirst,
            orientation: Orientation::Auto,
            frame_rate: FrameRate::SameAsFirst,
        };
        assert_eq!(
            s.target(&first),
            Target {
                width: 1278,
                height: 720,
                fps: "30000/1001".into()
            }
        );
        // Tốc độ lạ (90000 hình/giây do file hỏng) thì dùng 30.
        let weird = info(&ProbeJson {
            fps: "90000/1",
            ..ProbeJson::default()
        });
        assert_eq!(s.target(&weird).fps, "30/1");
    }

    #[test]
    fn filter_adds_silence_for_files_without_audio() {
        let infos = vec![
            info(&ProbeJson::default()),
            info(&ProbeJson {
                audio: false,
                duration: 4.5,
                ..ProbeJson::default()
            }),
        ];
        let f = merge_filter(&infos, &EncodeSettings::default().target(&infos[0]));
        assert!(f.contains("[0:1]aresample=48000"), "{f}");
        assert!(
            f.contains("anullsrc=r=48000:cl=stereo,atrim=duration=4.5"),
            "{f}"
        );
        assert!(!f.contains("[1:a]") && !f.contains("[1:1]"), "{f}");
        assert!(
            f.ends_with("[v0][a0][v1][a1]concat=n=2:v=1:a=1[v][a]"),
            "{f}"
        );
    }

    #[test]
    fn filter_uses_the_real_video_stream_not_cover_art() {
        let mut m = info(&ProbeJson::default());
        m.video.as_mut().unwrap().index = 1;
        m.audio.as_mut().unwrap().index = 2;
        let f = merge_filter(
            &[m],
            &Target {
                width: 1280,
                height: 720,
                fps: "25/1".into(),
            },
        );
        assert!(f.starts_with("[0:1]scale=1280:720"), "{f}");
        assert!(f.contains("fps=25/1"), "{f}");
        assert!(f.contains("[0:2]aresample"), "{f}");
    }

    #[test]
    fn identical_files_can_be_merged_fast() {
        let files = named(vec![
            info(&ProbeJson::default()),
            info(&ProbeJson::default()),
        ]);
        assert!(lossless_problems(&files).is_empty());
    }

    #[test]
    fn different_codec_size_rate_audio_are_explained() {
        let files = named(vec![
            info(&ProbeJson::default()),
            info(&ProbeJson {
                codec: "hevc",
                ..ProbeJson::default()
            }),
            info(&ProbeJson {
                rotation: Some(90),
                ..ProbeJson::default()
            }),
            info(&ProbeJson {
                width: 3840,
                height: 2160,
                ..ProbeJson::default()
            }),
            info(&ProbeJson {
                fps: "25/1",
                ..ProbeJson::default()
            }),
            info(&ProbeJson {
                audio: false,
                ..ProbeJson::default()
            }),
            info(&ProbeJson {
                sample_rate: 44100,
                ..ProbeJson::default()
            }),
        ]);
        let p = lossless_problems(&files);
        let all = p.join("\n");
        assert!(
            all.contains("File 2 (2.mp4): mã hình hevc, file 1 là h264."),
            "{all}"
        );
        assert!(
            all.contains("File 3 (3.mp4): kích thước 1080x1920 (dọc), file 1 là 1920x1080."),
            "{all}"
        );
        assert!(
            all.contains("File 4 (4.mp4): kích thước 3840x2160"),
            "{all}"
        );
        assert!(
            all.contains("File 5 (5.mp4): 25 hình/giây, file 1 là 30 hình/giây."),
            "{all}"
        );
        assert!(all.contains("File 6 (6.mp4) không có tiếng"), "{all}");
        assert!(
            all.contains("File 7 (7.mp4): tiếng 44100 Hz, file 1 là 48000 Hz."),
            "{all}"
        );
        assert_eq!(p.len(), 6, "{all}");
    }

    #[test]
    fn file_without_video_is_a_problem() {
        let mut m = info(&ProbeJson::default());
        m.video = None;
        let files = named(vec![info(&ProbeJson::default()), m]);
        assert_eq!(lossless_problems(&files), ["File 2 (2.mp4) không có hình."]);
    }
}

#[cfg(test)]
mod encoder_tests {
    use super::*;
    use crate::framework::{CancelToken, Error};
    use crate::system::{ProcessOutput, ProcessRunner};
    use std::path::Path;
    use std::sync::Mutex;
    use std::time::Duration;

    /// ffmpeg giả: bộ mã hóa trong `works` chạy được, bộ khác lỗi.
    struct EncRunner {
        works: Option<&'static str>,
        calls: Mutex<Vec<Vec<String>>>,
    }

    impl ProcessRunner for EncRunner {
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
            let ok = self.works.is_some_and(|w| args.contains(&w));
            Ok(ProcessOutput {
                exit_code: if ok { 0 } else { 1 },
                output: String::new(),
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

    #[test]
    fn software_args_keep_old_quality_and_add_threads() {
        assert_eq!(
            encode_args(&VideoEncoder::software(0)),
            [
                "-c:v",
                "libx264",
                "-crf",
                "20",
                "-preset",
                "veryfast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-b:a",
                "160k",
                "-movflags",
                "+faststart"
            ]
        );
        let t = VideoEncoder::software(3);
        assert_eq!(t.title, "CPU (3 luồng)");
        assert!(t.video_args.windows(2).any(|w| w == ["-threads", "3"]));
        assert!(!t.hardware);
    }

    #[test]
    fn candidates_are_nvidia_intel_amd_and_probe_writes_nothing() {
        let names: Vec<_> = VideoEncoder::hardware_candidates()
            .iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["h264_nvenc", "h264_qsv", "h264_amf"]);
        let a = probe_args(&VideoEncoder::hardware_candidates()[0]);
        assert_eq!(&a[a.len() - 3..], ["-f", "null", "-"]);
        assert!(a.contains(&"h264_nvenc".to_string()));
    }

    #[test]
    fn first_working_encoder_is_used_and_remembered() {
        clear_hw_cache();
        let r = EncRunner {
            works: Some("h264_qsv"),
            calls: Mutex::new(Vec::new()),
        };
        let ff = Path::new(r"C:\thu\ffmpeg-qsv.exe");
        let e = pick_encoder(&r, ff, &CancelToken::new()).unwrap();
        assert_eq!(e.name, "h264_qsv");
        assert!(e.hardware);
        assert_eq!(r.calls.lock().unwrap().len(), 2, "NVENC lỗi rồi tới QSV");
        pick_encoder(&r, ff, &CancelToken::new()).unwrap();
        assert_eq!(
            r.calls.lock().unwrap().len(),
            2,
            "lần sau dùng kết quả đã nhớ"
        );
    }

    #[test]
    fn no_card_means_cpu() {
        let r = EncRunner {
            works: None,
            calls: Mutex::new(Vec::new()),
        };
        let e = pick_encoder(
            &r,
            Path::new(r"C:\thu\ffmpeg-khong-card.exe"),
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(e.name, "libx264");
        assert_eq!(r.calls.lock().unwrap().len(), 3);
    }
}
