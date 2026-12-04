//! Cấu hình máy (chỉ ĐỌC): số luồng CPU, RAM, ổ hệ thống HDD hay SSD, bản Windows.
//! Dùng để xếp máy Yếu / Trung bình / Mạnh. Viết lại từ PCTool.Core/Perf/MachineProfile.cs.
//!
//! Ngưỡng (rõ ràng, có test):
//! - YẾU nếu có ít nhất một: RAM dưới 6 GB; ổ hệ thống là HDD; CPU từ 2 luồng trở xuống;
//!   CPU từ 4 luồng trở xuống VÀ RAM dưới 8 GB.
//! - MẠNH nếu đủ cả: CPU từ 8 luồng, RAM từ 15 GB (máy 16 GB thường báo 15,x GB), ổ hệ thống SSD.
//! - Còn lại là TRUNG BÌNH. Không rõ loại ổ thì không xếp Mạnh (cho chắc).

use crate::framework::{CancelToken, Error};
use crate::system::ScriptRunner;
use crate::system::registry::{Hive, RegKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineTier {
    Weak,
    Medium,
    Strong,
}

impl MachineTier {
    pub fn text(self) -> &'static str {
        match self {
            MachineTier::Weak => "Yếu",
            MachineTier::Medium => "Trung bình",
            MachineTier::Strong => "Mạnh",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskKind {
    Unknown,
    Hdd,
    Ssd,
}

impl DiskKind {
    pub fn text(self) -> &'static str {
        match self {
            DiskKind::Hdd => "HDD (ổ cơ)",
            DiskKind::Ssd => "SSD",
            DiskKind::Unknown => "không rõ loại",
        }
    }
}

const GIB: u64 = 1_073_741_824;
const WEAK_RAM: u64 = 6 * GIB;
const MEDIUM_RAM: u64 = 8 * GIB;
const STRONG_RAM: u64 = 15 * GIB;
const WINDOWS_11_BUILD: u32 = 22_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineProfile {
    pub logical_cpus: u32,
    pub total_ram: u64,
    pub free_ram: u64,
    pub system_disk: DiskKind,
    /// 0 = không rõ.
    pub windows_build: u32,
}

impl MachineProfile {
    pub fn weak_reasons(&self) -> Vec<&'static str> {
        let mut r = Vec::new();
        if self.total_ram > 0 && self.total_ram < WEAK_RAM {
            r.push("RAM dưới 6 GB");
        }
        if self.system_disk == DiskKind::Hdd {
            r.push("ổ hệ thống là HDD");
        }
        if self.logical_cpus > 0 && self.logical_cpus <= 2 {
            r.push("CPU chỉ có 2 luồng trở xuống");
        } else if self.logical_cpus > 0
            && self.logical_cpus <= 4
            && self.total_ram > 0
            && self.total_ram < MEDIUM_RAM
        {
            r.push("CPU 4 luồng trở xuống và RAM dưới 8 GB");
        }
        r
    }

    pub fn tier(&self) -> MachineTier {
        if !self.weak_reasons().is_empty() {
            MachineTier::Weak
        } else if self.logical_cpus >= 8
            && self.total_ram >= STRONG_RAM
            && self.system_disk == DiskKind::Ssd
        {
            MachineTier::Strong
        } else {
            MachineTier::Medium
        }
    }

    pub fn describe(&self) -> String {
        let os = if self.windows_build == 0 {
            "Windows (không rõ bản)".to_string()
        } else {
            format!(
                "Windows {} (bản {})",
                if self.windows_build >= WINDOWS_11_BUILD {
                    "11"
                } else {
                    "10"
                },
                self.windows_build
            )
        };
        let text = format!(
            "CPU {} luồng, RAM {} GB (trống {} GB), ổ hệ thống {}, {os} → máy {}",
            self.logical_cpus,
            gb(self.total_ram),
            gb(self.free_ram),
            self.system_disk.text(),
            self.tier().text()
        );
        let why = self.weak_reasons();
        if why.is_empty() {
            text
        } else {
            format!("{text} (vì {})", why.join("; "))
        }
    }
}

fn gb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / GIB as f64).replace('.', ",")
}

/// Tìm ổ vật lý chứa ổ hệ thống (thường là C:) rồi lấy loại ổ. Chỉ ĐỌC. Giống bản C#.
pub const DISK_SCRIPT: &str = r#"$ErrorActionPreference = 'SilentlyContinue'
$letter = $env:SystemDrive.Substring(0, 1)
$n = (Get-Partition -DriveLetter $letter | Get-Disk).Number
$p = Get-PhysicalDisk | Where-Object { "$($_.DeviceId)" -eq "$n" } | Select-Object -First 1
"$($p.MediaType)|$($p.SpindleSpeed)|$($p.BusType)"
"#;

/// Đọc dòng "MediaType|SpindleSpeed|BusType". NVMe luôn là SSD; MediaType không rõ thì xem
/// tốc độ quay (0 = SSD; 4294967295 nghĩa là "không rõ").
pub fn parse_disk(output: &str) -> DiskKind {
    let line = output
        .lines()
        .map(str::trim)
        .filter(|l| l.contains('|'))
        .last()
        .unwrap_or("");
    let mut parts = line.split('|').map(str::trim);
    let media = parts.next().unwrap_or("");
    let spin = parts.next().unwrap_or("");
    let bus = parts.next().unwrap_or("");
    if media.eq_ignore_ascii_case("HDD") || media == "3" {
        return DiskKind::Hdd;
    }
    if media.eq_ignore_ascii_case("SSD") || media == "4" {
        return DiskKind::Ssd;
    }
    if bus.eq_ignore_ascii_case("NVMe") || bus == "17" {
        return DiskKind::Ssd;
    }
    match spin.parse::<u64>() {
        Ok(0) => DiskKind::Ssd,
        Ok(rpm) if rpm < u32::MAX as u64 => DiskKind::Hdd,
        _ => DiskKind::Unknown,
    }
}

fn windows_build() -> u32 {
    RegKey::open(
        Hive::LocalMachine,
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
    )
    .and_then(|k| k.value("CurrentBuildNumber"))
    .and_then(|v| v.number())
    .and_then(|n| u32::try_from(n).ok())
    .unwrap_or(0)
}

/// Đọc cấu hình máy. Không đọc được loại ổ thì để `Unknown` (không lỗi).
pub fn read_profile(run: &dyn ScriptRunner, cancel: &CancelToken) -> Result<MachineProfile, Error> {
    let (total, free) = super::win::memory_status();
    let disk = match run.run(DISK_SCRIPT, cancel) {
        Ok(r) => parse_disk(&r.output),
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(_) => DiskKind::Unknown,
    };
    Ok(MachineProfile {
        logical_cpus: std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1),
        total_ram: total,
        free_ram: free,
        system_disk: disk,
        windows_build: windows_build(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::PowerShellOutput;

    pub(crate) fn p(cpus: u32, ram_gb: f64, disk: DiskKind) -> MachineProfile {
        MachineProfile {
            logical_cpus: cpus,
            total_ram: (ram_gb * GIB as f64) as u64,
            free_ram: GIB,
            system_disk: disk,
            windows_build: 19045,
        }
    }

    // Tương đương MachineProfileTests (C#).
    #[test]
    fn tiers_follow_documented_thresholds() {
        assert_eq!(p(4, 4.0, DiskKind::Ssd).tier(), MachineTier::Weak);
        assert_eq!(p(8, 16.0, DiskKind::Hdd).tier(), MachineTier::Weak);
        assert_eq!(p(2, 16.0, DiskKind::Ssd).tier(), MachineTier::Weak);
        assert_eq!(p(4, 7.9, DiskKind::Ssd).tier(), MachineTier::Weak);
        assert_eq!(p(4, 8.0, DiskKind::Ssd).tier(), MachineTier::Medium);
        assert_eq!(p(8, 15.9, DiskKind::Ssd).tier(), MachineTier::Strong);
        assert_eq!(p(8, 15.9, DiskKind::Unknown).tier(), MachineTier::Medium);
        assert_eq!(p(6, 32.0, DiskKind::Ssd).tier(), MachineTier::Medium);
    }

    #[test]
    fn unknown_values_do_not_make_machine_weak() {
        let m = MachineProfile {
            logical_cpus: 0,
            total_ram: 0,
            free_ram: 0,
            system_disk: DiskKind::Unknown,
            windows_build: 0,
        };
        assert_eq!(m.tier(), MachineTier::Medium);
    }

    #[test]
    fn describe_lists_reasons() {
        let d = p(4, 4.0, DiskKind::Hdd).describe();
        assert!(d.starts_with("CPU 4 luồng, RAM 4,0 GB (trống 1,0 GB), ổ hệ thống HDD (ổ cơ), Windows 10 (bản 19045) → máy Yếu (vì "), "{d}");
        assert!(
            d.contains("RAM dưới 6 GB; ổ hệ thống là HDD; CPU 4 luồng trở xuống và RAM dưới 8 GB"),
            "{d}"
        );
        let mut s = p(16, 32.0, DiskKind::Ssd);
        s.windows_build = 26100;
        assert!(s.describe().ends_with("Windows 11 (bản 26100) → máy Mạnh"));
    }

    #[test]
    fn disk_parsing() {
        assert_eq!(parse_disk("HDD|7200|SATA"), DiskKind::Hdd);
        assert_eq!(parse_disk("SSD|0|SATA"), DiskKind::Ssd);
        assert_eq!(parse_disk("4||"), DiskKind::Ssd);
        assert_eq!(parse_disk("3||"), DiskKind::Hdd);
        assert_eq!(parse_disk("Unspecified||NVMe"), DiskKind::Ssd);
        assert_eq!(parse_disk("0|0|RAID"), DiskKind::Ssd);
        assert_eq!(parse_disk("0|5400|SATA"), DiskKind::Hdd);
        assert_eq!(parse_disk("0|4294967295|SATA"), DiskKind::Unknown);
        assert_eq!(parse_disk("rác\n||"), DiskKind::Unknown);
        assert_eq!(parse_disk(""), DiskKind::Unknown);
        assert_eq!(parse_disk("cảnh báo\nSSD|0|SATA\n"), DiskKind::Ssd);
    }

    #[test]
    fn read_profile_uses_script_and_tolerates_errors() {
        let ok = |_: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> {
            Ok(PowerShellOutput {
                exit_code: 0,
                output: "SSD|0|NVMe\n".into(),
                error: String::new(),
                timed_out: false,
            })
        };
        let m = read_profile(&ok, &CancelToken::new()).unwrap();
        assert_eq!(m.system_disk, DiskKind::Ssd);
        assert!(m.logical_cpus >= 1 && m.total_ram > 0);

        let bad = |_: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> {
            Err(Error::other("hỏng"))
        };
        assert_eq!(
            read_profile(&bad, &CancelToken::new()).unwrap().system_disk,
            DiskKind::Unknown
        );
        let stop =
            |_: &str, _: &CancelToken| -> Result<PowerShellOutput, Error> { Err(Error::Cancelled) };
        assert_eq!(
            read_profile(&stop, &CancelToken::new()),
            Err(Error::Cancelled)
        );
    }
}
