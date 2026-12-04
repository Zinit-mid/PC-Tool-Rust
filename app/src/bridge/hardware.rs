//! Màn hình Phần cứng: CHỈ ĐỌC (dùng được cả khi bật Chế độ an toàn).

use std::sync::Arc;

use pctool_core::framework::{CancelToken, Error};
use pctool_core::hardware::{HardwareReader, HardwareReport, analyze, format_bytes};
use serde::Serialize;

use super::AppState;
use super::findings::{FindingView, read_output, views};
use super::jobs::{EventSink, JobKind};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareView {
    /// Báo cáo chữ (hiển thị và để sao chép).
    pub text: String,
    pub findings: Vec<FindingView>,
    /// Các đoạn ngắn cho dòng chạy ở thanh trên: CPU, GPU, RAM, ổ đĩa, Windows.
    pub specs: Vec<String>,
}

/// Các đoạn cấu hình ngắn gọn (không hiện dung lượng card đồ họa vì Windows báo không chính xác).
pub fn spec_lines(r: &HardwareReport) -> Vec<String> {
    let mut v = Vec::new();
    for c in &r.cpus {
        v.push(format!(
            "CPU: {} ({} nhân / {} luồng)",
            c.name.trim(),
            c.cores,
            c.logical_processors
        ));
    }
    let mut gpus: Vec<&str> = Vec::new();
    for g in &r.gpus {
        let n = g.name.trim();
        if !n.is_empty() && !gpus.contains(&n) {
            gpus.push(n);
        }
    }
    for g in gpus {
        v.push(format!("GPU: {g}"));
    }
    if r.total_ram_bytes > 0 {
        let mut ram = format!("RAM: {}", format_bytes(r.total_ram_bytes));
        if r.ram_speed_mhz > 0 {
            ram.push_str(&format!(" ({} MHz)", r.ram_speed_mhz));
        }
        v.push(ram);
    }
    for d in &r.disks {
        let kind = match d.media_type.to_ascii_lowercase().as_str() {
            "ssd" => "SSD",
            "hdd" => "HDD",
            _ => "Ổ đĩa",
        };
        v.push(format!(
            "{kind}: {} ({})",
            d.name.trim(),
            format_bytes(d.size_bytes)
        ));
    }
    if let Some(os) = &r.os {
        let cap = os.caption.trim().trim_start_matches("Microsoft ").trim();
        v.push(format!("Windows: {cap} (bản {})", os.build));
    }
    v
}

pub fn read(
    reader: &dyn HardwareReader,
    now: i64,
    cancel: &CancelToken,
) -> Result<HardwareView, Error> {
    let report = reader.read(cancel)?;
    Ok(HardwareView {
        text: report.to_text(),
        findings: views(&analyze(&report, now)),
        specs: spec_lines(&report),
    })
}

/// Nút "Đọc thông số": chạy nền, kết quả nằm trong `data` của sự kiện "xong".
pub fn start_read(
    state: &AppState,
    sink: Arc<dyn EventSink>,
    reader: Arc<dyn HardwareReader>,
    now: fn() -> i64,
) -> Result<u64, String> {
    state.jobs.start_timed(
        sink,
        JobKind::ReadOnly,
        "Đọc thông số phần cứng",
        move |progress, cancel| {
            progress("Đang đọc thông số máy...");
            read_output(read(reader.as_ref(), now(), cancel), "Đã đọc thông số máy.")
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::JobEvent;
    use crate::bridge::test_support::{FakeRestorePoints, RecordingSink, TempDir};
    use pctool_core::framework::SettingsService;
    use pctool_core::hardware::{CpuInfo, HardwareReport, VolumeInfo};

    const GB: i64 = 1 << 30;

    struct FakeReader(Result<HardwareReport, Error>);

    impl HardwareReader for FakeReader {
        fn read(&self, cancel: &CancelToken) -> Result<HardwareReport, Error> {
            cancel.check()?;
            self.0.clone()
        }
    }

    fn report() -> HardwareReport {
        HardwareReport {
            cpus: vec![CpuInfo {
                name: "CPU Thử 9000".into(),
                cores: 8,
                logical_processors: 16,
                max_mhz: 3600,
            }],
            total_ram_bytes: 16 * GB,
            volumes: vec![VolumeInfo::new("C:", "", 100 * GB, 4 * GB)],
            ..Default::default()
        }
    }

    #[test]
    fn spec_lines_cover_cpu_gpu_ram_disk_windows() {
        use pctool_core::hardware::{DiskInfo, GpuInfo, OsInfo};
        let mut r = report();
        r.gpus = vec![
            GpuInfo {
                name: "GPU A".into(),
                driver_version: None,
                adapter_ram_bytes: 0,
            },
            GpuInfo {
                name: "GPU A".into(),
                driver_version: None,
                adapter_ram_bytes: 0,
            },
        ];
        r.ram_speed_mhz = 3200;
        r.disks = vec![DiskInfo {
            name: "Ổ thử".into(),
            media_type: "SSD".into(),
            size_bytes: 512 * GB,
            health_status: String::new(),
            operational_status: String::new(),
        }];
        r.os = Some(OsInfo {
            caption: "Microsoft Windows 11 Pro".into(),
            version: String::new(),
            build: "22631".into(),
            architecture: String::new(),
            last_boot: None,
        });
        let s = spec_lines(&r);
        assert_eq!(s[0], "CPU: CPU Thử 9000 (8 nhân / 16 luồng)");
        assert_eq!(s.iter().filter(|x| x.starts_with("GPU")).count(), 1);
        assert!(s.contains(&"RAM: 16 GB (3200 MHz)".to_string()), "{s:?}");
        assert!(s.contains(&"SSD: Ổ thử (512 GB)".to_string()), "{s:?}");
        assert_eq!(s.last().unwrap(), "Windows: Windows 11 Pro (bản 22631)");
    }

    #[test]
    fn read_gives_text_and_findings() {
        let v = read(
            &FakeReader(Ok(report())),
            1_700_000_000,
            &CancelToken::new(),
        )
        .unwrap();
        assert!(v.text.contains("CPU Thử 9000"), "{}", v.text);
        assert!(
            v.findings.iter().any(|f| f.severity == "critical"),
            "ổ C còn 4% phải báo nghiêm trọng: {:?}",
            v.findings
        );
    }

    #[test]
    fn background_read_sends_data_or_error() {
        let dir = TempDir::new("hw-read");
        let st = AppState::new(
            Arc::new(SettingsService::open(dir.0.join("s.json"))),
            Arc::new(FakeRestorePoints::default()),
        );
        // Chế độ an toàn không chặn việc chỉ đọc.
        st.settings.set_safe_mode(true);
        let sink = RecordingSink::new();
        let id = start_read(&st, sink.clone(), Arc::new(FakeReader(Ok(report()))), || 0).unwrap();
        match sink.wait_done(id).last() {
            Some(JobEvent::Done {
                outcome,
                data: Some(d),
                ..
            }) => {
                assert_eq!(*outcome, "succeeded");
                assert!(d["text"].as_str().unwrap().contains("CPU"));
                assert!(d["findings"].is_array());
            }
            other => panic!("{other:?}"),
        }

        let id = start_read(
            &st,
            sink.clone(),
            Arc::new(FakeReader(Err(Error::other("Không chạy được PowerShell")))),
            || 0,
        )
        .unwrap();
        match sink.wait_done(id).last() {
            Some(JobEvent::Done {
                outcome,
                message,
                data,
                ..
            }) => {
                assert_eq!(*outcome, "failed");
                assert_eq!(message, "Không chạy được PowerShell");
                assert!(data.is_none());
            }
            other => panic!("{other:?}"),
        }
    }
}
