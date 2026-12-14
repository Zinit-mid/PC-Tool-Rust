use super::super::test_support::{ProbeJson, info};
use super::*;

#[test]
fn names_and_wire_values_are_stable() {
    let expected = ["mp4", "mkv", "mov", "webm", "avi", "mp3"];
    assert_eq!(TargetFormat::all().len(), expected.len());
    for (&target, ext) in TargetFormat::all().iter().zip(expected) {
        assert_eq!(target.as_ref(), ext);
        assert!(!target.to_string().is_empty());
        assert_eq!(serde_json::to_value(target).unwrap(), ext);
        let opts: ConversionOptions = serde_json::from_value(serde_json::json!({
            "targetFormat":ext,"preferRemux":true,"useHwAccel":false
        }))
        .unwrap();
        assert_eq!(opts.target_format, target);
    }
}

#[test]
fn remux_checks_both_streams_and_gpu_only_for_h264_encoding() {
    use ConversionMode::*;
    use TargetFormat::*;
    let mut src = VideoMetadata::try_from(&info(&ProbeJson::default())).unwrap();
    src.container = "mkv".into();
    assert!(can_remux(&src, Mp4));
    assert_eq!(
        format::modes(&src, Mp4, true, true),
        [Remux, Nvenc, Software]
    );
    assert_eq!(format::modes(&src, Mp4, false, true), [Nvenc, Software]);
    assert_eq!(format::modes(&src, Mp4, false, false), [Software]);
    assert_eq!(format::modes(&src, Webm, true, true), [Software]);
    assert_eq!(format::codec_args(Mkv, Remux), ["-c", "copy"]);
    src.audio_codec = Some("opus".into());
    assert!(!can_remux(&src, Mp4));
    src.video_codec = "vp9".into();
    assert!(can_remux(&src, Webm));
    src.audio_codec = None;
    assert!(can_remux(&src, Webm));
    assert!(!can_remux(&src, Mp3AudioOnly));
    src.audio_codec = Some("mp3".into());
    assert!(can_remux(&src, Mp3AudioOnly));
    assert!(!can_remux(&src, Webm));
}

#[test]
fn verification_catches_missing_audio_and_truncation_even_with_unknown_input_duration() {
    let mut src = info(&ProbeJson::default());
    src.container = "mp4".into();
    let mut out = src.clone();
    let check =
        |s: &MediaInfo, o: &MediaInfo| verify(s, o, TargetFormat::Mp4, ConversionMode::Remux);
    out.duration = 1.0;
    assert!(check(&src, &out).is_err());
    src.duration = 0.0;
    assert!(check(&src, &out).is_ok());
    out.duration = 0.0;
    assert!(check(&src, &out).is_err());
    out.duration = 1.0;
    out.audio = None;
    assert!(check(&src, &out).is_err());
}

#[test]
fn probe_disambiguates_containers_and_ignores_cover_art() {
    use super::super::probe::parse_probe_json;
    for (names, filename, brand, expected) in [
        ("mov,mp4,m4a,3gp,3g2,mj2", "a.mov", "isom", "mp4"),
        ("mov,mp4,m4a,3gp,3g2,mj2", "a.mp4", "qt  ", "mov"),
        ("matroska,webm", "a.WEBM", "", "webm"),
        ("matroska,webm", "a.mkv", "", "mkv"),
        ("asf", "a.wmv", "", "wmv"),
        ("dhav", "a.dav", "", "dav"),
        ("avi", "a.avi", "", "avi"),
        ("flv", "a.flv", "", "flv"),
    ] {
        let value = serde_json::json!({"format":{"filename":filename,"format_name":names,"tags":{"major_brand":brand},"duration":"N/A"},
        "streams":[{"codec_type":"video","codec_name":"mjpeg","disposition":{"attached_pic":1}},
            {"codec_type":"video","codec_name":"hevc","width":320,"height":180,"duration":"3.5"}]});
        let m = VideoMetadata::try_from(&parse_probe_json(&value.to_string()).unwrap()).unwrap();
        assert_eq!(m.container, expected);
        assert_eq!(m.video_codec, "hevc");
        assert_eq!(m.duration_secs, 3.5);
        assert_eq!(m.audio_codec, None);
    }
}
