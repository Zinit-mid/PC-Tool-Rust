//! Máy khách scan qua mạng LAN/Wi-Fi chuẩn **eSCL (AirScan)** — không cần cài driver hãng.
//! Hỗ trợ đa số máy in đa năng Wi-Fi/LAN đời mới của HP, Canon, Epson, Brother, Xerox, Ricoh,
//! Kyocera, Lexmark, Pantum...
//!
//! An toàn:
//! - Chỉ chấp nhận địa chỉ IPv4 mạng LAN nội bộ (`10.x`, `172.16-31.x`, `192.168.x`, `127.x`).
//! - Thuần Rust (`std::net::TcpStream`), không thêm crate ngoài.
//! - Ghi luồng JPEG vào `.tmp` rồi đổi tên nguyên tử, không bao giờ ghi đè tệp cũ.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use super::{ColorMode, ScanOptions, ScanSource, ScannerDevice, detect_vendor};
use crate::connect::{random_hex, unique_receive_path};
use crate::framework::{CancelToken, Error};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const IO_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_XML_BYTES: usize = 512 * 1024;
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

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
    matches!(nums[0], 10 | 127)
        || (nums[0] == 192 && nums[1] == 168)
        || (nums[0] == 172 && (16..=31).contains(&nums[1]))
}

/// Dò thông tin máy scan mạng eSCL theo địa chỉ IP LAN (thử cổng chỉ định hoặc 80 / 8080).
pub fn probe_escl(ip: &str, port: Option<u16>) -> Result<ScannerDevice, Error> {
    let clean_ip = ip.trim();
    if !is_private_lan_ipv4(clean_ip) {
        return Err(Error::Other(
            "Chỉ cho phép địa chỉ IPv4 mạng LAN nội bộ (vd: 192.168.1.50).".into(),
        ));
    }
    let ports: Vec<u16> = match port {
        Some(p) if p > 0 => vec![p],
        _ => vec![80, 8080, 9095],
    };

    let mut last_err = String::from("Không kết nối được máy scan mạng.");
    for p in ports {
        match http_request(clean_ip, p, "GET", "/eSCL/ScannerCapabilities", None, None) {
            Ok((200, _, body)) => {
                let xml = String::from_utf8_lossy(&body);
                return Ok(parse_capabilities(clean_ip, p, &xml));
            }
            Ok((code, _, _)) => {
                last_err = format!("Cổng {p} trả HTTP {code} (không phải máy scan eSCL).");
            }
            Err(e) => {
                last_err = format!("Cổng {p}: {e}");
            }
        }
    }
    Err(Error::Other(format!(
        "Không tìm thấy máy scan chuẩn eSCL/AirScan tại {clean_ip}. Chi tiết: {last_err}"
    )))
}

pub fn parse_capabilities(ip: &str, port: u16, xml: &str) -> ScannerDevice {
    let model = xml_tag_text(xml, "MakeAndModel")
        .or_else(|| xml_tag_text(xml, "Name"))
        .unwrap_or_else(|| format!("Máy scan mạng {ip}"));
    let lower = xml.to_ascii_lowercase();
    let supports_flatbed = lower.contains("platen");
    let supports_adf = lower.contains(":adf") || lower.contains("<adf");
    let supports_duplex = lower.contains("adfduplex") || lower.contains("duplex");
    let vendor = detect_vendor(&model, "");

    ScannerDevice {
        id: format!("escl://{ip}:{port}"),
        name: format!("{model} ({ip})"),
        manufacturer: vendor.clone(),
        vendor,
        description: format!("Máy scan mạng không cần driver (eSCL/AirScan) tại {ip}:{port}"),
        backend: "escl".into(),
        connection: format!("Wi-Fi / LAN ({ip}:{port})"),
        host: Some(ip.to_string()),
        port: Some(port),
        is_brother: model.to_ascii_lowercase().contains("brother"),
        supports_adf,
        supports_flatbed: supports_flatbed || !supports_adf,
        supports_duplex,
        adf_ready: supports_adf,
    }
}

/// Thực hiện quét qua eSCL và trả về danh sách tệp JPEG đã lưu nguyên tử.
pub fn scan_escl(
    host: &str,
    port: u16,
    opts: &ScanOptions,
    clean_prefix: &str,
    cancel: &CancelToken,
) -> Result<(String, Vec<PathBuf>, Vec<String>), Error> {
    if !is_private_lan_ipv4(host) {
        return Err(Error::Other("Địa chỉ IP máy scan mạng không thuộc mạng LAN.".into()));
    }
    fs::create_dir_all(&opts.out_dir)
        .map_err(|e| Error::Other(format!("Không tạo được thư mục lưu scan: {e}")))?;

    let (input_source, duplex, source_used) = match opts.source {
        ScanSource::Flatbed => ("Platen", false, "flatbed"),
        ScanSource::Feeder => ("Feeder", false, "feeder"),
        ScanSource::Duplex => ("Feeder", true, "duplex"),
        ScanSource::Auto => ("Platen", false, "flatbed"),
    };
    let color_mode = match opts.color {
        ColorMode::Color => "RGB24",
        ColorMode::Grayscale => "Grayscale8",
        ColorMode::BlackWhite => "Grayscale8",
    };

    let xml_body = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<scan:ScanSettings xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03" xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm">
  <pwg:Version>2.0</pwg:Version>
  <pwg:InputSource>{input_source}</pwg:InputSource>
  <scan:Duplex>{}</scan:Duplex>
  <scan:ColorMode>{color_mode}</scan:ColorMode>
  <scan:XResolution>{}</scan:XResolution>
  <scan:YResolution>{}</scan:YResolution>
  <pwg:DocumentFormat>image/jpeg</pwg:DocumentFormat>
</scan:ScanSettings>"#,
        if duplex { "true" } else { "false" },
        opts.dpi,
        opts.dpi
    );

    let (status, headers, _) = http_request(
        host,
        port,
        "POST",
        "/eSCL/ScanJobs",
        Some("text/xml; charset=utf-8"),
        Some(xml_body.as_bytes()),
    )?;
    if status != 201 && status != 200 {
        return Err(Error::Other(format!(
            "Máy scan mạng từ chối lệnh quét (HTTP {status}). Kiểm tra giấy trên khay/mặt kính."
        )));
    }
    let location = headers
        .get("location")
        .ok_or_else(|| Error::Other("Máy scan mạng không trả về địa chỉ phiên quét (Location).".into()))?;
    let job_path = normalize_location_path(location);

    let mut files = Vec::new();
    let mut warnings = Vec::new();
    let limit = if matches!(opts.source, ScanSource::Feeder | ScanSource::Duplex) {
        opts.max_pages
    } else {
        1
    };

    for page in 1..=limit {
        if cancel.is_cancelled() {
            let _ = http_request(host, port, "DELETE", &job_path, None, None);
            break;
        }
        let next_path = format!("{}/NextDocument", job_path.trim_end_matches('/'));
        let mut retries = 0u32;
        let fetched = loop {
            if cancel.is_cancelled() {
                break None;
            }
            match http_download_to_temp(host, port, &next_path, &opts.out_dir) {
                Ok(DownloadOutcome::Saved(tmp)) => break Some(tmp),
                Ok(DownloadOutcome::NotFound) => break None,
                Ok(DownloadOutcome::Busy) if retries < 20 => {
                    retries += 1;
                    thread::sleep(Duration::from_millis(500));
                }
                Ok(DownloadOutcome::Busy) => {
                    warnings.push(format!("Máy scan mạng bận quá lâu ở trang {page}."));
                    break None;
                }
                Err(e) => {
                    if files.is_empty() {
                        let _ = http_request(host, port, "DELETE", &job_path, None, None);
                        return Err(e);
                    }
                    warnings.push(format!("Dừng ở trang {page}: {e}"));
                    break None;
                }
            }
        };

        let Some(tmp_path) = fetched else {
            break;
        };

        let target_name = format!("{clean_prefix}-escl-{page:03}.jpg");
        let final_path = unique_receive_path(&opts.out_dir, &target_name);
        if let Err(e) = fs::rename(&tmp_path, &final_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(Error::Other(format!("Không lưu được ảnh trang {page}: {e}")));
        }
        files.push(final_path);
    }

    let _ = http_request(host, port, "DELETE", &job_path, None, None);

    if files.is_empty() {
        return Err(Error::Other(
            "Không nhận được trang nào từ máy scan mạng. Hãy kiểm tra giấy nạp.".into(),
        ));
    }

    Ok((source_used.to_string(), files, warnings))
}

fn normalize_location_path(loc: &str) -> String {
    let trimmed = loc.trim();
    if let Some(idx) = trimmed.find("://") {
        if let Some(slash) = trimmed[idx + 3..].find('/') {
            return trimmed[idx + 3 + slash..].to_string();
        }
    }
    if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        format!("/{trimmed}")
    }
}

fn xml_tag_text(xml: &str, local_name: &str) -> Option<String> {
    let close_pat = format!("{local_name}>");
    let mut search_from = 0usize;
    while let Some(end_idx) = xml[search_from..].find(&close_pat) {
        let abs_end = search_from + end_idx;
        let prefix = &xml[..abs_end];
        if let Some(open_slash) = prefix.rfind("</") {
            let tag_between = &prefix[open_slash + 2..];
            if tag_between.is_empty() || tag_between.ends_with(':') {
                if let Some(open_close_gt) = prefix[..open_slash].rfind('>') {
                    let val = prefix[open_close_gt + 1..open_slash].trim();
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
        search_from = abs_end + close_pat.len();
    }
    None
}

enum DownloadOutcome {
    Saved(PathBuf),
    NotFound,
    Busy,
}

fn connect_tcp(host: &str, port: u16) -> Result<TcpStream, Error> {
    let addr: SocketAddr = format!("{host}:{port}")
        .parse()
        .map_err(|e| Error::Other(format!("Địa chỉ mạng không hợp lệ: {e}")))?;
    let stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .map_err(|e| Error::Other(format!("Không kết nối được {host}:{port}: {e}")))?;
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    Ok(stream)
}

fn read_http_head(reader: &mut BufReader<&mut TcpStream>) -> Result<(u16, HashMap<String, String>), Error> {
    let mut raw = Vec::new();
    let mut b = [0u8; 1];
    while raw.len() < 32 * 1024 {
        let n = reader
            .read(&mut b)
            .map_err(|e| Error::Other(format!("Lỗi đọc phản hồi eSCL: {e}")))?;
        if n == 0 {
            return Err(Error::Other("Máy scan đóng kết nối sớm.".into()));
        }
        raw.push(b[0]);
        if raw.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let text = String::from_utf8_lossy(&raw);
    let mut lines = text.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| Error::Other("Phản hồi HTTP không hợp lệ từ máy scan.".into()))?;
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    Ok((status, headers))
}

fn http_request(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    content_type: Option<&str>,
    body: Option<&[u8]>,
) -> Result<(u16, HashMap<String, String>, Vec<u8>), Error> {
    let mut stream = connect_tcp(host, port)?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n");
    if let Some(ct) = content_type {
        req.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!("Content-Length: {}\r\n", b.len()));
    } else if method == "POST" {
        req.push_str("Content-Length: 0\r\n");
    }
    req.push_str("\r\n");
    let mut payload = req.into_bytes();
    if let Some(b) = body {
        payload.extend_from_slice(b);
    }
    stream
        .write_all(&payload)
        .map_err(|e| Error::Other(format!("Lỗi gửi yêu cầu tới máy scan: {e}")))?;
    let _ = stream.flush();

    let mut reader = BufReader::new(&mut stream);
    let (status, headers) = read_http_head(&mut reader)?;
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    let len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok());
    if let Some(expected) = len {
        let cap = expected.min(MAX_XML_BYTES);
        while out.len() < cap {
            let want = (cap - out.len()).min(buf.len());
            let n = reader.read(&mut buf[..want]).unwrap_or(0);
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
    } else {
        loop {
            let n = reader.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            if out.len() + n > MAX_XML_BYTES {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
    }
    Ok((status, headers, out))
}

fn http_download_to_temp(
    host: &str,
    port: u16,
    path: &str,
    out_dir: &Path,
) -> Result<DownloadOutcome, Error> {
    let mut stream = connect_tcp(host, port)?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(req.as_bytes())
        .map_err(|e| Error::Other(format!("Lỗi tải trang ảnh eSCL: {e}")))?;
    let _ = stream.flush();

    let mut reader = BufReader::new(&mut stream);
    let (status, headers) = read_http_head(&mut reader)?;
    if status == 404 {
        return Ok(DownloadOutcome::NotFound);
    }
    if status == 503 {
        return Ok(DownloadOutcome::Busy);
    }
    if status != 200 {
        return Err(Error::Other(format!("Máy scan mạng trả HTTP {status} khi lấy ảnh.")));
    }

    let tmp_path = out_dir.join(format!(
        ".escl-{}.tmp",
        random_hex(6).unwrap_or_else(|_| "tmp".into())
    ));
    let chunked = headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let content_len = headers.get("content-length").and_then(|v| v.parse::<u64>().ok());

    let res = (|| -> Result<u64, Error> {
        let mut f = File::create(&tmp_path)
            .map_err(|e| Error::Other(format!("Không tạo được file tạm ảnh scan: {e}")))?;
        let mut total = 0u64;
        if chunked {
            loop {
                let size = read_chunk_size(&mut reader)?;
                if size == 0 {
                    break;
                }
                let mut left = size;
                let mut buf = [0u8; 32768];
                while left > 0 {
                    let want = left.min(buf.len() as u64) as usize;
                    let n = reader
                        .read(&mut buf[..want])
                        .map_err(|e| Error::Other(format!("Lỗi đọc ảnh eSCL: {e}")))?;
                    if n == 0 {
                        return Err(Error::Other("Ảnh eSCL bị đứt giữa chừng.".into()));
                    }
                    total += n as u64;
                    if total > MAX_IMAGE_BYTES {
                        return Err(Error::Other("Ảnh scan vượt quá 64 MB.".into()));
                    }
                    f.write_all(&buf[..n])
                        .map_err(|e| Error::Other(format!("Lỗi ghi đĩa: {e}")))?;
                    left -= n as u64;
                }
                let mut crlf = [0u8; 2];
                let _ = reader.read_exact(&mut crlf);
            }
        } else {
            let mut buf = [0u8; 65536];
            loop {
                let want = match content_len {
                    Some(len) => {
                        if total >= len {
                            break;
                        }
                        (len - total).min(buf.len() as u64) as usize
                    }
                    None => buf.len(),
                };
                let n = reader
                    .read(&mut buf[..want])
                    .map_err(|e| Error::Other(format!("Lỗi đọc ảnh eSCL: {e}")))?;
                if n == 0 {
                    break;
                }
                total += n as u64;
                if total > MAX_IMAGE_BYTES {
                    return Err(Error::Other("Ảnh scan vượt quá 64 MB.".into()));
                }
                f.write_all(&buf[..n])
                    .map_err(|e| Error::Other(format!("Lỗi ghi đĩa: {e}")))?;
            }
        }
        f.sync_all()
            .map_err(|e| Error::Other(format!("Lỗi đồng bộ ảnh: {e}")))?;
        Ok(total)
    })();

    match res {
        Ok(n) if n > 0 => Ok(DownloadOutcome::Saved(tmp_path)),
        Ok(_) => {
            let _ = fs::remove_file(&tmp_path);
            Ok(DownloadOutcome::NotFound)
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp_path);
            Err(e)
        }
    }
}

fn read_chunk_size(reader: &mut BufReader<&mut TcpStream>) -> Result<u64, Error> {
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    while line.len() < 64 {
        let n = reader
            .read(&mut b)
            .map_err(|e| Error::Other(format!("Lỗi đọc chunk eSCL: {e}")))?;
        if n == 0 {
            return Ok(0);
        }
        line.push(b[0]);
        if line.ends_with(b"\r\n") {
            break;
        }
    }
    let s = String::from_utf8_lossy(&line);
    let hex_part = s.trim().split(';').next().unwrap_or("0").trim();
    u64::from_str_radix(hex_part, 16)
        .map_err(|_| Error::Other("Độ dài chunk eSCL không hợp lệ.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn probes_and_scans_multipage_escl_over_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let page_counter = Arc::new(AtomicUsize::new(0));
        let counter_srv = Arc::clone(&page_counter);

        let handle = thread::spawn(move || {
            // Serve 1 capabilities + 1 ScanJobs + 3 NextDocument (2 pages + 404) + 1 DELETE
            for _ in 0..6 {
                let Ok((mut s, _)) = listener.accept() else {
                    break;
                };
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut header_end = None;
                let mut expected_body = 0usize;
                while let Ok(n) = s.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            let end = pos + 4;
                            header_end = Some(end);
                            let head = String::from_utf8_lossy(&raw[..end]);
                            for line in head.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        expected_body = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(end) = header_end {
                        if raw.len() >= end + expected_body {
                            break;
                        }
                    }
                }
                let req = String::from_utf8_lossy(&raw);
                let first = req.lines().next().unwrap_or("");
                if first.starts_with("GET /eSCL/ScannerCapabilities") {
                    let xml = "<scan:ScannerCapabilities><pwg:MakeAndModel>HP LaserJet Pro MFP M428fdw</pwg:MakeAndModel><scan:Platen/><scan:Adf><scan:AdfDuplexInputCaps/></scan:Adf></scan:ScannerCapabilities>";
                    let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{xml}", xml.len());
                    let _ = s.write_all(resp.as_bytes());
                } else if first.starts_with("POST /eSCL/ScanJobs") {
                    let resp = "HTTP/1.1 201 Created\r\nLocation: /eSCL/ScanJobs/job-42\r\nContent-Length: 0\r\n\r\n";
                    let _ = s.write_all(resp.as_bytes());
                } else if first.starts_with("GET /eSCL/ScanJobs/job-42/NextDocument") {
                    let idx = counter_srv.fetch_add(1, Ordering::SeqCst);
                    if idx < 2 {
                        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08];
                        jpg.extend_from_slice(&1700u16.to_be_bytes());
                        jpg.extend_from_slice(&1200u16.to_be_bytes());
                        jpg.extend_from_slice(&[0x03, 0x01, 0x11, 0x00, 0xFF, 0xD9]);
                        let head = format!("HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n", jpg.len());
                        let _ = s.write_all(head.as_bytes());
                        let _ = s.write_all(&jpg);
                    } else {
                        let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                    }
                } else {
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
                }
                let _ = s.flush();
                let _ = s.shutdown(std::net::Shutdown::Write);
            }
        });

        let dev = probe_escl("127.0.0.1", Some(port)).unwrap();
        assert_eq!(dev.vendor, "HP");
        assert!(dev.supports_adf);
        assert!(dev.supports_duplex);
        assert!(dev.supports_flatbed);

        let dir = std::env::temp_dir().join(format!("pctool-escl-test-{}", random_hex(6).unwrap()));
        let opts = ScanOptions {
            device_id: dev.id.clone(),
            source: ScanSource::Feeder,
            color: ColorMode::Color,
            dpi: 300,
            max_pages: 10,
            out_dir: dir.clone(),
            name_prefix: "HP-Scan".into(),
            export_pdf: true,
            use_native_dialog: false,
        };
        let (src, files, _) = scan_escl("127.0.0.1", port, &opts, "HP-Scan", &CancelToken::new()).unwrap();
        assert_eq!(src, "feeder");
        assert_eq!(files.len(), 2);
        assert!(files.iter().all(|f| f.is_file()));

        let _ = handle.join();
        let _ = fs::remove_dir_all(&dir);
    }
}
