//! Đồ dùng cho test của module video: JSON ffprobe mẫu và bộ chạy giả theo kịch bản
//! (ffprobe trả JSON theo file, ffmpeg tạo file kết quả hoặc để lại file dở).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::framework::{CancelToken, Error};
use crate::system::{ProcessOutput, ProcessRunner};

use super::probe::{MediaInfo, parse_probe_json};

/// Thông số để dựng JSON ffprobe mẫu.
#[derive(Debug, Clone)]
pub struct ProbeJson {
    pub codec: &'static str,
    pub width: u32,
    pub height: u32,
    pub rotation: Option<i32>,
    pub fps: &'static str,
    pub audio: bool,
    pub sample_rate: u32,
    pub duration: f64,
}

impl Default for ProbeJson {
    fn default() -> Self {
        Self {
            codec: "h264",
            width: 1920,
            height: 1080,
            rotation: None,
            fps: "30/1",
            audio: true,
            sample_rate: 48000,
            duration: 10.0,
        }
    }
}

pub fn probe_json(p: &ProbeJson) -> String {
    let side = p
        .rotation
        .map(|r| {
            format!(r#","side_data_list":[{{"side_data_type":"Display Matrix","rotation":{r}}}]"#)
        })
        .unwrap_or_default();
    let mut streams = format!(
        r#"{{"index":0,"codec_type":"video","codec_name":"{}","profile":"High","width":{},"height":{},"pix_fmt":"yuv420p","r_frame_rate":"{}","avg_frame_rate":"{}","time_base":"1/15360","duration":"{}","disposition":{{"attached_pic":0}}{side}}}"#,
        p.codec, p.width, p.height, p.fps, p.fps, p.duration
    );
    if p.audio {
        streams.push_str(&format!(
            r#",{{"index":1,"codec_type":"audio","codec_name":"aac","sample_rate":"{}","channels":2,"duration":"{}"}}"#,
            p.sample_rate, p.duration
        ));
    }
    format!(
        r#"{{"streams":[{streams}],"format":{{"duration":"{}"}}}}"#,
        p.duration
    )
}

pub fn info(p: &ProbeJson) -> MediaInfo {
    parse_probe_json(&probe_json(p)).unwrap()
}

/// Việc ffmpeg giả sẽ làm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfmpegAct {
    /// Tạo file kết quả, thoát mã 0.
    Succeed,
    /// Để lại file dở rồi thoát mã 1 (stderr "boom").
    FailLeavingPartial,
    /// Để lại file dở rồi bị dừng (người dùng bấm Dừng).
    CancelLeavingPartial,
    /// Thoát mã 0 nhưng không tạo file.
    SucceedWithoutFile,
}

type ProbeFn = dyn Fn(&Path) -> Option<String> + Send + Sync;

pub struct ScriptedRunner {
    pub probe: Box<ProbeFn>,
    pub act: FfmpegAct,
    calls: Mutex<Vec<(String, Vec<String>, Duration)>>,
}

impl ScriptedRunner {
    pub fn new(
        act: FfmpegAct,
        probe: impl Fn(&Path) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            probe: Box::new(probe),
            act,
            calls: Mutex::new(Vec::new()),
        }
    }

    pub fn calls(&self) -> Vec<(String, Vec<String>, Duration)> {
        self.calls.lock().unwrap().clone()
    }

    /// Các lần gọi ffmpeg (không tính ffprobe).
    pub fn ffmpeg_calls(&self) -> Vec<Vec<String>> {
        self.calls()
            .into_iter()
            .filter(|(p, _, _)| !p.contains("ffprobe"))
            .map(|(_, a, _)| a)
            .collect()
    }
}

fn out(code: i32, stdout: String, stderr: &str) -> ProcessOutput {
    ProcessOutput {
        exit_code: code,
        output: stdout,
        error: stderr.into(),
        timed_out: false,
    }
}

impl ProcessRunner for ScriptedRunner {
    fn run(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
        _cancel: &CancelToken,
    ) -> Result<ProcessOutput, Error> {
        self.calls.lock().unwrap().push((
            program.into(),
            args.iter().map(|a| a.to_string()).collect(),
            timeout,
        ));
        let last = PathBuf::from(args.last().copied().unwrap_or_default());
        if program.contains("ffprobe") {
            return Ok(match (self.probe)(&last) {
                Some(json) if last.exists() => out(0, json, ""),
                _ => out(1, String::new(), "No such file or invalid data"),
            });
        }
        match self.act {
            FfmpegAct::Succeed => {
                std::fs::write(&last, b"video").unwrap();
                Ok(out(0, String::new(), ""))
            }
            FfmpegAct::SucceedWithoutFile => Ok(out(0, String::new(), "")),
            FfmpegAct::FailLeavingPartial => {
                std::fs::write(&last, b"do").unwrap();
                Ok(out(1, String::new(), "boom"))
            }
            FfmpegAct::CancelLeavingPartial => {
                std::fs::write(&last, b"do").unwrap();
                Err(Error::Cancelled)
            }
        }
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
