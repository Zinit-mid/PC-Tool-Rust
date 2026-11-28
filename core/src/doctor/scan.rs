//! Quét máy cho Bác sĩ máy tính. CHỈ ĐỌC. Mục nào không đọc được thì ghi rõ lý do,
//! không coi là bình thường. AI không tham gia bước này.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use super::evidence::{
    Area, Evidence, RawEvent, Section, SectionStatus, finalize, group_events, squash_whitespace,
    truncate_chars,
};
use super::mask::Masker;
use super::scripts;
use crate::framework::{CancelToken, Error, Finding, ScanProgress, Severity, logger};
use crate::hardware::{self, HardwareReader, HardwareReport, WmiHardwareReader, parse_iso8601};
use crate::system::{PowerShellRunner, ScriptRunner};

/// Các phần cần quyền Admin; báo trước cho người dùng khi app chưa có quyền.
pub const NEEDS_ADMIN: &[&str] = &[
    "Bộ đếm lỗi và nhiệt độ ổ đĩa",
    "Nhiệt độ (cảm biến ACPI)",
    "Danh sách file minidump (màn hình xanh)",
];

/// Kết quả một lần quét.
#[derive(Debug, Clone, PartialEq)]
pub struct DoctorScan {
    pub sections: Vec<Section>,
    pub evidence: Vec<Evidence>,
    /// Số bằng chứng bị bỏ vì quá nhiều (đã giữ những cái nặng nhất).
    pub dropped_evidence: usize,
    /// `None` nếu không biết.
    pub is_admin: Option<bool>,
    pub scanned_at: i64,
    /// Người dùng bấm Dừng giữa chừng: các phần chưa quét có trạng thái `NotRun`.
    pub cancelled: bool,
    pub masker: Masker,
}

impl DoctorScan {
    pub fn section(&self, area: Area) -> Option<&Section> {
        self.sections.iter().find(|s| s.area == area)
    }

    pub fn evidence_by_id(&self, id: &str) -> Option<&Evidence> {
        self.evidence.iter().find(|e| e.id == id)
    }

    /// Danh sách vấn đề theo quy tắc cố định (không cần AI), dùng khi Ollama chưa chạy.
    /// Phần không đọc được cũng thành một mục "Thông tin" để người dùng biết kết quả chưa đầy đủ.
    pub fn findings(&self) -> Vec<Finding> {
        let mut list: Vec<Finding> = self
            .evidence
            .iter()
            .map(|e| {
                let times = if e.count > 1 {
                    format!(" ({} lần)", e.count)
                } else {
                    String::new()
                };
                let mut f = Finding::new(
                    format!("doctor.{}", e.id),
                    format!("{}{times}", e.summary),
                    format!("Bằng chứng {}: nguồn {}, mã {}.", e.id, e.source, e.code),
                    e.severity,
                );
                f.technical_detail = Some(e.sample.clone()).filter(|s| !s.is_empty());
                f
            })
            .collect();
        for s in &self.sections {
            if matches!(s.status, SectionStatus::Read) {
                continue;
            }
            list.push(Finding::new(
                format!("doctor.section.{}", s.area.key()),
                format!("{}: {}", s.area.label(), s.status_text()),
                "Phần này chưa đọc được đầy đủ, KHÔNG có nghĩa là bình thường.",
                Severity::Info,
            ));
        }
        list.sort_by_key(|f| std::cmp::Reverse(f.severity));
        list
    }
}

pub struct DoctorScanner {
    run: Arc<dyn ScriptRunner>,
    hardware: Box<dyn HardwareReader>,
    now: Box<dyn Fn() -> i64 + Send + Sync>,
}

/// Mỗi đoạn quét tối đa 2 phút.
pub const SCRIPT_TIMEOUT: Duration = Duration::from_secs(120);

impl Default for DoctorScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl DoctorScanner {
    /// Bộ quét thật: PowerShell + module Phần cứng.
    pub fn new() -> Self {
        Self {
            run: Arc::new(PowerShellRunner::new(SCRIPT_TIMEOUT)),
            hardware: Box::new(WmiHardwareReader::new()),
            now: Box::new(hardware::unix_now),
        }
    }

    /// Dùng cho kiểm thử.
    pub fn with_parts(
        run: impl ScriptRunner + 'static,
        hardware: impl HardwareReader + 'static,
        now: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            run: Arc::new(run),
            hardware: Box::new(hardware),
            now: Box::new(now),
        }
    }

    /// Quét toàn bộ. Không bao giờ trả lỗi: phần nào lỗi thì ghi vào trạng thái phần đó;
    /// bấm Dừng thì trả kết quả dở với `cancelled = true`.
    pub fn scan(&self, progress: &mut dyn FnMut(ScanProgress), cancel: &CancelToken) -> DoctorScan {
        let now = (self.now)();
        let mut sections: Vec<Section> = Area::ALL
            .iter()
            .map(|&area| Section {
                area,
                status: SectionStatus::NotRun,
                notes: Vec::new(),
            })
            .collect();
        let mut evidence = Vec::new();
        let mut raw = Vec::new();
        let mut is_admin = None;
        let mut masker = env_masker(&[], &[]);
        let mut cancelled = false;

        let steps = [
            "Thông tin hệ thống, driver, dịch vụ",
            "Phần cứng và ổ đĩa",
            "Event Viewer",
            "App bị sập, màn hình xanh",
        ];
        for (i, name) in steps.iter().enumerate() {
            if cancel.is_cancelled() {
                cancelled = true;
                break;
            }
            progress(ScanProgress {
                index: i,
                total: steps.len(),
                check_name: (*name).to_string(),
            });
            logger::info(&format!("Bác sĩ máy tính đang quét: {name}"));
            let result = match i {
                0 => self.step_system(
                    &mut sections,
                    &mut evidence,
                    &mut is_admin,
                    &mut masker,
                    cancel,
                ),
                1 => self.step_hardware(&mut sections, &mut evidence, now, &masker, cancel),
                2 => self.step_events(&mut sections, &mut raw, cancel),
                _ => self.step_crashes(&mut sections, &mut raw, &mut evidence, &masker, cancel),
            };
            if let Err(Error::Cancelled) = result {
                cancelled = true;
                break;
            }
        }

        evidence.extend(group_events(&raw, Area::Events, &masker));
        // Không đọc được quyền Admin → mặc định coi là thiếu để báo trước.
        if is_admin == Some(false) {
            for s in sections
                .iter_mut()
                .filter(|s| matches!(s.area, Area::Disks | Area::Performance | Area::Crashes))
            {
                s.notes.push(
                    "App đang chạy KHÔNG có quyền Admin nên một số phần có thể thiếu.".into(),
                );
            }
        }
        let dropped_evidence = finalize(&mut evidence);
        DoctorScan {
            sections,
            evidence,
            dropped_evidence,
            is_admin,
            scanned_at: now,
            cancelled,
            masker,
        }
    }

    fn run_json(&self, script: &str, cancel: &CancelToken) -> Result<Value, Error> {
        let out = self.run.run(script, cancel)?;
        if out.timed_out {
            return Err(Error::other("Quét quá thời gian cho phép."));
        }
        let text = out.output.trim();
        if text.is_empty() {
            let reason = match out.error.trim() {
                "" => "PowerShell không trả về dữ liệu.".to_string(),
                e => truncate_chars(&squash_whitespace(e), 200),
            };
            return Err(Error::other(reason));
        }
        serde_json::from_str(text).map_err(|_| Error::other("Dữ liệu quét không đúng định dạng."))
    }

    fn step_system(
        &self,
        sections: &mut [Section],
        evidence: &mut Vec<Evidence>,
        is_admin: &mut Option<bool>,
        masker: &mut Masker,
        cancel: &CancelToken,
    ) -> Result<(), Error> {
        let root = match self.run_json(scripts::SYSTEM, cancel) {
            Ok(v) => v,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => {
                for a in [Area::Drivers, Area::Startup, Area::Services] {
                    set(sections, a, SectionStatus::Unreadable(e.to_string()));
                }
                set(
                    sections,
                    Area::Performance,
                    SectionStatus::Partial(vec![format!("Mức dùng CPU/RAM, nhiệt độ: {e}")]),
                );
                set(
                    sections,
                    Area::Disks,
                    SectionStatus::Partial(vec![format!("Bộ đếm lỗi ổ: {e}")]),
                );
                return Ok(());
            }
        };
        let names = &root["names"];
        *masker = env_masker(
            &[text(names, "user").as_str()],
            &[text(names, "machine").as_str()],
        );

        if let Ok(v) = part(&root, "admin") {
            *is_admin = v.as_bool();
        }

        // Thông tin cho phần CPU/RAM (phần cứng đọc ở bước sau sẽ bổ sung).
        let mut perf_missing = Vec::new();
        let perf = section_mut(sections, Area::Performance);
        match part(&root, "cpuLoad") {
            Ok(v) if v.is_number() => perf.notes.push(format!(
                "CPU đang dùng khoảng {}%.",
                v.as_f64().unwrap_or(0.0).round()
            )),
            Ok(_) => perf_missing.push("Mức dùng CPU: Windows không trả số liệu".to_string()),
            Err(e) => perf_missing.push(format!("Mức dùng CPU: {e}")),
        }
        match part(&root, "mem") {
            Ok(v) => {
                let (free, total) = (num(v, "free"), num(v, "total"));
                if total > 0.0 {
                    let pct = free / total * 100.0;
                    perf.notes.push(format!(
                        "RAM còn trống {} / {} ({}%).",
                        hardware::format_bytes((free * 1024.0) as i64),
                        hardware::format_bytes((total * 1024.0) as i64),
                        pct.round()
                    ));
                    if pct < 10.0 {
                        evidence.push(app_evidence(
                            Area::Performance,
                            "PCTool.Performance",
                            "ram.low",
                            Severity::Warning,
                            format!("RAM gần hết lúc quét (còn {}%)", pct.round()),
                            String::new(),
                        ));
                    }
                } else {
                    perf_missing.push("RAM: Windows không trả số liệu".into());
                }
            }
            Err(e) => perf_missing.push(format!("RAM: {e}")),
        }
        match part(&root, "temp") {
            Ok(v) => {
                let temps: Vec<f64> = list(v)
                    .iter()
                    .filter_map(|t| t.as_f64())
                    .filter(|t| *t > 0.0)
                    .map(|t| t / 10.0 - 273.15)
                    .collect();
                match temps
                    .iter()
                    .cloned()
                    .fold(None, |m: Option<f64>, t| Some(m.map_or(t, |m| m.max(t))))
                {
                    Some(t) => {
                        perf.notes.push(format!("Nhiệt độ vùng ACPI cao nhất: {}°C (có thể không phải nhiệt độ CPU thật).", t.round()));
                        if t >= 85.0 {
                            evidence.push(app_evidence(
                                Area::Performance,
                                "PCTool.Performance",
                                "temp.high",
                                if t >= 95.0 {
                                    Severity::Critical
                                } else {
                                    Severity::Warning
                                },
                                format!("Nhiệt độ cao: {}°C", t.round()),
                                String::new(),
                            ));
                        }
                    }
                    None => perf_missing.push("Nhiệt độ: máy không có cảm biến đọc được".into()),
                }
            }
            Err(e) => perf_missing.push(format!(
                "Nhiệt độ: không đọc được ({})",
                truncate_chars(&e, 120)
            )),
        }
        // Lưu tạm vào notes; bước phần cứng sẽ quyết định trạng thái cuối.
        perf.status = if perf_missing.is_empty() {
            SectionStatus::Read
        } else {
            SectionStatus::Partial(perf_missing)
        };

        // Bộ đếm lỗi ổ (cần Admin).
        let disks = section_mut(sections, Area::Disks);
        match part(&root, "reliability") {
            Ok(v) => {
                let items = list(v);
                let mut any_value = false;
                for d in items {
                    let name = text(d, "n");
                    let (temp, wear, re, we) = (
                        opt_num(d, "temp"),
                        opt_num(d, "wear"),
                        opt_num(d, "readErr"),
                        opt_num(d, "writeErr"),
                    );
                    if temp.is_some() || wear.is_some() || re.is_some() || we.is_some() {
                        any_value = true;
                    }
                    let errors = re.unwrap_or(0.0) + we.unwrap_or(0.0);
                    if errors > 0.0 {
                        evidence.push(app_evidence(
                            Area::Disks,
                            "PCTool.Disk",
                            "disk.io-errors",
                            Severity::Critical,
                            format!("Ổ {name} có {errors} lỗi đọc/ghi không sửa được"),
                            String::new(),
                        ));
                    }
                    if let Some(t) = temp.filter(|t| *t >= 70.0) {
                        evidence.push(app_evidence(
                            Area::Disks,
                            "PCTool.Disk",
                            "disk.hot",
                            Severity::Warning,
                            format!("Ổ {name} đang nóng ({t}°C)"),
                            String::new(),
                        ));
                    }
                    if let Some(w) = wear.filter(|w| *w >= 90.0) {
                        evidence.push(app_evidence(
                            Area::Disks,
                            "PCTool.Disk",
                            "disk.worn",
                            Severity::Warning,
                            format!("Ổ {name} đã dùng {w}% tuổi thọ"),
                            String::new(),
                        ));
                    }
                }
                disks.status = if any_value {
                    SectionStatus::Read
                } else {
                    SectionStatus::Partial(vec!["Bộ đếm lỗi ổ: Windows không trả số liệu (cần quyền Admin hoặc ổ không hỗ trợ)".into()])
                };
            }
            Err(e) => {
                disks.status = SectionStatus::Partial(vec![format!(
                    "Bộ đếm lỗi ổ: {}",
                    truncate_chars(&e, 120)
                )])
            }
        }

        // Thiết bị lỗi driver.
        match part(&root, "devices") {
            Ok(v) => {
                let mut by_code: std::collections::BTreeMap<i64, Vec<String>> = Default::default();
                for d in list(v) {
                    by_code
                        .entry(num(d, "code") as i64)
                        .or_default()
                        .push(text(d, "n"));
                }
                for (code, names) in by_code {
                    let (label, sev) = device_code(code);
                    let shown: Vec<String> = names
                        .iter()
                        .take(5)
                        .map(|n| truncate_chars(n, 60))
                        .collect();
                    let more = if names.len() > 5 {
                        format!(" và {} thiết bị khác", names.len() - 5)
                    } else {
                        String::new()
                    };
                    let mut e = app_evidence(
                        Area::Drivers,
                        "PCTool.Devices",
                        &code.to_string(),
                        sev,
                        masker.mask(&format!(
                            "Thiết bị {label} (mã {code}): {}{more}",
                            shown.join(", ")
                        )),
                        String::new(),
                    );
                    e.count = u32::try_from(names.len()).unwrap_or(u32::MAX);
                    evidence.push(e);
                }
                set(sections, Area::Drivers, SectionStatus::Read);
            }
            Err(e) => set(sections, Area::Drivers, SectionStatus::Unreadable(e)),
        }

        // App khởi động cùng Windows.
        match part(&root, "startup") {
            Ok(v) => {
                let items = list(v);
                let names: Vec<String> = items
                    .iter()
                    .map(|d| truncate_chars(&text(d, "n"), 50))
                    .collect();
                let sample = masker.mask(&truncate_chars(&names.join(", "), 300));
                let n = items.len();
                if n > 15 {
                    evidence.push(app_evidence(
                        Area::Startup,
                        "PCTool.Startup",
                        "startup.many",
                        Severity::Warning,
                        format!(
                            "Có {n} app khởi động cùng Windows (nhiều app làm máy khởi động chậm)"
                        ),
                        sample,
                    ));
                } else if n > 0 {
                    evidence.push(app_evidence(
                        Area::Startup,
                        "PCTool.Startup",
                        "startup.list",
                        Severity::Info,
                        format!("Có {n} app khởi động cùng Windows"),
                        sample,
                    ));
                }
                let s = section_mut(sections, Area::Startup);
                s.status = SectionStatus::Read;
                s.notes.push("Chỉ liệt kê từ Windows (Win32_StartupCommand); app khởi động kiểu khác có thể không có trong danh sách.".into());
            }
            Err(e) => set(sections, Area::Startup, SectionStatus::Unreadable(e)),
        }

        // Dịch vụ tự chạy nhưng đang dừng kèm mã lỗi. Mã 0 và 1077 (chưa từng chạy) là bình thường với
        // nhiều dịch vụ "khởi động trễ / khi cần" nên bỏ qua.
        match part(&root, "services") {
            Ok(v) => {
                for d in list(v) {
                    let exit = num(d, "exit") as i64;
                    if exit == 0 || exit == 1077 {
                        continue;
                    }
                    let (n, dn) = (text(d, "n"), text(d, "dn"));
                    let svc = num(d, "svcExit") as i64;
                    let extra = if exit == 1066 && svc != 0 {
                        format!(", mã riêng {svc}")
                    } else {
                        String::new()
                    };
                    evidence.push(app_evidence(
                        Area::Services,
                        "PCTool.Services",
                        "auto-stopped",
                        Severity::Warning,
                        masker.mask(&format!(
                            "Dịch vụ tự chạy nhưng đang dừng: {} ({}), mã thoát {exit}{extra}",
                            truncate_chars(&dn, 80),
                            truncate_chars(&n, 60)
                        )),
                        String::new(),
                    ));
                }
                set(sections, Area::Services, SectionStatus::Read);
            }
            Err(e) => set(sections, Area::Services, SectionStatus::Unreadable(e)),
        }
        Ok(())
    }

    fn step_hardware(
        &self,
        sections: &mut [Section],
        evidence: &mut Vec<Evidence>,
        now: i64,
        masker: &Masker,
        cancel: &CancelToken,
    ) -> Result<(), Error> {
        let report = match self.hardware.read(cancel) {
            Ok(r) => r,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => {
                set(
                    sections,
                    Area::Disks,
                    SectionStatus::Unreadable(format!("Thông số ổ đĩa: {e}")),
                );
                add_missing(
                    section_mut(sections, Area::Performance),
                    format!("Thông số CPU/RAM: {e}"),
                );
                return Ok(());
            }
        };
        add_hardware_notes(sections, &report);
        for f in hardware::analyze(&report, now) {
            let area = if f.id.starts_with("disk.") || f.id.starts_with("volume.") {
                Area::Disks
            } else {
                Area::Performance
            };
            let sample = match &f.technical_detail {
                Some(d) => format!("{} {d}", f.cause),
                None => f.cause.clone(),
            };
            evidence.push(app_evidence(
                area,
                "PCTool.Hardware",
                &f.id,
                f.severity,
                masker.mask(&f.title),
                masker.mask(&sample),
            ));
        }
        let disks = section_mut(sections, Area::Disks);
        if matches!(disks.status, SectionStatus::NotRun) {
            disks.status = SectionStatus::Read;
        }
        Ok(())
    }

    fn step_events(
        &self,
        sections: &mut [Section],
        raw: &mut Vec<RawEvent>,
        cancel: &CancelToken,
    ) -> Result<(), Error> {
        let root = match self.run_json(&scripts::events(), cancel) {
            Ok(v) => v,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => {
                set(
                    sections,
                    Area::Events,
                    SectionStatus::Unreadable(e.to_string()),
                );
                return Ok(());
            }
        };
        let mut missing = Vec::new();
        for (key, label) in [("system", "Log System"), ("application", "Log Application")] {
            match part(&root, key) {
                Ok(v) => raw.extend(parse_events(&v["items"])),
                Err(e) => missing.push(format!("{label}: {}", truncate_chars(&e, 120))),
            }
        }
        let status = if missing.len() == 2 {
            SectionStatus::Unreadable(missing.join("; "))
        } else if missing.is_empty() {
            SectionStatus::Read
        } else {
            SectionStatus::Partial(missing)
        };
        let s = section_mut(sections, Area::Events);
        s.status = status;
        s.notes.push(
            "7 ngày gần nhất; tối đa 400 sự kiện log System và 300 sự kiện log Application.".into(),
        );
        Ok(())
    }

    fn step_crashes(
        &self,
        sections: &mut [Section],
        raw: &mut Vec<RawEvent>,
        evidence: &mut Vec<Evidence>,
        masker: &Masker,
        cancel: &CancelToken,
    ) -> Result<(), Error> {
        let root = match self.run_json(&scripts::crashes(), cancel) {
            Ok(v) => v,
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => {
                set(
                    sections,
                    Area::Crashes,
                    SectionStatus::Unreadable(e.to_string()),
                );
                return Ok(());
            }
        };
        let parts = [
            ("kernelPower", "Tắt máy đột ngột (Kernel-Power 41)"),
            ("unexpected", "Tắt máy bất thường (6008)"),
            ("bugcheck", "Màn hình xanh (1001)"),
            ("appCrash", "App bị sập (1000)"),
            ("appHang", "App bị treo (1002)"),
        ];
        let mut missing = Vec::new();
        for (key, label) in parts {
            match part(&root, key) {
                Ok(v) => raw.extend(parse_events(&v["items"])),
                Err(e) => missing.push(format!("{label}: {}", truncate_chars(&e, 120))),
            }
        }
        match part(&root, "dumps") {
            Ok(v) => {
                let n = num(v, "count") as i64;
                if n > 0 {
                    let latest = parse_iso8601(&text(v, "latest"));
                    let mut e = app_evidence(
                        Area::Crashes,
                        "PCTool.Minidump",
                        "minidump",
                        Severity::Warning,
                        format!("Có {n} file minidump (Windows ghi lại khi bị màn hình xanh)"),
                        String::new(),
                    );
                    e.count = u32::try_from(n).unwrap_or(u32::MAX);
                    e.last_seen = latest;
                    evidence.push(e);
                }
            }
            Err(e) => missing.push(format!(
                "Danh sách minidump: {} (cần quyền Admin)",
                truncate_chars(&e, 120)
            )),
        }
        let _ = masker;
        let status = if missing.len() == parts.len() + 1 {
            SectionStatus::Unreadable(missing.join("; "))
        } else if missing.is_empty() {
            SectionStatus::Read
        } else {
            SectionStatus::Partial(missing)
        };
        let s = section_mut(sections, Area::Crashes);
        s.status = status;
        s.notes.push("30 ngày gần nhất.".into());
        Ok(())
    }
}

/// Chạy quét trong luồng nền để giao diện không bị đơ. Tiến trình gửi qua kênh `progress`.
pub fn spawn_scan(
    scanner: Arc<DoctorScanner>,
    cancel: CancelToken,
    progress: std::sync::mpsc::Sender<ScanProgress>,
) -> std::thread::JoinHandle<DoctorScan> {
    std::thread::spawn(move || {
        scanner.scan(
            &mut |p| {
                let _ = progress.send(p);
            },
            &cancel,
        )
    })
}

// ------------------------------------------------------------------ tiện ích

fn env_masker(users: &[&str], machines: &[&str]) -> Masker {
    let env_user = std::env::var("USERNAME").unwrap_or_default();
    let env_machine = std::env::var("COMPUTERNAME").unwrap_or_default();
    let mut u: Vec<&str> = users.to_vec();
    u.push(&env_user);
    let mut m: Vec<&str> = machines.to_vec();
    m.push(&env_machine);
    Masker::new(&u, &m)
}

fn set(sections: &mut [Section], area: Area, status: SectionStatus) {
    section_mut(sections, area).status = status;
}

fn section_mut(sections: &mut [Section], area: Area) -> &mut Section {
    sections
        .iter_mut()
        .find(|s| s.area == area)
        .expect("đủ mọi nhóm")
}

fn add_missing(s: &mut Section, what: String) {
    s.status = match std::mem::replace(&mut s.status, SectionStatus::NotRun) {
        SectionStatus::Partial(mut v) => {
            v.push(what);
            SectionStatus::Partial(v)
        }
        SectionStatus::Read => SectionStatus::Partial(vec![what]),
        SectionStatus::Unreadable(r) => SectionStatus::Unreadable(format!("{r}; {what}")),
        SectionStatus::NotRun => SectionStatus::Unreadable(what),
    };
}

fn add_hardware_notes(sections: &mut [Section], r: &HardwareReport) {
    let perf = section_mut(sections, Area::Performance);
    for c in &r.cpus {
        perf.notes.push(format!(
            "CPU: {} ({} nhân / {} luồng).",
            c.name, c.cores, c.logical_processors
        ));
    }
    if r.total_ram_bytes > 0 {
        perf.notes.push(format!(
            "RAM tổng: {}.",
            hardware::format_bytes(r.total_ram_bytes)
        ));
    }
    if matches!(perf.status, SectionStatus::NotRun) {
        perf.status = SectionStatus::Read;
    }
    let disks = section_mut(sections, Area::Disks);
    for v in &r.volumes {
        disks.notes.push(format!(
            "Ổ {}: trống {} / {}.",
            v.letter,
            hardware::format_bytes(v.free_bytes),
            hardware::format_bytes(v.size_bytes)
        ));
    }
}

fn app_evidence(
    area: Area,
    source: &str,
    code: &str,
    severity: Severity,
    summary: String,
    sample: String,
) -> Evidence {
    Evidence {
        id: String::new(),
        area,
        source: source.into(),
        code: code.into(),
        severity,
        count: 1,
        first_seen: None,
        last_seen: None,
        summary,
        sample,
    }
}

/// Tên dễ hiểu và mức độ cho mã lỗi Trình quản lý thiết bị (Code N). Tên mã theo trang
/// "Device Manager Error Messages" của Microsoft; mô tả tiếng Việt do app viết.
pub fn device_code(code: i64) -> (&'static str, Severity) {
    match code {
        1 => ("chưa được cấu hình đúng", Severity::Warning),
        3 => ("thiếu bộ nhớ hoặc driver hỏng", Severity::Warning),
        10 => ("không khởi động được", Severity::Warning),
        12 => ("bị xung đột tài nguyên", Severity::Warning),
        14 => ("cần khởi động lại máy", Severity::Info),
        18 => ("cần cài lại driver", Severity::Warning),
        19 => ("có cấu hình bị hỏng", Severity::Warning),
        21 => ("đang được Windows gỡ", Severity::Info),
        22 => ("đang bị tắt", Severity::Info),
        24 => ("không có mặt hoặc thiếu driver", Severity::Warning),
        28 => ("chưa cài driver", Severity::Warning),
        31 => ("không nạp được driver", Severity::Warning),
        39 => ("có driver hỏng hoặc thiếu", Severity::Warning),
        43 => ("bị Windows dừng vì báo lỗi", Severity::Warning),
        45 => ("hiện không cắm vào máy", Severity::Info),
        52 => ("có driver chưa được ký số", Severity::Warning),
        _ => ("báo lỗi", Severity::Warning),
    }
}

/// Lấy một phần `{ok, v|items, err}` của kết quả quét. Lỗi là chuỗi lý do dễ hiểu.
fn part<'a>(root: &'a Value, key: &str) -> Result<&'a Value, String> {
    let p = &root[key];
    if p.is_null() {
        return Err("không có dữ liệu".into());
    }
    if p["ok"].as_bool() == Some(true) {
        // Phần có `v` thì trả `v`; phần sự kiện/minidump trả cả đối tượng.
        Ok(if p.get("v").is_some() { &p["v"] } else { p })
    } else {
        let err = p["err"].as_str().unwrap_or("lỗi không rõ");
        Err(truncate_chars(&squash_whitespace(err), 200))
    }
}

/// PowerShell 5.1 biến mảng rỗng thành null và mảng 1 phần tử thành đối tượng.
fn list(v: &Value) -> Vec<&Value> {
    match v {
        Value::Null => Vec::new(),
        Value::Array(a) => a.iter().collect(),
        other => vec![other],
    }
}

fn text(v: &Value, key: &str) -> String {
    match &v[key] {
        Value::String(s) => s.trim().to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn opt_num(v: &Value, key: &str) -> Option<f64> {
    match &v[key] {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn num(v: &Value, key: &str) -> f64 {
    opt_num(v, key).unwrap_or(0.0)
}

fn parse_events(items: &Value) -> Vec<RawEvent> {
    list(items)
        .into_iter()
        .filter_map(|e| {
            let id = u32::try_from(num(e, "id") as i64).ok()?;
            let provider = text(e, "p");
            if provider.is_empty() {
                return None;
            }
            Some(RawEvent {
                log: text(e, "log"),
                provider,
                id,
                level: u8::try_from(num(e, "lv") as i64).unwrap_or(2),
                time: parse_iso8601(&text(e, "t")),
                first_property: text(e, "x"),
                message: text(e, "m"),
            })
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::system::PowerShellOutput;

    /// Bộ chạy PowerShell giả: trả JSON theo đoạn lệnh nào đang chạy.
    pub fn fake_runner(system: &str, events: &str, crashes: &str) -> impl ScriptRunner + 'static {
        let (s, e, c) = (system.to_string(), events.to_string(), crashes.to_string());
        move |script: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> {
            let output = if script.contains("Win32_PnPEntity") {
                s.clone()
            } else if script.contains("Read-Dumps") {
                c.clone()
            } else {
                e.clone()
            };
            Ok(PowerShellOutput {
                exit_code: 0,
                output,
                error: String::new(),
                timed_out: false,
            })
        }
    }

    pub struct FakeHardware(pub Result<HardwareReport, Error>);
    impl HardwareReader for FakeHardware {
        fn read(&self, _: &CancelToken) -> Result<HardwareReport, Error> {
            self.0.clone()
        }
    }

    pub const SYSTEM_OK: &str = r#"{"admin":{"ok":true,"v":true},"names":{"user":"zen","machine":"DESKTOP-ZEN1"},
        "cpuLoad":{"ok":true,"v":12},"mem":{"ok":true,"v":{"free":524288,"total":8388608}},
        "temp":{"ok":false,"err":"Not supported"},
        "reliability":{"ok":true,"v":{"n":"Samsung SSD","temp":45,"wear":3,"readErr":0,"writeErr":0}},
        "devices":{"ok":true,"v":[{"n":"Intel Wi-Fi","cls":"Net","code":43},{"n":"USB Camera","cls":"Camera","code":43},{"n":"PCI Device","cls":"","code":28}]},
        "startup":{"ok":true,"v":[{"n":"OneDrive","cmd":"C:\\Users\\zen\\AppData\\Local\\OneDrive.exe","loc":"HKU"}]},
        "services":{"ok":true,"v":[{"n":"Audiosrv","dn":"Windows Audio","exit":1067,"svcExit":0},{"n":"gupdate","dn":"Google Update","exit":0,"svcExit":0},{"n":"sppsvc","dn":"Software Protection","exit":1077,"svcExit":0}]}}"#;

    pub const EVENTS_OK: &str = r#"{"system":{"ok":true,"items":[
        {"log":"System","p":"disk","id":153,"lv":3,"t":"2026-11-27T10:00:00.0000000Z","x":"","m":"The IO operation at logical block address 0x1 for Disk 0 was retried."},
        {"log":"System","p":"disk","id":153,"lv":3,"t":"2026-11-27T11:00:00.0000000Z","x":"","m":"The IO operation at logical block address 0x2 for Disk 0 was retried."},
        {"log":"System","p":"Microsoft-Windows-Kernel-Power","id":41,"lv":1,"t":"2026-11-26T08:00:00.0000000Z","x":"159","m":"The system has rebooted without cleanly shutting down first."}]},
      "application":{"ok":false,"err":"Access is denied"}}"#;

    pub const CRASHES_OK: &str = r#"{"kernelPower":{"ok":true,"items":{"log":"System","p":"Microsoft-Windows-Kernel-Power","id":41,"lv":1,"t":"2026-11-26T08:00:00.0000000Z","x":"159","m":"The system has rebooted without cleanly shutting down first."}},
      "unexpected":{"ok":true,"items":[]},"bugcheck":{"ok":true,"items":[]},
      "appCrash":{"ok":true,"items":[{"log":"Application","p":"Application Error","id":1000,"lv":2,"t":"2026-11-25T08:00:00.0000000Z","x":"game.exe","m":"Faulting application name: game.exe, path C:\\Users\\zen\\Games\\game.exe"}]},
      "appHang":{"ok":true,"items":[]},
      "dumps":{"ok":false,"err":"Access to the path is denied."}}"#;

    pub fn scanner(
        system: &str,
        events: &str,
        crashes: &str,
        hw: Result<HardwareReport, Error>,
    ) -> DoctorScanner {
        DoctorScanner::with_parts(
            fake_runner(system, events, crashes),
            FakeHardware(hw),
            || 1_764_300_000,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use crate::hardware::VolumeInfo;

    fn hw_ok() -> Result<HardwareReport, Error> {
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

    fn scan_ok() -> DoctorScan {
        scanner(SYSTEM_OK, EVENTS_OK, CRASHES_OK, hw_ok()).scan(&mut |_| {}, &CancelToken::new())
    }

    fn find<'a>(s: &'a DoctorScan, source: &str, code: &str) -> Option<&'a Evidence> {
        s.evidence
            .iter()
            .find(|e| e.source == source && e.code == code)
    }

    #[test]
    fn fake_data_gives_expected_evidence() {
        let s = scan_ok();
        assert!(!s.cancelled);
        assert_eq!(s.is_admin, Some(true));

        // Kernel-Power 41 đọc từ hai đoạn quét nhưng chỉ tính một lần.
        let kp = find(&s, "Microsoft-Windows-Kernel-Power", "41").unwrap();
        assert_eq!(kp.count, 1);
        assert_eq!(kp.severity, Severity::Critical);

        assert_eq!(find(&s, "disk", "153").unwrap().count, 2);
        let crash = find(&s, "Application Error", "1000").unwrap();
        assert!(crash.summary.contains("game.exe"));
        assert!(
            crash.sample.contains(r"C:\Users\<người dùng>\Games"),
            "{}",
            crash.sample
        );

        let dev = find(&s, "PCTool.Devices", "43").unwrap();
        assert_eq!(dev.count, 2);
        assert!(dev.summary.contains("Intel Wi-Fi"));
        assert!(find(&s, "PCTool.Devices", "28").is_some());

        // Ổ C còn 3%: dùng lại quy tắc của module Phần cứng.
        assert_eq!(
            find(&s, "PCTool.Hardware", "volume.full").unwrap().severity,
            Severity::Critical
        );

        // Dịch vụ: chỉ Audiosrv (mã 1067); mã 0 và 1077 bỏ qua.
        let svc: Vec<_> = s
            .evidence
            .iter()
            .filter(|e| e.source == "PCTool.Services")
            .collect();
        assert_eq!(svc.len(), 1);
        assert!(svc[0].summary.contains("Audiosrv"));

        // Mã E1.. theo thứ tự nặng nhất trước.
        assert_eq!(s.evidence[0].id, "E1");
        assert_eq!(s.evidence[0].severity, Severity::Critical);
    }

    #[test]
    fn unreadable_parts_are_reported_not_treated_as_normal() {
        let s = scan_ok();
        // Log Application bị từ chối → Event Viewer đọc được một phần.
        assert!(
            matches!(&s.section(Area::Events).unwrap().status, SectionStatus::Partial(v) if v[0].contains("Access is denied"))
        );
        // Nhiệt độ không đọc được.
        assert!(
            matches!(&s.section(Area::Performance).unwrap().status, SectionStatus::Partial(v) if v.iter().any(|m| m.contains("Nhiệt độ")))
        );
        // Minidump bị từ chối.
        assert!(
            matches!(&s.section(Area::Crashes).unwrap().status, SectionStatus::Partial(v) if v.iter().any(|m| m.contains("minidump")))
        );
        // Mỗi phần chưa đọc đủ thành một mục Thông tin trong danh sách.
        let f = s.findings();
        assert!(f.iter().any(|f| f.id == "doctor.section.su_kien"
            && f.cause.contains("KHÔNG có nghĩa là bình thường")));
    }

    #[test]
    fn broken_scripts_mark_sections_unreadable() {
        let s = scanner("", "không phải json", "{}", Err(Error::other("WMI hỏng")))
            .scan(&mut |_| {}, &CancelToken::new());
        for a in [
            Area::Drivers,
            Area::Startup,
            Area::Services,
            Area::Events,
            Area::Disks,
        ] {
            assert!(
                matches!(s.section(a).unwrap().status, SectionStatus::Unreadable(_)),
                "{a:?}"
            );
        }
        assert!(matches!(
            s.section(Area::Crashes).unwrap().status,
            SectionStatus::Unreadable(_)
        ));
        assert!(s.evidence.is_empty());
    }

    #[test]
    fn names_from_scan_are_masked_everywhere() {
        let sys = SYSTEM_OK.replace("OneDrive\"", "OneDrive zen\"");
        let s =
            scanner(&sys, EVENTS_OK, CRASHES_OK, hw_ok()).scan(&mut |_| {}, &CancelToken::new());
        let start = find(&s, "PCTool.Startup", "startup.list").unwrap();
        assert!(
            start.sample.contains("OneDrive <người dùng>"),
            "{}",
            start.sample
        );
    }

    #[test]
    fn cancel_stops_and_marks_rest_not_run() {
        let cancel = CancelToken::new();
        let scanner = scanner(SYSTEM_OK, EVENTS_OK, CRASHES_OK, hw_ok());
        let mut calls = 0;
        let s = scanner.scan(
            &mut |p| {
                calls += 1;
                if p.index == 1 {
                    cancel.cancel();
                }
            },
            &cancel,
        );
        assert!(s.cancelled);
        assert_eq!(calls, 2);
        assert_eq!(
            s.section(Area::Events).unwrap().status,
            SectionStatus::NotRun
        );
        assert_eq!(
            s.section(Area::Events).unwrap().status_text(),
            "Chưa quét (đã dừng)"
        );
    }

    #[test]
    fn not_admin_is_noted() {
        let sys = SYSTEM_OK.replace(
            r#""admin":{"ok":true,"v":true}"#,
            r#""admin":{"ok":true,"v":false}"#,
        );
        let s =
            scanner(&sys, EVENTS_OK, CRASHES_OK, hw_ok()).scan(&mut |_| {}, &CancelToken::new());
        assert_eq!(s.is_admin, Some(false));
        assert!(
            s.section(Area::Disks)
                .unwrap()
                .notes
                .iter()
                .any(|n| n.contains("KHÔNG có quyền Admin"))
        );
    }

    #[test]
    fn many_startup_apps_is_warning() {
        let items: Vec<String> = (0..20)
            .map(|i| format!(r#"{{"n":"App{i}","cmd":"","loc":""}}"#))
            .collect();
        let sys = SYSTEM_OK.replace(
            r#"[{"n":"OneDrive","cmd":"C:\\Users\\zen\\AppData\\Local\\OneDrive.exe","loc":"HKU"}]"#,
            &format!("[{}]", items.join(",")),
        );
        let s =
            scanner(&sys, EVENTS_OK, CRASHES_OK, hw_ok()).scan(&mut |_| {}, &CancelToken::new());
        assert_eq!(
            find(&s, "PCTool.Startup", "startup.many").unwrap().severity,
            Severity::Warning
        );
    }

    #[test]
    fn spawn_scan_runs_in_background_and_reports_progress() {
        let (tx, rx) = std::sync::mpsc::channel();
        let h = spawn_scan(
            Arc::new(scanner(SYSTEM_OK, EVENTS_OK, CRASHES_OK, hw_ok())),
            CancelToken::new(),
            tx,
        );
        let s = h.join().unwrap();
        let steps: Vec<ScanProgress> = rx.iter().collect();
        assert_eq!(steps.len(), 4);
        assert!(!s.evidence.is_empty());
    }

    /// Chạy đoạn quét THẬT trên Windows (CI): chỉ kiểm tra chạy được và đúng định dạng,
    /// không kiểm tra máy có lỗi gì.
    #[cfg(windows)]
    #[test]
    fn real_scan_runs_on_windows() {
        let s = DoctorScanner::new().scan(&mut |_| {}, &CancelToken::new());
        assert!(!s.cancelled);
        for sec in &s.sections {
            assert!(
                !matches!(sec.status, SectionStatus::NotRun),
                "{:?} chưa chạy",
                sec.area
            );
            if let SectionStatus::Unreadable(r) = &sec.status {
                assert!(
                    !r.contains("không đúng định dạng"),
                    "{:?} lỗi định dạng: {r}",
                    sec.area
                );
            }
        }
        // Log System luôn đọc được trên Windows.
        assert!(
            !matches!(
                s.section(Area::Events).unwrap().status,
                SectionStatus::Unreadable(_)
            ),
            "{:?}",
            s.section(Area::Events)
        );
        assert!(s.is_admin.is_some());
    }
}
