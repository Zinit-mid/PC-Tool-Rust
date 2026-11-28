//! Bằng chứng: kết quả quét đã lọc, gộp trùng và che dữ liệu riêng tư. Mỗi bằng chứng có mã
//! E1, E2... để AI dẫn lại và app kiểm tra AI có dẫn đúng không.

use std::collections::HashMap;

use super::mask::Masker;
use crate::framework::Severity;

/// Nhóm quét.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Area {
    Events,
    Crashes,
    Disks,
    Performance,
    Drivers,
    Startup,
    Services,
}

impl Area {
    pub const ALL: [Area; 7] = [
        Area::Events,
        Area::Crashes,
        Area::Disks,
        Area::Performance,
        Area::Drivers,
        Area::Startup,
        Area::Services,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Area::Events => "Lỗi gần đây trong Event Viewer",
            Area::Crashes => "App bị sập, màn hình xanh, tắt máy bất thường",
            Area::Disks => "Ổ đĩa",
            Area::Performance => "CPU, RAM, nhiệt độ",
            Area::Drivers => "Thiết bị lỗi driver",
            Area::Startup => "App khởi động cùng Windows",
            Area::Services => "Dịch vụ bị lỗi",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Area::Events => "su_kien",
            Area::Crashes => "sap_tat_may",
            Area::Disks => "o_dia",
            Area::Performance => "cpu_ram",
            Area::Drivers => "driver",
            Area::Startup => "khoi_dong",
            Area::Services => "dich_vu",
        }
    }
}

/// Đọc được một nhóm quét tới đâu. "Không đọc được" KHÔNG có nghĩa là bình thường.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SectionStatus {
    Read,
    /// Đọc được một phần; danh sách ghi rõ phần nào thiếu và vì sao.
    Partial(Vec<String>),
    Unreadable(String),
    NotRun,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub area: Area,
    pub status: SectionStatus,
    /// Ghi chú thêm (ví dụ "CPU đang dùng 12%").
    pub notes: Vec<String>,
}

impl Section {
    pub fn status_text(&self) -> String {
        match &self.status {
            SectionStatus::Read => "Đã đọc".into(),
            SectionStatus::Partial(miss) => {
                format!("Đọc được một phần. Thiếu: {}", miss.join("; "))
            }
            SectionStatus::Unreadable(r) => format!("Không đọc được: {r}"),
            SectionStatus::NotRun => "Chưa quét (đã dừng)".into(),
        }
    }
}

/// Một sự kiện thô đọc từ Event Viewer (đã cắt ngắn trong PowerShell).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawEvent {
    pub log: String,
    pub provider: String,
    pub id: u32,
    /// 1 = Nghiêm trọng, 2 = Lỗi, 3 = Cảnh báo (theo Event Viewer).
    pub level: u8,
    /// Giây Unix UTC; `None` nếu không đọc được giờ.
    pub time: Option<i64>,
    /// Thuộc tính đầu tiên của sự kiện (ví dụ tên app bị sập).
    pub first_property: String,
    pub message: String,
}

/// Một bằng chứng đã gộp.
#[derive(Debug, Clone, PartialEq)]
pub struct Evidence {
    /// "E1", "E2"... gán sau khi gộp và sắp xếp.
    pub id: String,
    pub area: Area,
    /// Nguồn lỗi, ví dụ "Microsoft-Windows-Kernel-Power", "PCTool.Devices".
    pub source: String,
    /// Mã sự kiện / mã lỗi dạng chữ, ví dụ "41", "43", "volume.full".
    pub code: String,
    pub severity: Severity,
    pub count: u32,
    pub first_seen: Option<i64>,
    pub last_seen: Option<i64>,
    /// Tóm tắt tiếng Việt do APP viết (không phải AI).
    pub summary: String,
    /// Trích đoạn dữ liệu gốc (đã che), tối đa [`SAMPLE_MAX_CHARS`] ký tự.
    pub sample: String,
}

pub const SAMPLE_MAX_CHARS: usize = 300;
/// Giữ tối đa bao nhiêu bằng chứng sau khi gộp (nặng nhất, nhiều lần nhất trước).
pub const MAX_EVIDENCE: usize = 80;

/// Cắt chữ theo số ký tự (không cắt giữa ký tự tiếng Việt), thêm "…" nếu bị cắt.
pub fn truncate_chars(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Gom khoảng trắng/xuống dòng thừa thành một dấu cách.
pub fn squash_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Một sự kiện đã biết: tên dễ hiểu và mức độ. Chỉ là nhãn hiển thị của app; giải thích
/// chi tiết nằm trong Sổ tay lỗi.
struct Known {
    provider: &'static str,
    id: u32,
    area: Area,
    severity: Severity,
    summary: &'static str,
}

const KNOWN: &[Known] = &[
    Known {
        provider: "Microsoft-Windows-Kernel-Power",
        id: 41,
        area: Area::Crashes,
        severity: Severity::Critical,
        summary: "Máy khởi động lại mà không tắt đúng cách (treo, mất điện, màn hình xanh hoặc lỗi nguồn)",
    },
    Known {
        provider: "EventLog",
        id: 6008,
        area: Area::Crashes,
        severity: Severity::Warning,
        summary: "Lần tắt máy trước bị bất thường",
    },
    Known {
        provider: "Microsoft-Windows-WER-SystemErrorReporting",
        id: 1001,
        area: Area::Crashes,
        severity: Severity::Critical,
        summary: "Máy khởi động lại sau lỗi màn hình xanh (bugcheck)",
    },
    Known {
        provider: "Application Error",
        id: 1000,
        area: Area::Crashes,
        severity: Severity::Warning,
        summary: "Một ứng dụng bị sập",
    },
    Known {
        provider: "Application Hang",
        id: 1002,
        area: Area::Crashes,
        severity: Severity::Warning,
        summary: "Một ứng dụng bị treo (không phản hồi) và bị đóng",
    },
    Known {
        provider: "Ntfs",
        id: 55,
        area: Area::Disks,
        severity: Severity::Critical,
        summary: "Cấu trúc hệ thống file trên ổ bị hỏng",
    },
    Known {
        provider: "Ntfs",
        id: 98,
        area: Area::Disks,
        severity: Severity::Warning,
        summary: "Ổ cần kiểm tra lỗi (chkdsk) toàn bộ",
    },
    Known {
        provider: "disk",
        id: 7,
        area: Area::Disks,
        severity: Severity::Critical,
        summary: "Ổ đĩa báo có khối hỏng (bad block)",
    },
    Known {
        provider: "disk",
        id: 11,
        area: Area::Disks,
        severity: Severity::Critical,
        summary: "Bộ điều khiển báo lỗi trên ổ đĩa",
    },
    Known {
        provider: "disk",
        id: 51,
        area: Area::Disks,
        severity: Severity::Warning,
        summary: "Lỗi khi ghi/đọc trang bộ nhớ ảo xuống ổ đĩa",
    },
    Known {
        provider: "disk",
        id: 153,
        area: Area::Disks,
        severity: Severity::Warning,
        summary: "Ổ đĩa phải thử lại thao tác đọc/ghi",
    },
    Known {
        provider: "disk",
        id: 157,
        area: Area::Disks,
        severity: Severity::Warning,
        summary: "Ổ đĩa bị rút ra đột ngột",
    },
    Known {
        provider: "Service Control Manager",
        id: 7000,
        area: Area::Services,
        severity: Severity::Warning,
        summary: "Một dịch vụ không khởi động được",
    },
    Known {
        provider: "Service Control Manager",
        id: 7001,
        area: Area::Services,
        severity: Severity::Warning,
        summary: "Một dịch vụ không chạy vì dịch vụ nó cần bị lỗi",
    },
    Known {
        provider: "Service Control Manager",
        id: 7009,
        area: Area::Services,
        severity: Severity::Warning,
        summary: "Một dịch vụ khởi động quá lâu",
    },
    Known {
        provider: "Service Control Manager",
        id: 7011,
        area: Area::Services,
        severity: Severity::Warning,
        summary: "Một dịch vụ không phản hồi kịp",
    },
    Known {
        provider: "Service Control Manager",
        id: 7023,
        area: Area::Services,
        severity: Severity::Warning,
        summary: "Một dịch vụ dừng kèm lỗi",
    },
    Known {
        provider: "Service Control Manager",
        id: 7031,
        area: Area::Services,
        severity: Severity::Warning,
        summary: "Một dịch vụ dừng bất ngờ",
    },
    Known {
        provider: "Service Control Manager",
        id: 7034,
        area: Area::Services,
        severity: Severity::Warning,
        summary: "Một dịch vụ dừng bất ngờ",
    },
];

fn known(provider: &str, id: u32) -> Option<&'static Known> {
    let p = normalize_source(provider);
    KNOWN
        .iter()
        .find(|k| k.id == id && normalize_source(k.provider) == p)
}

/// So sánh nguồn lỗi: không phân biệt hoa/thường, bỏ tiền tố "Microsoft-Windows-".
pub fn normalize_source(s: &str) -> String {
    let l = s.trim().to_lowercase();
    l.strip_prefix("microsoft-windows-")
        .unwrap_or(&l)
        .to_string()
}

/// So sánh mã: bỏ chữ "code"/"mã", khoảng trắng; mã hex 0x... viết thường và bỏ số 0 đầu.
pub fn normalize_code(s: &str) -> String {
    let l = s.trim().to_lowercase();
    let l = l
        .strip_prefix("code")
        .or_else(|| l.strip_prefix("mã"))
        .unwrap_or(&l)
        .trim()
        .to_string();
    if let Some(hex) = l.strip_prefix("0x") {
        let t = hex.trim_start_matches('0');
        return format!("0x{}", if t.is_empty() { "0" } else { t });
    }
    l
}

fn level_severity(level: u8) -> Severity {
    match level {
        1 => Severity::Critical,
        2 => Severity::Warning,
        _ => Severity::Info,
    }
}

/// Gộp sự kiện trùng (cùng nguồn + cùng mã) thành một bằng chứng, đếm số lần, giữ lần đầu/lần cuối
/// và trích đoạn của lần gần nhất. Sự kiện giống hệt nhau (đọc trùng từ hai đoạn quét) chỉ tính một.
pub fn group_events(events: &[RawEvent], default_area: Area, masker: &Masker) -> Vec<Evidence> {
    let mut seen = std::collections::HashSet::new();
    let mut groups: HashMap<(String, u32), Vec<&RawEvent>> = HashMap::new();
    let mut order: Vec<(String, u32)> = Vec::new();
    for e in events {
        if !seen.insert((e.provider.to_lowercase(), e.id, e.time, e.message.clone())) {
            continue;
        }
        let key = (normalize_source(&e.provider), e.id);
        if !groups.contains_key(&key) {
            order.push(key.clone());
        }
        groups.entry(key).or_default().push(e);
    }

    order
        .into_iter()
        .map(|key| {
            let list = &groups[&key];
            let latest = list
                .iter()
                .max_by_key(|e| e.time.unwrap_or(i64::MIN))
                .expect("nhóm không rỗng");
            let k = known(&latest.provider, latest.id);
            let worst_level = list.iter().map(|e| e.level).min().unwrap_or(2);
            let (area, severity, base) = match k {
                Some(k) => (k.area, k.severity, k.summary.to_string()),
                None => (
                    default_area,
                    level_severity(worst_level),
                    format!("Lỗi từ {} (mã {})", latest.provider, latest.id),
                ),
            };
            let who = squash_whitespace(&latest.first_property);
            let summary = if k.is_some()
                && !who.is_empty()
                && matches!(area, Area::Crashes | Area::Services)
                && latest.id != 41
            {
                format!("{base}: {}", truncate_chars(&who, 80))
            } else {
                base
            };
            Evidence {
                id: String::new(),
                area,
                source: latest.provider.clone(),
                code: latest.id.to_string(),
                severity,
                count: u32::try_from(list.len()).unwrap_or(u32::MAX),
                first_seen: list.iter().filter_map(|e| e.time).min(),
                last_seen: list.iter().filter_map(|e| e.time).max(),
                summary: masker.mask(&summary),
                sample: masker.mask(&truncate_chars(
                    &squash_whitespace(&latest.message),
                    SAMPLE_MAX_CHARS,
                )),
            }
        })
        .collect()
}

/// Sắp xếp (nặng nhất, nhiều lần nhất, gần nhất trước), cắt còn [`MAX_EVIDENCE`], rồi đánh mã E1, E2...
/// Trả về số bằng chứng bị bỏ do quá nhiều.
pub fn finalize(list: &mut Vec<Evidence>) -> usize {
    list.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then(b.count.cmp(&a.count))
            .then(b.last_seen.cmp(&a.last_seen))
            .then(a.source.cmp(&b.source))
            .then(a.code.cmp(&b.code))
    });
    let dropped = list.len().saturating_sub(MAX_EVIDENCE);
    list.truncate(MAX_EVIDENCE);
    for (i, e) in list.iter_mut().enumerate() {
        e.id = format!("E{}", i + 1);
    }
    dropped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(provider: &str, id: u32, level: u8, time: i64, msg: &str) -> RawEvent {
        RawEvent {
            log: "System".into(),
            provider: provider.into(),
            id,
            level,
            time: Some(time),
            first_property: String::new(),
            message: msg.into(),
        }
    }

    #[test]
    fn same_source_and_code_are_grouped_and_counted() {
        let list = vec![
            ev("Microsoft-Windows-Kernel-Power", 41, 1, 100, "cũ"),
            ev("Microsoft-Windows-Kernel-Power", 41, 1, 300, "mới nhất"),
            ev("Microsoft-Windows-Kernel-Power", 41, 1, 200, "giữa"),
        ];
        let g = group_events(&list, Area::Events, &Masker::default());
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].count, 3);
        assert_eq!(g[0].first_seen, Some(100));
        assert_eq!(g[0].last_seen, Some(300));
        assert_eq!(g[0].sample, "mới nhất");
        assert_eq!(g[0].severity, Severity::Critical);
        assert_eq!(g[0].area, Area::Crashes);
    }

    #[test]
    fn same_code_from_different_sources_stays_separate() {
        let list = vec![ev("disk", 7, 2, 1, "a"), ev("SomeApp", 7, 2, 1, "b")];
        let g = group_events(&list, Area::Events, &Masker::default());
        assert_eq!(g.len(), 2);
        assert_eq!(
            g.iter().find(|e| e.source == "SomeApp").unwrap().summary,
            "Lỗi từ SomeApp (mã 7)"
        );
    }

    #[test]
    fn identical_events_read_twice_count_once() {
        let a = ev("EventLog", 6008, 2, 5, "x");
        let g = group_events(&[a.clone(), a], Area::Events, &Masker::default());
        assert_eq!(g[0].count, 1);
    }

    #[test]
    fn sample_is_trimmed_squashed_and_masked() {
        let long = format!("dòng 1\r\n\r\n  C:\\Users\\zen\\a {}", "x".repeat(500));
        let g = group_events(&[ev("X", 1, 2, 1, &long)], Area::Events, &Masker::default());
        assert!(g[0].sample.starts_with("dòng 1 C:\\Users\\<người dùng>\\a"));
        assert!(g[0].sample.chars().count() <= SAMPLE_MAX_CHARS + 20);
    }

    #[test]
    fn unknown_level_mapping() {
        let g = group_events(&[ev("X", 1, 3, 1, "")], Area::Events, &Masker::default());
        assert_eq!(g[0].severity, Severity::Info);
        assert_eq!(g[0].area, Area::Events);
    }

    #[test]
    fn finalize_sorts_numbers_and_caps() {
        let mut list: Vec<Evidence> = (0..(MAX_EVIDENCE + 5))
            .map(|i| Evidence {
                id: String::new(),
                area: Area::Events,
                source: format!("s{i}"),
                code: "1".into(),
                severity: if i == 50 {
                    Severity::Critical
                } else {
                    Severity::Info
                },
                count: 1,
                first_seen: None,
                last_seen: None,
                summary: String::new(),
                sample: String::new(),
            })
            .collect();
        let dropped = finalize(&mut list);
        assert_eq!(dropped, 5);
        assert_eq!(list.len(), MAX_EVIDENCE);
        assert_eq!(list[0].source, "s50");
        assert_eq!(list[0].id, "E1");
        assert_eq!(list[1].id, "E2");
    }

    #[test]
    fn code_and_source_normalization() {
        assert_eq!(normalize_code("Code 43"), "43");
        assert_eq!(normalize_code("0x0000009F"), "0x9f");
        assert_eq!(normalize_code(" 41 "), "41");
        assert_eq!(
            normalize_source("Microsoft-Windows-Kernel-Power"),
            "kernel-power"
        );
        assert_eq!(normalize_source("Kernel-Power"), "kernel-power");
    }
}
