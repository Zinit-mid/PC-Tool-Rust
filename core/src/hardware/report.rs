//! Kết quả đọc thông số máy. Mọi trường có thể rỗng nếu máy không cung cấp.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpuInfo {
    pub name: String,
    pub cores: i32,
    pub logical_processors: i32,
    pub max_mhz: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuInfo {
    pub name: String,
    pub driver_version: Option<String>,
    pub adapter_ram_bytes: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskInfo {
    pub name: String,
    pub media_type: String,
    pub size_bytes: i64,
    pub health_status: String,
    pub operational_status: String,
}

impl DiskInfo {
    pub fn new(
        name: &str,
        media_type: &str,
        size_bytes: i64,
        health: &str,
        operational: &str,
    ) -> Self {
        Self {
            name: name.into(),
            media_type: media_type.into(),
            size_bytes,
            health_status: health.into(),
            operational_status: operational.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeInfo {
    pub letter: String,
    pub label: String,
    pub size_bytes: i64,
    pub free_bytes: i64,
}

impl VolumeInfo {
    pub fn new(letter: &str, label: &str, size_bytes: i64, free_bytes: i64) -> Self {
        Self {
            letter: letter.into(),
            label: label.into(),
            size_bytes,
            free_bytes,
        }
    }

    /// Phần trăm còn trống. Ổ không rõ dung lượng thì coi như 100%.
    pub fn free_percent(&self) -> f64 {
        if self.size_bytes <= 0 {
            100.0
        } else {
            self.free_bytes as f64 * 100.0 / self.size_bytes as f64
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardInfo {
    pub manufacturer: String,
    pub product: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsInfo {
    pub caption: String,
    pub version: String,
    pub build: String,
    pub architecture: String,
    /// Lần khởi động gần nhất, tính bằng giây Unix (UTC). `None` nếu không đọc được.
    pub last_boot: Option<i64>,
}

/// Pin laptop. Máy bàn thì [`HardwareReport::battery`] là `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryInfo {
    pub design_capacity: i64,
    pub full_charge_capacity: i64,
    pub charge_percent: Option<i32>,
}

impl BatteryInfo {
    /// Phần trăm pin đã chai so với lúc mới (0-100). `None` nếu không đủ dữ liệu.
    pub fn wear_percent(&self) -> Option<f64> {
        if self.design_capacity > 0 && self.full_charge_capacity > 0 {
            let wear =
                (1.0 - self.full_charge_capacity as f64 / self.design_capacity as f64) * 100.0;
            Some(wear.clamp(0.0, 100.0))
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HardwareReport {
    pub cpus: Vec<CpuInfo>,
    pub total_ram_bytes: i64,
    pub ram_modules: i32,
    pub ram_speed_mhz: i32,
    pub gpus: Vec<GpuInfo>,
    pub board: Option<BoardInfo>,
    pub os: Option<OsInfo>,
    pub disks: Vec<DiskInfo>,
    pub volumes: Vec<VolumeInfo>,
    pub battery: Option<BatteryInfo>,
}

/// Đổi số byte sang chữ dễ đọc: "15.9 GB", "1.82 TB", hoặc "không rõ".
pub fn format_bytes(bytes: i64) -> String {
    if bytes <= 0 {
        return "không rõ".into();
    }
    let gb = bytes as f64 / 1_073_741_824.0;
    if gb >= 1000.0 {
        format!("{} TB", decimals(gb / 1024.0, 2))
    } else {
        format!("{} GB", decimals(gb, 1))
    }
}

/// Giống định dạng "0.#" / "0.##" của C#: tối đa `places` số lẻ, bỏ số 0 thừa.
fn decimals(value: f64, places: i32) -> String {
    let factor = 10f64.powi(places);
    let rounded = (value * factor).round() / factor;
    let s = format!("{rounded:.*}", places as usize);
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// Làm tròn kiểu "0" của C# (0.5 làm tròn lên, không phải về số chẵn).
pub(crate) fn whole(value: f64) -> String {
    format!("{}", value.round() as i64)
}

impl HardwareReport {
    /// Văn bản tiếng Việt để hiển thị và sao chép gửi người hỗ trợ.
    pub fn to_text(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        for c in &self.cpus {
            lines.push(format!(
                "CPU: {} ({} nhân, {} luồng, {} MHz)",
                c.name, c.cores, c.logical_processors, c.max_mhz
            ));
        }
        let mut ram = format!("RAM: {}", format_bytes(self.total_ram_bytes));
        if self.ram_modules > 0 {
            ram += &format!(" ({} thanh", self.ram_modules);
            if self.ram_speed_mhz > 0 {
                ram += &format!(", {} MHz", self.ram_speed_mhz);
            }
            ram += ")";
        }
        lines.push(ram);
        for g in &self.gpus {
            let driver = match g.driver_version.as_deref() {
                Some(v) if !v.is_empty() => format!(" (driver {v})"),
                _ => String::new(),
            };
            lines.push(format!("Card đồ họa: {}{driver}", g.name));
        }
        if let Some(b) = &self.board {
            lines.push(
                format!("Mainboard: {} {}", b.manufacturer, b.product)
                    .trim_end()
                    .to_string(),
            );
        }
        if let Some(o) = &self.os {
            lines.push(format!(
                "Windows: {} {}, phiên bản {} (build {})",
                o.caption, o.architecture, o.version, o.build
            ));
        }
        for d in &self.disks {
            lines.push(format!(
                "Ổ cứng: {} - {}, {}, sức khỏe: {}",
                d.name,
                d.media_type,
                format_bytes(d.size_bytes),
                d.health_status
            ));
        }
        for v in &self.volumes {
            lines.push(format!(
                "{}: trống {} / {} ({}% trống)",
                format!("Ổ {} {}", v.letter, v.label).trim_end(),
                format_bytes(v.free_bytes),
                format_bytes(v.size_bytes),
                whole(v.free_percent())
            ));
        }
        if let Some(b) = &self.battery {
            let mut line = String::from("Pin: ");
            match b.wear_percent() {
                Some(w) => line += &format!("đã chai khoảng {}%", whole(w)),
                None => line += "không đọc được độ chai",
            }
            if let Some(c) = b.charge_percent {
                line += &format!(", đang sạc {c}%");
            }
            lines.push(line);
        }
        let mut text = lines.join("\n");
        text.push('\n');
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: i64 = 1_073_741_824;

    #[test]
    fn format_bytes_cases() {
        assert_eq!(format_bytes(0), "không rõ");
        assert_eq!(format_bytes(-5), "không rõ");
        assert_eq!(format_bytes(16 * GB), "16 GB");
        assert_eq!(format_bytes(17_048_674_304), "15.9 GB");
        assert_eq!(format_bytes(2000 * GB), "1.95 TB");
    }

    #[test]
    fn free_percent_zero_size_is_100() {
        assert_eq!(VolumeInfo::new("E:", "", 0, 0).free_percent(), 100.0);
    }

    #[test]
    fn wear_percent_needs_both_capacities_and_is_clamped() {
        let b = |d, f| BatteryInfo {
            design_capacity: d,
            full_charge_capacity: f,
            charge_percent: None,
        };
        assert_eq!(b(0, 100).wear_percent(), None);
        assert_eq!(b(100, 0).wear_percent(), None);
        assert_eq!(b(100, 150).wear_percent(), Some(0.0));
        assert!((b(50_000, 40_000).wear_percent().unwrap() - 20.0).abs() < 1e-9);
    }

    #[test]
    fn whole_rounds_half_up_like_csharp() {
        assert_eq!(whole(2.5), "3");
        assert_eq!(whole(20.0), "20");
    }
}
