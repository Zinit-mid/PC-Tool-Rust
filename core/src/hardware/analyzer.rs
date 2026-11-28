//! Đọc [`HardwareReport`] và đưa ra các vấn đề. Chỉ báo, không có cách sửa tự động:
//! phần cứng hỏng hoặc pin chai thì app không sửa được.

use super::report::{HardwareReport, format_bytes, whole};
use crate::framework::{Finding, Severity};

const GB: f64 = 1_073_741_824.0;
/// Máy chạy liên tục từ bao nhiêu ngày thì nhắc khởi động lại.
const LONG_UPTIME_DAYS: i64 = 14;

/// `now` là giây Unix hiện tại (truyền vào để kiểm thử được).
pub fn analyze(report: &HardwareReport, now: i64) -> Vec<Finding> {
    let mut list = Vec::new();

    for d in &report.disks {
        let detail = format!(
            "HealthStatus={}; OperationalStatus={}",
            d.health_status, d.operational_status
        );
        let finding = match d.health_status.to_lowercase().as_str() {
            "unhealthy" => Finding::new(
                "disk.unhealthy",
                format!("Ổ cứng {} báo hỏng", d.name),
                "Windows báo ổ cứng này không còn khỏe. Hãy sao lưu dữ liệu quan trọng ngay và nên thay ổ mới.",
                Severity::Critical,
            ),
            "warning" => Finding::new(
                "disk.warning",
                format!("Ổ cứng {} có dấu hiệu yếu", d.name),
                "Windows báo ổ cứng này có cảnh báo sức khỏe. Nên sao lưu dữ liệu quan trọng sớm.",
                Severity::Warning,
            ),
            _ => continue,
        };
        list.push(Finding {
            technical_detail: Some(detail),
            ..finding
        });
    }

    for v in report.volumes.iter().filter(|v| v.size_bytes > 0) {
        let free = v.free_percent();
        let (free_text, pct) = (format_bytes(v.free_bytes), whole(free));
        if free < 5.0 {
            list.push(Finding::new(
                "volume.full",
                format!("Ổ {} gần đầy", v.letter),
                format!("Chỉ còn trống {free_text} ({pct}%). Ổ quá đầy làm máy chậm và Windows Update dễ lỗi."),
                Severity::Critical,
            ));
        } else if free < 10.0 {
            list.push(Finding::new(
                "volume.low",
                format!("Ổ {} sắp đầy", v.letter),
                format!("Còn trống {free_text} ({pct}%). Nên dọn bớt file."),
                Severity::Warning,
            ));
        }
    }

    if report.total_ram_bytes > 0 {
        let gb = report.total_ram_bytes as f64 / GB;
        let ram = format_bytes(report.total_ram_bytes);
        if gb < 4.0 {
            list.push(Finding::new(
                "ram.low",
                "RAM ít",
                format!("Máy chỉ có {ram} RAM, dễ bị chậm khi mở nhiều chương trình. Nên nâng lên ít nhất 8 GB."),
                Severity::Warning,
            ));
        } else if gb < 8.0 {
            list.push(Finding::new(
                "ram.modest",
                "RAM ở mức vừa phải",
                format!("Máy có {ram} RAM. Dùng văn phòng ổn, nhưng nâng lên 8 GB sẽ mượt hơn."),
                Severity::Info,
            ));
        }
    }

    if let Some(wear) = report.battery.as_ref().and_then(|b| b.wear_percent()) {
        let left = whole(100.0 - wear);
        if wear >= 60.0 {
            list.push(Finding::new(
                "battery.worn",
                "Pin đã chai nhiều",
                format!("Pin chỉ còn khoảng {left}% dung lượng so với lúc mới. Nên thay pin."),
                Severity::Critical,
            ));
        } else if wear >= 40.0 {
            list.push(Finding::new(
                "battery.aging",
                "Pin bắt đầu chai",
                format!("Pin còn khoảng {left}% dung lượng so với lúc mới."),
                Severity::Warning,
            ));
        }
    }

    if let Some(boot) = report.os.as_ref().and_then(|o| o.last_boot)
        && now.saturating_sub(boot) >= LONG_UPTIME_DAYS * 86_400
    {
        list.push(Finding::new(
            "os.long-uptime",
            "Máy chưa khởi động lại hơn 14 ngày",
            "Khởi động lại giúp giải phóng RAM và hoàn tất các bản cập nhật Windows đang chờ.",
            Severity::Info,
        ));
    }

    // Nặng nhất lên đầu, cùng mức thì theo tên.
    list.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.title.cmp(&b.title))
    });
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::{BatteryInfo, DiskInfo, OsInfo, VolumeInfo, parse_iso8601};

    const GB: i64 = 1_073_741_824;
    const DAY: i64 = 86_400;

    fn now() -> i64 {
        parse_iso8601("2026-11-20T12:00:00Z").unwrap()
    }

    fn os(last_boot: i64) -> OsInfo {
        OsInfo {
            caption: "Windows 11".into(),
            version: "10".into(),
            build: "22631".into(),
            architecture: "64-bit".into(),
            last_boot: Some(last_boot),
        }
    }

    fn battery(design: i64, full: i64, charge: Option<i32>) -> BatteryInfo {
        BatteryInfo {
            design_capacity: design,
            full_charge_capacity: full,
            charge_percent: charge,
        }
    }

    fn healthy() -> HardwareReport {
        HardwareReport {
            total_ram_bytes: 16 * GB,
            disks: vec![DiskInfo::new("SSD", "SSD", 500 * GB, "Healthy", "OK")],
            volumes: vec![VolumeInfo::new("C:", "", 500 * GB, 200 * GB)],
            os: Some(os(now() - 2 * DAY)),
            ..Default::default()
        }
    }

    fn single(report: &HardwareReport) -> Finding {
        let mut list = analyze(report, now());
        assert_eq!(list.len(), 1, "{list:?}");
        list.remove(0)
    }

    #[test]
    fn healthy_machine_has_no_findings() {
        assert!(analyze(&healthy(), now()).is_empty());
    }

    #[test]
    fn disk_health_is_reported() {
        for (health, expected) in [
            ("Unhealthy", Severity::Critical),
            ("Warning", Severity::Warning),
        ] {
            let report = HardwareReport {
                disks: vec![DiskInfo::new("HDD", "HDD", 1000 * GB, health, "OK")],
                ..Default::default()
            };

            let f = single(&report);

            assert_eq!(f.severity, expected);
            assert!(f.title.contains("HDD"));
            assert!(f.fixes.is_empty()); // phần cứng hỏng thì app không tự sửa
            assert!(f.technical_detail.unwrap().contains(health));
        }
    }

    #[test]
    fn unknown_disk_health_is_not_reported_as_problem() {
        let report = HardwareReport {
            disks: vec![DiskInfo::new("X", "", GB, "", "")],
            ..Default::default()
        };

        assert!(analyze(&report, now()).is_empty());
    }

    #[test]
    fn low_free_space_is_reported() {
        for (free_percent, expected) in [(4, Severity::Critical), (9, Severity::Warning)] {
            let report = HardwareReport {
                volumes: vec![VolumeInfo::new("D:", "", 100 * GB, free_percent * GB)],
                ..Default::default()
            };

            assert_eq!(single(&report).severity, expected);
        }
    }

    #[test]
    fn volume_with_zero_size_is_ignored() {
        let report = HardwareReport {
            volumes: vec![VolumeInfo::new("E:", "", 0, 0)],
            ..Default::default()
        };

        assert!(analyze(&report, now()).is_empty());
    }

    #[test]
    fn low_ram_is_reported() {
        for (gb, expected) in [(2, Severity::Warning), (6, Severity::Info)] {
            let report = HardwareReport {
                total_ram_bytes: gb * GB,
                ..Default::default()
            };

            assert_eq!(single(&report).severity, expected);
        }
    }

    #[test]
    fn worn_battery_is_reported() {
        // chai 45% → cảnh báo, chai 70% → nghiêm trọng
        for (full, expected) in [(55_000, Severity::Warning), (30_000, Severity::Critical)] {
            let report = HardwareReport {
                battery: Some(battery(100_000, full, None)),
                ..Default::default()
            };

            assert_eq!(single(&report).severity, expected);
        }
    }

    #[test]
    fn good_battery_is_not_reported() {
        let report = HardwareReport {
            battery: Some(battery(50_000, 48_000, Some(90))),
            ..Default::default()
        };

        assert!(analyze(&report, now()).is_empty());
    }

    #[test]
    fn long_uptime_is_info() {
        let report = HardwareReport {
            os: Some(os(now() - 20 * DAY)),
            ..Default::default()
        };

        assert_eq!(single(&report).severity, Severity::Info);
    }

    #[test]
    fn findings_are_sorted_most_severe_first() {
        let report = HardwareReport {
            total_ram_bytes: 6 * GB,
            disks: vec![DiskInfo::new("D", "HDD", GB, "Unhealthy", "OK")],
            ..Default::default()
        };

        let severities: Vec<Severity> =
            analyze(&report, now()).iter().map(|f| f.severity).collect();

        assert_eq!(severities, [Severity::Critical, Severity::Info]);
    }

    // Thêm so với bản C#: kiểm tra đúng ngưỡng.

    #[test]
    fn thresholds_are_exact() {
        // Đúng 5% trống → chỉ "sắp đầy"; đúng 10% → không báo.
        let vol = |free| HardwareReport {
            volumes: vec![VolumeInfo::new("C:", "", 100 * GB, free * GB)],
            ..Default::default()
        };
        assert_eq!(single(&vol(5)).id, "volume.low");
        assert!(analyze(&vol(10), now()).is_empty());

        // Đúng 8 GB RAM → không báo; đúng 4 GB → chỉ "vừa phải".
        let ram = |gb| HardwareReport {
            total_ram_bytes: gb * GB,
            ..Default::default()
        };
        assert!(analyze(&ram(8), now()).is_empty());
        assert_eq!(single(&ram(4)).id, "ram.modest");

        // Đúng 14 ngày → nhắc; 13 ngày → không.
        let up = |days| HardwareReport {
            os: Some(os(now() - days * DAY)),
            ..Default::default()
        };
        assert_eq!(single(&up(14)).id, "os.long-uptime");
        assert!(analyze(&up(13), now()).is_empty());

        // Pin chai đúng 40% → cảnh báo, đúng 60% → nghiêm trọng.
        let bat = |full| HardwareReport {
            battery: Some(battery(100, full, None)),
            ..Default::default()
        };
        assert_eq!(single(&bat(60)).id, "battery.aging");
        assert_eq!(single(&bat(40)).id, "battery.worn");
    }

    #[test]
    fn messages_show_numbers() {
        let report = HardwareReport {
            volumes: vec![VolumeInfo::new("D:", "", 100 * GB, 4 * GB)],
            ..Default::default()
        };
        assert!(single(&report).cause.contains("4 GB (4%)"));

        let report = HardwareReport {
            battery: Some(battery(100, 30, None)),
            ..Default::default()
        };
        assert!(single(&report).cause.contains("khoảng 30%"));
    }
}
