//! Kết nối mạng LAN với ứng dụng CAMSCAN trên điện thoại Android (CamScan Connect v1).
//!
//! Nguyên tắc an toàn:
//! - Chỉ chạy khi người dùng chủ động bật "Kết nối điện thoại", tắt sạch khi dừng.
//! - Không mở UPnP, không gửi dữ liệu ra Internet, chỉ ghép nối qua PIN 6 số (giới hạn 5 lần sai).
//! - Token phiên 256-bit so sánh hằng thời gian, không ghi token vào log hay trả về UI sau ghép nối.
//! - Chặn tên tệp thực thi (.exe, .bat, .ps1...), chống path traversal (`../`), ghi file `.tmp`
//!   kiểm tra SHA-256 trước khi đổi tên nguyên tử; không bao giờ ghi đè tệp sẵn có.

pub mod network;
pub mod qr;
pub mod server;

use std::fs;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::framework::Error;
use crate::sha256;

pub const PROTOCOL_VERSION: u32 = 1;
pub const DEFAULT_PORT: u16 = 53318;
pub const MAX_FILE_BYTES: u64 = 250 * 1024 * 1024;
pub const MAX_PIN_FAILURES: u32 = 5;

const BLOCKED_EXTENSIONS: &[&str] = &[
    "exe", "bat", "cmd", "ps1", "psm1", "psd1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "msi",
    "msp", "scr", "com", "pif", "lnk", "hta", "reg", "dll", "sys", "cpl", "jar",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustedDeviceView {
    pub device_id: String,
    pub device_name: String,
    pub paired_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrustedDevice {
    pub device_id: String,
    pub device_name: String,
    pub token: String,
    pub paired_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedState {
    #[serde(default = "default_auto_start")]
    auto_start: bool,
    #[serde(default)]
    receive_dir: Option<String>,
    #[serde(default)]
    preferred_ip: Option<String>,
    #[serde(default)]
    devices: Vec<TrustedDevice>,
}

fn default_auto_start() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxItemView {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub mime: String,
    pub sha256: String,
    pub created_at: u64,
    pub downloaded: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct OutboxItem {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub mime: String,
    pub sha256: String,
    pub created_at: u64,
    pub downloaded: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceivedFileView {
    pub id: String,
    pub saved_name: String,
    pub path: String,
    pub size: u64,
    pub sha256: String,
    pub from_device: String,
    pub received_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectStatusView {
    pub running: bool,
    pub auto_start: bool,
    pub ip: String,
    pub port: u16,
    pub pc_name: String,
    pub pin: String,
    pub pin_locked: bool,
    pub qr_payload: String,
    pub qr_size: usize,
    pub qr_bits: String,
    pub receive_dir: String,
    pub lan_candidates: Vec<network::LanCandidate>,
    pub firewall: network::FirewallStatus,
    pub devices: Vec<TrustedDeviceView>,
    pub outbox: Vec<OutboxItemView>,
    pub received: Vec<ReceivedFileView>,
}

pub(crate) struct Inner {
    pub running: bool,
    pub auto_start: bool,
    pub ip: String,
    pub preferred_ip: Option<String>,
    pub port: u16,
    pub pc_name: String,
    pub pin: String,
    pub pin_failures: u32,
    pub receive_dir: PathBuf,
    pub state_file: Option<PathBuf>,
    pub lan_candidates: Vec<network::LanCandidate>,
    pub firewall: network::FirewallStatus,
    pub devices: Vec<TrustedDevice>,
    pub outbox: Vec<OutboxItem>,
    pub received: Vec<ReceivedFileView>,
    pub stop_flag: Option<Arc<AtomicBool>>,
}

/// Quản lý dịch vụ CamScan Connect (thread-safe, không phụ thuộc Tauri).
pub struct ConnectService {
    pub(crate) inner: Arc<Mutex<Inner>>,
}

impl Default for ConnectService {
    fn default() -> Self {
        Self::new(default_receive_dir())
    }
}

impl ConnectService {
    pub fn new(receive_dir: PathBuf) -> Self {
        let pc_name = default_pc_name();
        let ip = detect_lan_ipv4();
        let pin = random_pin().unwrap_or_else(|_| "000000".to_string());
        let lan_candidates = network::parse_lan_candidates_json("", &ip);
        let firewall = network::evaluate_firewall_diagnosis(DEFAULT_PORT, false, "Unknown");
        Self {
            inner: Arc::new(Mutex::new(Inner {
                running: false,
                auto_start: true,
                ip,
                preferred_ip: None,
                port: DEFAULT_PORT,
                pc_name,
                pin,
                pin_failures: 0,
                receive_dir,
                state_file: None,
                lan_candidates,
                firewall,
                devices: Vec::new(),
                outbox: Vec::new(),
                received: Vec::new(),
                stop_flag: None,
            })),
        }
    }

    /// Gắn tệp lưu cấu hình lâu dài (`camscan-connect.json`), nạp thiết bị đã ghép nối trước đó
    /// và tự bật máy chủ LAN nếu người dùng đang bật `auto_start` và đã có ít nhất 1 điện thoại ghép nối.
    pub fn attach_storage(&self, state_file: PathBuf) {
        let mut should_auto_start = false;
        let loaded = fs::read_to_string(&state_file)
            .ok()
            .and_then(|raw| serde_json::from_str::<PersistedState>(&raw).ok());
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.state_file = Some(state_file);
            if let Some(st) = loaded {
                g.auto_start = st.auto_start;
                if let Some(dir) = st.receive_dir.filter(|s| !s.trim().is_empty()) {
                    g.receive_dir = PathBuf::from(dir);
                }
                g.preferred_ip = st.preferred_ip.filter(|ip| network::is_private_lan_ipv4(ip));
                g.devices = st
                    .devices
                    .into_iter()
                    .filter(|d| !d.device_id.trim().is_empty() && d.token.len() >= 16)
                    .collect();
                should_auto_start = g.auto_start && !g.devices.is_empty() && !g.running;
            }
        }
        if should_auto_start {
            let _ = self.start(None);
        } else {
            let _ = self.refresh_network();
        }
    }

    pub fn status(&self) -> ConnectStatusView {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let qr_payload = if g.running {
            qr_payload_json(&g.ip, g.port, &g.pc_name, &g.pin)
        } else {
            String::new()
        };
        let (qr_size, qr_bits) = if !qr_payload.is_empty() {
            qr::encode(&qr_payload)
                .map(|m| {
                    let bits: String = m
                        .modules
                        .iter()
                        .map(|&b| if b { '1' } else { '0' })
                        .collect();
                    (m.size, bits)
                })
                .unwrap_or((0, String::new()))
        } else {
            (0, String::new())
        };
        ConnectStatusView {
            running: g.running,
            auto_start: g.auto_start,
            ip: g.ip.clone(),
            port: g.port,
            pc_name: g.pc_name.clone(),
            pin: g.pin.clone(),
            pin_locked: g.pin_failures >= MAX_PIN_FAILURES,
            qr_payload,
            qr_size,
            qr_bits,
            receive_dir: g.receive_dir.display().to_string(),
            lan_candidates: g.lan_candidates.clone(),
            firewall: g.firewall.clone(),
            devices: g
                .devices
                .iter()
                .map(|d| TrustedDeviceView {
                    device_id: d.device_id.clone(),
                    device_name: d.device_name.clone(),
                    paired_at: d.paired_at,
                })
                .collect(),
            outbox: g
                .outbox
                .iter()
                .map(|o| OutboxItemView {
                    id: o.id.clone(),
                    name: o.name.clone(),
                    size: o.size,
                    mime: o.mime.clone(),
                    sha256: o.sha256.clone(),
                    created_at: o.created_at,
                    downloaded: o.downloaded,
                })
                .collect(),
            received: g.received.clone(),
        }
    }

    pub fn refresh_network(&self) -> ConnectStatusView {
        let (port, fallback_ip, preferred) = {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (g.port, detect_lan_ipv4(), g.preferred_ip.clone())
        };
        let candidates = network::list_lan_candidates(&fallback_ip);
        let firewall = network::check_firewall_status(port);
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let chosen = preferred
                .filter(|p| candidates.iter().any(|c| c.ip == *p))
                .or_else(|| candidates.first().map(|c| c.ip.clone()))
                .unwrap_or(fallback_ip);
            g.ip = chosen;
            g.lan_candidates = candidates;
            g.firewall = firewall;
        }
        self.status()
    }

    pub fn start(&self, requested_port: Option<u16>) -> Result<ConnectStatusView, Error> {
        {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if g.running {
                drop(g);
                return Ok(self.refresh_network());
            }
        }
        let port = requested_port.unwrap_or(DEFAULT_PORT);
        let pin = random_pin()?;
        let fallback_ip = detect_lan_ipv4();
        let candidates = network::list_lan_candidates(&fallback_ip);
        let (actual_port, stop_flag) = server::spawn_server(Arc::clone(&self.inner), port)?;
        let firewall = network::check_firewall_status(actual_port);
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            fs::create_dir_all(&g.receive_dir).map_err(|e| {
                Error::Other(format!("Không tạo được thư mục nhận tệp: {e}"))
            })?;
            let chosen = g
                .preferred_ip
                .clone()
                .filter(|p| candidates.iter().any(|c| c.ip == *p))
                .or_else(|| candidates.first().map(|c| c.ip.clone()))
                .unwrap_or(fallback_ip);
            g.running = true;
            g.ip = chosen;
            g.port = actual_port;
            g.pin = pin;
            g.pin_failures = 0;
            g.lan_candidates = candidates;
            g.firewall = firewall;
            g.stop_flag = Some(stop_flag);
            persist_inner(&g);
        }
        Ok(self.status())
    }

    pub fn stop(&self) -> ConnectStatusView {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(flag) = g.stop_flag.take() {
            flag.store(true, Ordering::SeqCst);
        }
        g.running = false;
        drop(g);
        self.status()
    }

    pub fn set_auto_start(&self, enabled: bool) -> ConnectStatusView {
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.auto_start = enabled;
            persist_inner(&g);
        }
        self.status()
    }

    pub fn select_ip(&self, ip: &str) -> Result<ConnectStatusView, Error> {
        let trimmed = ip.trim();
        if !network::is_private_lan_ipv4(trimmed) {
            return Err(Error::Other(
                "Chỉ chấp nhận địa chỉ IPv4 mạng LAN nội bộ (192.168.x.x, 10.x.x.x...).".into(),
            ));
        }
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.ip = trimmed.to_string();
            g.preferred_ip = Some(trimmed.to_string());
            persist_inner(&g);
        }
        Ok(self.status())
    }

    pub fn allow_firewall(&self) -> Result<ConnectStatusView, Error> {
        let port = {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.port
        };
        let fw = network::allow_firewall_port(port)?;
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.firewall = fw;
        }
        Ok(self.status())
    }

    pub fn regenerate_pin(&self) -> Result<ConnectStatusView, Error> {
        let pin = random_pin()?;
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.pin = pin;
            g.pin_failures = 0;
        }
        Ok(self.status())
    }

    pub fn set_receive_dir(&self, dir: PathBuf) -> Result<ConnectStatusView, Error> {
        if dir.as_os_str().is_empty() {
            return Err(Error::Other("Thư mục nhận không được để trống.".into()));
        }
        fs::create_dir_all(&dir)
            .map_err(|e| Error::Other(format!("Không truy cập được thư mục nhận: {e}")))?;
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.receive_dir = dir;
            persist_inner(&g);
        }
        Ok(self.status())
    }

    pub fn revoke_device(&self, device_id: &str) -> ConnectStatusView {
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.devices.retain(|d| d.device_id != device_id);
            persist_inner(&g);
        }
        self.status()
    }

    pub fn queue_outbox_file(&self, path: &Path) -> Result<OutboxItemView, Error> {
        let meta = fs::metadata(path)
            .map_err(|e| Error::Other(format!("Không đọc được tệp cần gửi: {e}")))?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(Error::Other("Chỉ gửi được tệp có nội dung.".into()));
        }
        if meta.len() > MAX_FILE_BYTES {
            return Err(Error::Other("Tệp vượt quá giới hạn 250 MB.".into()));
        }
        let raw_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "tai-lieu.bin".into());
        let safe_name = sanitize_filename(&raw_name)?;
        let digest = sha256::hex_of_file(path)
            .map_err(|e| Error::Other(format!("Không tính được SHA-256 của tệp: {e}")))?;
        let item = OutboxItem {
            id: random_hex(8)?,
            name: safe_name.clone(),
            path: path.to_path_buf(),
            size: meta.len(),
            mime: mime_for_name(&safe_name).to_string(),
            sha256: digest,
            created_at: unix_now(),
            downloaded: false,
        };
        let view = OutboxItemView {
            id: item.id.clone(),
            name: item.name.clone(),
            size: item.size,
            mime: item.mime.clone(),
            sha256: item.sha256.clone(),
            created_at: item.created_at,
            downloaded: item.downloaded,
        };
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.outbox.insert(0, item);
            if g.outbox.len() > 100 {
                g.outbox.truncate(100);
            }
        }
        Ok(view)
    }

    pub fn remove_outbox_item(&self, id: &str) -> ConnectStatusView {
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.outbox.retain(|i| i.id != id);
        }
        self.status()
    }

    /// Tra cứu đường dẫn thật của tệp đã nhận theo mã (không nhận đường dẫn trực tiếp từ giao diện).
    pub fn received_file_path(&self, id: &str) -> Option<PathBuf> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.received
            .iter()
            .find(|f| f.id == id)
            .map(|f| PathBuf::from(&f.path))
    }
}

/// Ghi bền cấu hình ghép nối (thiết bị tin cậy, thư mục nhận, IP ưu tiên, tự bật) theo cách nguyên tử.
pub(crate) fn persist_inner(g: &Inner) {
    let Some(path) = g.state_file.as_ref() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let payload = PersistedState {
        auto_start: g.auto_start,
        receive_dir: Some(g.receive_dir.display().to_string()),
        preferred_ip: g.preferred_ip.clone(),
        devices: g.devices.clone(),
    };
    let Ok(bytes) = serde_json::to_vec_pretty(&payload) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, bytes).is_ok() {
        if fs::rename(&tmp, path).is_err() {
            let _ = fs::remove_file(path);
            let _ = fs::rename(&tmp, path);
        }
    }
}

pub fn qr_payload_json(ip: &str, port: u16, pc_name: &str, pin: &str) -> String {
    serde_json::json!({
        "app": "camscan-connect",
        "v": PROTOCOL_VERSION,
        "ip": ip,
        "port": port,
        "name": pc_name,
        "pin": pin,
    })
    .to_string()
}

pub fn sanitize_filename(raw: &str) -> Result<String, Error> {
    let base = raw.replace('\\', "/");
    let leaf = base.rsplit('/').next().unwrap_or("").trim();
    if leaf.is_empty() || leaf == "." || leaf == ".." {
        return Err(Error::Other("Tên tệp không hợp lệ.".into()));
    }
    let mut cleaned = String::with_capacity(leaf.len().min(120));
    for ch in leaf.chars() {
        if cleaned.chars().count() >= 120 {
            break;
        }
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            cleaned.push('_');
        } else {
            cleaned.push(ch);
        }
    }
    let cleaned = cleaned.trim_matches(|c| c == '.' || c == ' ').to_string();
    if cleaned.is_empty() {
        return Err(Error::Other("Tên tệp sau khi chuẩn hóa bị trống.".into()));
    }
    let ext = Path::new(&cleaned)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if BLOCKED_EXTENSIONS.contains(&ext.as_str()) {
        return Err(Error::Other(format!(
            "Từ chối tệp có đuôi .{ext} vì lý do an toàn."
        )));
    }
    Ok(cleaned)
}

pub fn unique_receive_path(dir: &Path, safe_name: &str) -> PathBuf {
    let candidate = dir.join(safe_name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = Path::new(safe_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("tai-lieu");
    let ext = Path::new(safe_name).extension().and_then(|s| s.to_str());
    for n in 2..=9999 {
        let next = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
            _ => format!("{stem} ({n})"),
        };
        let p = dir.join(next);
        if !p.exists() {
            return p;
        }
    }
    dir.join(format!("{stem}-{}.bin", unix_now()))
}

pub fn mime_for_name(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".pdf") {
        "application/pdf"
    } else if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".docx") {
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    } else {
        "application/octet-stream"
    }
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn default_receive_dir() -> PathBuf {
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile).join("Documents").join("CamScan");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join("Documents").join("CamScan");
    }
    std::env::temp_dir().join("CamScan")
}

fn default_pc_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "PC-Windows".to_string())
}

pub fn detect_lan_ipv4() -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("192.0.2.1:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                let ip = addr.ip().to_string();
                if !ip.starts_with("127.") && ip != "0.0.0.0" {
                    return ip;
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

pub fn random_bytes(len: usize) -> Result<Vec<u8>, Error> {
    let mut buf = vec![0u8; len];
    fill_os_random(&mut buf)?;
    Ok(buf)
}

pub fn random_hex(num_bytes: usize) -> Result<String, Error> {
    let bytes = random_bytes(num_bytes)?;
    let mut out = String::with_capacity(num_bytes * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

pub fn random_pin() -> Result<String, Error> {
    let bytes = random_bytes(4)?;
    let n = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) % 1_000_000;
    Ok(format!("{n:06}"))
}

#[cfg(windows)]
fn fill_os_random(buf: &mut [u8]) -> Result<(), Error> {
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(
            h_algorithm: *mut std::ffi::c_void,
            pb_buffer: *mut u8,
            cb_buffer: u32,
            dw_flags: u32,
        ) -> i32;
    }
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(Error::Other(format!(
            "Không tạo được mã ngẫu nhiên (BCryptGenRandom lỗi {status:#x})."
        )));
    }
    Ok(())
}

#[cfg(not(windows))]
fn fill_os_random(buf: &mut [u8]) -> Result<(), Error> {
    use std::io::Read;
    let mut f = fs::File::open("/dev/urandom")
        .map_err(|e| Error::Other(format!("Không đọc được /dev/urandom: {e}")))?;
    f.read_exact(buf)
        .map_err(|e| Error::Other(format!("Không tạo được mã ngẫu nhiên: {e}")))?;
    Ok(())
}
