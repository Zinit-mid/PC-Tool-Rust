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

/// Tham số mã hóa H.264/AAC dùng chung cho cắt và ghép.
pub fn h264_aac_args() -> Vec<String> {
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
        "+faststart",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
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
