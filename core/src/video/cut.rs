//! Cắt một đoạn video thành file MỚI cạnh file gốc (không ghi đè, không đụng file gốc).
//! Viết lại từ `VideoCutFix` (C#), thêm: kiểm tra điểm kết thúc với độ dài video, kiểm tra
//! file kết quả bằng ffprobe, file tạm + dọn file dở, nút Dừng, % tiến độ.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::framework::{CancelToken, Error, Fix, FixResult, logger};
use crate::system::ProcessRunner;

use super::encode::{HW_NOTE, VideoEncoder, encode_args, h264_aac_args, pick_encoder};
use super::info::{
    check_video, chosen_output, extension_of, file_name, fmt_seconds, full_path, human_duration,
    parse_time, stem, unique_path,
};
use super::job::{
    Expect, FfmpegRun, FfmpegTools, base_tolerance, finalize, temp_output_for, verify_temp,
};
use super::probe::probe;

/// Cắt nhanh (không mã hóa lại) nhảy theo khung hình chính nên có thể dài hơn đoạn đã chọn
/// tới vài giây. Cho phép lệch thêm bấy nhiêu.
pub const LOSSLESS_EXTRA_TOLERANCE: f64 = 10.0;

pub struct VideoCutFix {
    tools: FfmpegTools,
    runner: Arc<dyn ProcessRunner>,
    input: PathBuf,
    start: f64,
    duration: f64,
    lossless: bool,
    output: PathBuf,
    created: Mutex<Option<PathBuf>>,
    /// Lúc chạy thì dò bộ mã hóa phần cứng (card đồ họa) và dùng nếu được.
    hardware_encoder: bool,
}

impl VideoCutFix {
    pub fn new(
        tools: FfmpegTools,
        input: &Path,
        start_text: &str,
        end_text: &str,
        lossless: bool,
        runner: Arc<dyn ProcessRunner>,
    ) -> Result<Self, String> {
        if let Some(e) = check_video(Some(input)) {
            return Err(e);
        }
        let start = parse_time(Some(start_text)).map_err(|e| format!("Điểm bắt đầu: {e}"))?;
        let end = parse_time(Some(end_text)).map_err(|e| format!("Điểm kết thúc: {e}"))?;
        if end <= start {
            return Err("Điểm kết thúc phải sau điểm bắt đầu.".into());
        }
        let input = full_path(input).ok_or("Đường dẫn không hợp lệ.")?;
        let ext = if lossless {
            extension_of(&input)
        } else {
            ".mp4".into()
        };
        let dir = input.parent().unwrap_or(Path::new(".")).to_path_buf();
        let output = unique_path(&dir, &format!("{}-cat", stem(&input)), &ext);
        Ok(Self {
            tools,
            runner,
            input,
            start,
            duration: end - start,
            lossless,
            output,
            created: Mutex::new(None),
            hardware_encoder: false,
        })
    }

    /// Bật dò bộ mã hóa phần cứng lúc chạy (giao diện bật; test để tắt cho dễ đoán).
    pub fn with_hardware_encoder(mut self, on: bool) -> Self {
        self.hardware_encoder = on;
        self
    }

    /// Tên file kết quả dự kiến (nếu lúc chạy tên này đã có thì lấy "(2)", "(3)"...).
    /// Lưu vào nơi người dùng chọn (nút "Chọn nơi lưu..."). Đuôi file giữ theo kiểu cắt,
    /// không ghi đè, không lưu vào thư mục hệ thống.
    pub fn save_to(mut self, chosen: &Path) -> Result<Self, String> {
        self.output = chosen_output(chosen, &extension_of(&self.output))?;
        Ok(self)
    }

    pub fn output_path(&self) -> &Path {
        &self.output
    }

    /// File thật sự đã tạo (sau khi chạy xong).
    pub fn created_path(&self) -> Option<PathBuf> {
        self.created.lock().unwrap().clone()
    }

    /// Tham số ffmpeg, ghi ra `output`.
    pub fn build_args_to(&self, output: &Path) -> Vec<String> {
        self.build_args_with(output, None)
    }

    /// Như [`Self::build_args_to`] nhưng chọn bộ mã hóa (`None` = CPU).
    pub fn build_args_with(&self, output: &Path, enc: Option<&VideoEncoder>) -> Vec<String> {
        let mut a: Vec<String> = ["-hide_banner", "-nostdin", "-n", "-ss"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        a.push(fmt_seconds(self.start));
        a.push("-i".into());
        a.push(self.input.to_string_lossy().into_owned());
        a.push("-t".into());
        a.push(fmt_seconds(self.duration));
        if self.lossless {
            a.extend(
                ["-c", "copy", "-avoid_negative_ts", "make_zero"]
                    .iter()
                    .map(|s| s.to_string()),
            );
        } else {
            a.extend(enc.map(encode_args).unwrap_or_else(h264_aac_args));
        }
        a.push(output.to_string_lossy().into_owned());
        a
    }

    /// Tham số ffmpeg ghi ra tên dự kiến (giống BuildArgs của C#).
    pub fn build_args(&self) -> Vec<String> {
        self.build_args_to(&self.output)
    }
}

impl Fix for VideoCutFix {
    fn title(&self) -> &str {
        "Cắt video"
    }

    fn actions(&self) -> Vec<String> {
        let mut list = vec![
            format!(
                "Cắt đoạn từ {} giây, dài {} giây, từ file {}",
                fmt_seconds(self.start),
                fmt_seconds(self.duration),
                file_name(&self.input)
            ),
            if self.lossless {
                "Cắt nhanh, KHÔNG mã hóa lại (không mất chất lượng, nhưng điểm cắt có thể lệch vài giây theo khung hình chính)".into()
            } else {
                "Mã hóa lại (H.264/AAC, .mp4): cắt đúng điểm nhưng lâu hơn và có thể giảm chất lượng chút ít".into()
            },
            format!(
                "Lưu thành file mới: {}. File gốc giữ nguyên; không ghi đè file nào",
                self.output.display()
            ),
            "Làm xong sẽ đọc lại file mới để kiểm tra có hình, có tiếng và đúng độ dài. Lỗi hoặc bấm Dừng thì xóa file làm dở".into(),
        ];
        if self.hardware_encoder && !self.lossless {
            list.push(HW_NOTE.into());
        }
        list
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
        progress("Đang đọc thông số video...");
        let src = probe(
            self.runner.as_ref(),
            &self.tools.ffprobe,
            &self.input,
            cancel,
        )?;
        if src.video.is_none() {
            return Ok(FixResult::failed(
                "File này không có hình nên không cắt được.",
            ));
        }
        let end = self.start + self.duration;
        if src.duration > 0.0 && end > src.duration + 0.5 {
            return Ok(FixResult::failed(format!(
                "Điểm kết thúc ({} giây) vượt quá độ dài video ({}, tức {} giây).",
                fmt_seconds(end),
                human_duration(src.duration),
                fmt_seconds(src.duration)
            )));
        }

        let temp = temp_output_for(&self.output);
        let enc = if self.hardware_encoder && !self.lossless {
            let e = pick_encoder(self.runner.as_ref(), &self.tools.ffmpeg, cancel)?;
            logger::info(&format!("Mã hóa video sẽ dùng: {}", e.title));
            Some(e)
        } else {
            None
        };
        let mut args = self.build_args_with(&temp, enc.as_ref());
        args.pop(); // tên file kết quả do FfmpegRun thêm vào cuối
        let cpu_fallback = enc.filter(|e| e.hardware).map(|_| {
            let mut a = self.build_args_with(&temp, None);
            a.pop();
            a
        });
        progress("Đang cắt video...");
        let run = FfmpegRun {
            runner: self.runner.as_ref(),
            ffmpeg: &self.tools.ffmpeg,
            args,
            output: &temp,
            media_seconds: self.duration,
            label: "Đang cắt video",
            cpu_fallback,
        };
        if let Err(msg) = run.run(progress, cancel)? {
            return Ok(FixResult::failed(msg));
        }

        let extra = if self.lossless {
            LOSSLESS_EXTRA_TOLERANCE
        } else {
            0.0
        };
        let expect = Expect {
            duration: self.duration,
            tolerance: base_tolerance(self.duration) + extra,
            need_audio: src.audio.is_some(),
            size: None,
        };
        if let Err(msg) = verify_temp(
            self.runner.as_ref(),
            &self.tools.ffprobe,
            &temp,
            &expect,
            progress,
            cancel,
        )? {
            return Ok(FixResult::failed(msg));
        }
        let created = finalize(&temp, &self.output).map_err(Error::other)?;
        *self.created.lock().unwrap() = Some(created.clone());
        Ok(FixResult::succeeded(format!(
            "Đã tạo: {}",
            created.display()
        )))
    }

    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(self
            .created_path()
            .and_then(|p| std::fs::metadata(p).ok())
            .is_some_and(|m| m.is_file() && m.len() > 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::framework::test_doubles::FakeRestorePoints;
    use crate::framework::{FixExecutor, FixOptions, FixOutcome};
    use crate::video::test_support::{FfmpegAct, ProbeJson, ScriptedRunner, probe_json};

    fn tools() -> FfmpegTools {
        FfmpegTools {
            ffmpeg: PathBuf::from("ffmpeg-gia"),
            ffprobe: PathBuf::from("ffprobe-gia"),
        }
    }

    fn runner(act: FfmpegAct) -> Arc<ScriptedRunner> {
        // File gốc dài 100 giây; file kết quả (tên .pctool-dang-lam) dài 2 giây.
        Arc::new(ScriptedRunner::new(act, |p| {
            let d = if p.to_string_lossy().contains("pctool-dang-lam") {
                2.0
            } else {
                100.0
            };
            Some(probe_json(&ProbeJson {
                duration: d,
                ..ProbeJson::default()
            }))
        }))
    }

    fn real_run(fix: &VideoCutFix) -> FixResult {
        let ex = FixExecutor::new(Arc::new(FakeRestorePoints::default()));
        let opts = FixOptions {
            dry_run: false,
            safe_mode: false,
            create_restore_point: true,
        };
        ex.run(fix, opts, &mut |_| {}, &CancelToken::new())
    }

    fn entries(d: &TestDir) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&d.path)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn lossless_args_no_overwrite_same_ext() {
        // Giống Cut_Lossless_Args_NoOverwrite_SameExt (C#).
        let d = TestDir::new("cut-args");
        let f = d.file("phim.mkv", 1, b'x');
        let fix = VideoCutFix::new(
            tools(),
            &f,
            "00:01:00",
            "00:01:30",
            true,
            runner(FfmpegAct::Succeed),
        )
        .unwrap();
        assert_eq!(fix.output_path(), d.join("phim-cat.mkv"));
        let a = fix.build_args();
        assert!(a.contains(&"-n".to_string()));
        assert!(!a.contains(&"-y".to_string()));
        let at = |k: &str| a[a.iter().position(|x| x == k).unwrap() + 1].clone();
        assert_eq!(at("-c"), "copy");
        assert_eq!(at("-ss"), "60");
        assert_eq!(at("-t"), "30");
        assert_eq!(a.last().unwrap(), &fix.output_path().to_string_lossy());
        assert!(!fix.requires_restore_point());
    }

    #[test]
    fn save_to_keeps_cut_extension_and_never_overwrites() {
        let d = TestDir::new("cut-save-to");
        let f = d.file("phim.mkv", 1, b'x');
        let out = d.path.join("ra");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("ket-qua.mkv"), b"o").unwrap();
        let fix = VideoCutFix::new(
            tools(),
            &f,
            "00:00:01",
            "00:00:02",
            true,
            runner(FfmpegAct::Succeed),
        )
        .unwrap()
        .save_to(&out.join("ket-qua.mp4"))
        .unwrap();
        // Cắt nhanh giữ đuôi gốc .mkv; tên đã có thì thêm (2).
        assert_eq!(fix.output_path(), out.join("ket-qua (2).mkv"));
        let bad = VideoCutFix::new(
            tools(),
            &f,
            "00:00:01",
            "00:00:02",
            true,
            runner(FfmpegAct::Succeed),
        )
        .unwrap()
        .save_to(&d.join("khong-co").join("a.mkv"));
        assert!(bad.is_err());
    }

    #[test]
    fn reencode_uses_mp4_and_new_name_if_exists() {
        // Giống Cut_Reencode_UsesMp4_AndNewNameIfExists (C#).
        let d = TestDir::new("cut-reenc");
        let f = d.file("a.avi", 1, b'x');
        d.file("a-cat.mp4", 5, b'o');
        let fix =
            VideoCutFix::new(tools(), &f, "0", "10", false, runner(FfmpegAct::Succeed)).unwrap();
        assert_ne!(fix.output_path(), d.join("a-cat.mp4"));
        assert!(fix.output_path().to_string_lossy().ends_with(".mp4"));
        assert!(fix.build_args().contains(&"libx264".to_string()));
    }

    #[test]
    fn validations() {
        // Giống Cut_Validations (C#).
        let d = TestDir::new("cut-valid");
        let f = d.file("a.mp4", 1, b'x');
        let r = || runner(FfmpegAct::Succeed);
        assert!(VideoCutFix::new(tools(), &f, "10", "5", true, r()).is_err());
        assert!(VideoCutFix::new(tools(), &f, "abc", "5", true, r()).is_err());
        let exe = d.file("a.exe", 1, b'x');
        assert!(VideoCutFix::new(tools(), &exe, "1", "5", true, r()).is_err());
        assert!(VideoCutFix::new(tools(), &d.join("khong-co.mp4"), "1", "5", true, r()).is_err());
    }

    #[test]
    fn runs_verifies_and_reports_failure() {
        // Giống Cut_Runs_AndVerifies_AndReportsFailure (C#), qua FixExecutor.
        let d = TestDir::new("cut-run");
        let f = d.file("Phim Đà Lạt 2.mp4", 1, b'x');
        let run = runner(FfmpegAct::Succeed);
        let fix = VideoCutFix::new(tools(), &f, "1", "3", true, run.clone()).unwrap();
        let res = real_run(&fix);
        assert_eq!(res.outcome, FixOutcome::Succeeded, "{}", res.message);
        assert_eq!(run.calls()[0].0, "ffprobe-gia");
        assert_eq!(run.ffmpeg_calls().len(), 1);
        assert_eq!(fix.created_path(), Some(d.join("Phim Đà Lạt 2-cat.mp4")));
        assert!(fix.verify(&CancelToken::new()).unwrap());
        assert_eq!(std::fs::read(&f).unwrap(), b"x", "file gốc không bị đụng");
        assert_eq!(entries(&d), ["Phim Đà Lạt 2-cat.mp4", "Phim Đà Lạt 2.mp4"]);

        let bad = runner(FfmpegAct::FailLeavingPartial);
        let fix2 = VideoCutFix::new(tools(), &f, "1", "3", false, bad).unwrap();
        let r2 = real_run(&fix2);
        assert_eq!(r2.outcome, FixOutcome::Failed);
        assert!(r2.message.contains("boom"), "{}", r2.message);
        assert_eq!(
            entries(&d),
            ["Phim Đà Lạt 2-cat.mp4", "Phim Đà Lạt 2.mp4"],
            "file dở phải bị xóa"
        );
    }

    #[test]
    fn cancel_cleans_partial_file() {
        let d = TestDir::new("cut-cancel");
        let f = d.file("a.mp4", 1, b'x');
        let fix = VideoCutFix::new(
            tools(),
            &f,
            "1",
            "3",
            false,
            runner(FfmpegAct::CancelLeavingPartial),
        )
        .unwrap();
        let r = real_run(&fix);
        assert_eq!(r.outcome, FixOutcome::Cancelled);
        assert_eq!(entries(&d), ["a.mp4"]);
    }

    #[test]
    fn end_after_video_length_is_refused_before_running_ffmpeg() {
        let d = TestDir::new("cut-long");
        let f = d.file("a.mp4", 1, b'x');
        let run = runner(FfmpegAct::Succeed);
        let fix = VideoCutFix::new(tools(), &f, "90", "02:00", false, run.clone()).unwrap();
        let r = real_run(&fix);
        assert_eq!(r.outcome, FixOutcome::Failed);
        assert!(r.message.contains("vượt quá độ dài video"), "{}", r.message);
        assert!(run.ffmpeg_calls().is_empty());
    }

    #[test]
    fn wrong_length_output_is_deleted_and_reported() {
        let d = TestDir::new("cut-wrong");
        let f = d.file("a.mp4", 1, b'x');
        // Cần 20 giây nhưng file ra chỉ 2 giây.
        let fix =
            VideoCutFix::new(tools(), &f, "0", "20", false, runner(FfmpegAct::Succeed)).unwrap();
        let r = real_run(&fix);
        assert_eq!(r.outcome, FixOutcome::Failed);
        assert!(r.message.contains("cần khoảng"), "{}", r.message);
        assert_eq!(entries(&d), ["a.mp4"]);
    }

    #[test]
    fn dry_run_lists_actions_and_touches_nothing() {
        let d = TestDir::new("cut-dry");
        let f = d.file("a.mp4", 1, b'x');
        let run = runner(FfmpegAct::Succeed);
        let fix = VideoCutFix::new(tools(), &f, "1", "3", true, run.clone()).unwrap();
        let ex = FixExecutor::new(Arc::new(FakeRestorePoints::default()));
        let r = ex.run(
            &fix,
            FixOptions::default(),
            &mut |_| {},
            &CancelToken::new(),
        );
        assert_eq!(r.outcome, FixOutcome::Simulated);
        assert!(run.calls().is_empty());
        assert_eq!(entries(&d), ["a.mp4"]);
    }
}
