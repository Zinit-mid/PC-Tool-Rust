//! Ghép nhiều video theo thứ tự thành MỘT file mới. Viết lại từ `VideoMergeFix` (C#), thêm:
//! đọc thông số bằng ffprobe trước khi ghép, giải thích vì sao không ghép nhanh được, chèn tiếng
//! im lặng cho file thiếu tiếng, chọn kích thước/tốc độ khung hình, kiểm tra file kết quả
//! (thời lượng, luồng hình/tiếng, kích thước), file tạm + dọn file dở, nút Dừng, % tiến độ.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::framework::{CancelToken, Error, Fix, FixResult, logger};
use crate::system::ProcessRunner;

use super::encode::{
    EncodeSettings, HW_NOTE, Target, VideoEncoder, encode_args, h264_aac_args, lossless_problems,
    merge_filter, pick_encoder,
};
use super::info::{
    MAX_MERGE_FILES, check_video, chosen_output, concat_list_text, extension_of, file_name,
    full_path, human_duration, stem, unique_path,
};
use super::job::{
    Expect, FfmpegRun, FfmpegTools, base_tolerance, finalize, remove_own_file, temp_file,
    temp_output_for, verify_temp,
};
use super::probe::{MediaInfo, probe};

/// Ghép nhanh: mỗi file được lệch thêm bấy nhiêu giây (luồng hình/tiếng của từng file
/// thường dài lệch nhau một chút).
pub const LOSSLESS_TOLERANCE_PER_FILE: f64 = 0.1;

/// Kết quả kiểm tra trước khi ghép.
#[derive(Debug, Clone)]
pub struct MergeCheck {
    /// Thông số từng file, theo thứ tự ghép.
    pub files: Vec<(String, MediaInfo)>,
    /// Lý do không ghép được (rỗng = ghép được với chế độ đã chọn).
    pub problems: Vec<String>,
    /// Ghi chú thêm (không chặn), ví dụ file không có tiếng sẽ được chèn tiếng im lặng.
    pub notes: Vec<String>,
    /// Kích thước/tốc độ đầu ra khi mã hóa lại.
    pub target: Option<Target>,
}

impl MergeCheck {
    pub fn total_seconds(&self) -> f64 {
        self.files.iter().map(|(_, m)| m.duration).sum()
    }
}

pub struct VideoMergeFix {
    tools: FfmpegTools,
    runner: Arc<dyn ProcessRunner>,
    inputs: Vec<PathBuf>,
    lossless: bool,
    settings: EncodeSettings,
    output: PathBuf,
    created: Mutex<Option<PathBuf>>,
    /// Lúc chạy thì dò bộ mã hóa phần cứng (card đồ họa) và dùng nếu được.
    hardware_encoder: bool,
}

impl VideoMergeFix {
    pub fn new(
        tools: FfmpegTools,
        inputs: &[PathBuf],
        lossless: bool,
        settings: EncodeSettings,
        runner: Arc<dyn ProcessRunner>,
    ) -> Result<Self, String> {
        if inputs.len() < 2 {
            return Err("Cần ít nhất 2 file để ghép.".into());
        }
        if inputs.len() > MAX_MERGE_FILES {
            return Err(format!("Tối đa {MAX_MERGE_FILES} file mỗi lần ghép."));
        }
        let mut list = Vec::with_capacity(inputs.len());
        for f in inputs {
            if let Some(e) = check_video(Some(f)) {
                return Err(e);
            }
            list.push(full_path(f).ok_or("Đường dẫn không hợp lệ.")?);
        }
        let first = &list[0];
        let ext = if lossless {
            extension_of(first)
        } else {
            ".mp4".into()
        };
        let dir = first.parent().unwrap_or(Path::new(".")).to_path_buf();
        let output = unique_path(&dir, &format!("{}-ghep", stem(first)), &ext);
        Ok(Self {
            tools,
            runner,
            inputs: list,
            lossless,
            settings,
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

    /// Lưu vào nơi người dùng chọn (nút "Chọn nơi lưu..."). Đuôi file giữ theo kiểu ghép,
    /// không ghi đè, không lưu vào thư mục hệ thống.
    pub fn save_to(mut self, chosen: &Path) -> Result<Self, String> {
        self.output = chosen_output(chosen, &extension_of(&self.output))?;
        Ok(self)
    }

    pub fn output_path(&self) -> &Path {
        &self.output
    }

    pub fn created_path(&self) -> Option<PathBuf> {
        self.created.lock().unwrap().clone()
    }

    pub fn inputs(&self) -> &[PathBuf] {
        &self.inputs
    }

    /// Tham số ghép có mã hóa lại, ghi ra `output`.
    pub fn build_reencode_args(
        &self,
        infos: &[MediaInfo],
        target: &Target,
        output: &Path,
    ) -> Vec<String> {
        self.build_reencode_args_with(infos, target, output, None)
    }

    /// Như [`Self::build_reencode_args`] nhưng chọn bộ mã hóa (`None` = CPU).
    pub fn build_reencode_args_with(
        &self,
        infos: &[MediaInfo],
        target: &Target,
        output: &Path,
        enc: Option<&VideoEncoder>,
    ) -> Vec<String> {
        let mut a: Vec<String> = ["-hide_banner", "-nostdin", "-n"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        for f in &self.inputs {
            a.push("-i".into());
            a.push(f.to_string_lossy().into_owned());
        }
        a.push("-filter_complex".into());
        a.push(merge_filter(infos, target));
        a.extend(["-map", "[v]", "-map", "[a]"].iter().map(|s| s.to_string()));
        a.extend(enc.map(encode_args).unwrap_or_else(h264_aac_args));
        a.push(output.to_string_lossy().into_owned());
        a
    }

    /// Tham số ghép nhanh (bộ ghép concat, không mã hóa lại).
    pub fn build_lossless_args(list_file: &Path, output: &Path) -> Vec<String> {
        let mut a: Vec<String> = [
            "-hide_banner",
            "-nostdin",
            "-n",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        a.push(list_file.to_string_lossy().into_owned());
        a.extend(["-c", "copy"].iter().map(|s| s.to_string()));
        a.push(output.to_string_lossy().into_owned());
        a
    }

    /// Đọc thông số mọi file và cho biết có ghép được không. Giao diện gọi hàm này TRƯỚC khi
    /// hỏi xác nhận để giải thích cho người dùng (chỉ đọc, không đổi gì).
    pub fn check(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<MergeCheck, Error> {
        let n = self.inputs.len();
        let mut files = Vec::with_capacity(n);
        for (i, f) in self.inputs.iter().enumerate() {
            progress(&format!(
                "Đang đọc thông số file {}/{n}: {}",
                i + 1,
                file_name(f)
            ));
            files.push((
                file_name(f),
                probe(self.runner.as_ref(), &self.tools.ffprobe, f, cancel)?,
            ));
        }

        let mut problems = Vec::new();
        let mut notes = Vec::new();
        for (i, (name, m)) in files.iter().enumerate() {
            if m.video.is_none() {
                problems.push(format!(
                    "File {} ({name}) không có hình, không ghép được.",
                    i + 1
                ));
            }
        }
        let target = if self.lossless {
            let diff = lossless_problems(&files);
            if !diff.is_empty() && problems.is_empty() {
                problems.push(
                    "Các file khác thông số nên KHÔNG ghép nhanh được (ghép nhanh sẽ ra file lỗi hình/tiếng hoặc sai độ dài):"
                        .into(),
                );
                problems.extend(diff.into_iter().map(|d| format!("  {d}")));
                problems.push("Hãy bỏ chọn \"Ghép nhanh\" để mã hóa lại: lâu hơn nhưng ghép được mọi loại file.".into());
            }
            None
        } else {
            for (i, (name, m)) in files.iter().enumerate() {
                if m.audio.is_none() && m.video.is_some() {
                    notes.push(format!(
                        "File {} ({name}) không có tiếng: sẽ chèn tiếng im lặng dài {}.",
                        i + 1,
                        human_duration(m.duration)
                    ));
                }
            }
            files.first().map(|(_, m)| self.settings.target(m))
        };
        Ok(MergeCheck {
            files,
            problems,
            notes,
            target,
        })
    }

    fn expect(&self, check: &MergeCheck) -> Expect {
        let total = check.total_seconds();
        let first = &check.files[0].1;
        if self.lossless {
            Expect {
                duration: total,
                tolerance: base_tolerance(total)
                    + LOSSLESS_TOLERANCE_PER_FILE * check.files.len() as f64,
                need_audio: first.audio.is_some(),
                size: first.video.as_ref().map(|v| v.display_size()),
            }
        } else {
            Expect {
                duration: total,
                tolerance: base_tolerance(total),
                need_audio: true,
                size: check.target.as_ref().map(|t| (t.width, t.height)),
            }
        }
    }
}

impl Fix for VideoMergeFix {
    fn title(&self) -> &str {
        "Ghép video"
    }

    fn actions(&self) -> Vec<String> {
        let order: Vec<String> = self.inputs.iter().map(|p| file_name(p)).collect();
        let mut list = vec![
            format!("Ghép {} file theo thứ tự: {}", self.inputs.len(), order.join(" → ")),
            "Trước khi ghép: đọc thông số từng file (mã hình, kích thước, tốc độ khung hình, tiếng)".into(),
            if self.lossless {
                "Ghép nhanh, KHÔNG mã hóa lại: chỉ làm khi mọi file cùng thông số; nếu khác sẽ dừng và giải thích".into()
            } else {
                format!(
                    "Mã hóa lại (H.264/AAC, .mp4) về {}: ghép được file khác định dạng nhưng lâu hơn. File không có tiếng được chèn tiếng im lặng",
                    self.settings.describe()
                )
            },
            format!("Lưu thành file mới: {}. File gốc giữ nguyên; không ghi đè file nào", self.output.display()),
            "Làm xong sẽ đọc lại file mới để kiểm tra tổng thời lượng, có hình và có tiếng. Lỗi hoặc bấm Dừng thì xóa file tạm và file làm dở".into(),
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
        let check = self.check(progress, cancel)?;
        if !check.problems.is_empty() {
            return Ok(FixResult::failed(check.problems.join("\n")));
        }
        for n in &check.notes {
            progress(n);
        }
        let infos: Vec<MediaInfo> = check.files.iter().map(|(_, m)| m.clone()).collect();
        let temp = temp_output_for(&self.output);
        let total = check.total_seconds();

        progress("Đang ghép video (có thể mất lâu)...");
        let mut list_file = None;
        let mut cpu_fallback = None;
        let mut args = if self.lossless {
            let lf = temp_file("PCTool-concat", ".txt");
            if let Err(e) = std::fs::write(&lf, concat_list_text(&self.inputs)) {
                return Ok(FixResult::failed(format!(
                    "Không tạo được file danh sách tạm: {e}"
                )));
            }
            let a = Self::build_lossless_args(&lf, &temp);
            list_file = Some(lf);
            a
        } else {
            let target = check
                .target
                .clone()
                .unwrap_or_else(|| self.settings.target(&infos[0]));
            let enc = if self.hardware_encoder {
                let e = pick_encoder(self.runner.as_ref(), &self.tools.ffmpeg, cancel)?;
                logger::info(&format!("Mã hóa video sẽ dùng: {}", e.title));
                Some(e)
            } else {
                None
            };
            if enc.as_ref().is_some_and(|e| e.hardware) {
                let mut cpu = self.build_reencode_args(&infos, &target, &temp);
                cpu.pop();
                cpu_fallback = Some(cpu);
            }
            self.build_reencode_args_with(&infos, &target, &temp, enc.as_ref())
        };
        args.pop(); // tên file kết quả do FfmpegRun thêm vào cuối

        let run = FfmpegRun {
            runner: self.runner.as_ref(),
            ffmpeg: &self.tools.ffmpeg,
            args,
            output: &temp,
            media_seconds: total,
            label: "Đang ghép video",
            cpu_fallback,
        };
        let ran = run.run(progress, cancel);
        if let Some(lf) = &list_file {
            remove_own_file(lf);
        }
        if let Err(msg) = ran? {
            return Ok(FixResult::failed(msg));
        }

        let expect = self.expect(&check);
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
            "Đã tạo: {} (dài {}).",
            created.display(),
            human_duration(total)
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
    use crate::video::encode::{FrameRate, Orientation, Resolution};
    use crate::video::test_support::{FfmpegAct, ProbeJson, ScriptedRunner, info, probe_json};

    fn tools() -> FfmpegTools {
        FfmpegTools {
            ffmpeg: PathBuf::from("ffmpeg-gia"),
            ffprobe: PathBuf::from("ffprobe-gia"),
        }
    }

    /// Mỗi file vào dài 10 giây; file kết quả có thông số `out`.
    fn runner(act: FfmpegAct, input: ProbeJson, out: ProbeJson) -> Arc<ScriptedRunner> {
        let (i, o) = (probe_json(&input), probe_json(&out));
        Arc::new(ScriptedRunner::new(act, move |p| {
            Some(if p.to_string_lossy().contains("pctool-dang-lam") {
                o.clone()
            } else {
                i.clone()
            })
        }))
    }

    fn ok_runner(n: usize) -> Arc<ScriptedRunner> {
        runner(
            FfmpegAct::Succeed,
            ProbeJson::default(),
            ProbeJson {
                duration: 10.0 * n as f64,
                ..ProbeJson::default()
            },
        )
    }

    fn real_run(fix: &VideoMergeFix) -> FixResult {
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

    fn inputs_in(args: &[String]) -> Vec<String> {
        args.iter()
            .enumerate()
            .filter(|(_, x)| *x == "-i")
            .map(|(i, _)| file_name(Path::new(&args[i + 1])))
            .collect()
    }

    #[test]
    fn keeps_given_order_in_actions_and_args() {
        // Giống Merge_KeepsGivenOrder_InActionsAndArgs (C#).
        let d = TestDir::new("merge-order");
        let (a, b, c) = (
            d.file("a.mp4", 1, b'x'),
            d.file("b.mp4", 1, b'x'),
            d.file("c.mp4", 1, b'x'),
        );
        let fix = VideoMergeFix::new(
            tools(),
            &[c.clone(), a.clone(), b.clone()],
            false,
            EncodeSettings::default(),
            ok_runner(3),
        )
        .unwrap();
        assert!(fix.actions()[0].contains("c.mp4 → a.mp4 → b.mp4"));
        let infos = vec![info(&ProbeJson::default()); 3];
        let t = EncodeSettings::default().target(&infos[0]);
        let args = fix.build_reencode_args(&infos, &t, fix.output_path());
        assert_eq!(inputs_in(&args), ["c.mp4", "a.mp4", "b.mp4"]);
        let s = |p: &Path| p.to_string_lossy().replace('\\', "/");
        assert_eq!(
            concat_list_text(&[c.clone(), a.clone(), b.clone()]),
            format!("file '{}'\nfile '{}'\nfile '{}'\n", s(&c), s(&a), s(&b))
        );
    }

    #[test]
    fn reencode_filter_has_every_input_and_limits() {
        // Giống Merge_Reencode_FilterHasEveryInput_AndLimits (C#).
        let d = TestDir::new("merge-filter");
        let (a, b, c) = (
            d.file("1.mp4", 1, b'x'),
            d.file("2.mkv", 1, b'x'),
            d.file("3.mov", 1, b'x'),
        );
        let fix = VideoMergeFix::new(
            tools(),
            &[a.clone(), b, c],
            false,
            EncodeSettings::default(),
            ok_runner(3),
        )
        .unwrap();
        let infos = vec![info(&ProbeJson::default()); 3];
        let args = fix.build_reencode_args(
            &infos,
            &EncodeSettings::default().target(&infos[0]),
            fix.output_path(),
        );
        assert_eq!(args.iter().filter(|x| *x == "-i").count(), 3);
        let filter = &args[args.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        assert!(filter.contains("concat=n=3:v=1:a=1"));
        assert!(filter.contains("[2:1]aresample"));
        assert!(fix.output_path().to_string_lossy().ends_with(".mp4"));
        let r = || ok_runner(2);
        assert!(
            VideoMergeFix::new(
                tools(),
                std::slice::from_ref(&a),
                true,
                EncodeSettings::default(),
                r()
            )
            .is_err()
        );
        assert!(
            VideoMergeFix::new(
                tools(),
                &[a.clone(), d.join("khong.mp4")],
                true,
                EncodeSettings::default(),
                r()
            )
            .is_err()
        );
        let many: Vec<PathBuf> = (0..=MAX_MERGE_FILES).map(|_| a.clone()).collect();
        assert!(VideoMergeFix::new(tools(), &many, false, EncodeSettings::default(), r()).is_err());
    }

    #[test]
    fn lossless_uses_concat_list_file_and_cleans_it() {
        // Giống Merge_Lossless_UsesConcatListFile_AndCleansIt (C#).
        let d = TestDir::new("merge-lossless");
        let (a, b) = (d.file("1.mp4", 1, b'x'), d.file("2.mp4", 1, b'x'));
        let run = ok_runner(2);
        let fix = VideoMergeFix::new(
            tools(),
            &[a, b],
            true,
            EncodeSettings::default(),
            run.clone(),
        )
        .unwrap();
        assert_eq!(fix.output_path(), d.join("1-ghep.mp4"));
        let res = real_run(&fix);
        assert_eq!(res.outcome, FixOutcome::Succeeded, "{}", res.message);
        let args = &run.ffmpeg_calls()[0];
        assert!(args.contains(&"concat".to_string()));
        assert!(args.contains(&"copy".to_string()));
        let list = &args[args.iter().position(|x| x == "-i").unwrap() + 1];
        assert!(!Path::new(list).exists(), "file danh sách tạm phải bị xóa");
        assert_eq!(entries(&d), ["1-ghep.mp4", "1.mp4", "2.mp4"]);
    }

    #[test]
    fn lossless_refuses_different_files_and_explains() {
        let d = TestDir::new("merge-diff");
        let (a, b) = (d.file("ngang.mp4", 1, b'x'), d.file("doc.mp4", 1, b'x'));
        let (ja, jb) = (
            probe_json(&ProbeJson::default()),
            probe_json(&ProbeJson {
                width: 1080,
                height: 1920,
                codec: "hevc",
                audio: false,
                ..ProbeJson::default()
            }),
        );
        let run = Arc::new(ScriptedRunner::new(FfmpegAct::Succeed, move |p| {
            Some(if p.to_string_lossy().contains("doc") {
                jb.clone()
            } else {
                ja.clone()
            })
        }));
        let fix = VideoMergeFix::new(
            tools(),
            &[a, b],
            true,
            EncodeSettings::default(),
            run.clone(),
        )
        .unwrap();
        let check = fix.check(&mut |_| {}, &CancelToken::new()).unwrap();
        let all = check.problems.join("\n");
        assert!(all.contains("KHÔNG ghép nhanh được"), "{all}");
        assert!(all.contains("mã hình hevc"), "{all}");
        assert!(all.contains("1080x1920 (dọc)"), "{all}");
        assert!(all.contains("không có tiếng"), "{all}");
        assert!(all.contains("bỏ chọn \"Ghép nhanh\""), "{all}");

        let res = real_run(&fix);
        assert_eq!(res.outcome, FixOutcome::Failed);
        assert!(run.ffmpeg_calls().is_empty(), "không được chạy ffmpeg");
        assert_eq!(entries(&d), ["doc.mp4", "ngang.mp4"]);
    }

    #[test]
    fn reencode_adds_silence_for_file_without_audio_and_supports_vertical_4k() {
        let d = TestDir::new("merge-silent");
        let (a, b) = (
            d.file("Tập 1.mp4", 1, b'x'),
            d.file("Tập 2 không tiếng.mov", 1, b'x'),
        );
        let (ja, jb) = (
            probe_json(&ProbeJson {
                width: 2160,
                height: 3840,
                ..ProbeJson::default()
            }),
            probe_json(&ProbeJson {
                codec: "hevc",
                audio: false,
                duration: 5.0,
                ..ProbeJson::default()
            }),
        );
        let jo = probe_json(&ProbeJson {
            width: 2160,
            height: 3840,
            duration: 15.0,
            fps: "60/1",
            ..ProbeJson::default()
        });
        let run = Arc::new(ScriptedRunner::new(FfmpegAct::Succeed, move |p| {
            let s = p.to_string_lossy();
            Some(if s.contains("pctool-dang-lam") {
                jo.clone()
            } else if s.contains("không tiếng") {
                jb.clone()
            } else {
                ja.clone()
            })
        }));
        let settings = EncodeSettings {
            resolution: Resolution::P2160,
            orientation: Orientation::Auto,
            frame_rate: FrameRate::F60,
        };
        let fix = VideoMergeFix::new(tools(), &[a, b], false, settings, run.clone()).unwrap();
        let mut lines = Vec::new();
        let res = FixExecutor::new(Arc::new(FakeRestorePoints::default())).run(
            &fix,
            FixOptions {
                dry_run: false,
                safe_mode: false,
                create_restore_point: true,
            },
            &mut |s| lines.push(s.to_string()),
            &CancelToken::new(),
        );
        assert_eq!(res.outcome, FixOutcome::Succeeded, "{}", res.message);
        assert!(
            lines
                .iter()
                .any(|l| l.contains("File 2 (Tập 2 không tiếng.mov) không có tiếng")),
            "{lines:?}"
        );
        let args = &run.ffmpeg_calls()[0];
        let filter = &args[args.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        assert!(filter.contains("scale=2160:3840"), "{filter}");
        assert!(filter.contains("fps=60/1"), "{filter}");
        assert!(
            filter.contains("anullsrc=r=48000:cl=stereo,atrim=duration=5"),
            "{filter}"
        );
        assert_eq!(
            entries(&d),
            ["Tập 1-ghep.mp4", "Tập 1.mp4", "Tập 2 không tiếng.mov"]
        );
    }

    #[test]
    fn wrong_total_duration_fails_and_output_is_removed() {
        // Ghép 2 file 10 giây mà ra 14,8 giây: phải báo lỗi (bản C# vẫn báo "Xong").
        let d = TestDir::new("merge-wrong");
        let (a, b) = (d.file("1.mp4", 1, b'x'), d.file("2.mp4", 1, b'x'));
        let run = runner(
            FfmpegAct::Succeed,
            ProbeJson::default(),
            ProbeJson {
                duration: 14.8,
                ..ProbeJson::default()
            },
        );
        let fix =
            VideoMergeFix::new(tools(), &[a, b], false, EncodeSettings::default(), run).unwrap();
        let res = real_run(&fix);
        assert_eq!(res.outcome, FixOutcome::Failed);
        assert!(res.message.contains("lệch 5.2 giây"), "{}", res.message);
        assert_eq!(entries(&d), ["1.mp4", "2.mp4"]);
    }

    #[test]
    fn output_without_audio_fails() {
        let d = TestDir::new("merge-noaudio-out");
        let (a, b) = (d.file("1.mp4", 1, b'x'), d.file("2.mp4", 1, b'x'));
        let run = runner(
            FfmpegAct::Succeed,
            ProbeJson::default(),
            ProbeJson {
                duration: 20.0,
                audio: false,
                ..ProbeJson::default()
            },
        );
        let fix =
            VideoMergeFix::new(tools(), &[a, b], false, EncodeSettings::default(), run).unwrap();
        let res = real_run(&fix);
        assert_eq!(res.outcome, FixOutcome::Failed);
        assert!(res.message.contains("không có tiếng"), "{}", res.message);
    }

    #[test]
    fn failure_and_cancel_remove_partial_and_list_files() {
        for act in [
            FfmpegAct::FailLeavingPartial,
            FfmpegAct::CancelLeavingPartial,
            FfmpegAct::SucceedWithoutFile,
        ] {
            let d = TestDir::new("merge-fail");
            let (a, b) = (d.file("1.mp4", 1, b'x'), d.file("2.mp4", 1, b'x'));
            let run = ok_runner(2);
            let run = Arc::new(ScriptedRunner::new(act, {
                let r = run.clone();
                move |p| (r.probe)(p)
            }));
            let fix = VideoMergeFix::new(
                tools(),
                &[a, b],
                true,
                EncodeSettings::default(),
                run.clone(),
            )
            .unwrap();
            let res = real_run(&fix);
            let expected = if act == FfmpegAct::CancelLeavingPartial {
                FixOutcome::Cancelled
            } else {
                FixOutcome::Failed
            };
            assert_eq!(res.outcome, expected, "{act:?}: {}", res.message);
            assert_eq!(entries(&d), ["1.mp4", "2.mp4"], "{act:?}");
            let args = &run.ffmpeg_calls()[0];
            let list = &args[args.iter().position(|x| x == "-i").unwrap() + 1];
            assert!(!Path::new(list).exists(), "{act:?}: file danh sách tạm còn");
        }
    }

    #[test]
    fn existing_output_name_is_never_overwritten() {
        let d = TestDir::new("merge-exists");
        let (a, b) = (d.file("1.mp4", 1, b'x'), d.file("2.mp4", 1, b'x'));
        let fix = VideoMergeFix::new(
            tools(),
            &[a, b],
            false,
            EncodeSettings::default(),
            ok_runner(2),
        )
        .unwrap();
        // Tên dự kiến bị chiếm SAU khi tạo cách sửa (ví dụ người dùng vừa chép file vào).
        let taken = d.file("1-ghep.mp4", 4, b'o');
        let res = real_run(&fix);
        assert_eq!(res.outcome, FixOutcome::Succeeded, "{}", res.message);
        assert_eq!(std::fs::read(&taken).unwrap(), b"oooo");
        assert_eq!(fix.created_path(), Some(d.join("1-ghep (2).mp4")));
    }

    #[test]
    fn timeout_grows_with_total_length() {
        let d = TestDir::new("merge-timeout");
        let (a, b) = (d.file("1.mp4", 1, b'x'), d.file("2.mp4", 1, b'x'));
        let long = ProbeJson {
            duration: 3600.0,
            ..ProbeJson::default()
        };
        let run = runner(
            FfmpegAct::Succeed,
            long.clone(),
            ProbeJson {
                duration: 7200.0,
                ..long
            },
        );
        let fix = VideoMergeFix::new(
            tools(),
            &[a, b],
            false,
            EncodeSettings::default(),
            run.clone(),
        )
        .unwrap();
        assert_eq!(real_run(&fix).outcome, FixOutcome::Succeeded);
        let t = run
            .calls()
            .into_iter()
            .find(|(p, _, _)| p == "ffmpeg-gia")
            .unwrap()
            .2;
        assert_eq!(t.as_secs(), 72_000);
    }
}
