//! Màn hình "Bác sĩ máy tính" (giai đoạn 1: chỉ QUÉT và GIẢI THÍCH, chưa có nút sửa).
//!
//! Quét chỉ đọc, chạy nền, Dừng được. Kết quả quét + câu trả lời AI giữ trong Rust theo mã;
//! giao diện chỉ gửi mã + tên model (kiểm tra bằng mẫu ký tự an toàn). AI chạy trên máy
//! (Ollama ở 127.0.0.1), app kiểm tra lại mọi câu trả lời (lõi `doctor::ai`).
//! Xuất báo cáo tạo file .txt MỚI (đã che dữ liệu riêng tư) qua hộp xác nhận + FixExecutor.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use pctool_core::doctor::ai::draft::request_draft;
use pctool_core::doctor::ai::ollama::{DEFAULT_MODEL, DEFAULT_NUM_CTX, is_valid_model};
use pctool_core::doctor::ai::{
    AiOutcome, AiStatus, LlmClient, OllamaClient, OllamaConfig, explain, release_vram,
};
use pctool_core::doctor::notebook::{Notebook, NotebookState};
use pctool_core::doctor::report;
use pctool_core::doctor::{Area, DoctorScan, DoctorScanner, NEEDS_ADMIN, SectionStatus};
use pctool_core::framework::{CancelToken, Error, Fix, FixResult, paths};
use serde::Serialize;

use super::findings::{FindingView, read_output, severity_code, views};
use super::fixes::{self, FixPreview};
use super::jobs::{EventSink, JobKind};
use super::notebook::{self, EntryForm};
use super::scans::{SCAN_EXPIRED, ScanData};
use super::video::{MakesFile, recorded};
use super::{AppState, lock};

pub const BAD_MODEL: &str = "Tên model không hợp lệ (ví dụ đúng: qwen3:14b).";

/// Những gì màn hình Bác sĩ cần từ máy. Bản thật: [`RealDoctor`]; test dùng bản giả.
pub trait DoctorServices: Send + Sync {
    fn scanner(&self) -> Arc<DoctorScanner>;
    /// Bộ nói chuyện với AI cho `model` (đã kiểm tra tên).
    fn llm(&self, model: &str) -> Result<Box<dyn LlmClient>, String>;
    /// File Sổ tay lỗi của bạn (trang Sổ tay ghi qua đây).
    fn notebook_store(&self) -> Notebook;
    fn notebook(&self) -> NotebookState {
        self.notebook_store().load()
    }
    /// Thư mục lưu báo cáo.
    fn report_dir(&self) -> PathBuf;
}

pub struct RealDoctor {
    scanner: Arc<DoctorScanner>,
}

impl RealDoctor {
    pub fn new() -> Self {
        Self {
            scanner: Arc::new(DoctorScanner::new()),
        }
    }
}

impl Default for RealDoctor {
    fn default() -> Self {
        Self::new()
    }
}

impl DoctorServices for RealDoctor {
    fn scanner(&self) -> Arc<DoctorScanner> {
        Arc::clone(&self.scanner)
    }
    fn llm(&self, model: &str) -> Result<Box<dyn LlmClient>, String> {
        let config = OllamaConfig {
            model: model.to_string(),
            ..OllamaConfig::default()
        };
        OllamaClient::new(config)
            .map(|c| Box::new(c) as Box<dyn LlmClient>)
            .map_err(|e| e.explain())
    }
    fn notebook_store(&self) -> Notebook {
        Notebook::open_default()
    }
    fn report_dir(&self) -> PathBuf {
        paths::report_dir()
    }
}

fn model_name(model: &str) -> Result<String, String> {
    let m = model.trim();
    if !is_valid_model(m) {
        return Err(BAD_MODEL.into());
    }
    Ok(m.to_string())
}

// ---------------------------------------------------------------- Mở màn hình

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorInfo {
    pub default_model: &'static str,
    /// Mục cần quyền Administrator (báo trước nếu chưa có quyền).
    pub needs_admin: Vec<&'static str>,
    pub areas: Vec<&'static str>,
}

pub fn info() -> DoctorInfo {
    DoctorInfo {
        default_model: DEFAULT_MODEL,
        needs_admin: NEEDS_ADMIN.to_vec(),
        areas: Area::ALL.iter().map(|a| a.label()).collect(),
    }
}

// ---------------------------------------------------------------- Quét

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SectionView {
    pub label: &'static str,
    /// `read`, `partial`, `unreadable`, `notRun`.
    pub state: &'static str,
    pub text: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceView {
    pub id: String,
    pub area: &'static str,
    pub source: String,
    pub code: String,
    pub severity: &'static str,
    pub severity_label: &'static str,
    pub count: u32,
    /// Giây Unix (giao diện tự đổi sang giờ máy).
    pub first_seen: Option<i64>,
    pub last_seen: Option<i64>,
    pub summary: String,
    pub sample: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanView {
    pub token: u64,
    pub is_admin: Option<bool>,
    pub cancelled: bool,
    pub sections: Vec<SectionView>,
    pub findings: Vec<FindingView>,
    pub evidence: Vec<EvidenceView>,
    pub dropped: usize,
}

fn scan_view(token: u64, s: &DoctorScan) -> ScanView {
    ScanView {
        token,
        is_admin: s.is_admin,
        cancelled: s.cancelled,
        sections: s
            .sections
            .iter()
            .map(|sec| SectionView {
                label: sec.area.label(),
                state: match sec.status {
                    SectionStatus::Read => "read",
                    SectionStatus::Partial(_) => "partial",
                    SectionStatus::Unreadable(_) => "unreadable",
                    SectionStatus::NotRun => "notRun",
                },
                text: sec.status_text(),
                notes: sec.notes.clone(),
            })
            .collect(),
        findings: views(&s.findings()),
        evidence: s
            .evidence
            .iter()
            .map(|e| EvidenceView {
                id: e.id.clone(),
                area: e.area.label(),
                source: e.source.clone(),
                code: e.code.clone(),
                severity: severity_code(e.severity),
                severity_label: e.severity.label(),
                count: e.count,
                first_seen: e.first_seen,
                last_seen: e.last_seen,
                summary: e.summary.clone(),
                sample: e.sample.clone(),
            })
            .collect(),
        dropped: s.dropped_evidence,
    }
}

/// Nút "Quét máy" (chỉ đọc). Bấm Dừng: vẫn trả kết quả dở (`cancelled = true`).
pub fn start_scan(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn DoctorServices>,
) -> Result<u64, String> {
    let scans = Arc::clone(&state.scans);
    let token = scans.reserve();
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Bác sĩ: quét máy",
        move |progress, cancel| {
            let scanner = svc.scanner();
            let scan = scanner.scan(
                &mut |p| {
                    let total = p.total.max(1);
                    progress(&format!(
                        "Đang quét: {} ({}/{}, {}%)",
                        p.check_name,
                        p.index + 1,
                        total,
                        (p.index * 100) / total
                    ));
                },
                cancel,
            );
            let view = scan_view(token, &scan);
            let msg = if scan.cancelled {
                "Đã dừng giữa chừng: kết quả chưa đầy đủ."
            } else {
                "Đã quét xong."
            };
            scans.put(
                token,
                ScanData::Doctor {
                    scan: Box::new(scan),
                    ai: None,
                },
            );
            read_output(Ok(view), msg)
        },
    )
}

fn stored(state: &AppState, token: u64) -> Result<(Box<DoctorScan>, Option<AiOutcome>), String> {
    match state.scans.get(token) {
        Some(ScanData::Doctor { scan, ai }) => Ok((scan, ai)),
        _ => Err(SCAN_EXPIRED.into()),
    }
}

// ---------------------------------------------------------------- AI

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OllamaView {
    pub version: String,
    pub has_model: bool,
    pub model: String,
}

/// Nút "Kiểm tra Ollama" (chỉ đọc).
pub fn start_check_ollama(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn DoctorServices>,
    model: &str,
) -> Result<u64, String> {
    let model = model_name(model)?;
    let client = svc.llm(&model)?;
    state
        .jobs
        .start(sink, JobKind::ReadOnly, move |progress, cancel| {
            progress("Đang hỏi Ollama trên máy này...");
            let r = client
                .status(cancel)
                .map(|s| OllamaView {
                    version: s.version,
                    has_model: s.has_model,
                    model,
                })
                .map_err(|e| Error::Other(e.explain()));
            read_output(r, "Đã kiểm tra Ollama.")
        })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotebookRefView {
    pub id: String,
    pub title: String,
    pub status: &'static str,
    pub kind: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionView {
    pub title: &'static str,
    pub what: &'static str,
    pub risk: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosisView {
    pub title: String,
    pub severity: &'static str,
    pub severity_label: &'static str,
    pub evidence: Vec<String>,
    pub cause: String,
    pub confidence: &'static str,
    pub remedy: String,
    pub more_checks: String,
    pub notebook: Vec<NotebookRefView>,
    pub label: String,
    /// Gợi ý hành động: CHỈ là chữ, chưa có nút sửa.
    pub actions: Vec<ActionView>,
    pub app_notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiView {
    /// `done`, `partial`, `unavailable`.
    pub status: &'static str,
    /// Lý do thiếu giải thích (nếu có).
    pub reason: String,
    pub diagnoses: Vec<DiagnosisView>,
    pub warnings: Vec<String>,
    pub unsent: Vec<String>,
}

fn ai_view(o: &AiOutcome) -> AiView {
    let (status, reason) = match &o.status {
        AiStatus::Done => ("done", String::new()),
        AiStatus::Partial(r) => ("partial", r.clone()),
        AiStatus::Unavailable(r) => ("unavailable", r.clone()),
    };
    AiView {
        status,
        reason,
        diagnoses: o
            .diagnoses
            .iter()
            .map(|d| DiagnosisView {
                title: d.title.clone(),
                severity: severity_code(d.severity),
                severity_label: d.severity.label(),
                evidence: d.evidence_ids.clone(),
                cause: d.cause.clone(),
                confidence: d.confidence.label(),
                remedy: d.remedy.clone(),
                more_checks: d.more_checks.clone(),
                notebook: d
                    .notebook
                    .iter()
                    .map(|n| NotebookRefView {
                        id: n.id.clone(),
                        title: n.title.clone(),
                        status: n.status.label(),
                        kind: n.kind.label(),
                    })
                    .collect(),
                label: d.label.clone(),
                actions: d
                    .actions
                    .iter()
                    .map(|a| ActionView {
                        title: a.title,
                        what: a.what,
                        risk: a.risk,
                    })
                    .collect(),
                app_notes: d.app_notes.clone(),
            })
            .collect(),
        warnings: o.warnings.clone(),
        unsent: o.unsent_evidence.clone(),
    }
}

/// Nút "Nhờ AI giải thích" (chỉ đọc máy; gửi bằng chứng đã che tới Ollama trên máy này).
/// Kết quả AI gắn vào cùng mã quét để báo cáo có cả phần giải thích.
pub fn start_explain(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn DoctorServices>,
    token: u64,
    model: &str,
) -> Result<u64, String> {
    let (scan, _) = stored(state, token)?;
    let model = model_name(model)?;
    let client = svc.llm(&model)?;
    let scans = Arc::clone(&state.scans);
    state
        .jobs
        .start(sink, JobKind::ReadOnly, move |progress, cancel| {
            progress("Đang đọc Sổ tay lỗi...");
            let notebook = svc.notebook();
            let outcome = explain(
                &scan,
                &notebook,
                client.as_ref(),
                DEFAULT_NUM_CTX as usize,
                &mut |i, n| {
                    progress(&format!(
                        "Đang hỏi AI phần {}/{} ({}%)...",
                        i + 1,
                        n.max(1),
                        i * 100 / n.max(1)
                    ))
                },
                cancel,
            );
            if cancel.is_cancelled() {
                return read_output::<AiView>(Err(Error::Cancelled), "");
            }
            let view = ai_view(&outcome);
            scans.put(
                token,
                ScanData::Doctor {
                    scan,
                    ai: Some(outcome),
                },
            );
            read_output(Ok(view), "AI đã trả lời, app đã kiểm tra lại.")
        })
}

/// Nút "AI soạn nháp mục sổ tay" cho một bằng chứng (chỉ đọc). Trả bản nháp để hiện trong form;
/// KHÔNG lưu gì: bạn xem, sửa, bấm Lưu thì mới ghi vào sổ.
pub fn start_draft_entry(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn DoctorServices>,
    token: u64,
    evidence_id: &str,
    model: &str,
) -> Result<u64, String> {
    let (scan, _) = stored(state, token)?;
    let ev = scan
        .evidence_by_id(evidence_id)
        .cloned()
        .ok_or_else(|| "Không có bằng chứng này trong lần quét.".to_string())?;
    let model = model_name(model)?;
    let client = svc.llm(&model)?;
    let today = notebook::today();
    state
        .jobs
        .start(sink, JobKind::ReadOnly, move |progress, cancel| {
            progress("Đang nhờ AI soạn nháp...");
            let r = request_draft(client.as_ref(), &ev, &scan.masker, &today, cancel);
            if cancel.is_cancelled() {
                return read_output::<EntryForm>(Err(Error::Cancelled), "");
            }
            match r {
                Ok(e) => read_output(
                    Ok(EntryForm::from_entry(&e)),
                    "AI đã soạn nháp. Hãy đọc, sửa rồi bấm Lưu.",
                ),
                Err(m) => read_output::<EntryForm>(Err(Error::Other(m)), ""),
            }
        })
}

/// Nút "Xả VRAM": bảo Ollama nhả model khỏi bộ nhớ card màn hình.
pub fn start_release_vram(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    svc: Arc<dyn DoctorServices>,
    model: &str,
) -> Result<u64, String> {
    let model = model_name(model)?;
    let client = svc.llm(&model)?;
    state
        .jobs
        .start(sink, JobKind::ReadOnly, move |progress, cancel| {
            progress("Đang yêu cầu Ollama nhả bộ nhớ...");
            match release_vram(client.as_ref(), cancel) {
                Ok(m) => FixResult::succeeded(m).into(),
                Err(e) => super::jobs::JobOutput::failed(e),
            }
        })
}

// ---------------------------------------------------------------- Báo cáo

/// Chữ báo cáo (đã che) cho nút "Sao chép báo cáo".
pub fn report_text(state: &AppState, token: u64) -> Result<String, String> {
    let (scan, ai) = stored(state, token)?;
    Ok(report::to_text(&scan, ai.as_ref()))
}

/// Lưu báo cáo ra file .txt MỚI trong thư mục báo cáo.
pub struct SaveReportFix {
    scan: Box<DoctorScan>,
    ai: Option<AiOutcome>,
    dir: PathBuf,
    created: Mutex<Option<PathBuf>>,
}

impl MakesFile for SaveReportFix {
    fn created(&self) -> Option<PathBuf> {
        lock(&self.created).clone()
    }
}

impl Fix for SaveReportFix {
    fn title(&self) -> &str {
        "Xuất báo cáo Bác sĩ máy tính"
    }
    fn actions(&self) -> Vec<String> {
        vec![
            format!(
                "Tạo file báo cáo MỚI (.txt) trong thư mục: {}",
                self.dir.display()
            ),
            if self.ai.is_some() {
                "Gồm kết quả quét và phần giải thích của AI".into()
            } else {
                "Gồm kết quả quét (chưa có phần giải thích của AI)".into()
            },
            "Tên người dùng, tên máy, IP, mã máy, mật khẩu, khóa đã được che tự động; nên đọc lại trước khi gửi người khác".into(),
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
        cancel.check()?;
        progress("Đang ghi báo cáo...");
        let p = report::save(&self.scan, self.ai.as_ref(), Some(&self.dir))
            .map_err(|e| Error::other(format!("Không ghi được báo cáo: {e}")))?;
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        *lock(&self.created) = Some(p);
        Ok(FixResult::succeeded(format!("Đã lưu báo cáo: {name}")))
    }
    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        Ok(lock(&self.created).as_ref().is_some_and(|p| p.is_file()))
    }
}

/// Nút "Xuất báo cáo".
pub fn preview_save_report(
    state: &AppState,
    svc: &dyn DoctorServices,
    token: u64,
) -> Result<FixPreview, String> {
    let (scan, ai) = stored(state, token)?;
    let fix = SaveReportFix {
        scan,
        ai,
        dir: svc.report_dir(),
        created: Mutex::new(None),
    };
    Ok(fixes::preview(state, recorded(state, fix)))
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use pctool_core::doctor::ai::{AiError, ChatRequest, OllamaStatus};
    use pctool_core::doctor::notebook::Notebook;
    use pctool_core::framework::SettingsService;
    use pctool_core::hardware::{HardwareReader, HardwareReport, VolumeInfo};
    use pctool_core::system::PowerShellOutput;

    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::test_support::{FakeRestorePoints, RecordingSink, TempDir};
    use crate::bridge::video::last_output_folder;

    const SYSTEM: &str = r#"{"admin":{"ok":true,"v":true},"names":{"user":"zen","machine":"DESKTOP-ZEN1"},
        "cpuLoad":{"ok":true,"v":12},"mem":{"ok":true,"v":{"free":524288,"total":8388608}},
        "temp":{"ok":false,"err":"Not supported"},
        "reliability":{"ok":true,"v":{"n":"Samsung SSD","temp":45,"wear":3,"readErr":0,"writeErr":0}},
        "devices":{"ok":true,"v":[{"n":"Intel Wi-Fi","cls":"Net","code":43}]},
        "startup":{"ok":true,"v":[]},
        "services":{"ok":true,"v":[]}}"#;

    const EVENTS: &str = r#"{"system":{"ok":true,"items":[
        {"log":"System","p":"Microsoft-Windows-Kernel-Power","id":41,"lv":1,"t":"2026-11-26T08:00:00.0000000Z","x":"159","m":"The system has rebooted without cleanly shutting down first. User zen on DESKTOP-ZEN1."}]},
      "application":{"ok":false,"err":"Access is denied"}}"#;

    const CRASHES: &str = r#"{"kernelPower":{"ok":true,"items":[]},
      "unexpected":{"ok":true,"items":[]},"bugcheck":{"ok":true,"items":[]},
      "appCrash":{"ok":true,"items":[]},"appHang":{"ok":true,"items":[]},
      "dumps":{"ok":true,"items":[]}}"#;

    struct FakeHardware;
    impl HardwareReader for FakeHardware {
        fn read(&self, _: &CancelToken) -> Result<HardwareReport, Error> {
            Ok(HardwareReport {
                volumes: vec![VolumeInfo::new(
                    "C:",
                    "",
                    100 * 1_073_741_824,
                    3 * 1_073_741_824,
                )],
                ..Default::default()
            })
        }
    }

    fn scanner(stop: Arc<AtomicBool>) -> DoctorScanner {
        DoctorScanner::with_parts(
            move |script: &str, cancel: &CancelToken| -> Result<PowerShellOutput, Error> {
                if stop.load(Ordering::SeqCst) {
                    cancel.cancel();
                    return Err(Error::Cancelled);
                }
                let output = if script.contains("Win32_PnPEntity") {
                    SYSTEM
                } else if script.contains("Read-Dumps") {
                    CRASHES
                } else {
                    EVENTS
                };
                Ok(PowerShellOutput {
                    exit_code: 0,
                    output: output.into(),
                    error: String::new(),
                    timed_out: false,
                })
            },
            FakeHardware,
            || 1_764_300_000,
        )
    }

    /// AI giả: trả lời dẫn một bằng chứng thật (E1) và một bằng chứng bịa (E99).
    struct FakeLlm {
        running: bool,
        chats: Arc<AtomicUsize>,
    }

    impl LlmClient for FakeLlm {
        fn chat(&self, req: &ChatRequest, _c: &CancelToken) -> Result<String, AiError> {
            if !self.running {
                return Err(AiError::NotRunning("tắt".into()));
            }
            self.chats.fetch_add(1, Ordering::SeqCst);
            if req.system.contains("NHÁP") {
                return Ok(r#"{"ten":"Máy tắt không sạch (của zen)","trieu_chung":"Tự khởi động lại","nguyen_nhan":["Nguồn yếu"],
                    "cach_kiem_tra":["Xem lại nguồn"],"cac_buoc_sua":["Thay nguồn"],"rui_ro":"thấp","hoan_tac":"không cần",
                    "tu_khoa":["kernel power"],"tham_khao":["http://bad.example"],"trang_thai":"da_hieu_qua","hanh_dong":["xoa_het"]}"#
                    .into());
            }
            Ok(r#"{"van_de":[{"tieu_de":"Máy tắt đột ngột","muc_do":"canh_bao","bang_chung":["E1","E99"],
                "nguyen_nhan":"Mất điện hoặc nguồn yếu","do_chac_chan":"vua","cach_xu_ly":"Kiểm tra nguồn",
                "can_kiem_tra_them":"Xem lại ổ cắm","muc_so_tay":[],"ma_hanh_dong":["xoa_het"]}]}"#
                .into())
        }
        fn unload(&self, _c: &CancelToken) -> Result<(), AiError> {
            Ok(())
        }
        fn status(&self, _c: &CancelToken) -> Result<OllamaStatus, AiError> {
            if self.running {
                Ok(OllamaStatus {
                    version: "0.9.0".into(),
                    has_model: true,
                })
            } else {
                Err(AiError::NotRunning("tắt".into()))
            }
        }
    }

    struct FakeDoctor {
        scanner: Arc<DoctorScanner>,
        stop: Arc<AtomicBool>,
        running: bool,
        chats: Arc<AtomicUsize>,
        dir: PathBuf,
    }

    impl FakeDoctor {
        fn new(dir: &Path, running: bool) -> Arc<Self> {
            let stop = Arc::new(AtomicBool::new(false));
            Arc::new(Self {
                scanner: Arc::new(scanner(Arc::clone(&stop))),
                stop,
                running,
                chats: Arc::new(AtomicUsize::new(0)),
                dir: dir.join("reports"),
            })
        }
    }

    impl DoctorServices for FakeDoctor {
        fn scanner(&self) -> Arc<DoctorScanner> {
            Arc::clone(&self.scanner)
        }
        fn llm(&self, _model: &str) -> Result<Box<dyn LlmClient>, String> {
            Ok(Box::new(FakeLlm {
                running: self.running,
                chats: Arc::clone(&self.chats),
            }))
        }
        fn notebook_store(&self) -> Notebook {
            Notebook::new(self.dir.join("so-tay.json"))
        }
        fn report_dir(&self) -> PathBuf {
            self.dir.clone()
        }
    }

    fn state(dir: &TempDir) -> AppState {
        AppState::new(
            Arc::new(SettingsService::open(dir.0.join("s.json"))),
            Arc::new(FakeRestorePoints::default()),
        )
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

    fn scan_token(st: &AppState, sink: &Arc<RecordingSink>, svc: &Arc<FakeDoctor>) -> u64 {
        let id = start_scan(st, sink.clone(), svc.clone()).unwrap();
        last(sink, id).2.unwrap()["token"].as_u64().unwrap()
    }

    #[test]
    fn scan_shows_sections_findings_and_masked_evidence() {
        let dir = TempDir::new("doc-scan");
        let st = state(&dir);
        let svc = FakeDoctor::new(&dir.0, true);
        let sink = RecordingSink::new();
        let id = start_scan(&st, sink.clone(), svc.clone()).unwrap();
        let events = sink.wait_done(id);
        assert!(
            events.iter().any(|e| matches!(
                e,
                JobEvent::Progress {
                    percent: Some(_),
                    ..
                }
            )),
            "có tiến độ theo %"
        );
        let (o, _, d) = last(&sink, id);
        assert_eq!(o, "succeeded");
        let d = d.unwrap();
        assert_eq!(d["cancelled"], false);
        assert_eq!(d["isAdmin"], true);
        assert_eq!(d["sections"].as_array().unwrap().len(), Area::ALL.len());
        assert!(
            d["sections"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["state"] == "partial"),
            "phần Application không đọc được thì ghi rõ"
        );
        let text = d.to_string();
        assert!(text.contains("Kernel-Power"));
        assert!(!text.contains("DESKTOP-ZEN1"), "tên máy đã che");
        assert!(!d["findings"].as_array().unwrap().is_empty());
        assert_eq!(info().default_model, DEFAULT_MODEL);
    }

    #[test]
    fn stop_keeps_partial_result() {
        let dir = TempDir::new("doc-stop");
        let st = state(&dir);
        let svc = FakeDoctor::new(&dir.0, true);
        svc.stop.store(true, Ordering::SeqCst);
        let sink = RecordingSink::new();
        let id = start_scan(&st, sink.clone(), svc.clone()).unwrap();
        let (_, m, d) = last(&sink, id);
        let d = d.unwrap();
        assert_eq!(d["cancelled"], true, "{m}");
        assert!(
            d["sections"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["state"] == "notRun")
        );
    }

    #[test]
    fn ai_answer_is_checked_and_bad_input_refused() {
        let dir = TempDir::new("doc-ai");
        let st = state(&dir);
        let svc = FakeDoctor::new(&dir.0, true);
        let sink = RecordingSink::new();
        let token = scan_token(&st, &sink, &svc);

        assert_eq!(
            start_explain(&st, sink.clone(), svc.clone(), token, "qwen3:14b; rm").unwrap_err(),
            BAD_MODEL
        );
        assert_eq!(
            start_explain(&st, sink.clone(), svc.clone(), token + 50, "qwen3:14b").unwrap_err(),
            SCAN_EXPIRED
        );

        let id = start_explain(&st, sink.clone(), svc.clone(), token, "qwen3:14b").unwrap();
        let (o, m, d) = last(&sink, id);
        assert_eq!(o, "succeeded", "{m}");
        let d = d.unwrap();
        assert_eq!(svc.chats.load(Ordering::SeqCst), 1);
        let diag = &d["diagnoses"][0];
        assert_eq!(diag["evidence"], serde_json::json!(["E1"]), "đã gỡ E99");
        assert!(diag["appNotes"].to_string().contains("E99"));
        assert!(
            diag["actions"].as_array().unwrap().is_empty(),
            "mã hành động lạ bị gỡ"
        );
        assert_eq!(diag["label"], "Gợi ý chưa kiểm chứng");

        // Báo cáo có cả phần AI, không lộ tên máy.
        let text = report_text(&st, token).unwrap();
        assert!(text.contains("Máy tắt đột ngột"));
        assert!(!text.contains("DESKTOP-ZEN1"));

        let id = start_check_ollama(&st, sink.clone(), svc.clone(), "qwen3:14b").unwrap();
        assert_eq!(last(&sink, id).2.unwrap()["hasModel"], true);
        let id = start_release_vram(&st, sink.clone(), svc.clone(), "qwen3:14b").unwrap();
        assert_eq!(last(&sink, id).0, "succeeded");
    }

    #[test]
    fn ai_draft_fills_form_but_saves_nothing() {
        let dir = TempDir::new("doc-draft");
        let st = state(&dir);
        let svc = FakeDoctor::new(&dir.0, true);
        let sink = RecordingSink::new();
        let token = scan_token(&st, &sink, &svc);
        let before = svc.notebook().entries.len();

        let bad = |t: u64, e: &str, m: &str| {
            start_draft_entry(&st, sink.clone(), svc.clone(), t, e, m).unwrap_err()
        };
        assert_eq!(bad(token, "E1", "x y"), BAD_MODEL);
        assert_eq!(bad(token + 50, "E1", "qwen3:14b"), SCAN_EXPIRED);
        assert!(bad(token, "E99", "qwen3:14b").contains("bằng chứng"));

        let id =
            start_draft_entry(&st, sink.clone(), svc.clone(), token, "E1", "qwen3:14b").unwrap();
        let (o, m, d) = last(&sink, id);
        assert_eq!(o, "succeeded", "{m}");
        let d = d.unwrap();
        assert_eq!(d["status"], "draft");
        assert_eq!(d["source"], "Microsoft-Windows-Kernel-Power");
        assert_eq!(d["codes"], serde_json::json!(["41"]));
        assert!(
            d["references"].as_array().unwrap().is_empty(),
            "link http bị bỏ"
        );
        assert!(d.get("actions").is_none(), "form không có hành động sửa");
        assert!(!d.to_string().contains("zen)"), "tên người dùng đã che");
        assert_eq!(svc.notebook().entries.len(), before, "chưa lưu gì");
        assert!(!svc.dir.join("so-tay.json").exists());
    }

    #[test]
    fn ollama_not_running_keeps_scan_result() {
        let dir = TempDir::new("doc-noai");
        let st = state(&dir);
        let svc = FakeDoctor::new(&dir.0, false);
        let sink = RecordingSink::new();
        let token = scan_token(&st, &sink, &svc);
        let id = start_explain(&st, sink.clone(), svc.clone(), token, "qwen3:14b").unwrap();
        let d = last(&sink, id).2.unwrap();
        assert_eq!(d["status"], "unavailable");
        assert!(d["reason"].as_str().unwrap().contains("Ollama"));
        assert!(report_text(&st, token).unwrap().contains("Kernel-Power"));
        let id = start_check_ollama(&st, sink.clone(), svc.clone(), "qwen3:14b").unwrap();
        assert_eq!(last(&sink, id).0, "failed");
    }

    #[test]
    fn save_report_dry_run_safe_mode_and_real() {
        let dir = TempDir::new("doc-report");
        let st = state(&dir);
        let svc = FakeDoctor::new(&dir.0, true);
        let sink = RecordingSink::new();
        let token = scan_token(&st, &sink, &svc);
        std::fs::create_dir_all(&svc.dir).unwrap();
        let count = || std::fs::read_dir(&svc.dir).unwrap().count();

        assert!(preview_save_report(&st, svc.as_ref(), token + 50).is_err());
        let p = preview_save_report(&st, svc.as_ref(), token).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, true).unwrap();
        assert_eq!(last(&sink, id).0, "simulated");
        assert_eq!(count(), 0, "chạy thử không tạo file");

        st.settings.set_safe_mode(true);
        let p = preview_save_report(&st, svc.as_ref(), token).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        assert_eq!(last(&sink, id).0, "blocked");
        assert_eq!(count(), 0);

        st.settings.set_safe_mode(false);
        let p = preview_save_report(&st, svc.as_ref(), token).unwrap();
        let id = fixes::confirm(&st, sink.clone(), p.token, false).unwrap();
        let (o, m, _) = last(&sink, id);
        assert_eq!(o, "succeeded", "{m}");
        assert_eq!(count(), 1);
        let file = std::fs::read_dir(&svc.dir)
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        let text = std::fs::read_to_string(file.path()).unwrap();
        assert!(!text.contains("DESKTOP-ZEN1"));
        assert_eq!(last_output_folder(&st).unwrap(), svc.dir);
    }
}
