//! Đọc kết quả quét máy in (JSON do PowerShell in ra) và suy ra lỗi + gợi ý + hướng dẫn.
//! Chỉ ĐỌC, không sửa gì. Chuyển từ PCTool.Core/Printer/PrinterDiagnostics.cs.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use serde_json::Value;

use super::guides;

/// Mức của một dòng kết quả (dùng để tô màu và sắp xếp: lỗi nặng lên trước).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Level {
    Error,
    Warn,
    Info,
    Ok,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::Error => "Lỗi",
            Level::Warn => "Cảnh báo",
            Level::Info => "Thông tin",
            Level::Ok => "Ổn",
        }
    }
}

/// Nút sửa / nút mở được gợi ý cho một lỗi. Giao diện chỉ gửi lại loại nút + số thứ tự máy in;
/// Rust tự lấy tên máy in từ kết quả quét đang giữ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Suggestion {
    RestartSpooler,
    ClearQueue,
    SetOnline,
    OpenPrinters,
    OpenDeviceManager,
}

impl Suggestion {
    pub fn label(self) -> &'static str {
        match self {
            Suggestion::RestartSpooler => "Khởi động lại dịch vụ in",
            Suggestion::ClearQueue => "Dọn hàng đợi in kẹt",
            Suggestion::SetOnline => "Bỏ chế độ Offline",
            Suggestion::OpenPrinters => "Mở trang Máy in của Windows",
            Suggestion::OpenDeviceManager => "Mở Trình quản lý thiết bị",
        }
    }
}

/// Mã loại lỗi (ổn định, dùng để gắn cách sửa và hướng dẫn).
pub mod codes {
    pub const SPOOLER_STOPPED: &str = "printer.spooler-stopped";
    pub const QUEUE_STUCK: &str = "printer.queue-stuck";
    pub const OFFLINE_FLAG: &str = "printer.offline-flag";
    pub const DRIVER_MISSING: &str = "printer.driver-missing";
    pub const DRIVER_GONE: &str = "printer.driver-gone";
    pub const DRIVER_GENERIC: &str = "printer.driver-generic";
    pub const STATUS: &str = "printer.status";
    pub const NET_UNREACHABLE: &str = "printer.net-unreachable";
    pub const PORT_CLOSED: &str = "printer.port-closed";
    pub const USB: &str = "printer.usb";
    pub const WSD: &str = "printer.wsd";
    pub const NO_PRINTER: &str = "printer.no-printer";
    pub const PNP: &str = "printer.pnp";
    pub const EVENTS: &str = "printer.events";
    pub const WAITING: &str = "printer.waiting";
    pub const ALL_OK: &str = "printer.ok";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinterRow {
    pub name: String,
    pub driver: String,
    pub port: String,
    pub status: String,
    pub connection: String,
    pub is_default: bool,
    pub work_offline: bool,
    pub is_virtual: bool,
    pub jobs: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinterFinding {
    pub level: Level,
    pub code: String,
    /// Tên máy in (rỗng nếu lỗi chung).
    pub printer: String,
    /// Số thứ tự máy in trong `PrinterReport::printers` (để nút sửa biết máy nào).
    pub printer_index: Option<usize>,
    pub problem: String,
    /// Gợi ý ngắn: nên làm gì.
    pub advice: String,
    /// Hướng dẫn từng bước (cho việc app không tự làm được).
    pub steps: Vec<String>,
    pub suggestion: Option<Suggestion>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinterReport {
    pub spooler_running: bool,
    pub spooler_text: String,
    pub printers: Vec<PrinterRow>,
    pub findings: Vec<PrinterFinding>,
    pub has_stuck_jobs: bool,
    /// Tên các driver máy in đã cài (cho nút "Đổi driver").
    pub drivers: Vec<String>,
}

impl PrinterReport {
    /// Báo cáo chữ để sao chép gửi người hỗ trợ.
    pub fn to_text(&self, when: &str) -> String {
        let mut s = format!(
            "Báo cáo máy in - {when}\nPrint Spooler: {}\n\nMáy in:\n",
            self.spooler_text
        );
        for p in &self.printers {
            s.push_str(&format!(
                " - {}{} | driver: {} | cổng: {} | {} | {}\n",
                p.name,
                if p.is_default { " (mặc định)" } else { "" },
                p.driver,
                p.port,
                p.status,
                p.connection
            ));
        }
        s.push_str("\nKết quả:\n");
        for f in &self.findings {
            let who = if f.printer.is_empty() {
                String::new()
            } else {
                format!("{}: ", f.printer)
            };
            s.push_str(&format!(" [{}] {who}{}\n", f.level.label(), f.problem));
            if !f.advice.is_empty() {
                s.push_str(&format!("    -> {}\n", f.advice));
            }
        }
        s
    }
}

/// Tên driver / máy in ảo: không có phần cứng để kiểm tra.
const VIRTUAL_MARKERS: &[&str] = &[
    "Microsoft Print to PDF",
    "Microsoft XPS",
    "OneNote",
    "Fax",
    "Send To",
    "PDF",
    "Snagit",
    "AnyDesk",
];
const VIRTUAL_PORTS: &[&str] = &[
    "PORTPROMPT:",
    "nul:",
    "FILE:",
    "SHRFAX:",
    "XPSPort:",
    "Microsoft.Office",
];

/// Mã lỗi máy in hay gặp có thể xuất hiện trong nhật ký Windows.
const KNOWN_CODES: &[&str] = &["0x0000011b", "0x00000709", "0x0000007c", "0x00000bcb"];

const MAX_TEXT: usize = 300;

pub fn is_virtual(driver: &str, port: &str) -> bool {
    let d = driver.to_lowercase();
    let p = port.to_lowercase();
    VIRTUAL_MARKERS
        .iter()
        .any(|m| d.contains(&m.to_lowercase()))
        || VIRTUAL_PORTS
            .iter()
            .any(|v| p.starts_with(&v.to_lowercase()))
}

fn status_text(status: &str, offline: bool) -> String {
    if offline {
        return "Ngoại tuyến (Use Offline)".into();
    }
    match status {
        "Normal" => "Sẵn sàng",
        "Paused" => "Đang tạm dừng",
        "Error" => "Lỗi",
        "PendingDeletion" => "Đang xóa",
        "PaperJam" => "Kẹt giấy",
        "PaperOut" => "Hết giấy",
        "ManualFeed" => "Chờ nạp giấy tay",
        "PaperProblem" => "Lỗi giấy",
        "Offline" => "Ngoại tuyến",
        "Printing" => "Đang in",
        "Busy" => "Bận",
        "TonerLow" => "Sắp hết mực",
        "NoToner" => "Hết mực",
        "DoorOpen" => "Nắp đang mở",
        "UserIntervention" => "Cần người xử lý",
        "OutOfMemory" => "Hết bộ nhớ máy in",
        "OutputBinFull" => "Khay ra đầy",
        "PowerSave" => "Tiết kiệm điện",
        "" => "Không rõ",
        other => return clip(other, 60),
    }
    .into()
}

fn status_info(status: &str) -> Option<(Level, &'static str)> {
    Some(match status {
        "Offline" => (
            Level::Error,
            "Bật máy in, kiểm tra cáp / mạng, rồi bỏ \"Use Printer Offline\" nếu có.",
        ),
        "Error" => (
            Level::Error,
            "Xem đèn báo / màn hình trên máy in (hết giấy, kẹt giấy, nắp mở...) rồi xử lý.",
        ),
        "PaperJam" => (
            Level::Error,
            "Gỡ giấy kẹt trong máy in rồi nhấn nút tiếp tục trên máy.",
        ),
        "PaperOut" => (Level::Error, "Nạp thêm giấy vào khay."),
        "PaperProblem" => (
            Level::Error,
            "Kiểm tra giấy trong khay (sai khổ, ẩm, nạp lệch).",
        ),
        "NoToner" => (Level::Error, "Thay mực / toner."),
        "DoorOpen" => (Level::Error, "Đóng nắp máy in."),
        "UserIntervention" => (
            Level::Error,
            "Máy in đang chờ thao tác trực tiếp; xem màn hình / đèn báo trên máy.",
        ),
        "OutOfMemory" => (
            Level::Warn,
            "Giảm độ phân giải / số trang mỗi lệnh in hoặc tắt bật lại máy in.",
        ),
        "Paused" => (
            Level::Warn,
            "Mở hàng đợi in, menu Printer, bỏ tick \"Pause Printing\".",
        ),
        "TonerLow" => (Level::Warn, "Chuẩn bị mực / toner thay thế."),
        "OutputBinFull" => (Level::Warn, "Lấy giấy ra khỏi khay ra."),
        _ => return None,
    })
}

fn is_bad_status(text: &str) -> bool {
    matches!(
        text,
        "Ngoại tuyến"
            | "Ngoại tuyến (Use Offline)"
            | "Lỗi"
            | "Kẹt giấy"
            | "Hết giấy"
            | "Cần người xử lý"
    )
}

fn is_stuck_job(status: &str) -> bool {
    let s = status.to_lowercase();
    [
        "error",
        "blocked",
        "offline",
        "deleting",
        "userintervention",
        "paused",
        "paperout",
        "retained",
    ]
    .iter()
    .any(|k| s.contains(k))
}

fn pnp_advice(problem: &str) -> &'static str {
    match problem {
        "CM_PROB_FAILED_INSTALL" | "CM_PROB_FAILED_ADD" => {
            "Cài driver lỗi: gỡ thiết bị rồi cài lại driver chính hãng."
        }
        "CM_PROB_DISABLED" => "Thiết bị đang bị tắt: bật lại trong Trình quản lý thiết bị.",
        "CM_PROB_NEED_RESTART" => "Khởi động lại máy để hoàn tất cài đặt.",
        "CM_PROB_DRIVER_FAILED_LOAD" | "CM_PROB_DRIVER_SERVICE_KEY_INVALID" => {
            "Driver bị hỏng: gỡ rồi cài lại driver chính hãng."
        }
        _ => "Mở Trình quản lý thiết bị xem thiết bị này, thử cập nhật hoặc cài lại driver.",
    }
}

/// Cắt chuỗi (theo ký tự) và bỏ ký tự điều khiển, vì dữ liệu đến từ máy in / nhật ký.
pub fn clip(s: &str, max: usize) -> String {
    let clean: String = s.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim();
    if clean.chars().count() <= max {
        clean.to_string()
    } else {
        format!("{}…", clean.chars().take(max).collect::<String>())
    }
}

/// PowerShell thu gọn mảng 1 phần tử thành object tùy phiên bản, nên chấp nhận cả hai dạng.
fn arr<'a>(v: &'a Value, key: &str) -> Vec<&'a Value> {
    match v.get(key) {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(x @ (Value::Object(_) | Value::String(_))) => vec![x],
        _ => Vec::new(),
    }
}

fn s(v: &Value, key: &str) -> String {
    match v.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(x)) => clip(x, MAX_TEXT),
        Some(other) => clip(&other.to_string(), MAX_TEXT),
    }
}

fn b(v: &Value, key: &str) -> bool {
    matches!(v.get(key), Some(Value::Bool(true)))
}

struct Builder {
    findings: Vec<PrinterFinding>,
}

impl Builder {
    fn add(
        &mut self,
        level: Level,
        code: &str,
        printer: Option<(usize, &str)>,
        problem: String,
        advice: &str,
        suggestion: Option<Suggestion>,
    ) {
        self.findings.push(PrinterFinding {
            level,
            code: code.to_string(),
            printer: printer.map(|p| p.1.to_string()).unwrap_or_default(),
            printer_index: printer.map(|p| p.0),
            problem,
            advice: advice.to_string(),
            steps: guides::steps(code).iter().map(|x| x.to_string()).collect(),
            suggestion,
        });
    }
}

/// Đọc JSON của đoạn quét. `Err` khi không phải JSON hợp lệ.
pub fn parse(json: &str) -> Result<PrinterReport, String> {
    let root: Value = serde_json::from_str(json.trim().trim_start_matches('\u{FEFF}'))
        .map_err(|_| "Kết quả quét máy in không đúng định dạng.".to_string())?;
    if !root.is_object() {
        return Err("Kết quả quét máy in không đúng định dạng.".into());
    }
    let mut report = PrinterReport::default();
    let mut out = Builder {
        findings: Vec::new(),
    };

    // ---- Print Spooler ----
    let (sp_status, sp_start) = root
        .get("spooler")
        .map(|sp| (s(sp, "status"), s(sp, "startType")))
        .unwrap_or_default();
    report.spooler_running = sp_status.eq_ignore_ascii_case("Running");
    report.spooler_text = if sp_status.is_empty() {
        "không đọc được".into()
    } else {
        format!("{sp_status} (khởi động: {sp_start})")
    };
    if !report.spooler_running {
        let disabled = sp_start.eq_ignore_ascii_case("Disabled");
        out.add(
            Level::Error,
            codes::SPOOLER_STOPPED,
            None,
            format!(
                "Dịch vụ in (Print Spooler) không chạy (trạng thái: {}{}).",
                if sp_status.is_empty() {
                    "không rõ"
                } else {
                    &sp_status
                },
                if disabled { ", bị tắt hẳn" } else { "" }
            ),
            "Bấm \"Khởi động lại dịch vụ in\": app đặt dịch vụ tự chạy cùng Windows rồi bật lại.",
            Some(Suggestion::RestartSpooler),
        );
    }

    // ---- Dữ liệu thô ----
    let mut driver_names: Vec<String> = arr(&root, "drivers")
        .into_iter()
        .filter_map(|d| d.as_str().map(|x| clip(x, MAX_TEXT)))
        .filter(|x| !x.is_empty())
        .collect();
    driver_names.sort_by_key(|d| d.to_lowercase());
    driver_names.dedup();
    let drivers: HashSet<String> = driver_names.iter().map(|x| x.to_lowercase()).collect();
    report.drivers = driver_names;
    let ports: HashMap<String, (String, i64)> = arr(&root, "ports")
        .into_iter()
        .map(|p| {
            (
                s(p, "name").to_lowercase(),
                (
                    s(p, "host"),
                    p.get("portNumber").and_then(Value::as_i64).unwrap_or(0),
                ),
            )
        })
        .collect();
    // Kết quả thử kết nối (do đoạn quét tự làm): "host:port" -> (ping, tcp).
    let probes: HashMap<String, (bool, bool)> = arr(&root, "probes")
        .into_iter()
        .map(|p| {
            let key = format!(
                "{}:{}",
                s(p, "host").to_lowercase(),
                p.get("port").and_then(Value::as_i64).unwrap_or(0)
            );
            (key, (b(p, "ping"), b(p, "tcp")))
        })
        .collect();
    let jobs: Vec<(String, String, String)> = arr(&root, "jobs")
        .into_iter()
        .map(|j| (s(j, "printer"), s(j, "doc"), s(j, "status")))
        .collect();

    // ---- Từng máy in ----
    let mut real = 0usize;
    for (idx, p) in arr(&root, "printers").into_iter().enumerate() {
        let name = s(p, "name");
        let driver = s(p, "driver");
        let port = s(p, "port");
        let status = s(p, "status");
        let offline = b(p, "workOffline");
        let mine: Vec<&(String, String, String)> = jobs.iter().filter(|j| j.0 == name).collect();
        let mut row = PrinterRow {
            name: name.clone(),
            driver: driver.clone(),
            port: port.clone(),
            status: status_text(&status, offline),
            connection: String::new(),
            is_default: b(p, "isDefault"),
            work_offline: offline,
            is_virtual: is_virtual(&driver, &port),
            jobs: mine.len(),
        };
        if row.is_virtual {
            row.connection = "Máy in ảo (không cần kiểm tra)".into();
            report.printers.push(row);
            continue;
        }
        real += 1;
        let who = Some((idx, name.as_str()));

        // 1) Driver
        if driver.trim().is_empty() {
            out.add(
                Level::Error,
                codes::DRIVER_MISSING,
                who,
                "Máy in chưa có driver.".into(),
                "Cài driver đúng model (xem hướng dẫn), rồi chọn lại driver cho máy in.",
                Some(Suggestion::OpenPrinters),
            );
        } else if !drivers.is_empty() && !drivers.contains(&driver.to_lowercase()) {
            out.add(
                Level::Error,
                codes::DRIVER_GONE,
                who,
                format!("Driver \"{driver}\" không còn trong máy (bị gỡ hoặc hỏng)."),
                "Cài lại driver của hãng đúng model, rồi chọn lại driver cho máy in.",
                Some(Suggestion::OpenPrinters),
            );
        } else if driver.to_lowercase().contains("generic") {
            out.add(
                Level::Warn,
                codes::DRIVER_GENERIC,
                who,
                "Đang dùng driver chung (Generic), dễ in sai khổ hoặc mất tính năng.".into(),
                "Cài driver chính hãng đúng model.",
                None,
            );
        }

        // 2) Trạng thái
        if offline {
            out.add(
                Level::Warn,
                codes::OFFLINE_FLAG,
                who,
                "Máy in đang bật chế độ \"Use Printer Offline\" nên Windows không gửi lệnh in."
                    .into(),
                "Bấm \"Bỏ chế độ Offline\".",
                Some(Suggestion::SetOnline),
            );
        }
        let info = status_info(&status);
        if let Some((level, advice)) = info {
            out.add(
                level,
                codes::STATUS,
                who,
                format!("Trạng thái: {}.", row.status),
                advice,
                None,
            );
        }

        // 3) Kết nối
        row.connection = connection(&mut out, &row, idx, &ports, &probes);

        // 4) Hàng đợi
        let stuck: Vec<_> = mine.iter().filter(|j| is_stuck_job(&j.2)).collect();
        if let Some(first) = stuck.first() {
            report.has_stuck_jobs = true;
            out.add(
                Level::Warn,
                codes::QUEUE_STUCK,
                who,
                format!(
                    "{} lệnh in đang kẹt (ví dụ: \"{}\" - {}).",
                    stuck.len(),
                    clip(&first.1, 50),
                    first.2
                ),
                "Bấm \"Dọn hàng đợi in kẹt\" để dọn lệnh kẹt rồi in lại.",
                Some(Suggestion::ClearQueue),
            );
        } else if !mine.is_empty() && info.is_some() {
            out.add(
                Level::Info,
                codes::WAITING,
                who,
                format!("Có {} lệnh in đang chờ.", mine.len()),
                "Sẽ tự in khi máy in sẵn sàng; nếu không thì dọn hàng đợi.",
                Some(Suggestion::ClearQueue),
            );
        }
        report.printers.push(row);
    }

    if real == 0 && report.spooler_running {
        out.add(
            Level::Warn,
            codes::NO_PRINTER,
            None,
            if report.printers.is_empty() {
                "Không có máy in nào được cài trên máy này.".into()
            } else {
                "Chỉ có máy in ảo (PDF / XPS...), chưa có máy in thật.".into()
            },
            "Mở trang Máy in của Windows, bấm Thêm thiết bị để Windows tự tìm driver.",
            Some(Suggestion::OpenPrinters),
        );
    }

    // ---- Thiết bị báo lỗi trong Device Manager ----
    for d in arr(&root, "pnp") {
        let st = s(d, "status");
        let problem = s(d, "problem");
        let bad = st.eq_ignore_ascii_case("Error")
            || (!problem.is_empty() && !problem.eq_ignore_ascii_case("CM_PROB_NONE"));
        if !bad {
            continue;
        }
        let name = s(d, "name");
        out.findings.push(PrinterFinding {
            level: Level::Error,
            code: codes::PNP.into(),
            printer: name,
            printer_index: None,
            problem: format!(
                "Windows báo thiết bị lỗi ({}).",
                if problem.is_empty() { &st } else { &problem }
            ),
            advice: pnp_advice(&problem).into(),
            steps: guides::steps(codes::PNP)
                .iter()
                .map(|x| x.to_string())
                .collect(),
            suggestion: Some(Suggestion::OpenDeviceManager),
        });
    }

    // ---- Lỗi in trong nhật ký Windows ----
    let events = arr(&root, "events");
    if let Some(e0) = events.first() {
        let all: String = events
            .iter()
            .map(|e| s(e, "msg").to_lowercase())
            .collect::<Vec<_>>()
            .join(" ");
        let found: Vec<&str> = KNOWN_CODES
            .iter()
            .copied()
            .filter(|c| all.contains(c))
            .collect();
        let extra = if found.is_empty() {
            String::new()
        } else {
            format!(
                " Có mã lỗi {}: xem mục \"Lỗi hay gặp\" bên dưới.",
                found.join(", ")
            )
        };
        out.add(
            Level::Warn,
            codes::EVENTS,
            None,
            format!(
                "Có {}+ lỗi in trong nhật ký Windows 7 ngày qua. Gần nhất ({}, mã {}): {}.{extra}",
                events.len(),
                s(e0, "time"),
                s(e0, "id"),
                clip(&s(e0, "msg"), 160)
            ),
            "Xem chi tiết trong Event Viewer nếu cần gửi cho người hỗ trợ.",
            None,
        );
    }

    if out.findings.is_empty() {
        out.add(Level::Ok, codes::ALL_OK, None,
            "Không thấy vấn đề (dịch vụ in chạy, có driver, kết nối được, hàng đợi trống).".into(),
            "Nếu vẫn không in được, thử in trang thử từ Windows hoặc kiểm tra mực / giấy / đèn báo trên máy in.", None);
    }
    // Lỗi nặng lên trước; cùng mức giữ thứ tự.
    out.findings.sort_by_key(|f| f.level);
    report.findings = out.findings;
    Ok(report)
}

fn connection(
    out: &mut Builder,
    row: &PrinterRow,
    idx: usize,
    ports: &HashMap<String, (String, i64)>,
    probes: &HashMap<String, (bool, bool)>,
) -> String {
    let port = &row.port;
    let who = Some((idx, row.name.as_str()));
    let target = if let Some(rest) = port.strip_prefix("\\\\") {
        // Máy in chia sẻ: \\máy-chủ\tên
        rest.split('\\').next().map(|h| (h.to_string(), 445))
    } else {
        ports
            .get(&port.to_lowercase())
            .filter(|(h, _)| !h.trim().is_empty())
            .map(|(h, n)| (h.clone(), if *n > 0 { *n } else { 9100 }))
    };
    if let Some((host, tcp_port)) = target {
        let (ping, tcp) = probes
            .get(&format!("{}:{tcp_port}", host.to_lowercase()))
            .copied()
            .unwrap_or((false, false));
        if tcp {
            return format!("Kết nối được ({host}:{tcp_port})");
        }
        if ping {
            out.add(Level::Error, codes::PORT_CLOSED, who,
                format!("Thấy máy in ở {host} nhưng cổng {tcp_port} đóng."),
                if tcp_port == 445 {
                    "Máy chia sẻ có thể chặn chia sẻ máy in; kiểm tra tên chia sẻ và quyền truy cập."
                } else {
                    "Kiểm tra máy in đã bật cổng RAW / 9100 chưa, hoặc sửa đúng số cổng trong Port Settings."
                }, None);
            return format!("Ping được, cổng {tcp_port} đóng");
        }
        out.add(
            Level::Error,
            codes::NET_UNREACHABLE,
            who,
            format!("Không kết nối được tới {host} (không ping được, cổng {tcp_port} không mở)."),
            "Kiểm tra máy in đã bật và nối mạng; IP máy in có thể đã đổi.",
            None,
        );
        return "Không kết nối được".into();
    }
    let up = port.to_uppercase();
    if up.starts_with("USB") || up.starts_with("DOT4") {
        if is_bad_status(&row.status) {
            out.add(
                Level::Warn,
                codes::USB,
                who,
                "Máy in cổng USB đang báo lỗi / ngoại tuyến.".into(),
                "Kiểm tra cáp USB và nguồn máy in, thử cổng USB khác.",
                None,
            );
        }
        return "Cổng USB (không kiểm tra từ xa được)".into();
    }
    if up.starts_with("WSD") {
        if is_bad_status(&row.status) {
            out.add(
                Level::Warn,
                codes::WSD,
                who,
                "Máy in dùng cổng WSD đang báo lỗi / ngoại tuyến.".into(),
                "Cổng WSD hay mất kết nối khi IP đổi; nên thêm lại máy in bằng địa chỉ IP.",
                None,
            );
        }
        return "Cổng WSD (không biết IP để thử)".into();
    }
    "Không xác định".into()
}
