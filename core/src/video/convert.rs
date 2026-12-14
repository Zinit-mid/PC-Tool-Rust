//! Đổi toàn bộ bản ghi DAV sang MP4. Không dùng thời lượng ước tính để cắt file.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::framework::{CancelToken, Error, Fix, FixResult};
use crate::system::ProcessRunner;

use super::encode::{encode_args, h264_aac_args, pick_encoder};
use super::info::{check_dav, chosen_output, file_name, full_path};
use super::job::{
    Expect, FfmpegRun, FfmpegTools, base_tolerance, check_output, finalize, remove_own_file,
    temp_output_for, verify_temp_with,
};
use super::probe::{DAV_OPTIONS, MediaInfo, VideoStream, probe};

pub struct VideoConvertFix {
    tools: FfmpegTools,
    runner: Arc<dyn ProcessRunner>,
    input: PathBuf,
    output: PathBuf,
    hardware_encoder: bool,
    created: Mutex<Option<PathBuf>>,
}

impl VideoConvertFix {
    pub fn new(
        tools: FfmpegTools,
        input: &Path,
        save_to: Option<&Path>,
        runner: Arc<dyn ProcessRunner>,
    ) -> Result<Self, String> {
        if let Some(reason) = check_dav(input) {
            return Err(reason);
        }
        let input = full_path(input).ok_or("Đường dẫn không hợp lệ.")?;
        // Cả nơi lưu mặc định và nơi người dùng chọn đều phải qua cùng một bước kiểm tra.
        let output = chosen_output(save_to.unwrap_or(&input), ".mp4")?;
        Ok(Self {
            tools,
            runner,
            input,
            output,
            hardware_encoder: false,
            created: Mutex::new(None),
        })
    }

    pub fn with_hardware_encoder(mut self, on: bool) -> Self {
        self.hardware_encoder = on;
        self
    }

    pub fn created_path(&self) -> Option<PathBuf> {
        self.created.lock().unwrap().clone()
    }

    fn input_args(&self, video: &VideoStream) -> Vec<String> {
        let mut args =
            Vec::from(["-hide_banner", "-nostdin", "-n", "-fflags", "+genpts"].map(String::from));
        args.extend(DAV_OPTIONS.map(String::from));
        args.extend([
            "-i".into(),
            self.input.to_string_lossy().into_owned(),
            "-map".into(),
            format!("0:{}", video.index),
            "-map".into(),
            "0:a:0?".into(),
        ]);
        args
    }
}

fn check_mp4(src: &MediaInfo, video: &VideoStream, out: &MediaInfo) -> Vec<String> {
    // Đầu ghi có thể chỉ ghi thời gian đến giây, hoặc không ghi tổng thời lượng.
    let expected = Expect {
        duration: if src.duration > 0.0 {
            src.duration
        } else {
            out.duration
        },
        tolerance: base_tolerance(src.duration).max(1.5),
        need_audio: src.audio.is_some(),
        size: Some(video.display_size()),
    };
    let mut problems = check_output(out, &expected);
    if out.duration <= 0.0 || out.video.as_ref().is_some_and(|v| v.codec != "h264") {
        problems.push("MP4 thiếu thời lượng hoặc hình H.264 không hợp lệ.".into());
    }
    if out.audio.as_ref().is_some_and(|a| a.codec != "aac") {
        problems.push("Âm thanh trong MP4 chưa ở dạng AAC.".into());
    }
    problems
}

impl Fix for VideoConvertFix {
    fn title(&self) -> &str {
        "Đổi DAV sang MP4"
    }

    fn actions(&self) -> Vec<String> {
        vec![
            format!("Chuyển toàn bộ bản ghi {} sang MP4.", file_name(&self.input)),
            "Giữ nguyên hình khi đã tương thích với H.264. Chuyển âm thanh sang AAC nếu bản ghi có tiếng.".into(),
            format!("Lưu file mới tại {}. Giữ nguyên bản gốc và mọi file đã có.", self.output.display()),
            "Kiểm tra MP4 trước khi lưu. Nếu bấm Dừng, ứng dụng sẽ xóa file làm dở.".into(),
        ]
    }

    fn requires_restore_point(&self) -> bool {
        false
    }

    fn is_undoable(&self) -> bool {
        false
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress("Đang đọc bản ghi DAV...");
        let runner = self.runner.as_ref();
        let src = match probe(runner, &self.tools.ffprobe, &self.input, cancel) {
            Ok(info) => info,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(Error::Other(msg)) => {
                return Ok(FixResult::failed(format!(
                    "Không đọc được DAV. Hãy kiểm tra file hoặc xuất lại bản ghi không mã hóa từ đầu ghi. {msg}"
                )));
            }
        };
        let Some(video) = &src.video else {
            return Ok(FixResult::failed("Bản ghi DAV không có hình."));
        };
        if video.width == 0 || video.height == 0 || video.codec.is_empty() {
            return Ok(FixResult::failed(
                "FFmpeg không đọc được hình trong bản ghi DAV này.",
            ));
        }

        let temp = temp_output_for(&self.output);
        let mut args = self.input_args(video);
        let copy = video.codec == "h264" && video.pix_fmt == "yuv420p";
        let mut cpu_fallback = None;
        if copy {
            progress("Đang chuyển sang MP4, giữ nguyên hình H.264...");
            args.extend(
                ["-c:v", "copy", "-c:a", "aac", "-movflags", "+faststart"].map(String::from),
            );
        } else {
            // Giữ nhịp hình theo mốc thời gian, tránh nhân bản khung hình ở khoảng trống.
            args.extend(["-fps_mode", "vfr"].map(String::from));
            if self.hardware_encoder {
                let enc = pick_encoder(runner, &self.tools.ffmpeg, cancel)?;
                progress(&format!(
                    "Đang chuyển hình sang H.264 bằng {}...",
                    enc.title
                ));
                if enc.hardware {
                    let mut cpu = args.clone();
                    cpu.extend(h264_aac_args());
                    cpu_fallback = Some(cpu);
                }
                args.extend(encode_args(&enc));
            } else {
                progress("Đang chuyển hình sang H.264...");
                args.extend(h264_aac_args());
            }
        }

        let run = FfmpegRun {
            runner,
            ffmpeg: &self.tools.ffmpeg,
            args,
            output: &temp,
            media_seconds: src.duration,
            label: "Đang đổi DAV sang MP4",
            cpu_fallback,
        };
        if let Err(msg) = run.run(progress, cancel)? {
            return Ok(FixResult::failed(msg));
        }
        if let Err(msg) = verify_temp_with(
            runner,
            &self.tools.ffprobe,
            &temp,
            |out| check_mp4(&src, video, out),
            progress,
            cancel,
        )? {
            return Ok(FixResult::failed(msg));
        }
        if cancel.is_cancelled() {
            remove_own_file(&temp);
            return Err(Error::Cancelled);
        }
        let created = finalize(&temp, &self.output).map_err(Error::other)?;
        *self.created.lock().unwrap() = Some(created.clone());
        Ok(FixResult::succeeded(format!(
            "Đã tạo MP4 tại {}",
            created.display()
        )))
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(self
            .created_path()
            .and_then(|p| p.metadata().ok())
            .is_some_and(|m| m.is_file() && m.len() > 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::video::test_support::{FfmpegAct, ProbeJson, ScriptedRunner, info, probe_json};

    #[test]
    fn unknown_duration_still_requires_valid_video_and_source_audio() {
        let src = info(&ProbeJson {
            duration: 0.0,
            ..Default::default()
        });
        let v = src.video.as_ref().unwrap();
        let mut out = info(&ProbeJson::default());
        assert!(check_mp4(&src, v, &out).is_empty());
        out.duration = 0.0;
        assert!(!check_mp4(&src, v, &out).is_empty());
        out.duration = 10.0;
        out.audio = None;
        assert!(!check_mp4(&src, v, &out).is_empty());
    }

    #[test]
    fn failed_conversion_or_bad_output_never_leaves_a_partial_mp4() {
        for action in [FfmpegAct::FailLeavingPartial, FfmpegAct::Succeed] {
            let dir = TestDir::new("dav-error");
            let input = dir.join("camera.dav");
            std::fs::write(&input, b"original").unwrap();
            let runner = Arc::new(ScriptedRunner::new(action, |path| {
                Some(probe_json(&ProbeJson {
                    duration: if path.extension().unwrap() == "dav" {
                        90.0
                    } else {
                        1.0
                    },
                    ..Default::default()
                }))
            }));
            let tools = FfmpegTools {
                ffmpeg: "ffmpeg".into(),
                ffprobe: "ffprobe".into(),
            };
            let fix = VideoConvertFix::new(tools, &input, None, runner.clone()).unwrap();
            let result = fix.execute(&mut |_| {}, &CancelToken::new()).unwrap();
            assert!(!result.is_success());
            assert!(fix.created_path().is_none());
            assert_eq!(std::fs::read_dir(&dir.path).unwrap().count(), 1);
            assert_eq!(std::fs::read(&input).unwrap(), b"original");
            let calls = runner.ffmpeg_calls();
            assert!(calls[0].windows(2).any(|s| s == ["-c:v", "copy"]));
            assert!(!calls[0].iter().any(|s| s == "-t" || s == "-shortest"));
        }
    }
}
