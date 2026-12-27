//! Máy chủ HTTP/1.1 mạng LAN thuần Rust (`std::net::TcpListener`, không cần crate ngoài).

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde::Deserialize;

use super::{
    Inner, MAX_FILE_BYTES, MAX_PIN_FAILURES, PROTOCOL_VERSION, ReceivedFileView, TrustedDevice,
    ct_eq, random_hex, sanitize_filename, unique_receive_path, unix_now,
};
use crate::framework::Error;
use crate::sha256::{Sha256, to_hex};

const MAX_HEADER_BYTES: usize = 32 * 1024;
const MAX_JSON_BODY: usize = 64 * 1024;

pub(crate) fn spawn_server(
    inner: Arc<Mutex<Inner>>,
    requested_port: u16,
) -> Result<(u16, Arc<AtomicBool>), Error> {
    let listener = TcpListener::bind(("0.0.0.0", requested_port))
        .or_else(|_| TcpListener::bind(("0.0.0.0", 0)))
        .map_err(|e| Error::Other(format!("Không mở được cổng LAN: {e}")))?;
    let actual_port = listener
        .local_addr()
        .map_err(|e| Error::Other(format!("Không đọc được cổng LAN: {e}")))?
        .port();
    listener
        .set_nonblocking(true)
        .map_err(|e| Error::Other(format!("Không cấu hình được socket LAN: {e}")))?;

    let stop = Arc::new(AtomicBool::new(false));
    let stop_worker = Arc::clone(&stop);

    thread::Builder::new()
        .name("camscan-connect".into())
        .spawn(move || {
            while !stop_worker.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        let shared = Arc::clone(&inner);
                        let _ = thread::Builder::new()
                            .name("camscan-conn".into())
                            .spawn(move || handle_client(stream, shared));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(60));
                    }
                    Err(_) => {
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        })
        .map_err(|e| Error::Other(format!("Không khởi chạy được luồng LAN: {e}")))?;

    Ok((actual_port, stop))
}

struct RequestHead {
    method: String,
    path: String,
    headers: HashMap<String, String>,
}

fn read_request_head(reader: &mut BufReader<&mut TcpStream>) -> Result<RequestHead, String> {
    let mut raw = Vec::new();
    let mut byte = [0u8; 1];
    while raw.len() < MAX_HEADER_BYTES {
        let n = reader
            .read(&mut byte)
            .map_err(|e| format!("Lỗi đọc yêu cầu: {e}"))?;
        if n == 0 {
            return Err("Kết nối bị đóng sớm.".into());
        }
        raw.push(byte[0]);
        if raw.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    if !raw.ends_with(b"\r\n\r\n") {
        return Err("Header HTTP quá dài hoặc không hợp lệ.".into());
    }
    let text = String::from_utf8_lossy(&raw);
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts
        .next()
        .unwrap_or("")
        .split('?')
        .next()
        .unwrap_or("")
        .to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    Ok(RequestHead {
        method,
        path,
        headers,
    })
}

fn send_json(stream: &mut TcpStream, status: u16, reason: &str, body: &serde_json::Value) {
    let payload = body.to_string();
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        payload.len(),
        payload
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn bearer_token(headers: &HashMap<String, String>) -> Option<&str> {
    let auth = headers.get("authorization")?;
    auth.strip_prefix("Bearer ").map(str::trim)
}

fn authenticate(inner: &Arc<Mutex<Inner>>, headers: &HashMap<String, String>) -> Option<String> {
    let token = bearer_token(headers)?;
    let g = inner.lock().unwrap_or_else(|e| e.into_inner());
    for d in &g.devices {
        if ct_eq(d.token.as_bytes(), token.as_bytes()) {
            return Some(d.device_name.clone());
        }
    }
    None
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairRequest {
    device_id: String,
    device_name: Option<String>,
    pin: String,
}

fn handle_client(mut stream: TcpStream, inner: Arc<Mutex<Inner>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_nonblocking(false);

    let mut cloned = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let mut reader = BufReader::new(&mut cloned);
    let head = match read_request_head(&mut reader) {
        Ok(h) => h,
        Err(msg) => {
            send_json(
                &mut stream,
                400,
                "Bad Request",
                &serde_json::json!({ "error": msg }),
            );
            return;
        }
    };

    match (head.method.as_str(), head.path.as_str()) {
        ("GET", "/api/v1/status") => {
            let g = inner.lock().unwrap_or_else(|e| e.into_inner());
            send_json(
                &mut stream,
                200,
                "OK",
                &serde_json::json!({
                    "app": "camscan-connect",
                    "v": PROTOCOL_VERSION,
                    "pcName": g.pc_name,
                    "ready": g.running,
                }),
            );
        }
        ("POST", "/api/v1/pair") => handle_pair(&mut reader, &mut stream, &head, &inner),
        ("POST", "/api/v1/upload") => handle_upload(&mut reader, &mut stream, &head, &inner),
        ("GET", "/api/v1/outbox") => handle_outbox(&mut stream, &head, &inner),
        ("GET", p) if p.starts_with("/api/v1/download/") => {
            let id = &p["/api/v1/download/".len()..];
            handle_download(&mut stream, &head, &inner, id);
        }
        ("POST", p) if p.starts_with("/api/v1/outbox/") && p.ends_with("/ack") => {
            let id = &p["/api/v1/outbox/".len()..p.len() - "/ack".len()];
            handle_ack(&mut stream, &head, &inner, id);
        }
        _ => send_json(
            &mut stream,
            404,
            "Not Found",
            &serde_json::json!({ "error": "Không tìm thấy đường dẫn API." }),
        ),
    }
}

fn handle_pair(
    reader: &mut BufReader<&mut TcpStream>,
    stream: &mut TcpStream,
    head: &RequestHead,
    inner: &Arc<Mutex<Inner>>,
) {
    let len: usize = head
        .headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if len == 0 || len > MAX_JSON_BODY {
        send_json(
            stream,
            400,
            "Bad Request",
            &serde_json::json!({ "error": "Dữ liệu ghép nối không hợp lệ." }),
        );
        return;
    }
    let mut body = vec![0u8; len];
    if reader.read_exact(&mut body).is_err() {
        send_json(
            stream,
            400,
            "Bad Request",
            &serde_json::json!({ "error": "Không đọc đủ dữ liệu ghép nối." }),
        );
        return;
    }
    let req: PairRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(_) => {
            send_json(
                stream,
                400,
                "Bad Request",
                &serde_json::json!({ "error": "JSON ghép nối không đúng định dạng." }),
            );
            return;
        }
    };
    let device_id = req.device_id.trim();
    if device_id.is_empty() || device_id.len() > 80 {
        send_json(
            stream,
            400,
            "Bad Request",
            &serde_json::json!({ "error": "Mã thiết bị không hợp lệ." }),
        );
        return;
    }
    let device_name = req
        .device_name
        .unwrap_or_else(|| "CAMSCAN Android".into())
        .trim()
        .chars()
        .take(64)
        .collect::<String>();

    let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
    if g.pin_failures >= MAX_PIN_FAILURES {
        send_json(
            stream,
            429,
            "Too Many Requests",
            &serde_json::json!({ "error": "PIN đã bị khóa do nhập sai quá 5 lần. Hãy tạo mã PIN mới trên PC." }),
        );
        return;
    }
    if !ct_eq(g.pin.as_bytes(), req.pin.trim().as_bytes()) {
        g.pin_failures += 1;
        send_json(
            stream,
            403,
            "Forbidden",
            &serde_json::json!({ "error": "Mã PIN không đúng." }),
        );
        return;
    }
    let token = match random_hex(32) {
        Ok(t) => t,
        Err(e) => {
            send_json(
                stream,
                500,
                "Internal Server Error",
                &serde_json::json!({ "error": e.to_string() }),
            );
            return;
        }
    };
    g.pin_failures = 0;
    g.devices.retain(|d| d.device_id != device_id);
    g.devices.push(TrustedDevice {
        device_id: device_id.to_string(),
        device_name: if device_name.is_empty() {
            "CAMSCAN Android".into()
        } else {
            device_name
        },
        token: token.clone(),
        paired_at: unix_now(),
    });
    super::persist_inner(&g);
    let pc_name = g.pc_name.clone();
    drop(g);

    send_json(
        stream,
        200,
        "OK",
        &serde_json::json!({
            "token": token,
            "pcName": pc_name,
            "v": PROTOCOL_VERSION,
        }),
    );
}

fn handle_upload(
    reader: &mut BufReader<&mut TcpStream>,
    stream: &mut TcpStream,
    head: &RequestHead,
    inner: &Arc<Mutex<Inner>>,
) {
    let Some(from_device) = authenticate(inner, &head.headers) else {
        send_json(
            stream,
            401,
            "Unauthorized",
            &serde_json::json!({ "error": "Chưa ghép nối hoặc thiết bị đã bị thu hồi quyền." }),
        );
        return;
    };

    let content_len: u64 = match head
        .headers
        .get("content-length")
        .and_then(|v| v.parse::<u64>().ok())
    {
        Some(n) if n > 0 && n <= MAX_FILE_BYTES => n,
        _ => {
            send_json(
                stream,
                400,
                "Bad Request",
                &serde_json::json!({ "error": "Kích thước tệp không hợp lệ (tối đa 250 MB)." }),
            );
            return;
        }
    };

    let raw_name = head
        .headers
        .get("x-file-name")
        .map(|s| percent_decode(s))
        .unwrap_or_else(|| "scan.pdf".into());
    let safe_name = match sanitize_filename(&raw_name) {
        Ok(n) => n,
        Err(e) => {
            send_json(
                stream,
                400,
                "Bad Request",
                &serde_json::json!({ "error": e.to_string() }),
            );
            return;
        }
    };
    let expected_sha = head
        .headers
        .get("x-file-sha256")
        .map(|s| s.trim().to_ascii_uppercase())
        .unwrap_or_default();

    let receive_dir = {
        let g = inner.lock().unwrap_or_else(|e| e.into_inner());
        g.receive_dir.clone()
    };
    if let Err(e) = fs::create_dir_all(&receive_dir) {
        send_json(
            stream,
            500,
            "Internal Server Error",
            &serde_json::json!({ "error": format!("Không tạo được thư mục nhận: {e}") }),
        );
        return;
    }

    let tmp_name = format!(".camscan-{}.tmp", random_hex(8).unwrap_or_else(|_| "tmp".into()));
    let tmp_path = receive_dir.join(tmp_name);

    let mut hasher = Sha256::new();
    let mut written = 0u64;
    let write_res = (|| -> Result<(), String> {
        let mut out = File::create(&tmp_path).map_err(|e| format!("Không tạo được file tạm: {e}"))?;
        let mut buf = [0u8; 65536];
        while written < content_len {
            let want = (content_len - written).min(buf.len() as u64) as usize;
            let n = reader
                .read(&mut buf[..want])
                .map_err(|e| format!("Lỗi đọc luồng tệp: {e}"))?;
            if n == 0 {
                return Err("Kết nối bị ngắt trước khi nhận đủ dữ liệu.".into());
            }
            out.write_all(&buf[..n])
                .map_err(|e| format!("Lỗi ghi đĩa: {e}"))?;
            hasher.update(&buf[..n]);
            written += n as u64;
        }
        out.sync_all().map_err(|e| format!("Lỗi đồng bộ đĩa: {e}"))?;
        Ok(())
    })();

    if let Err(msg) = write_res {
        let _ = fs::remove_file(&tmp_path);
        send_json(stream, 400, "Bad Request", &serde_json::json!({ "error": msg }));
        return;
    }

    let actual_sha = to_hex(&hasher.finish());
    if !expected_sha.is_empty() && !ct_eq(actual_sha.as_bytes(), expected_sha.as_bytes()) {
        let _ = fs::remove_file(&tmp_path);
        send_json(
            stream,
            400,
            "Bad Request",
            &serde_json::json!({ "error": "Mã kiểm tra SHA-256 không khớp. Tệp tạm đã được xóa." }),
        );
        return;
    }

    let final_path = unique_receive_path(&receive_dir, &safe_name);
    if let Err(e) = fs::rename(&tmp_path, &final_path) {
        let _ = fs::remove_file(&tmp_path);
        send_json(
            stream,
            500,
            "Internal Server Error",
            &serde_json::json!({ "error": format!("Không lưu được tệp đích: {e}") }),
        );
        return;
    }

    let saved_name = final_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or(safe_name);

    {
        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
        g.received.insert(
            0,
            ReceivedFileView {
                id: random_hex(6).unwrap_or_else(|_| unix_now().to_string()),
                saved_name: saved_name.clone(),
                path: final_path.display().to_string(),
                size: written,
                sha256: actual_sha.clone(),
                from_device,
                received_at: unix_now(),
            },
        );
        if g.received.len() > 100 {
            g.received.truncate(100);
        }
    }

    send_json(
        stream,
        200,
        "OK",
        &serde_json::json!({
            "savedName": saved_name,
            "size": written,
            "sha256": actual_sha,
        }),
    );
}

fn handle_outbox(stream: &mut TcpStream, head: &RequestHead, inner: &Arc<Mutex<Inner>>) {
    if authenticate(inner, &head.headers).is_none() {
        send_json(
            stream,
            401,
            "Unauthorized",
            &serde_json::json!({ "error": "Chưa ghép nối hoặc thiết bị đã bị thu hồi quyền." }),
        );
        return;
    }
    let g = inner.lock().unwrap_or_else(|e| e.into_inner());
    let items: Vec<_> = g
        .outbox
        .iter()
        .filter(|i| i.path.is_file())
        .map(|i| {
            serde_json::json!({
                "id": i.id,
                "name": i.name,
                "size": i.size,
                "mime": i.mime,
                "sha256": i.sha256,
                "createdAt": i.created_at,
            })
        })
        .collect();
    send_json(stream, 200, "OK", &serde_json::json!({ "items": items }));
}

fn handle_download(stream: &mut TcpStream, head: &RequestHead, inner: &Arc<Mutex<Inner>>, id: &str) {
    if authenticate(inner, &head.headers).is_none() {
        send_json(
            stream,
            401,
            "Unauthorized",
            &serde_json::json!({ "error": "Chưa ghép nối hoặc thiết bị đã bị thu hồi quyền." }),
        );
        return;
    }
    let item = {
        let g = inner.lock().unwrap_or_else(|e| e.into_inner());
        g.outbox.iter().find(|i| i.id == id).cloned()
    };
    let Some(item) = item else {
        send_json(
            stream,
            404,
            "Not Found",
            &serde_json::json!({ "error": "Không thấy tệp trong hàng đợi gửi." }),
        );
        return;
    };
    let Ok(mut file) = File::open(&item.path) else {
        send_json(
            stream,
            404,
            "Not Found",
            &serde_json::json!({ "error": "Tệp nguồn không còn trên máy tính." }),
        );
        return;
    };
    let Ok(meta) = file.metadata() else {
        send_json(
            stream,
            500,
            "Internal Server Error",
            &serde_json::json!({ "error": "Không đọc được thông tin tệp." }),
        );
        return;
    };
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nX-File-Name: {}\r\nX-File-Sha256: {}\r\nConnection: close\r\n\r\n",
        item.mime,
        meta.len(),
        percent_encode(&item.name),
        item.sha256
    );
    if stream.write_all(header.as_bytes()).is_err() {
        return;
    }
    let mut buf = [0u8; 65536];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if stream.write_all(&buf[..n]).is_err() {
                    return;
                }
            }
            Err(_) => return,
        }
    }
    let _ = stream.flush();
}

fn handle_ack(stream: &mut TcpStream, head: &RequestHead, inner: &Arc<Mutex<Inner>>, id: &str) {
    if authenticate(inner, &head.headers).is_none() {
        send_json(
            stream,
            401,
            "Unauthorized",
            &serde_json::json!({ "error": "Chưa ghép nối." }),
        );
        return;
    }
    {
        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(item) = g.outbox.iter_mut().find(|i| i.id == id) {
            item.downloaded = true;
        }
    }
    send_json(stream, 200, "OK", &serde_json::json!({ "ok": true }));
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect::ConnectService;
    use crate::sha256::hex_of_bytes;

    fn http_raw(port: u16, req: &[u8]) -> (u16, String, Vec<u8>) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(req).unwrap();
        s.flush().unwrap();
        let mut resp = Vec::new();
        match s.read_to_end(&mut resp) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset && !resp.is_empty() => {}
            Err(e) => panic!("Lỗi đọc phản hồi HTTP thử nghiệm: {e}"),
        }
        let pos = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&resp[..pos]).into_owned();
        let status = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u16>()
            .unwrap();
        (status, head, resp[pos + 4..].to_vec())
    }

    #[test]
    fn full_pair_upload_download_and_security_flow() {
        let dir = std::env::temp_dir().join(format!(
            "pctool-connect-test-{}",
            random_hex(6).unwrap()
        ));
        let svc = ConnectService::new(dir.clone());
        let st = svc.start(Some(0)).unwrap();
        assert!(st.running);
        let port = st.port;

        // 1. Wrong PIN is rejected
        let bad_pair = serde_json::json!({
            "deviceId": "dev-1",
            "deviceName": "TestPhone",
            "pin": "999999"
        })
        .to_string();
        let req = format!(
            "POST /api/v1/pair HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\n\r\n{}",
            bad_pair.len(),
            bad_pair
        );
        let (code, _, _) = http_raw(port, req.as_bytes());
        assert_eq!(code, 403);

        // 2. Correct PIN issues token
        let ok_pair = serde_json::json!({
            "deviceId": "dev-1",
            "deviceName": "TestPhone",
            "pin": st.pin
        })
        .to_string();
        let req = format!(
            "POST /api/v1/pair HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\n\r\n{}",
            ok_pair.len(),
            ok_pair
        );
        let (code, _, body) = http_raw(port, req.as_bytes());
        assert_eq!(code, 200);
        let val: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let token = val["token"].as_str().unwrap().to_string();
        assert_eq!(token.len(), 64);

        // 3. Executable upload is rejected
        let exe_req = format!(
            "POST /api/v1/upload HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nX-File-Name: virus.exe\r\nContent-Length: 4\r\n\r\nMZ90"
        );
        let (code, _, _) = http_raw(port, exe_req.as_bytes());
        assert_eq!(code, 400);

        // 4. Valid PDF upload with SHA-256 succeeds and resists path traversal
        let pdf_bytes = b"%PDF-1.4\nhello camscan\n%%EOF\n";
        let sha = hex_of_bytes(pdf_bytes);
        let mut up_req = format!(
            "POST /api/v1/upload HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nX-File-Name: ..%2F..%2FH%E1%BB%A3p%20%C4%91%E1%BB%93ng.pdf\r\nX-File-Sha256: {sha}\r\nContent-Length: {}\r\n\r\n",
            pdf_bytes.len()
        )
        .into_bytes();
        up_req.extend_from_slice(pdf_bytes);
        let (code, _, body) = http_raw(port, &up_req);
        assert_eq!(code, 200);
        let up_val: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(up_val["savedName"], "Hợp đồng.pdf");
        assert!(dir.join("Hợp đồng.pdf").is_file());

        // 5. Wrong SHA-256 is rejected and leaves no temp file
        let mut bad_sha_req = format!(
            "POST /api/v1/upload HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nX-File-Name: corrupt.pdf\r\nX-File-Sha256: 0000000000000000000000000000000000000000000000000000000000000000\r\nContent-Length: {}\r\n\r\n",
            pdf_bytes.len()
        )
        .into_bytes();
        bad_sha_req.extend_from_slice(pdf_bytes);
        let (code, _, _) = http_raw(port, &bad_sha_req);
        assert_eq!(code, 400);
        assert!(!dir.join("corrupt.pdf").exists());

        // 6. Queue file on PC -> phone lists & downloads -> SHA matches -> ack
        let send_file = dir.join("from-pc.pdf");
        fs::write(&send_file, b"%PDF-1.4\npc-to-phone\n").unwrap();
        let queued = svc.queue_outbox_file(&send_file).unwrap();
        let list_req = format!(
            "GET /api/v1/outbox HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\n\r\n"
        );
        let (code, _, body) = http_raw(port, list_req.as_bytes());
        assert_eq!(code, 200);
        let list_val: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(list_val["items"].as_array().unwrap().len(), 1);

        let dl_req = format!(
            "GET /api/v1/download/{} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\n\r\n",
            queued.id
        );
        let (code, _, dl_bytes) = http_raw(port, dl_req.as_bytes());
        assert_eq!(code, 200);
        assert_eq!(dl_bytes, b"%PDF-1.4\npc-to-phone\n");

        // 7. Revoke device -> token immediately gets 401
        svc.revoke_device("dev-1");
        let (code, _, _) = http_raw(port, list_req.as_bytes());
        assert_eq!(code, 401);

        svc.stop();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persisted_paired_device_survives_restart_and_select_ip_validates() {
        let dir = std::env::temp_dir().join(format!(
            "pctool-connect-persist-{}",
            super::random_hex(4).unwrap()
        ));
        fs::create_dir_all(&dir).unwrap();
        let state_file = dir.join("camscan-connect.json");

        let svc1 = ConnectService::new(dir.clone());
        svc1.attach_storage(state_file.clone());
        let st1 = svc1.start(Some(0)).unwrap();
        assert!(svc1.select_ip("8.8.8.8").is_err());
        let st_ip = svc1.select_ip("192.168.1.55").unwrap();
        assert_eq!(st_ip.ip, "192.168.1.55");

        let pair_body = serde_json::json!({
            "deviceId": "phone-persist-1",
            "deviceName": "Xiaomi Test",
            "pin": st1.pin,
        })
        .to_string();
        let pair_req = format!(
            "POST /api/v1/pair HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\n\r\n{}",
            pair_body.len(),
            pair_body
        );
        let (code, _, body) = http_raw(st1.port, pair_req.as_bytes());
        assert_eq!(code, 200);
        let token = serde_json::from_slice::<serde_json::Value>(&body).unwrap()["token"]
            .as_str()
            .unwrap()
            .to_string();
        svc1.stop();

        // New ConnectService instance reloads paired device + preferred IP from disk.
        let svc2 = ConnectService::new(dir.clone());
        svc2.set_auto_start(false);
        // Attach loads file (which has auto_start=true & 1 device) and preserves device token.
        {
            let mut raw: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(&state_file).unwrap()).unwrap();
            raw["autoStart"] = serde_json::Value::Bool(false);
            fs::write(&state_file, serde_json::to_vec(&raw).unwrap()).unwrap();
        }
        svc2.attach_storage(state_file.clone());
        let st2 = svc2.start(Some(0)).unwrap();
        assert_eq!(st2.devices.len(), 1);
        assert_eq!(st2.devices[0].device_id, "phone-persist-1");

        // Old token from before restart still authenticates without re-scanning QR!
        let list_req = format!(
            "GET /api/v1/outbox HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\n\r\n"
        );
        let (code, _, _) = http_raw(st2.port, list_req.as_bytes());
        assert_eq!(code, 200);

        svc2.stop();
        let _ = fs::remove_dir_all(&dir);
    }
}
