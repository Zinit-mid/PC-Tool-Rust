//! Nút "Xuất báo cáo": báo cáo chữ (UTF-8, có BOM để Notepad đọc đúng dấu), đã che dữ liệu riêng tư.

use std::path::{Path, PathBuf};

use super::ai::{AiOutcome, AiStatus};
use super::evidence::Area;
use super::scan::{DoctorScan, NEEDS_ADMIN};
use crate::framework::atomic_file::write_atomic;
use crate::framework::{local_time, paths};

fn utc(secs: Option<i64>) -> String {
    match secs.and_then(|s| u64::try_from(s).ok()) {
        Some(s) => {
            let t = local_time::from_unix_utc(s);
            format!(
                "{:04}-{:02}-{:02} {} UTC",
                t.year,
                t.month,
                t.day,
                t.clock()
            )
        }
        None => "không rõ".into(),
    }
}

/// Nội dung báo cáo. Mọi chữ đi qua bộ che thêm một lần cho chắc.
pub fn to_text(scan: &DoctorScan, ai: Option<&AiOutcome>) -> String {
    let mut s = String::new();
    let mut line = |t: &str| {
        s.push_str(t);
        s.push_str("\r\n");
    };
    line("BÁO CÁO BÁC SĨ MÁY TÍNH (Tool PC)");
    line(&format!("Thời điểm quét: {}", utc(Some(scan.scanned_at))));
    line(
        "Dữ liệu chỉ xử lý trên máy này. Tên người dùng, tên máy, IP, mã máy, mật khẩu, khóa đã được che tự động; nên xem lại trước khi gửi người khác.",
    );
    match scan.is_admin {
        Some(true) => line("Quyền: Administrator."),
        Some(false) => line(&format!(
            "Quyền: KHÔNG phải Administrator. Có thể thiếu: {}.",
            NEEDS_ADMIN.join("; ")
        )),
        None => line("Quyền: không xác định được."),
    }
    if scan.cancelled {
        line("LƯU Ý: Đã bấm Dừng giữa chừng, kết quả chưa đầy đủ.");
    }
    line("");
    line("== CÁC PHẦN ĐÃ QUÉT ==");
    for a in Area::ALL {
        if let Some(sec) = scan.section(a) {
            line(&format!("- {}: {}", a.label(), sec.status_text()));
            for n in &sec.notes {
                line(&format!("    {n}"));
            }
        }
    }
    line("");
    line("== BẰNG CHỨNG (app tự quét, không phải AI) ==");
    if scan.evidence.is_empty() {
        line("Không thấy dấu hiệu lỗi trong các phần đọc được.");
    }
    for e in &scan.evidence {
        line(&format!(
            "[{}] {} | {} | nguồn {} | mã {} | {} lần | gần nhất {}",
            e.id,
            e.severity.label(),
            e.summary,
            e.source,
            e.code,
            e.count,
            utc(e.last_seen)
        ));
        if !e.sample.is_empty() {
            line(&format!("    {}", e.sample));
        }
    }
    if scan.dropped_evidence > 0 {
        line(&format!(
            "(Còn {} bằng chứng ít quan trọng hơn không ghi vào báo cáo.)",
            scan.dropped_evidence
        ));
    }
    line("");
    line("== GIẢI THÍCH CỦA AI (Ollama, chạy trên máy) ==");
    match ai {
        None => line("Chưa hỏi AI."),
        Some(out) => {
            match &out.status {
                AiStatus::Done => {}
                AiStatus::Partial(m) => line(&format!("Chỉ có giải thích một phần: {m}")),
                AiStatus::Unavailable(m) => line(&format!("Không có giải thích: {m}")),
            }
            for d in &out.diagnoses {
                line(&format!(
                    "* [{}] {} (độ chắc chắn: {})",
                    d.severity.label(),
                    d.title,
                    d.confidence.label()
                ));
                line(&format!("    Nguồn: {}", d.label));
                line(&format!(
                    "    Bằng chứng: {}",
                    if d.evidence_ids.is_empty() {
                        "không có".into()
                    } else {
                        d.evidence_ids.join(", ")
                    }
                ));
                line(&format!("    Nguyên nhân có thể: {}", d.cause));
                line(&format!("    Cách xử lý: {}", d.remedy));
                line(&format!("    Cần kiểm tra thêm: {}", d.more_checks));
                for n in &d.notebook {
                    for r in &n.references {
                        line(&format!("    Tham khảo: {r}"));
                    }
                }
                for a in &d.actions {
                    line(&format!(
                        "    Gợi ý: {} (chưa có nút sửa trong bản này)",
                        a.title
                    ));
                }
                for n in &d.app_notes {
                    line(&format!("    App ghi chú: {n}"));
                }
            }
            for w in &out.warnings {
                line(&format!("- {w}"));
            }
        }
    }
    // Link tham khảo không đi qua bộ che (bộ che có thể nhầm đường dẫn dài là khóa).
    s.split("\r\n")
        .map(|l| {
            if l.trim_start().starts_with("Tham khảo: https://") {
                l.to_string()
            } else {
                scan.masker.mask(l)
            }
        })
        .collect::<Vec<_>>()
        .join("\r\n")
}

/// Ghi báo cáo vào `dir` (mặc định `%ProgramData%\PCTool\reports`). Trả đường dẫn file.
pub fn save(
    scan: &DoctorScan,
    ai: Option<&AiOutcome>,
    dir: Option<&Path>,
) -> std::io::Result<PathBuf> {
    let dir = dir.map(Path::to_path_buf).unwrap_or_else(paths::report_dir);
    let t = local_time::now();
    let name = format!(
        "bac-si-may-tinh-{}-{}.txt",
        t.date_stamp(),
        t.clock().replace(':', "")
    );
    let path = dir.join(name);
    let mut bytes = "\u{FEFF}".as_bytes().to_vec();
    bytes.extend_from_slice(to_text(scan, ai).as_bytes());
    write_atomic(&path, &bytes)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::doctor::scan::test_support::*;
    use crate::framework::CancelToken;
    use crate::hardware::HardwareReport;

    #[test]
    fn report_lists_sections_evidence_and_is_masked() {
        let s = scanner(
            SYSTEM_OK,
            EVENTS_OK,
            CRASHES_OK,
            Ok(HardwareReport::default()),
        )
        .scan(&mut |_| {}, &CancelToken::new());
        let r = to_text(&s, None);
        assert!(r.contains("== CÁC PHẦN ĐÃ QUÉT =="));
        assert!(r.contains("Không đọc được") || r.contains("Đọc được một phần"));
        assert!(r.contains("[E1]"));
        assert!(r.contains("Chưa hỏi AI."));
        assert!(!r.contains(r"\Users\zen"));
        assert!(!r.contains("DESKTOP-ZEN1"));
    }

    #[test]
    fn report_explains_missing_ai() {
        let s = scanner(
            SYSTEM_OK,
            EVENTS_OK,
            CRASHES_OK,
            Ok(HardwareReport::default()),
        )
        .scan(&mut |_| {}, &CancelToken::new());
        let ai = AiOutcome {
            status: AiStatus::Unavailable("Ollama chưa chạy".into()),
            diagnoses: vec![],
            warnings: vec![],
            unsent_evidence: vec![],
        };
        assert!(to_text(&s, Some(&ai)).contains("Không có giải thích: Ollama chưa chạy"));
    }

    #[test]
    fn save_writes_bom_file() {
        let d = TestDir::new("doctor-report");
        let s = scanner(
            SYSTEM_OK,
            EVENTS_OK,
            CRASHES_OK,
            Ok(HardwareReport::default()),
        )
        .scan(&mut |_| {}, &CancelToken::new());
        let p = save(&s, None, Some(&d.path)).unwrap();
        let bytes = std::fs::read(p).unwrap();
        assert!(bytes.starts_with("\u{FEFF}".as_bytes()));
    }
}
