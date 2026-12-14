//! Test chạy ffmpeg/ffprobe THẬT trên video nhỏ tự tạo (vài giây).
//! Máy không có ffmpeg thì bỏ qua, TRỪ KHI đặt biến môi trường `PCTOOL_REQUIRE_FFMPEG=1`
//! (CI đặt biến này để không bị "bỏ qua" mà tưởng là đạt).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::cleanup::fs_util::test_support::TestDir;
use crate::framework::test_doubles::FakeRestorePoints;
use crate::framework::{CancelToken, FixExecutor, FixOptions, FixOutcome, FixResult};
use crate::system::{ProcessRunner, SystemProcessRunner};

use super::encode::{EncodeSettings, FrameRate, Orientation, Resolution};
use super::job::FfmpegTools;
use super::probe::{MediaInfo, probe};
use super::{VideoCutFix, VideoMergeFix};

fn tools() -> Option<FfmpegTools> {
    let t = FfmpegTools::find();
    if t.is_none() {
        assert!(
            std::env::var("PCTOOL_REQUIRE_FFMPEG").is_err(),
            "PCTOOL_REQUIRE_FFMPEG đã đặt nhưng không tìm thấy ffmpeg/ffprobe"
        );
        eprintln!("BỎ QUA: máy này không có ffmpeg/ffprobe");
    }
    t
}

struct Clip<'a> {
    name: &'a str,
    size: (u32, u32),
    fps: u32,
    seconds: f64,
    audio: bool,
    /// Bộ mã hình: libx264 hoặc mpeg4.
    codec: &'a str,
    /// Cờ xoay kiểu video điện thoại.
    rotation: Option<i32>,
    sample_rate: u32,
}

impl Default for Clip<'_> {
    fn default() -> Self {
        Self {
            name: "a.mp4",
            size: (640, 360),
            fps: 25,
            seconds: 2.0,
            audio: true,
            codec: "libx264",
            rotation: None,
            sample_rate: 44100,
        }
    }
}

fn run_ffmpeg(t: &FfmpegTools, args: &[String]) {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let r = SystemProcessRunner
        .run(
            &t.ffmpeg.to_string_lossy(),
            &refs,
            Duration::from_secs(300),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(r.exit_code, 0, "ffmpeg tạo video mẫu lỗi: {}", r.error);
}

fn make(t: &FfmpegTools, d: &TestDir, c: Clip) -> PathBuf {
    let out = d.join(c.name);
    let tmp = d.join(&format!("mau-{}", c.name));
    let (w, h) = c.size;
    let mut a: Vec<String> = vec![
        "-hide_banner".into(),
        "-v".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
    ];
    a.extend([
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        format!(
            "testsrc2=size={w}x{h}:rate={}:duration={}",
            c.fps, c.seconds
        ),
    ]);
    if c.audio {
        a.extend([
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!(
                "sine=frequency=440:sample_rate={}:duration={}",
                c.sample_rate, c.seconds
            ),
        ]);
    }
    a.extend([
        "-c:v".into(),
        c.codec.into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
    ]);
    if c.codec == "libx264" {
        a.extend(["-preset".into(), "ultrafast".into()]);
    }
    if c.audio {
        a.extend(["-c:a".into(), "aac".into()]);
    }
    let target = if c.rotation.is_some() {
        tmp.clone()
    } else {
        out.clone()
    };
    a.push(target.to_string_lossy().into_owned());
    run_ffmpeg(t, &a);
    if let Some(r) = c.rotation {
        // Gắn cờ xoay như video quay điện thoại (không mã hóa lại).
        let a: Vec<String> = vec![
            "-hide_banner".into(),
            "-v".into(),
            "error".into(),
            "-nostdin".into(),
            "-y".into(),
            "-display_rotation".into(),
            r.to_string(),
            "-i".into(),
            tmp.to_string_lossy().into_owned(),
            "-c".into(),
            "copy".into(),
            out.to_string_lossy().into_owned(),
        ];
        run_ffmpeg(t, &a);
        std::fs::remove_file(&tmp).unwrap();
    }
    out
}

fn info_of(t: &FfmpegTools, p: &Path) -> MediaInfo {
    probe(&SystemProcessRunner, &t.ffprobe, p, &CancelToken::new()).unwrap()
}

fn run_fix(fix: &dyn crate::framework::Fix, cancel: &CancelToken) -> FixResult {
    let ex = FixExecutor::new(Arc::new(FakeRestorePoints::default()));
    let opts = FixOptions {
        dry_run: false,
        safe_mode: false,
        create_restore_point: true,
    };
    ex.run(fix, opts, &mut |s| eprintln!("  {s}"), cancel)
}

fn names(d: &TestDir) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(&d.path)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn runner() -> Arc<dyn ProcessRunner> {
    Arc::new(SystemProcessRunner)
}

#[test]
fn real_reencode_merge_of_different_files_with_silence_and_vertical() {
    let Some(t) = tools() else { return };
    let d = TestDir::new("real-merge");
    let a = make(
        &t,
        &d,
        Clip {
            name: "Tập 1 ngang.mp4",
            ..Clip::default()
        },
    );
    let b = make(
        &t,
        &d,
        Clip {
            name: "Tập 2 – dọc không tiếng.avi",
            size: (360, 640),
            fps: 30,
            audio: false,
            codec: "mpeg4",
            seconds: 1.5,
            ..Clip::default()
        },
    );
    let c = make(
        &t,
        &d,
        Clip {
            name: "Tập 10 điện thoại.mp4",
            rotation: Some(-90),
            sample_rate: 48000,
            ..Clip::default()
        },
    );
    let before: Vec<Vec<u8>> = [&a, &b, &c]
        .iter()
        .map(|p| std::fs::read(p).unwrap())
        .collect();

    assert!(
        info_of(&t, &c).video.unwrap().is_portrait(),
        "cờ xoay phải được đọc"
    );
    assert!(info_of(&t, &b).audio.is_none());

    let fix = VideoMergeFix::new(
        t.clone(),
        &[a.clone(), b.clone(), c.clone()],
        false,
        EncodeSettings::default(),
        runner(),
    )
    .unwrap();
    let r = run_fix(&fix, &CancelToken::new());
    assert_eq!(r.outcome, FixOutcome::Succeeded, "{}", r.message);

    let out = fix.created_path().unwrap();
    let m = info_of(&t, &out);
    assert_eq!(m.video.as_ref().unwrap().display_size(), (1920, 1080));
    assert!(m.audio.is_some());
    assert!((m.duration - 5.5).abs() < 1.0, "thời lượng {}", m.duration);
    let after: Vec<Vec<u8>> = [&a, &b, &c]
        .iter()
        .map(|p| std::fs::read(p).unwrap())
        .collect();
    assert_eq!(before, after, "file gốc không được đổi");
    assert!(
        !names(&d).iter().any(|n| n.contains("pctool-dang-lam")),
        "{:?}",
        names(&d)
    );
}

#[test]
fn real_vertical_4k_same_as_first() {
    let Some(t) = tools() else { return };
    let d = TestDir::new("real-4k");
    let a = make(
        &t,
        &d,
        Clip {
            name: "doc4k.mp4",
            size: (2160, 3840),
            fps: 30,
            seconds: 1.0,
            ..Clip::default()
        },
    );
    let b = make(
        &t,
        &d,
        Clip {
            name: "ngang.mp4",
            seconds: 1.0,
            audio: false,
            ..Clip::default()
        },
    );
    let s = EncodeSettings {
        resolution: Resolution::SameAsFirst,
        orientation: Orientation::Auto,
        frame_rate: FrameRate::SameAsFirst,
    };
    let fix = VideoMergeFix::new(t.clone(), &[a, b], false, s, runner()).unwrap();
    let r = run_fix(&fix, &CancelToken::new());
    assert_eq!(r.outcome, FixOutcome::Succeeded, "{}", r.message);
    let m = info_of(&t, &fix.created_path().unwrap());
    assert_eq!(m.video.as_ref().unwrap().display_size(), (2160, 3840));
    assert!(m.audio.is_some());
}

#[test]
fn real_lossless_merge_same_files_ok_and_different_files_refused() {
    let Some(t) = tools() else { return };
    let d = TestDir::new("real-lossless");
    let a = make(
        &t,
        &d,
        Clip {
            name: "phần 1.mp4",
            ..Clip::default()
        },
    );
    let b = make(
        &t,
        &d,
        Clip {
            name: "phần 2.mp4",
            ..Clip::default()
        },
    );
    let fix = VideoMergeFix::new(
        t.clone(),
        &[a.clone(), b],
        true,
        EncodeSettings::default(),
        runner(),
    )
    .unwrap();
    let r = run_fix(&fix, &CancelToken::new());
    assert_eq!(r.outcome, FixOutcome::Succeeded, "{}", r.message);
    let m = info_of(&t, &fix.created_path().unwrap());
    assert!((m.duration - 4.0).abs() < 1.0, "thời lượng {}", m.duration);
    assert!(m.audio.is_some());

    // Khác kích thước + không tiếng: bản C# ghép ra file sai mà vẫn báo xong.
    let c = make(
        &t,
        &d,
        Clip {
            name: "khác.mp4",
            size: (1280, 720),
            audio: false,
            ..Clip::default()
        },
    );
    let fix = VideoMergeFix::new(
        t.clone(),
        &[a, c],
        true,
        EncodeSettings::default(),
        runner(),
    )
    .unwrap();
    let before = names(&d);
    let r = run_fix(&fix, &CancelToken::new());
    assert_eq!(r.outcome, FixOutcome::Failed);
    assert!(r.message.contains("KHÔNG ghép nhanh được"), "{}", r.message);
    assert_eq!(names(&d), before, "không được tạo file nào");
}

#[test]
fn real_cut_reencode_and_lossless() {
    let Some(t) = tools() else { return };
    let d = TestDir::new("real-cut");
    let a = make(
        &t,
        &d,
        Clip {
            name: "Phim Đà Lạt.mkv",
            seconds: 6.0,
            ..Clip::default()
        },
    );
    let fix = VideoCutFix::new(t.clone(), &a, "1", "00:00:03.5", false, runner()).unwrap();
    let r = run_fix(&fix, &CancelToken::new());
    assert_eq!(r.outcome, FixOutcome::Succeeded, "{}", r.message);
    let m = info_of(&t, &fix.created_path().unwrap());
    assert!((m.duration - 2.5).abs() < 0.5, "thời lượng {}", m.duration);
    assert!(
        fix.created_path()
            .unwrap()
            .to_string_lossy()
            .ends_with("Phim Đà Lạt-cat.mp4")
    );

    let fix = VideoCutFix::new(t.clone(), &a, "0", "2", true, runner()).unwrap();
    let r = run_fix(&fix, &CancelToken::new());
    assert_eq!(r.outcome, FixOutcome::Succeeded, "{}", r.message);
    assert!(
        fix.created_path()
            .unwrap()
            .to_string_lossy()
            .ends_with("Phim Đà Lạt-cat.mkv")
    );

    let fix = VideoCutFix::new(t.clone(), &a, "5", "20", false, runner()).unwrap();
    let r = run_fix(&fix, &CancelToken::new());
    assert_eq!(r.outcome, FixOutcome::Failed);
    assert!(r.message.contains("vượt quá độ dài"), "{}", r.message);
}

#[test]
fn real_cancel_stops_ffmpeg_and_removes_partial_file() {
    let Some(t) = tools() else { return };
    let d = TestDir::new("real-cancel");
    let a = make(
        &t,
        &d,
        Clip {
            name: "dai 1.mp4",
            size: (320, 180),
            seconds: 60.0,
            ..Clip::default()
        },
    );
    let b = make(
        &t,
        &d,
        Clip {
            name: "dai 2.mp4",
            size: (320, 180),
            seconds: 60.0,
            ..Clip::default()
        },
    );
    let before = names(&d);
    let s = EncodeSettings {
        resolution: Resolution::P2160,
        ..EncodeSettings::default()
    };
    let fix = VideoMergeFix::new(t.clone(), &[a, b], false, s, runner()).unwrap();
    let cancel = CancelToken::new();
    let c2 = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(2500));
        c2.cancel();
    });
    let started = Instant::now();
    let r = run_fix(&fix, &cancel);
    assert_eq!(r.outcome, FixOutcome::Cancelled, "{}", r.message);
    assert!(started.elapsed() < Duration::from_secs(60));
    assert_eq!(names(&d), before, "file dở phải bị xóa");
}

/// Đóng gói khung hình hoặc tiếng vào một gói DHAV có mốc thời gian của đầu ghi.
/// Dùng dữ liệu tự tạo để kiểm tra bộ đọc DAV thật, không cần camera hoặc file riêng tư.
fn dav_packet(buf: &mut Vec<u8>, kind: u8, n: u32, extra: &[u8], data: &[u8]) {
    let start = buf.len();
    let len = (32 + extra.len() + data.len()) as u32;
    let date = (26 << 26) | (12 << 22) | (14 << 17) | (n / 10);
    buf.extend(b"DHAV");
    buf.extend([kind, 0, 0, 0]);
    buf.extend(n.to_le_bytes());
    buf.extend(len.to_le_bytes());
    buf.extend(date.to_le_bytes());
    buf.extend(((n * 100) as u16).to_le_bytes());
    buf.extend([extra.len() as u8, 0]);
    buf.extend(extra);
    buf[start + 23] = buf[start..].iter().fold(0u8, |a, b| a.wrapping_add(*b));
    buf.extend(data);
    buf.extend(b"dhav");
    buf.extend(len.to_le_bytes());
}

#[test]
fn real_dav_to_mp4_preserves_all_frames_and_optional_audio() {
    let Some(t) = tools() else { return };
    for (codec, raw, id) in [("libx264", "h264", 8), ("libx265", "hevc", 12)] {
        let d = TestDir::new("real-dav");
        let frame = d.join("frame.bin");
        let mut args = vec![
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=160x96:r=10",
            "-frames:v",
            "1",
            "-c:v",
            codec,
            "-preset",
            "ultrafast",
            "-f",
            raw,
        ];
        args.push(frame.to_str().unwrap());
        run_ffmpeg(&t, &args.into_iter().map(String::from).collect::<Vec<_>>());
        let data = std::fs::read(frame).unwrap();
        for sound in [false, true] {
            let source = d.join(if sound {
                "Cổng 1.DAV"
            } else {
                "Cổng 2.dav"
            });
            let mut dav = Vec::new();
            for i in 0..30 {
                dav_packet(
                    &mut dav,
                    0xfd,
                    i,
                    &[0x80, 0, 20, 12, 0x81, 0, id, 10],
                    &data,
                );
                if sound {
                    // 100 ms G.711 A-law mono ở 8 kHz.
                    dav_packet(&mut dav, 0xf0, i, &[0x83, 1, 0x0e, 0], &[0xd5; 800]);
                }
            }
            std::fs::write(&source, &dav).unwrap();
            let before = info_of(&t, &source);
            assert_eq!(before.video.unwrap().codec, raw);
            assert_eq!(before.audio.is_some(), sound);
            let fix = super::VideoConvertFix::new(
                t.clone(),
                &source,
                None,
                super::convert::ConversionOptions {
                    use_hw_accel: false,
                    ..Default::default()
                },
            )
            .unwrap();
            let result = run_fix(&fix, &CancelToken::new());
            assert_eq!(result.outcome, FixOutcome::Succeeded, "{result:?}");
            let output = fix.created_path().unwrap();
            assert_eq!(output, source.with_extension("mp4"));
            assert_eq!(std::fs::read(&source).unwrap(), dav);
            let after = info_of(&t, &output);
            assert_eq!(after.video.unwrap().codec, "h264");
            assert_eq!(after.audio.map(|a| a.codec), sound.then(|| "aac".into()));
            assert!((after.duration - 3.0).abs() < 0.25, "{}", after.duration);

            // Giải mã MP4 thật, kiểm tra đủ 30 hình kể cả khi DAV chỉ báo 2 giây.
            let decoded = d.join("decoded.yuv");
            run_ffmpeg(
                &t,
                &[
                    "-v".into(),
                    "error".into(),
                    "-xerror".into(),
                    "-y".into(),
                    "-i".into(),
                    output.to_str().unwrap().into(),
                    "-fps_mode".into(),
                    "passthrough".into(),
                    "-pix_fmt".into(),
                    "yuv420p".into(),
                    "-f".into(),
                    "rawvideo".into(),
                    decoded.to_str().unwrap().into(),
                ],
            );
            assert_eq!(
                std::fs::metadata(decoded).unwrap().len(),
                30 * 160 * 96 * 3 / 2
            );
        }
    }
}

#[tokio::test]
async fn real_conversion_all_targets_and_stream_copy() {
    use super::convert::{ConversionMode, ConversionOptions, TargetFormat::*};
    let Some(t) = tools() else { return };
    let dir = TestDir::new("convert-all");
    let src = make(
        &t,
        &dir,
        Clip {
            name: "Nguồn gốc.mkv",
            size: (160, 96),
            seconds: 1.4,
            ..Default::default()
        },
    );
    let old = std::fs::read(&src).unwrap();
    let m = t.probe_video(&src).await.unwrap();
    assert_eq!(
        (
            m.container.as_str(),
            m.video_codec.as_str(),
            m.audio_codec.as_deref()
        ),
        ("mkv", "h264", Some("aac"))
    );
    assert_eq!(m.resolution, (160, 96));
    assert!((m.duration_secs - 1.4).abs() < 0.15);
    for (target, copy, video, audio) in [
        (Mp4, true, Some("h264"), "aac"),
        (Mkv, false, Some("h264"), "aac"),
        (Mov, false, Some("h264"), "aac"),
        (Webm, true, Some("vp9"), "opus"),
        (Avi, true, Some("mpeg4"), "mp3"),
        (Mp3AudioOnly, true, None, "mp3"),
    ] {
        let mut events = Vec::new();
        let opts = ConversionOptions {
            target_format: target,
            prefer_remux: copy,
            use_hw_accel: false,
        };
        let result = t
            .convert_video(&src, &dir.path, opts, &CancelToken::new(), |e| {
                events.push(e)
            })
            .await
            .unwrap();
        assert_ne!(src, result.output_path);
        assert_eq!(
            result.mode,
            if target == Mp4 {
                ConversionMode::Remux
            } else {
                ConversionMode::Software
            }
        );
        let out = info_of(&t, &result.output_path);
        assert_eq!(out.container, target.extension());
        assert_eq!(out.video.as_ref().map(|v| v.codec.as_str()), video);
        assert_eq!(out.audio.unwrap().codec, audio);
        assert_eq!(events.first().unwrap().percent, 0.0);
        assert_eq!(events.last().unwrap().percent, 100.0);
        assert!(
            events.iter().any(|e| e.percent > 0.0 && e.percent < 100.0),
            "{events:?}"
        );
        assert!(events.windows(2).all(|p| p[0].percent <= p[1].percent));
        assert_eq!(std::fs::read(&src).unwrap(), old);
    }
}

#[tokio::test]
async fn real_conversion_silent_input_cancel_and_missing_binary() {
    use super::convert::{ConversionError, ConversionOptions, TargetFormat};
    let Some(t) = tools() else { return };
    let dir = TestDir::new("convert-stop");
    let src = make(
        &t,
        &dir,
        Clip {
            name: "silent.mp4",
            audio: false,
            seconds: 2.0,
            ..Default::default()
        },
    );
    let mut opts = ConversionOptions {
        target_format: TargetFormat::Mp3AudioOnly,
        ..Default::default()
    };
    let token = CancelToken::new();
    let e = t
        .convert_video(&src, &dir.path, opts, &token, |_| {})
        .await
        .unwrap_err();
    assert!(matches!(e, ConversionError::NoAudio));
    opts.target_format = TargetFormat::Webm;
    let mut broken = t.clone();
    broken.ffmpeg = dir.join("missing-ffmpeg");
    let e = broken
        .convert_video(&src, &dir.path, opts, &token, |_| {})
        .await
        .unwrap_err();
    assert!(matches!(e, ConversionError::Spawn { .. }));
    let mut events = Vec::new();
    let result = t
        .convert_video(&src, &dir.path, opts, &token, |e| {
            events.push(e.percent);
            // Chỉ hủy khi đã nhận out_time_us thật, không phụ thuộc tốc độ máy CI.
            if events.len() == 2 {
                token.cancel();
            }
        })
        .await;
    assert!(events.len() >= 2);
    assert!(
        matches!(result, Err(ConversionError::Cancelled)),
        "{result:?}"
    );
    assert!(!events.contains(&100.0));
    assert_eq!(names(&dir), ["silent.mp4"]);
}

#[tokio::test]
async fn real_old_avi_to_mp4_tries_nvenc_and_falls_back_to_cpu() {
    use super::convert::{ConversionMode, ConversionOptions};
    let Some(t) = tools() else { return };
    let dir = TestDir::new("avi-nvenc");
    let src = make(
        &t,
        &dir,
        Clip {
            name: "old.avi",
            codec: "mpeg4",
            size: (320, 192),
            audio: false,
            ..Default::default()
        },
    );
    let mut seen = Vec::new();
    let result = t
        .convert_video(
            &src,
            &dir.path,
            ConversionOptions::default(),
            &CancelToken::new(),
            |e| seen.push(e.mode),
        )
        .await
        .unwrap();
    assert_eq!(seen[0], ConversionMode::Nvenc);
    assert!(matches!(
        result.mode,
        ConversionMode::Software | ConversionMode::Nvenc
    ));
    let output = info_of(&t, &result.output_path);
    assert_eq!(output.video.unwrap().codec, "h264");
    assert!(output.audio.is_none());
    assert_eq!(names(&dir), ["old.avi", "old.mp4"]);
}

#[tokio::test]
async fn real_mp3_copy_and_invalid_input() {
    use super::convert::{ConversionMode, ConversionOptions, TargetFormat};
    let Some(t) = tools() else { return };
    let dir = TestDir::new("real-mp3-copy");
    let bad = dir.join("invalid.dav");
    std::fs::write(&bad, b"not a camera recording").unwrap();
    let token = CancelToken::new();
    let opts = ConversionOptions {
        target_format: TargetFormat::Mp3AudioOnly,
        ..Default::default()
    };
    assert!(
        t.convert_video(&bad, &dir.path, opts, &token, |_| {})
            .await
            .is_err()
    );
    assert_eq!(names(&dir), ["invalid.dav"]);
    let src = dir.join("source.avi");
    let args = [
        "-v",
        "error",
        "-nostdin",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=s=160x96:r=10:d=1",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=1",
        "-c:v",
        "mpeg4",
        "-c:a",
        "libmp3lame",
        src.to_str().unwrap(),
    ];
    run_ffmpeg(&t, &args.map(String::from));
    let result = t
        .convert_video(&src, &dir.path, opts, &token, |_| {})
        .await
        .unwrap();
    assert_eq!(result.mode, ConversionMode::Remux);
    let audio = info_of(&t, &result.output_path);
    assert!(audio.video.is_none());
    assert_eq!(audio.audio.unwrap().codec, "mp3");
}
