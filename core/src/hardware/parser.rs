//! Đổi JSON do PowerShell trả về thành [`HardwareReport`].
//! Chịu được dữ liệu thiếu: PowerShell 5.1 hay biến mảng 1 phần tử thành đối tượng,
//! và máy có thể thiếu cảm biến.

use serde_json::{Map, Value};

use super::report::{
    BatteryInfo, BoardInfo, CpuInfo, DiskInfo, GpuInfo, HardwareReport, OsInfo, VolumeInfo,
};
use super::time::parse_iso8601;
use crate::framework::Error;

/// Báo lỗi khi `json` không phải JSON hợp lệ hoặc không phải một đối tượng `{...}`.
pub fn parse(json: &str) -> Result<HardwareReport, Error> {
    let root: Value = serde_json::from_str(json)
        .map_err(|e| Error::other(format!("Dữ liệu phần cứng không phải JSON hợp lệ: {e}")))?;
    let Value::Object(root) = root else {
        return Err(Error::other("Dữ liệu phần cứng không đúng định dạng."));
    };

    let rams = items(&root, "ram");
    let battery_full = items(&root, "batteryFull")
        .first()
        .map_or(0, |e| long(e, "FullChargedCapacity"));
    let battery_design = items(&root, "batteryDesign")
        .first()
        .map_or(0, |e| long(e, "DesignedCapacity"));
    let charge_items = items(&root, "batteryCharge");
    let battery_charge = charge_items
        .first()
        .map(|e| int(e, "EstimatedChargeRemaining"));
    let has_battery = !charge_items.is_empty() || battery_design > 0;

    Ok(HardwareReport {
        cpus: items(&root, "cpu")
            .into_iter()
            .map(|e| CpuInfo {
                name: text(e, "Name"),
                cores: int(e, "NumberOfCores"),
                logical_processors: int(e, "NumberOfLogicalProcessors"),
                max_mhz: int(e, "MaxClockSpeed"),
            })
            .collect(),
        total_ram_bytes: long(&root, "totalRam"),
        ram_modules: i32::try_from(rams.len()).unwrap_or(i32::MAX),
        ram_speed_mhz: rams.iter().map(|e| int(e, "Speed")).max().unwrap_or(0),
        gpus: items(&root, "gpu")
            .into_iter()
            .map(|e| GpuInfo {
                name: text(e, "Name"),
                driver_version: Some(text(e, "DriverVersion")).filter(|s| !s.is_empty()),
                adapter_ram_bytes: long(e, "AdapterRAM"),
            })
            .collect(),
        board: items(&root, "board").first().map(|e| BoardInfo {
            manufacturer: text(e, "Manufacturer"),
            product: text(e, "Product"),
        }),
        os: items(&root, "os").first().map(|e| OsInfo {
            caption: text(e, "Caption"),
            version: text(e, "Version"),
            build: text(e, "BuildNumber"),
            architecture: text(e, "OSArchitecture"),
            last_boot: parse_iso8601(&text(e, "LastBoot")),
        }),
        disks: items(&root, "disks")
            .into_iter()
            .map(|e| DiskInfo {
                name: text(e, "FriendlyName"),
                media_type: text(e, "MediaType"),
                size_bytes: long(e, "Size"),
                health_status: text(e, "HealthStatus"),
                operational_status: text(e, "OperationalStatus"),
            })
            .collect(),
        volumes: items(&root, "volumes")
            .into_iter()
            .map(|e| VolumeInfo {
                letter: text(e, "DeviceID"),
                label: text(e, "VolumeName"),
                size_bytes: long(e, "Size"),
                free_bytes: long(e, "FreeSpace"),
            })
            .collect(),
        battery: has_battery.then_some(BatteryInfo {
            design_capacity: battery_design,
            full_charge_capacity: battery_full,
            charge_percent: battery_charge,
        }),
    })
}

type Obj = Map<String, Value>;

/// Các đối tượng trong `root[name]`: chấp nhận cả mảng lẫn một đối tượng lẻ, bỏ qua phần tử lạ.
fn items<'a>(root: &'a Obj, name: &str) -> Vec<&'a Obj> {
    match root.get(name) {
        Some(Value::Array(list)) => list.iter().filter_map(Value::as_object).collect(),
        Some(Value::Object(o)) => vec![o],
        _ => Vec::new(),
    }
}

/// Chuỗi đã cắt khoảng trắng; số/đúng-sai thì đổi sang chữ; thiếu hoặc null thì rỗng.
fn text(e: &Obj, name: &str) -> String {
    match e.get(name) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(other) => other.to_string().trim().to_string(),
    }
}

/// Số nguyên: chấp nhận số, số thực (bỏ phần lẻ) và chuỗi chứa số nguyên. Còn lại là 0.
fn long(e: &Obj, name: &str) -> i64 {
    match e.get(name) {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

/// Như [`long`] nhưng ngoài khoảng i32 thì là 0.
fn int(e: &Obj, name: &str) -> i32 {
    i32::try_from(long(e, name)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
    {
      "cpu":[{"Name":"Intel(R) Core(TM) i5-10400 CPU","NumberOfCores":6,"NumberOfLogicalProcessors":12,"MaxClockSpeed":2900}],
      "totalRam":17048674304,
      "ram":[{"Capacity":8589934592,"Speed":2666},{"Capacity":8589934592,"Speed":2666}],
      "gpu":[{"Name":"NVIDIA GeForce RTX 3060","DriverVersion":"31.0.15.5123","AdapterRAM":4293918720}],
      "board":[{"Manufacturer":"ASUSTeK","Product":"PRIME B460M-A"}],
      "os":[{"Caption":"Microsoft Windows 11 Pro","Version":"10.0.22631","BuildNumber":"22631","OSArchitecture":"64-bit","LastBoot":"2026-11-10T08:00:00.0000000+07:00"}],
      "disks":[{"FriendlyName":"Samsung SSD 970","MediaType":"SSD","Size":500107862016,"HealthStatus":"Healthy","OperationalStatus":"OK"}],
      "volumes":[{"DeviceID":"C:","VolumeName":"Windows","Size":500000000000,"FreeSpace":100000000000}],
      "batteryCharge":[{"EstimatedChargeRemaining":80}],
      "batteryDesign":[{"DesignedCapacity":50000}],
      "batteryFull":[{"FullChargedCapacity":40000}]
    }
    "#;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn parse_full_document_reads_everything() {
        let r = parse(FULL).unwrap();

        assert_eq!(r.cpus.len(), 1);
        assert_eq!(r.cpus[0].cores, 6);
        assert_eq!(r.cpus[0].logical_processors, 12);
        assert_eq!(r.total_ram_bytes, 17_048_674_304);
        assert_eq!(r.ram_modules, 2);
        assert_eq!(r.ram_speed_mhz, 2666);
        assert_eq!(r.gpus.len(), 1);
        assert_eq!(r.gpus[0].name, "NVIDIA GeForce RTX 3060");
        assert_eq!(r.board.as_ref().unwrap().product, "PRIME B460M-A");
        let os = r.os.as_ref().unwrap();
        assert_eq!(os.build, "22631");
        assert_eq!(os.last_boot, parse_iso8601("2026-11-10T01:00:00Z"));
        assert!(os.last_boot.is_some());
        assert_eq!(r.disks.len(), 1);
        assert_eq!(r.disks[0].health_status, "Healthy");
        assert_eq!(r.volumes.len(), 1);
        assert!(close(r.volumes[0].free_percent(), 20.0));
        let bat = r.battery.as_ref().unwrap();
        assert_eq!(bat.charge_percent, Some(80));
        assert!(close(bat.wear_percent().unwrap(), 20.0));
    }

    #[test]
    fn parse_single_object_instead_of_array_is_accepted() {
        let r = parse(r#"{"cpu":{"Name":"X","NumberOfCores":2,"NumberOfLogicalProcessors":4,"MaxClockSpeed":3000}}"#).unwrap();

        assert_eq!(r.cpus.len(), 1);
        assert_eq!(r.cpus[0].name, "X");
    }

    #[test]
    fn parse_desktop_has_no_battery() {
        let r =
            parse(r#"{"cpu":[],"batteryCharge":[],"batteryDesign":[],"batteryFull":[]}"#).unwrap();

        assert!(r.battery.is_none());
    }

    #[test]
    fn parse_missing_and_null_fields_do_not_fail() {
        let r = parse(r#"{"gpu":[{"Name":"GPU","DriverVersion":null,"AdapterRAM":null}],"disks":[{"FriendlyName":"D"}]}"#).unwrap();

        assert_eq!(r.gpus.len(), 1);
        assert_eq!(r.gpus[0].driver_version, None);
        assert_eq!(r.disks[0].size_bytes, 0);
        assert_eq!(r.disks[0].health_status, "");
    }

    #[test]
    fn parse_numbers_as_strings_are_accepted() {
        let r =
            parse(r#"{"volumes":[{"DeviceID":"D:","Size":"1000","FreeSpace":"250"}]}"#).unwrap();

        assert!(close(r.volumes[0].free_percent(), 25.0));
    }

    #[test]
    fn parse_bad_input_fails() {
        for bad in ["không phải json", "[1,2]"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn to_text_contains_key_facts() {
        let text = parse(FULL).unwrap().to_text();

        assert!(text.contains("RTX 3060"));
        assert!(text.contains("RAM: 15.9 GB"));
        assert!(text.contains("Ổ C:"));
        assert!(text.contains("Pin: đã chai khoảng 20%"));
    }

    // Thêm so với bản C#: các trường hợp dễ sai khi viết lại.

    #[test]
    fn parse_odd_values_do_not_fail() {
        let r = parse(r#"{"totalRam":1.6e10,"cpu":[1,"x",{"Name":"  A  ","NumberOfCores":99999999999}],
            "os":{"LastBoot":"không phải ngày"},"board":[],"batteryDesign":{"DesignedCapacity":100}}"#).unwrap();

        assert_eq!(r.total_ram_bytes, 16_000_000_000);
        assert_eq!(r.cpus.len(), 1);
        assert_eq!(r.cpus[0].name, "A");
        assert_eq!(r.cpus[0].cores, 0); // ngoài khoảng i32
        assert_eq!(r.os.unwrap().last_boot, None);
        assert!(r.board.is_none());
        let bat = r.battery.unwrap(); // có dung lượng thiết kế thì coi là có pin
        assert_eq!(bat.charge_percent, None);
        assert_eq!(bat.wear_percent(), None);
    }

    #[test]
    fn to_text_of_empty_report_does_not_fail() {
        assert_eq!(HardwareReport::default().to_text(), "RAM: không rõ\n");
    }
}
