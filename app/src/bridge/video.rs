//! Màn hình cắt, ghép và đổi định dạng video.
//!
//! Đường dẫn video đến từ hộp chọn file của Windows; mỗi lần nhận, Rust kiểm tra lại (lõi
//! `check_video`: có thật, đúng đuôi video, không phải đường dẫn mạng). Ghép phải qua bước
//! "Kiểm tra" trước: danh sách + cài đặt được giữ trong Rust theo mã, chỉ khi không có vấn đề.
//! Đường dẫn file kết quả cũng giữ trong Rust (nút "Mở thư mục" không gửi đường dẫn).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use pctool_core::framework::{CancelToken, Error, Fix, FixResult};
use pctool_core::installer::InstallAppFix;
use pctool_core::system::{ProcessRunner, SystemProcessRunner};
use pctool_core::video::convert::{ConversionOptions, TargetFormat, VideoMetadata, can_remux};
use pctool_core::video::info::{
    MAX_MERGE_FILES, check_dav, check_video, fmt_seconds, human_duration, install_entry,
};
use pctool_core::video::natural::{sort_by_date, sort_by_name};
use pctool_core::video::probe::probe;
use pctool_core::video::{
    EncodeSettings, FfmpegTools, FrameRate, Orientation, Resolution, VideoConvertFix, VideoCutFix,
    VideoMergeFix, pages,
};
use serde::{Deserialize, Serialize};

use super::findings::read_output;
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind};
use super::scans::{SCAN_EXPIRED, ScanData};
use super::{AppState, lock};

/// Đường dẫn / chữ nhận từ giao diện dài tối đa bấy nhiêu byte.
pub const MAX_TEXT: usize = 2048;
pub const NO_FFMPEG: &str = "Máy chưa có FFmpeg. Bấm \"Cài FFmpeg\" trước.";

/// Những gì màn hình Video cần từ máy. Bản thật: [`RealVideo`]; test dùng bản giả.
pub trait VideoServices: Send + Sync {
    /// `None` = chưa cài FFmpeg (hoặc thiếu ffprobe).
    fn tools(&self) -> Option<FfmpegTools>;
    fn runner(&self) -> Arc<dyn ProcessRunner>;
    fn install_fix(&self) -> Result<Box<dyn Fix>, String>;
    fn open_url(&self, url: &str) -> Result<(), String>;
    /// Dò và dùng bộ mã hóa phần cứng (card đồ họa) khi phải mã hóa lại. Test để `false`.
    fn hardware_encoder(&self) -> bool {
        false
    }
}

pub struct RealVideo;

impl VideoServices for RealVideo {
    fn tools(&self) -> Option<FfmpegTools> {
        FfmpegTools::find()
    }
    fn runner(&self) -> Arc<dyn ProcessRunner> {
        Arc::new(SystemProcessRunner)
    }
    fn install_fix(&self) -> Result<Box<dyn Fix>, String> {
        Ok(Box::new(InstallAppFix::for_this_pc(&install_entry())?))
    }
    fn open_url(&self, url: &str) -> Result<(), String> {
        pctool_core::installer::browser::open_in_browser(url)
    }
    fn hardware_encoder(&self) -> bool {
        true
    }
}

fn check_text(s: &str, what: &str) -> Result<(), String> {
    if s.len() > MAX_TEXT {
        return Err(format!("{what} quá dài."));
    }
    Ok(())
}

/// Nơi lưu người dùng chọn (nút "Chọn nơi lưu..."). Rỗng / không có = lưu cạnh video như cũ.
fn save_place(save_to: Option<&str>) -> Result<Option<PathBuf>, String> {
    match save_to.map(str::trim) {
        None | Some("") => Ok(None),
        Some(t) => {
            check_text(t, "Nơi lưu")?;
            Ok(Some(PathBuf::from(t)))
        }
    }
}

fn tools(svc: &dyn VideoServices) -> Result<FfmpegTools, String> {
    svc.tools().ok_or_else(|| NO_FFMPEG.to_string())
}

// ---------------------------------------------------------------- FFmpeg + trang web

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatOption {
    pub value: TargetFormat,
    pub label: String,
    pub supports_nvenc: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoStatus {
    pub formats: Vec<FormatOption>,
    pub installed: bool,
    pub ffmpeg: String,
    pub pages: Vec<&'static str>,
}

/// Mở màn hình: FFmpeg đã cài chưa + tên các trang web công cụ (địa chỉ nằm trong Rust).
pub fn status(svc: &dyn VideoServices) -> VideoStatus {
    let t = svc.tools();
    VideoStatus {
        formats: TargetFormat::all()
            .iter()
            .map(|&value| FormatOption {
                value,
                label: value.to_string(),
                supports_nvenc: value.supports_nvenc(),
            })
            .collect(),
        installed: t.is_some(),
        ffmpeg: t
            .map(|t| t.ffmpeg.display().to_string())
            .unwrap_or_default(),
        pages: pages::ALL.iter().map(|p| p.title).collect(),
    }
}

/// Nút "Cài FFmpeg" (winget, qua hộp xác nhận như màn Cài nhanh).
pub fn preview_install_ffmpeg(
    state: &AppState,
    svc: &dyn VideoServices,
) -> Result<FixPreview, String> {
    Ok(fixes::preview(state, svc.install_fix()?))
}

/// Ba nút trang web: giao diện gửi số thứ tự, Rust mở đúng địa chỉ cố định của lõi.
pub fn open_page(svc: &dyn VideoServices, index: usize) -> Result<(), String> {
    let page = pages::ALL
        .get(index)
        .ok_or_else(|| "Không có trang này.".to_string())?;
    let mut result = Ok(());
    pages::open(page.url, |u| result = svc.open_url(u))?;
    result
}

// ---------------------------------------------------------------- File kết quả

/// Nhớ file kết quả của cách sửa video vừa chạy xong.
pub(crate) trait MakesFile: Fix {
    fn created(&self) -> Option<PathBuf>;
}

impl MakesFile for VideoConvertFix {
    fn created(&self) -> Option<PathBuf> {
        self.created_path()
    }
}

impl MakesFile for VideoCutFix {
    fn created(&self) -> Option<PathBuf> {
        self.created_path()
    }
}

impl MakesFile for VideoMergeFix {
    fn created(&self) -> Option<PathBuf> {
        self.created_path()
    }
}

/// Bọc cách cắt/ghép: chạy xong thì ghi tên file thật đã tạo vào `slot`.
struct RecordOutput<F: MakesFile> {
    inner: F,
    slot: Arc<Mutex<Option<PathBuf>>>,
}

impl<F: MakesFile> Fix for RecordOutput<F> {
    fn title(&self) -> &str {
        self.inner.title()
    }
    fn actions(&self) -> Vec<String> {
        self.inner.actions()
    }
    fn requires_restore_point(&self) -> bool {
        self.inner.requires_restore_point()
    }
    fn is_undoable(&self) -> bool {
        self.inner.is_undoable()
    }
    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        let r = self.inner.execute(progress, cancel);
        if let Some(p) = self.inner.created() {
            *lock(&self.slot) = Some(p);
        }
        r
    }
    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        self.inner.verify(cancel)
    }
}

pub(crate) fn recorded<F: MakesFile + 'static>(state: &AppState, fix: F) -> Box<dyn Fix> {
    Box::new(RecordOutput {
        inner: fix,
        slot: Arc::clone(&state.last_output),
    })
}

/// Nút "Mở thư mục chứa file kết quả": thư mục của file vừa tạo (Rust nhớ, không nhận từ giao diện).
pub fn last_output_folder(state: &AppState) -> Result<PathBuf, String> {
    lock(&state.last_output)
        .as_ref()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .ok_or_else(|| "Chưa có file kết quả nào.".to_string())
}

// ---------------------------------------------------------------- Cắt

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoInfoView {
    pub metadata: VideoMetadata,
    pub remux_targets: Vec<TargetFormat>,
    pub name: String,
    pub summary: String,
    pub duration: String,
    /// Dạng gõ được vào ô Kết thúc, ví dụ "93.5".
    pub end_text: String,
}

fn video_path(path: &str) -> Result<PathBuf, String> {
    check_text(path, "Đường dẫn")?;
    let p = PathBuf::from(path);
    if let Some(e) = check_video(Some(&p)) {
        return Err(e);
    }
    Ok(p)
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Đọc thông số để cắt hoặc đổi định dạng. DAV chỉ dùng trong thẻ Đổi định dạng.
pub fn start_info(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn VideoServices>,
    path: &str,
) -> Result<u64, String> {
    check_text(path, "Đường dẫn")?;
    let p = PathBuf::from(path);
    let dav = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dav"));
    let error = if dav {
        check_dav(&p)
    } else {
        check_video(Some(&p))
    };
    if let Some(reason) = error {
        return Err(reason);
    }
    let t = tools(svc.as_ref())?;
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Đọc thông số video",
        move |progress, cancel| {
            progress("Đang đọc thông số video...");
            let result = probe(svc.runner().as_ref(), &t.ffprobe, &p, cancel).and_then(|m| {
                let metadata =
                    VideoMetadata::try_from(&m).map_err(|e| Error::other(e.to_string()))?;
                let remux_targets = TargetFormat::all()
                    .iter()
                    .copied()
                    .filter(|t| can_remux(&metadata, *t))
                    .collect();
                Ok(VideoInfoView {
                    metadata,
                    remux_targets,
                    name: file_name(&p),
                    summary: m.summary(),
                    duration: if m.duration == 0.0 {
                        "Chưa rõ thời lượng".into()
                    } else if dav {
                        format!("Khoảng {}", human_duration(m.duration))
                    } else {
                        human_duration(m.duration)
                    },
                    end_text: fmt_seconds(m.duration),
                })
            });
            read_output(result, "Đã đọc thông số.")
        },
    )
}

/// Nút "Cắt". Lõi kiểm tra file và thời gian gõ vào.
pub fn preview_cut(
    state: &AppState,
    svc: &dyn VideoServices,
    path: &str,
    start: &str,
    end: &str,
    lossless: bool,
    save_to: Option<&str>,
) -> Result<FixPreview, String> {
    check_text(start, "Điểm bắt đầu")?;
    check_text(end, "Điểm kết thúc")?;
    let p = video_path(path)?;
    let place = save_place(save_to)?;
    let mut fix = VideoCutFix::new(tools(svc)?, &p, start, end, lossless, svc.runner())?
        .with_hardware_encoder(svc.hardware_encoder());
    if let Some(place) = place {
        fix = fix.save_to(&place)?;
    }
    Ok(fixes::preview(state, recorded(state, fix)))
}

// ---------------------------------------------------------------- Đổi định dạng

pub fn preview_convert(
    state: &AppState,
    svc: &dyn VideoServices,
    path: &str,
    save_to: Option<&str>,
    options: ConversionOptions,
) -> Result<FixPreview, String> {
    check_text(path, "Đường dẫn")?;
    let place = save_place(save_to)?;
    let fix = VideoConvertFix::new(tools(svc)?, Path::new(path), place.as_deref(), options)?;
    Ok(fixes::preview(state, recorded(state, fix)))
}

// ---------------------------------------------------------------- Ghép

/// Ba ô chọn khi mã hóa lại (chỉ chọn trong danh sách).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncodeChoice {
    /// `same`, `720`, `1080`, `1440`, `2160`.
    pub resolution: String,
    /// `auto`, `landscape`, `portrait`.
    pub orientation: String,
    /// `same`, `24`, `25`, `30`, `50`, `60`.
    pub frame_rate: String,
}

pub fn encode_settings(c: &EncodeChoice) -> Result<EncodeSettings, String> {
    let resolution = match c.resolution.as_str() {
        "same" => Resolution::SameAsFirst,
        "720" => Resolution::P720,
        "1080" => Resolution::P1080,
        "1440" => Resolution::P1440,
        "2160" => Resolution::P2160,
        _ => return Err("Độ phân giải không có trong danh sách.".into()),
    };
    let orientation = match c.orientation.as_str() {
        "auto" => Orientation::Auto,
        "landscape" => Orientation::Landscape,
        "portrait" => Orientation::Portrait,
        _ => return Err("Khung hình không có trong danh sách.".into()),
    };
    let frame_rate = match c.frame_rate.as_str() {
        "same" => FrameRate::SameAsFirst,
        "24" => FrameRate::F24,
        "25" => FrameRate::F25,
        "30" => FrameRate::F30,
        "50" => FrameRate::F50,
        "60" => FrameRate::F60,
        _ => return Err("Tốc độ khung hình không có trong danh sách.".into()),
    };
    Ok(EncodeSettings {
        resolution,
        orientation,
        frame_rate,
    })
}

/// Danh sách file ghép từ giao diện: tối đa 50, không trùng, đường dẫn không quá dài.
/// (Từng file còn được lõi kiểm tra khi dựng cách ghép.)
fn input_list(paths: &[String]) -> Result<Vec<PathBuf>, String> {
    if paths.len() > MAX_MERGE_FILES {
        return Err(format!("Tối đa {MAX_MERGE_FILES} file mỗi lần ghép."));
    }
    let mut seen = Vec::new();
    for p in paths {
        check_text(p, "Đường dẫn")?;
        let key = p.to_lowercase();
        if seen.contains(&key) {
            return Err(format!(
                "File bị trùng trong danh sách: {}",
                file_name(Path::new(p))
            ));
        }
        seen.push(key);
    }
    Ok(paths.iter().map(PathBuf::from).collect())
}

/// Nút "Xếp theo tên" / "Xếp theo ngày". Chỉ đọc ngày sửa file, không đổi gì.
pub fn sort_files(paths: &[String], by_date: bool) -> Result<Vec<String>, String> {
    let list = input_list(paths)?;
    let sorted = if by_date {
        sort_by_date(&list)
    } else {
        sort_by_name(&list)
    };
    Ok(sorted
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeFileView {
    pub name: String,
    pub summary: String,
    pub duration: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeCheckView {
    /// Có khi KHÔNG có vấn đề: gửi lại mã này để ghép.
    pub token: Option<u64>,
    pub files: Vec<MergeFileView>,
    pub problems: Vec<String>,
    pub notes: Vec<String>,
    /// Kích thước / tốc độ đầu ra khi mã hóa lại.
    pub target: Option<String>,
    pub total: String,
}

/// Nút "Kiểm tra" (chỉ đọc): đọc thông số từng file, cho biết ghép được không.
pub fn start_merge_check(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn VideoServices>,
    paths: &[String],
    lossless: bool,
    choice: &EncodeChoice,
) -> Result<u64, String> {
    let inputs = input_list(paths)?;
    let settings = encode_settings(choice)?;
    let t = tools(svc.as_ref())?;
    // Dựng thử ngay để báo sớm (ít hơn 2 file, file không phải video...).
    let fix = VideoMergeFix::new(t, &inputs, lossless, settings, svc.runner())?;
    let scans = Arc::clone(&state.scans);
    let token = scans.reserve();
    state
        .jobs
        .start(sink, JobKind::ReadOnly, move |progress, cancel| {
            let result = fix.check(progress, cancel).map(|c| {
                let ok = c.problems.is_empty();
                if ok {
                    scans.put(
                        token,
                        ScanData::VideoMerge {
                            inputs,
                            lossless,
                            settings,
                        },
                    );
                }
                MergeCheckView {
                    token: ok.then_some(token),
                    total: human_duration(c.total_seconds()),
                    files: c
                        .files
                        .iter()
                        .map(|(name, m)| MergeFileView {
                            name: name.clone(),
                            summary: m.summary(),
                            duration: human_duration(m.duration),
                        })
                        .collect(),
                    problems: c.problems,
                    notes: c.notes,
                    target: c.target.map(|t| t.describe()),
                }
            });
            read_output(result, "Kiểm tra xong.")
        })
}

/// Nút "Ghép": dùng đúng danh sách + cài đặt của lần Kiểm tra `token` (chỉ lưu khi không có vấn đề).
pub fn preview_merge(
    state: &AppState,
    svc: &dyn VideoServices,
    token: u64,
    save_to: Option<&str>,
) -> Result<FixPreview, String> {
    let place = save_place(save_to)?;
    let Some(ScanData::VideoMerge {
        inputs,
        lossless,
        settings,
    }) = state.scans.get(token)
    else {
        return Err(SCAN_EXPIRED.into());
    };
    let mut fix = VideoMergeFix::new(tools(svc)?, &inputs, lossless, settings, svc.runner())?
        .with_hardware_encoder(svc.hardware_encoder());
    if let Some(place) = place {
        fix = fix.save_to(&place)?;
    }
    Ok(fixes::preview(state, recorded(state, fix)))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use pctool_core::framework::SettingsService;
    use pctool_core::system::ProcessOutput;

    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::test_support::{FakeFix, FakeRestorePoints, RecordingSink, TempDir};

    fn probe_json(duration: f64, video: bool) -> String {
        let mut streams = Vec::new();
        if video {
            streams.push(format!(
                r#"{{"index":0,"codec_type":"video","codec_name":"h264","width":1920,"height":1080,"pix_fmt":"yuv420p","r_frame_rate":"30/1","avg_frame_rate":"30/1","duration":"{duration}","disposition":{{"attached_pic":0}}}}"#
            ));
        }
        streams.push(format!(
            r#"{{"index":1,"codec_type":"audio","codec_name":"aac","sample_rate":"48000","channels":2,"duration":"{duration}"}}"#
        ));
        format!(
            r#"{{"streams":[{}],"format":{{"duration":"{duration}"}}}}"#,
            streams.join(",")
        )
    }

    /// ffprobe / ffmpeg giả. File gốc dài 10 giây; file kết quả dài `out_seconds`.
    /// File tên có "am-thanh" thì không có hình.
    struct FakeRunner {
        out_seconds: Mutex<f64>,
        ffmpeg_runs: AtomicUsize,
        stop_during_ffmpeg: AtomicBool,
    }

    fn done(output: String) -> Result<ProcessOutput, Error> {
        Ok(ProcessOutput {
            exit_code: 0,
            output,
            error: String::new(),
            timed_out: false,
        })
    }

    impl ProcessRunner for FakeRunner {
        fn run(
            &self,
            program: &str,
            args: &[&str],
            _t: std::time::Duration,
            cancel: &CancelToken,
        ) -> Result<ProcessOutput, Error> {
            let last = *args.last().unwrap();
            if program.contains("ffprobe") {
                let made = last.contains("-cat") || last.contains("-ghep");
                let secs = if made {
                    *self.out_seconds.lock().unwrap()
                } else {
                    10.0
                };
                return done(probe_json(secs, !last.contains("am-thanh")));
            }
            self.ffmpeg_runs.fetch_add(1, Ordering::SeqCst);
            std::fs::write(last, b"video").unwrap();
            if self.stop_during_ffmpeg.load(Ordering::SeqCst) {
                cancel.cancel();
                return Err(Error::Cancelled);
            }
            done(String::new())
        }
        fn run_in(
            &self,
            program: &str,
            args: &[&str],
            _dir: &Path,
            t: std::time::Duration,
            cancel: &CancelToken,
        ) -> Result<ProcessOutput, Error> {
            self.run(program, args, t, cancel)
        }
    }

    struct FakeVideo {
        installed: bool,
        runner: Arc<FakeRunner>,
        opened: Mutex<Vec<String>>,
    }

    impl FakeVideo {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                installed: true,
                runner: Arc::new(FakeRunner {
                    out_seconds: Mutex::new(3.0),
                    ffmpeg_runs: AtomicUsize::new(0),
                    stop_during_ffmpeg: AtomicBool::new(false),
                }),
                opened: Mutex::new(Vec::new()),
            })
        }
    }

    impl VideoServices for FakeVideo {
        fn tools(&self) -> Option<FfmpegTools> {
            self.installed.then(|| FfmpegTools {
                ffmpeg: PathBuf::from("/gia/ffmpeg"),
                ffprobe: PathBuf::from("/gia/ffprobe"),
            })
        }
        fn runner(&self) -> Arc<dyn ProcessRunner> {
            self.runner.clone()
        }
        fn install_fix(&self) -> Result<Box<dyn Fix>, String> {
            Ok(Box::new(FakeFix::new().0))
        }
        fn open_url(&self, url: &str) -> Result<(), String> {
            self.opened.lock().unwrap().push(url.to_string());
            Ok(())
        }
    }

    fn state(dir: &TempDir) -> AppState {
        AppState::new(
            Arc::new(SettingsService::open(dir.0.join("s.json"))),
            Arc::new(FakeRestorePoints::default()),
        )
    }

    fn video(dir: &TempDir, name: &str) -> String {
        let p = dir.0.join(name);
        std::fs::write(&p, b"goc").unwrap();
        p.to_string_lossy().into_owned()
    }

    fn last(sink: &RecordingSink, id: u64) -> (&'static str, String, Option<serde_json::Value>) {
        match sink.wait_done(id).pop() {
            Some(JobEvent::Done {
                outcome,
                message,
                data,
                ..
            }) => (outcome, message, data),
            other => panic!("{other:?}"),
        }
    }

    fn files_in(dir: &TempDir) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&dir.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n != "s.json")
            .collect();
        v.sort();
        v
    }

    fn choice() -> EncodeChoice {
        EncodeChoice {
            resolution: "1080".into(),
            orientation: "auto".into(),
            frame_rate: "30".into(),
        }
    }

    #[test]
    fn status_pages_and_install() {
        let dir = TempDir::new("vid-status");
        let st = state(&dir);
        let svc = FakeVideo::new();
        let s = status(svc.as_ref());
        assert!(s.installed);
        assert_eq!(s.pages.len(), 3);
        open_page(svc.as_ref(), 1).unwrap();
        assert_eq!(svc.opened.lock().unwrap()[0], pages::ALL[1].url);
        assert!(open_page(svc.as_ref(), 3).is_err());
        assert!(preview_install_ffmpeg(&st, svc.as_ref()).is_ok());

        let none = FakeVideo {
            installed: false,
            runner: svc.runner.clone(),
            opened: Mutex::new(Vec::new()),
        };
        assert!(!status(&none).installed);
        let v = video(&dir, "a.mp4");
        assert_eq!(
            preview_cut(&st, &none, &v, "0", "3", false, None).unwrap_err(),
            NO_FFMPEG
        );
    }

    #[test]
    fn conversion_preview_validates_options_and_inputs() {
        let dir = TempDir::new("vid-convert");
        let st = state(&dir);
        let svc = FakeVideo::new();
        let sink = RecordingSink::new();
        let v = video(&dir, "Cổng trước.DAV");
        let invalid = video(&dir, "not-video.txt");
        let opts = ConversionOptions::default();
        assert!(preview_convert(&st, svc.as_ref(), &invalid, None, opts).is_err());
        assert!(preview_convert(&st, svc.as_ref(), &"x".repeat(MAX_TEXT + 1), None, opts).is_err());
        assert!(preview_cut(&st, svc.as_ref(), &v, "0", "2", true, None).is_err());
        let id = start_info(&st, sink.clone(), svc.clone(), &v).unwrap();
        let data = last(&sink, id).2.unwrap();
        assert_eq!(data["name"], "Cổng trước.DAV");
        assert_eq!(data["metadata"]["videoCodec"], "h264");
        assert_eq!(data["metadata"]["audioCodec"], "aac");
        assert_eq!(
            data["metadata"]["resolution"],
            serde_json::json!([1920, 1080])
        );
        assert!(
            data["remuxTargets"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!("mp4"))
        );
        let status = serde_json::to_value(status(svc.as_ref())).unwrap();
        assert_eq!(status["formats"][5]["value"], "mp3");
        assert_eq!(status["formats"][3]["supportsNvenc"], false);
        assert!(serde_json::from_str::<TargetFormat>(r#""exe""#).is_err());
        let preview = || preview_convert(&st, svc.as_ref(), &v, None, opts).unwrap();
        let id = fixes::confirm(&st, sink.clone(), preview().token, true).unwrap();
        assert_eq!(last(&sink, id).0, "simulated");
        st.settings.set_safe_mode(true);
        let id = fixes::confirm(&st, sink.clone(), preview().token, false).unwrap();
        assert_eq!(last(&sink, id).0, "blocked");
        assert!(last_output_folder(&st).is_err());
        assert_eq!(std::fs::read(v).unwrap(), b"goc");
    }

    #[test]
    fn convert_preserves_source_and_existing_mp4_and_remembers_folder() {
        let Some(tools) = FfmpegTools::find() else {
            assert!(std::env::var_os("PCTOOL_REQUIRE_FFMPEG").is_none());
            return;
        };
        let dir = TempDir::new("vid-save-convert");
        let st = state(&dir);
        let src = dir.0.join("Cổng trước.mkv");
        let args = [
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=160x96:r=10:d=1",
            "-c:v",
            "libx264",
            src.to_str().unwrap(),
        ];
        let r = SystemProcessRunner
            .run(
                tools.ffmpeg.to_str().unwrap(),
                &args,
                std::time::Duration::from_secs(30),
                &CancelToken::new(),
            )
            .unwrap();
        assert_eq!(r.exit_code, 0, "{}", r.error);
        let original = std::fs::read(&src).unwrap();
        let out = dir.0.join("ra");
        std::fs::create_dir(&out).unwrap();
        let old = out.join("Ban sao.mp4");
        std::fs::write(&old, b"cu").unwrap();
        let p = preview_convert(
            &st,
            &RealVideo,
            src.to_str().unwrap(),
            out.join("Ban sao.avi").to_str(),
            ConversionOptions::default(),
        )
        .unwrap();
        let sink = RecordingSink::new();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        let (o, m, _) = last(&sink, id);
        assert_eq!(o, "succeeded", "{m}");
        assert_eq!(std::fs::read(src).unwrap(), original);
        assert_eq!(std::fs::read(old).unwrap(), b"cu");
        assert!(out.join("Ban sao (2).mp4").is_file());
        assert_eq!(last_output_folder(&st).unwrap(), out);
    }

    #[test]
    fn cut_refuses_bad_input() {
        let dir = TempDir::new("vid-cut-bad");
        let st = state(&dir);
        let svc = FakeVideo::new();
        let v = video(&dir, "a.mp4");
        let txt = video(&dir, "a.txt");
        assert!(preview_cut(&st, svc.as_ref(), &txt, "0", "3", false, None).is_err());
        let missing = dir.0.join("khong-co.mp4");
        assert!(
            preview_cut(
                &st,
                svc.as_ref(),
                missing.to_str().unwrap(),
                "0",
                "3",
                false,
                None
            )
            .is_err()
        );
        assert!(preview_cut(&st, svc.as_ref(), &v, "abc", "3", false, None).is_err());
        assert!(preview_cut(&st, svc.as_ref(), &v, "5", "3", false, None).is_err());
        assert!(preview_cut(&st, svc.as_ref(), &v, &"9".repeat(3000), "3", false, None).is_err());
        assert!(st.pending.is_empty());
    }

    #[test]
    fn info_then_cut_dry_run_and_real_run_remembers_output() {
        let dir = TempDir::new("vid-cut");
        let st = state(&dir);
        let svc = FakeVideo::new();
        let v = video(&dir, "phim.mp4");
        let sink = RecordingSink::new();

        let id = start_info(&st, sink.clone(), svc.clone(), &v).unwrap();
        let (o, _, d) = last(&sink, id);
        assert_eq!(o, "succeeded");
        let d = d.unwrap();
        assert_eq!(d["name"], "phim.mp4");
        assert_eq!(d["endText"], "10");
        assert!(d["summary"].as_str().unwrap().contains("1920x1080"));

        assert!(last_output_folder(&st).is_err());
        let p = preview_cut(&st, svc.as_ref(), &v, "0:02", "5", false, None).unwrap();
        assert_eq!(p.title, "Cắt video");
        let id = fixes::confirm(&st, sink.clone(), p.token, true).unwrap();
        assert_eq!(last(&sink, id).0, "simulated");
        assert_eq!(files_in(&dir), ["phim.mp4"], "chạy thử không tạo file");

        let p = preview_cut(&st, svc.as_ref(), &v, "0:02", "5", false, None).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        let (o, m, _) = last(&sink, id);
        assert_eq!(o, "succeeded", "{m}");
        assert_eq!(files_in(&dir), ["phim-cat.mp4", "phim.mp4"]);
        assert_eq!(last_output_folder(&st).unwrap(), dir.0);
    }

    #[test]
    fn cut_saves_to_chosen_place_without_overwrite() {
        let dir = TempDir::new("vid-save-to");
        let st = state(&dir);
        let svc = FakeVideo::new();
        let v = video(&dir, "phim.mp4");
        let out = dir.0.join("ra");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("ket-qua-cat.mp4"), b"cu").unwrap();
        let chosen = out.join("ket-qua-cat.avi").to_string_lossy().into_owned();
        let p = preview_cut(&st, svc.as_ref(), &v, "0:02", "5", false, Some(&chosen)).unwrap();
        let sink = RecordingSink::new();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        let (o, m, _) = last(&sink, id);
        assert_eq!(o, "succeeded", "{m}");
        assert!(
            out.join("ket-qua-cat (2).mp4").is_file(),
            "đuôi ép về .mp4, không đè"
        );
        assert_eq!(std::fs::read(out.join("ket-qua-cat.mp4")).unwrap(), b"cu");
        assert_eq!(last_output_folder(&st).unwrap(), out);
        // Rỗng = như cũ; thư mục không có = từ chối.
        assert!(preview_cut(&st, svc.as_ref(), &v, "0", "3", false, Some("  ")).is_ok());
        let bad = dir
            .0
            .join("khong-co")
            .join("a.mp4")
            .to_string_lossy()
            .into_owned();
        assert!(preview_cut(&st, svc.as_ref(), &v, "0", "3", false, Some(&bad)).is_err());
    }

    #[test]
    fn stop_during_cut_leaves_no_half_file() {
        let dir = TempDir::new("vid-stop");
        let st = state(&dir);
        let svc = FakeVideo::new();
        svc.runner.stop_during_ffmpeg.store(true, Ordering::SeqCst);
        let v = video(&dir, "phim.mp4");
        let p = preview_cut(&st, svc.as_ref(), &v, "0", "3", false, None).unwrap();
        let sink = RecordingSink::new();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        assert_eq!(last(&sink, id).0, "cancelled");
        assert_eq!(svc.runner.ffmpeg_runs.load(Ordering::SeqCst), 1);
        assert_eq!(files_in(&dir), ["phim.mp4"], "file làm dở đã bị xóa");
        assert!(last_output_folder(&st).is_err());
    }

    #[test]
    fn safe_mode_blocks_cut() {
        let dir = TempDir::new("vid-safe");
        let st = state(&dir);
        st.settings.set_safe_mode(true);
        let svc = FakeVideo::new();
        let v = video(&dir, "phim.mp4");
        let p = preview_cut(&st, svc.as_ref(), &v, "0", "3", false, None).unwrap();
        let sink = RecordingSink::new();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        assert_eq!(last(&sink, id).0, "blocked");
        assert_eq!(svc.runner.ffmpeg_runs.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn merge_needs_a_clean_check_first() {
        let dir = TempDir::new("vid-merge");
        let st = state(&dir);
        let svc = FakeVideo::new();
        *svc.runner.out_seconds.lock().unwrap() = 20.0;
        let a = video(&dir, "b 2.mp4");
        let b = video(&dir, "b 10.mp4");
        let sink = RecordingSink::new();

        // Danh sách sai: bị từ chối trước khi chạy.
        let one = vec![a.clone()];
        assert!(start_merge_check(&st, sink.clone(), svc.clone(), &one, false, &choice()).is_err());
        let dup = vec![a.clone(), a.clone()];
        assert!(start_merge_check(&st, sink.clone(), svc.clone(), &dup, false, &choice()).is_err());
        let many: Vec<String> = (0..=MAX_MERGE_FILES).map(|i| format!("{i}.mp4")).collect();
        assert!(
            start_merge_check(&st, sink.clone(), svc.clone(), &many, false, &choice()).is_err()
        );
        let mut odd = choice();
        odd.resolution = "8000".into();
        let two = vec![a.clone(), b.clone()];
        assert!(start_merge_check(&st, sink.clone(), svc.clone(), &two, false, &odd).is_err());

        // File không có hình: có vấn đề, không có mã để ghép.
        let audio = video(&dir, "am-thanh.mp4");
        let bad = vec![a.clone(), audio];
        let id = start_merge_check(&st, sink.clone(), svc.clone(), &bad, false, &choice()).unwrap();
        let d = last(&sink, id).2.unwrap();
        assert!(d["token"].is_null());
        assert!(!d["problems"].as_array().unwrap().is_empty());

        // Xếp theo tên kiểu tự nhiên: "b 2" trước "b 10".
        let sorted = sort_files(&[b.clone(), a.clone()], false).unwrap();
        assert_eq!(sorted, [a.clone(), b.clone()]);

        let id =
            start_merge_check(&st, sink.clone(), svc.clone(), &sorted, false, &choice()).unwrap();
        let d = last(&sink, id).2.unwrap();
        assert_eq!(d["files"].as_array().unwrap().len(), 2);
        assert!(d["target"].as_str().unwrap().contains("1920"));
        let token = d["token"].as_u64().unwrap();

        assert_eq!(
            preview_merge(&st, svc.as_ref(), token + 99, None).unwrap_err(),
            SCAN_EXPIRED
        );
        let p = preview_merge(&st, svc.as_ref(), token, None).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        let (o, m, _) = last(&sink, id);
        assert_eq!(o, "succeeded", "{m}");
        assert!(
            files_in(&dir).contains(&"b 2-ghep.mp4".to_string()),
            "{:?}",
            files_in(&dir)
        );
        assert_eq!(last_output_folder(&st).unwrap(), dir.0);
    }
}
