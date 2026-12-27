//! Hỗ trợ liệt kê IP LAN và kiểm tra / mở tường lửa Windows cho CamScan Connect.
//!
//! Nguyên tắc an toàn:
//! - Không nội suy dữ liệu người dùng vào lệnh hệ thống; dùng tham số cố định cho `netsh.exe`
//!   và tập lệnh PowerShell tĩnh (chỉ đọc).
//! - Luật tường lửa chỉ mở hướng vào (`dir=in`) cho đúng 1 cổng TCP đang lắng nghe và giới hạn
//!   `remoteip=LocalSubnet` (chỉ thiết bị trong cùng lớp mạng nội bộ, không nhận từ Internet).

use serde::{Deserialize, Serialize};

use crate::framework::Error;

pub const FIREWALL_RULE_NAME: &str = "Tool PC CamScan LAN";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanCandidate {
    pub ip: String,
    pub adapter: String,
    pub is_virtual: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallStatus {
    pub rule_exists: bool,
    pub network_category: String,
    pub summary: String,
    pub needs_fix: bool,
}

/// Kiểm tra địa chỉ IPv4 thuộc mạng LAN nội bộ RFC1918 (loại trừ loopback 127.x và APIPA 169.254.x).
pub fn is_private_lan_ipv4(ip: &str) -> bool {
    let parts: Vec<&str> = ip.trim().split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    let mut nums = [0u8; 4];
    for (i, p) in parts.iter().enumerate() {
        let Ok(n) = p.parse::<u8>() else {
            return false;
        };
        nums[i] = n;
    }
    match nums {
        [10, ..] => true,
        [172, b, ..] if (16..=31).contains(&b) => true,
        [192, 168, ..] => true,
        _ => false,
    }
}

pub fn looks_virtual_adapter(name: &str, desc: &str) -> bool {
    let combined = format!("{} {}", name.to_ascii_lowercase(), desc.to_ascii_lowercase());
    const VIRTUAL_MARKERS: &[&str] = &[
        "vethernet",
        "wsl",
        "hyper-v",
        "vmware",
        "virtualbox",
        "vbox",
        "virtual",
        "tailscale",
        "zerotier",
        "wireguard",
        "openvpn",
        "radmin",
        "hamachi",
        "tap-windows",
        "wintun",
        "loopback",
        "docker",
    ];
    VIRTUAL_MARKERS.iter().any(|m| combined.contains(m))
}

#[derive(Deserialize)]
struct RawAdapterIp {
    #[serde(default, alias = "IPAddress")]
    ip: String,
    #[serde(default, alias = "InterfaceAlias")]
    alias: String,
    #[serde(default, alias = "InterfaceDescription")]
    desc: String,
}

/// Phân tích JSON đầu ra từ PowerShell (chấp nhận cả 1 đối tượng đơn lẫn mảng).
pub fn parse_lan_candidates_json(raw_json: &str, fallback_ip: &str) -> Vec<LanCandidate> {
    let trimmed = raw_json.trim();
    let parsed: Vec<RawAdapterIp> = if trimmed.is_empty() {
        Vec::new()
    } else if trimmed.starts_with('[') {
        serde_json::from_str(trimmed).unwrap_or_default()
    } else if trimmed.starts_with('{') {
        serde_json::from_str::<RawAdapterIp>(trimmed)
            .map(|one| vec![one])
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let mut out: Vec<LanCandidate> = Vec::new();
    for item in parsed {
        let ip = item.ip.trim().to_string();
        if !is_private_lan_ipv4(&ip) || out.iter().any(|c| c.ip == ip) {
            continue;
        }
        let is_virtual = looks_virtual_adapter(&item.alias, &item.desc);
        let adapter = if !item.alias.trim().is_empty() {
            item.alias.trim().to_string()
        } else if !item.desc.trim().is_empty() {
            item.desc.trim().to_string()
        } else {
            "LAN".to_string()
        };
        out.push(LanCandidate {
            ip,
            adapter,
            is_virtual,
        });
    }

    let fb = fallback_ip.trim();
    if is_private_lan_ipv4(fb) && !out.iter().any(|c| c.ip == fb) {
        out.push(LanCandidate {
            ip: fb.to_string(),
            adapter: "Mặc định".to_string(),
            is_virtual: false,
        });
    }

    // Ưu tiên card mạng thật (Wi-Fi / Ethernet) trước card ảo, giữ thứ tự ổn định trong mỗi nhóm.
    out.sort_by_key(|c| {
        let wifi_or_eth = {
            let low = c.adapter.to_ascii_lowercase();
            low.contains("wi-fi") || low.contains("wifi") || low.contains("ethernet")
        };
        let is_fallback = c.ip == fb;
        (c.is_virtual, !is_fallback, !wifi_or_eth)
    });

    if out.is_empty() && !fb.is_empty() {
        out.push(LanCandidate {
            ip: fb.to_string(),
            adapter: "Mặc định".to_string(),
            is_virtual: false,
        });
    }
    out
}

pub fn evaluate_firewall_diagnosis(
    port: u16,
    rule_exists: bool,
    network_category: &str,
) -> FirewallStatus {
    let cat = network_category.trim();
    let is_public = cat.eq_ignore_ascii_case("Public");
    if rule_exists {
        FirewallStatus {
            rule_exists: true,
            network_category: if cat.is_empty() {
                "Unknown".into()
            } else {
                cat.into()
            },
            summary: format!(
                "Đã mở tường lửa Windows cho cổng {port} (chỉ cho phép thiết bị trong cùng mạng LAN)."
            ),
            needs_fix: false,
        }
    } else if is_public {
        FirewallStatus {
            rule_exists: false,
            network_category: "Public".into(),
            summary: format!(
                "Mạng Wi-Fi/LAN đang ở chế độ Công cộng (Public) và chưa mở cổng {port}. Điện thoại có thể báo quá thời gian chờ — bấm 'Mở tường lửa' để khắc phục ngay."
            ),
            needs_fix: true,
        }
    } else {
        FirewallStatus {
            rule_exists: false,
            network_category: if cat.is_empty() {
                "Unknown".into()
            } else {
                cat.into()
            },
            summary: format!(
                "Chưa có luật tường lửa riêng cho cổng {port}. Nếu điện thoại báo hết thời gian chờ (timeout), hãy bấm 'Mở tường lửa'."
            ),
            needs_fix: true,
        }
    }
}

#[cfg(windows)]
pub fn list_lan_candidates(fallback_ip: &str) -> Vec<LanCandidate> {
    use std::time::Duration;

    use crate::framework::CancelToken;
    use crate::system::powershell::{PowerShellRunner, ScriptRunner};

    const SCRIPT: &str = r#"
$ErrorActionPreference = 'SilentlyContinue'
$up = @{}
Get-NetAdapter | Where-Object { $_.Status -eq 'Up' } | ForEach-Object {
  $up[$_.ifIndex] = $_.InterfaceDescription
}
$rows = Get-NetIPAddress -AddressFamily IPv4 | Where-Object {
  $_.IPAddress -notlike '127.*' -and $_.IPAddress -notlike '169.254.*' -and $up.ContainsKey($_.InterfaceIndex)
} | ForEach-Object {
  [PSCustomObject]@{
    ip = $_.IPAddress
    alias = $_.InterfaceAlias
    desc = $up[$_.InterfaceIndex]
  }
}
if ($rows) { $rows | ConvertTo-Json -Compress } else { '[]' }
"#;
    let ps = PowerShellRunner::new(Duration::from_secs(8));
    let cancel = CancelToken::new();
    match ps.run(SCRIPT, &cancel) {
        Ok(out) => parse_lan_candidates_json(&out.output, fallback_ip),
        Err(_) => parse_lan_candidates_json("", fallback_ip),
    }
}

#[cfg(not(windows))]
pub fn list_lan_candidates(fallback_ip: &str) -> Vec<LanCandidate> {
    parse_lan_candidates_json("", fallback_ip)
}

#[cfg(windows)]
pub fn check_firewall_status(port: u16) -> FirewallStatus {
    use std::time::Duration;

    use crate::framework::CancelToken;
    use crate::system::powershell::{PowerShellRunner, ScriptRunner};
    use crate::system::process::{ProcessRunner, SystemProcessRunner, windows_path};

    let cancel = CancelToken::new();
    let netsh = windows_path(r"System32\netsh.exe")
        .to_string_lossy()
        .into_owned();
    let name_arg = format!("name={FIREWALL_RULE_NAME}");
    let rule_exists = SystemProcessRunner
        .run(
            &netsh,
            &["advfirewall", "firewall", "show", "rule", &name_arg],
            Duration::from_secs(6),
            &cancel,
        )
        .map(|res| {
            res.exit_code == 0
                && res.output.contains(&port.to_string())
                && res.output.to_ascii_lowercase().contains("localsubnet")
        })
        .unwrap_or(false);

    const CAT_SCRIPT: &str = r#"
$ErrorActionPreference = 'SilentlyContinue'
$cats = @(Get-NetConnectionProfile | Select-Object -ExpandProperty NetworkCategory)
if ($cats -contains 'Public') { 'Public' }
elseif ($cats -contains 'Private') { 'Private' }
elseif ($cats -contains 'DomainAuthenticated') { 'Domain' }
else { 'Unknown' }
"#;
    let ps = PowerShellRunner::new(Duration::from_secs(6));
    let category = ps
        .run(CAT_SCRIPT, &cancel)
        .map(|o| o.output.trim().to_string())
        .unwrap_or_else(|_| "Unknown".to_string());

    evaluate_firewall_diagnosis(port, rule_exists, &category)
}

#[cfg(not(windows))]
pub fn check_firewall_status(port: u16) -> FirewallStatus {
    FirewallStatus {
        rule_exists: false,
        network_category: "Unknown".into(),
        summary: format!(
            "Kiểm tra tường lửa Windows (cổng {port}) chỉ áp dụng trên Windows."
        ),
        needs_fix: false,
    }
}

#[cfg(windows)]
pub fn allow_firewall_port(port: u16) -> Result<FirewallStatus, Error> {
    use std::time::Duration;

    use crate::framework::CancelToken;
    use crate::system::process::{ProcessRunner, SystemProcessRunner, windows_path};

    if port < 1024 {
        return Err(Error::Other("Cổng kết nối không hợp lệ (phải từ 1024 trở lên).".into()));
    }
    let cancel = CancelToken::new();
    let netsh = windows_path(r"System32\netsh.exe")
        .to_string_lossy()
        .into_owned();
    let name_arg = format!("name={FIREWALL_RULE_NAME}");
    let port_arg = format!("localport={port}");

    // Xóa luật cũ cùng tên trước (nếu có) để tránh trùng lặp luật khi đổi cổng.
    let _ = SystemProcessRunner.run(
        &netsh,
        &["advfirewall", "firewall", "delete", "rule", &name_arg],
        Duration::from_secs(8),
        &cancel,
    );

    let res = SystemProcessRunner.run(
        &netsh,
        &[
            "advfirewall",
            "firewall",
            "add",
            "rule",
            &name_arg,
            "dir=in",
            "action=allow",
            "protocol=TCP",
            &port_arg,
            "remoteip=LocalSubnet",
            "profile=private,domain,public",
            "enable=yes",
        ],
        Duration::from_secs(10),
        &cancel,
    )?;

    if res.exit_code != 0 {
        let detail = if !res.error.trim().is_empty() {
            res.error.trim()
        } else {
            res.output.trim()
        };
        return Err(Error::Other(format!(
            "Không mở được tường lửa Windows (cần quyền Administrator): {detail}"
        )));
    }

    Ok(check_firewall_status(port))
}

#[cfg(not(windows))]
pub fn allow_firewall_port(port: u16) -> Result<FirewallStatus, Error> {
    if port < 1024 {
        return Err(Error::Other("Cổng kết nối không hợp lệ.".into()));
    }
    Err(Error::Other(
        "Mở tường lửa Windows chỉ chạy trên máy Windows.".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_private_ipv4_and_prioritizes_physical_adapters() {
        let raw = r#"[
            {"ip":"172.24.16.1","alias":"vEthernet (WSL)","desc":"Hyper-V Virtual Ethernet Adapter"},
            {"ip":"169.254.10.2","alias":"Ethernet 2","desc":"APIPA"},
            {"ip":"8.8.8.8","alias":"WAN","desc":"Public"},
            {"ip":"192.168.1.10","alias":"Wi-Fi","desc":"Intel Wi-Fi 6 AX201"}
        ]"#;
        let list = parse_lan_candidates_json(raw, "192.168.1.10");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].ip, "192.168.1.10");
        assert!(!list[0].is_virtual);
        assert_eq!(list[1].ip, "172.24.16.1");
        assert!(list[1].is_virtual);
    }

    #[test]
    fn handles_single_json_object_from_powershell() {
        let raw = r#"{"ip":"192.168.1.25","alias":"Ethernet","desc":"Realtek PCIe"}"#;
        let list = parse_lan_candidates_json(raw, "192.168.1.25");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].ip, "192.168.1.25");
        assert_eq!(list[0].adapter, "Ethernet");
    }

    #[test]
    fn firewall_diagnosis_reports_public_and_ok_states() {
        let pub_st = evaluate_firewall_diagnosis(53318, false, "Public");
        assert!(pub_st.needs_fix);
        assert_eq!(pub_st.network_category, "Public");

        let ok_st = evaluate_firewall_diagnosis(53318, true, "Public");
        assert!(!ok_st.needs_fix);
        assert!(ok_st.rule_exists);
    }
}
