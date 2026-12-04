//! Ô "Tình trạng nhanh" ở Trang chủ: CHỈ ĐỌC. Mỗi dòng đọc riêng; dòng nào lỗi thì ghi
//! "không đọc được", không làm hỏng các dòng khác.

use std::sync::Arc;

use pctool_core::defender::DefenderControl;
use pctool_core::doctor::ai::ollama::DEFAULT_MODEL;
use pctool_core::framework::{CancelToken, Error};
use pctool_core::hardware::{HardwareReader, format_bytes};
use pctool_core::ocr::pdfium::LibraryStatus;
use serde::Serialize;

use super::AppState;
use super::doctor::DoctorServices;
use super::findings::read_output;
use super::jobs::{EventSink, JobKind};
use super::ocr::OcrServices;
use super::video::VideoServices;

/// Các nguồn đọc (bản thật nằm trong `window.rs`, test dùng bản giả).
#[derive(Clone)]
pub struct Sources {
    pub hardware: Arc<dyn HardwareReader>,
    pub defender: Arc<dyn DefenderControl>,
    pub video: Arc<dyn VideoServices>,
    pub ocr: Arc<dyn OcrServices>,
    pub doctor: Arc<dyn DoctorServices>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewItem {
    pub label: &'static str,
    /// `ok`, `warn`, `info`, `unknown`.
    pub level: &'static str,
    pub text: String,
    /// Màn hình liên quan (bấm vào dòng thì mở).
    pub page: &'static str,
}

fn item(
    label: &'static str,
    level: &'static str,
    text: impl Into<String>,
    page: &'static str,
) -> OverviewItem {
    OverviewItem {
        label,
        level,
        text: text.into(),
        page,
    }
}

fn defender_item(svc: &dyn DefenderControl, now: i64, cancel: &CancelToken) -> OverviewItem {
    let label = "Windows Defender";
    let st = match svc.status(cancel) {
        Ok(s) => s,
        Err(_) => return item(label, "unknown", "Không đọc được trạng thái.", "defender"),
    };
    let timer = svc.load_timer().is_some_and(|t| now < t.re_enable_at);
    match (st.service_enabled, st.real_time_enabled) {
        (Some(false), _) => item(
            label,
            "info",
            "Không hoạt động (máy có thể đang dùng phần mềm diệt virus khác).",
            "defender",
        ),
        (_, Some(true)) => item(label, "ok", "Đang bật bảo vệ thời gian thực.", "defender"),
        (_, Some(false)) if timer => item(
            label,
            "warn",
            "Đang tắt tạm, đã hẹn giờ tự bật lại.",
            "defender",
        ),
        (_, Some(false)) => item(label, "warn", "Bảo vệ thời gian thực đang TẮT.", "defender"),
        _ => item(label, "unknown", "Không đọc được trạng thái.", "defender"),
    }
}

fn disk_item(hw: &dyn HardwareReader, cancel: &CancelToken) -> OverviewItem {
    let label = "Ổ C";
    let report = match hw.read(cancel) {
        Ok(r) => r,
        Err(_) => return item(label, "unknown", "Không đọc được dung lượng.", "cleanup"),
    };
    let Some(v) = report
        .volumes
        .iter()
        .find(|v| v.letter.eq_ignore_ascii_case("C:") && v.size_bytes > 0)
    else {
        return item(label, "unknown", "Không thấy ổ C.", "cleanup");
    };
    let pct = v.free_percent();
    let text = format!(
        "Còn trống {} / {} ({}%).",
        format_bytes(v.free_bytes),
        format_bytes(v.size_bytes),
        pct.round() as i64
    );
    let level = if pct < 10.0 { "warn" } else { "ok" };
    item(label, level, text, "cleanup")
}

fn tools_items(s: &Sources) -> Vec<OverviewItem> {
    let ffmpeg = match s.video.tools() {
        Some(_) => item("FFmpeg (video)", "ok", "Đã cài.", "video"),
        None => item(
            "FFmpeg (video)",
            "info",
            "Chưa cài (chỉ cần khi cắt / ghép video).",
            "video",
        ),
    };
    let tesseract = match s.ocr.tesseract() {
        Some(_) => item("Tesseract (đọc chữ)", "ok", "Đã cài.", "pdf"),
        None => item(
            "Tesseract (đọc chữ)",
            "info",
            "Chưa cài (chỉ cần khi đọc chữ từ ảnh / PDF scan).",
            "pdf",
        ),
    };
    let pdfium = match s.ocr.pdfium() {
        LibraryStatus::Ready(_) => item("Thư viện đọc PDF", "ok", "Đã có.", "pdf"),
        LibraryStatus::WrongHash(_) => item(
            "Thư viện đọc PDF",
            "warn",
            "Có nhưng SAI MÃ kiểm tra, không dùng. Hãy tải lại.",
            "pdf",
        ),
        LibraryStatus::Missing => item(
            "Thư viện đọc PDF",
            "info",
            "Chưa có (cần khi đọc chữ PDF).",
            "pdf",
        ),
    };
    vec![ffmpeg, tesseract, pdfium]
}

fn ollama_item(svc: &dyn DoctorServices, cancel: &CancelToken) -> OverviewItem {
    let label = "Ollama (AI trên máy)";
    let client = match svc.llm(DEFAULT_MODEL) {
        Ok(c) => c,
        Err(e) => return item(label, "unknown", e, "doctor"),
    };
    match client.status(cancel) {
        Ok(s) if s.has_model => item(
            label,
            "ok",
            format!("Đang chạy, có model {DEFAULT_MODEL}."),
            "doctor",
        ),
        Ok(_) => item(
            label,
            "info",
            format!("Đang chạy nhưng chưa có model {DEFAULT_MODEL}."),
            "doctor",
        ),
        Err(_) => item(
            label,
            "info",
            "Chưa chạy (không bắt buộc; Bác sĩ máy tính vẫn quét được).",
            "doctor",
        ),
    }
}

/// Đọc cả ô Tổng quan. Không bao giờ lỗi cả ô: dòng nào lỗi thì ghi riêng dòng đó.
pub fn read(
    s: &Sources,
    safe_mode: bool,
    now: i64,
    progress: &mut dyn FnMut(&str),
    cancel: &CancelToken,
) -> Result<Vec<OverviewItem>, Error> {
    let mut out = vec![if safe_mode {
        item(
            "Chế độ an toàn",
            "info",
            "Đang BẬT: app chỉ xem, không sửa gì.",
            "settings",
        )
    } else {
        item("Chế độ an toàn", "info", "Đang tắt.", "settings")
    }];
    progress("Đang đọc Defender...");
    out.push(defender_item(s.defender.as_ref(), now, cancel));
    cancel.check()?;
    progress("Đang đọc dung lượng ổ C...");
    out.push(disk_item(s.hardware.as_ref(), cancel));
    cancel.check()?;
    out.extend(tools_items(s));
    progress("Đang hỏi Ollama...");
    out.push(ollama_item(s.doctor.as_ref(), cancel));
    cancel.check()?;
    Ok(out)
}

/// Mở Trang chủ / bấm "Đọc lại".
pub fn start(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    sources: Sources,
    now: fn() -> i64,
) -> Result<u64, String> {
    let safe_mode = state.settings.safe_mode();
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Tình trạng máy",
        move |progress, cancel| {
            read_output(
                read(&sources, safe_mode, now(), progress, cancel),
                "Đã đọc tình trạng nhanh.",
            )
        },
    )
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use pctool_core::defender::{DefenderOpResult, DefenderStatus, DefenderTimerState};
    use pctool_core::doctor::DoctorScanner;
    use pctool_core::doctor::ai::{AiError, ChatRequest, LlmClient, OllamaStatus};
    use pctool_core::doctor::notebook::Notebook;
    use pctool_core::framework::Fix;
    use pctool_core::hardware::{HardwareReport, VolumeInfo};
    use pctool_core::ocr::{OcrReport, ReadOptions};
    use pctool_core::system::ProcessRunner;
    use pctool_core::video::FfmpegTools;

    use super::*;

    struct Hw(bool);
    impl HardwareReader for Hw {
        fn read(&self, _: &CancelToken) -> Result<HardwareReport, Error> {
            if !self.0 {
                return Err(Error::other("WMI lỗi"));
            }
            Ok(HardwareReport {
                volumes: vec![VolumeInfo::new(
                    "C:",
                    "",
                    100 * 1_073_741_824,
                    5 * 1_073_741_824,
                )],
                ..Default::default()
            })
        }
    }

    struct Def(Option<bool>);
    impl DefenderControl for Def {
        fn status(&self, _: &CancelToken) -> Result<DefenderStatus, Error> {
            Ok(DefenderStatus::new(self.0, None, Some(true)))
        }
        fn load_timer(&self) -> Option<DefenderTimerState> {
            None
        }
        fn disable_with_timer(
            &self,
            _: i32,
            _: i64,
            _: &CancelToken,
        ) -> Result<DefenderOpResult, Error> {
            unreachable!("Tổng quan chỉ đọc")
        }
        fn enable(&self, _: &CancelToken) -> Result<DefenderOpResult, Error> {
            unreachable!("Tổng quan chỉ đọc")
        }
    }

    struct Video;
    impl VideoServices for Video {
        fn tools(&self) -> Option<FfmpegTools> {
            None
        }
        fn runner(&self) -> Arc<dyn ProcessRunner> {
            unreachable!()
        }
        fn install_fix(&self) -> Result<Box<dyn Fix>, String> {
            unreachable!()
        }
        fn open_url(&self, _: &str) -> Result<(), String> {
            unreachable!()
        }
    }

    struct Ocr;
    impl OcrServices for Ocr {
        fn tesseract(&self) -> Option<PathBuf> {
            Some(PathBuf::from("t.exe"))
        }
        fn has_data(&self, _: &Path, _: &str) -> bool {
            true
        }
        fn pdfium(&self) -> LibraryStatus {
            LibraryStatus::WrongHash(PathBuf::from("pdfium.dll"))
        }
        fn install_tesseract_fix(&self) -> Result<Box<dyn Fix>, String> {
            unreachable!()
        }
        fn data_fix(&self, _: &Path) -> Result<Box<dyn Fix>, String> {
            unreachable!()
        }
        fn pdfium_fix(&self) -> Box<dyn Fix> {
            unreachable!()
        }
        fn read(
            &self,
            _: &Path,
            _: &ReadOptions,
            _: &CancelToken,
            _: &mut dyn FnMut(&str),
        ) -> Result<OcrReport, Error> {
            unreachable!()
        }
        fn reocr(
            &self,
            _: &Path,
            _: &mut OcrReport,
            _: &[usize],
            _: &ReadOptions,
            _: &CancelToken,
            _: &mut dyn FnMut(&str),
        ) -> Result<(), Error> {
            unreachable!()
        }
    }

    struct NoOllama;
    impl LlmClient for NoOllama {
        fn chat(&self, _: &ChatRequest, _: &CancelToken) -> Result<String, AiError> {
            unreachable!("Tổng quan không hỏi AI")
        }
        fn unload(&self, _: &CancelToken) -> Result<(), AiError> {
            unreachable!()
        }
        fn status(&self, _: &CancelToken) -> Result<OllamaStatus, AiError> {
            Err(AiError::NotRunning("tắt".into()))
        }
    }

    struct Doc;
    impl DoctorServices for Doc {
        fn scanner(&self) -> Arc<DoctorScanner> {
            unreachable!()
        }
        fn llm(&self, _: &str) -> Result<Box<dyn LlmClient>, String> {
            Ok(Box::new(NoOllama))
        }
        fn notebook_store(&self) -> Notebook {
            unreachable!()
        }
        fn report_dir(&self) -> PathBuf {
            unreachable!()
        }
    }

    fn sources(hw_ok: bool, rt: Option<bool>) -> Sources {
        Sources {
            hardware: Arc::new(Hw(hw_ok)),
            defender: Arc::new(Def(rt)),
            video: Arc::new(Video),
            ocr: Arc::new(Ocr),
            doctor: Arc::new(Doc),
        }
    }

    fn find<'a>(list: &'a [OverviewItem], label: &str) -> &'a OverviewItem {
        list.iter().find(|i| i.label == label).unwrap()
    }

    #[test]
    fn each_line_is_read_on_its_own() {
        let c = CancelToken::new();
        let list = read(&sources(true, Some(false)), true, 0, &mut |_| {}, &c).unwrap();
        assert_eq!(list.len(), 7);
        assert!(find(&list, "Chế độ an toàn").text.contains("BẬT"));
        assert_eq!(find(&list, "Windows Defender").level, "warn");
        let disk = find(&list, "Ổ C");
        assert_eq!(disk.level, "warn", "còn 5% là ít");
        assert!(disk.text.contains("5%"));
        assert_eq!(find(&list, "FFmpeg (video)").level, "info");
        assert_eq!(find(&list, "Tesseract (đọc chữ)").level, "ok");
        assert_eq!(find(&list, "Thư viện đọc PDF").level, "warn");
        assert_eq!(find(&list, "Ollama (AI trên máy)").level, "info");

        // WMI lỗi, Defender không rõ: chỉ dòng đó ghi "không đọc được".
        let list = read(&sources(false, None), false, 0, &mut |_| {}, &c).unwrap();
        assert_eq!(find(&list, "Ổ C").level, "unknown");
        assert_eq!(find(&list, "Windows Defender").level, "unknown");
        assert_eq!(find(&list, "Tesseract (đọc chữ)").level, "ok");
    }
}
