//! Đọc chữ từ ảnh trang bằng AI cục bộ qua Ollama Vision (`127.0.0.1:11434`).
//!
//! - Chỉ kết nối `127.0.0.1` qua [`crate::doctor::ai::http`], không gửi dữ liệu ra mạng.
//! - Không thêm crate ngoài: tự mã hóa Base64 chuẩn RFC 4648.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::doctor::ai::http::{self, HttpError};
use crate::framework::{CancelToken, Error};

pub const DEFAULT_VISION_MODEL: &str = "qwen2.5vl:7b";
pub const DEFAULT_OLLAMA_PORT: u16 = 11434;
const VISION_TIMEOUT: Duration = Duration::from_secs(180);

const OCR_PROMPT: &str = "Hãy đọc chính xác toàn bộ chữ trong ảnh tài liệu tiếng Việt này. \
Giữ nguyên dấu tiếng Việt, số liệu, ngày tháng, ký hiệu và bố cục đoạn/điều khoản. \
Nếu trang bị xoay ngược hoặc nghiêng hãy tự đọc đúng chiều. \
Chỉ trả về đúng nội dung văn bản đọc được, không thêm lời mở đầu hay giải thích.";

#[derive(Serialize)]
struct GenerateRequest<'a> {
    model: &'a str,
    prompt: &'a str,
    images: Vec<String>,
    stream: bool,
    options: GenerateOptions,
}

#[derive(Serialize)]
struct GenerateOptions {
    temperature: f32,
}

#[derive(Deserialize)]
struct GenerateResponse {
    #[serde(default)]
    response: String,
    #[serde(default)]
    error: Option<String>,
}

/// Đọc chữ từ một file ảnh (BMP/PNG/JPG) bằng model Ollama Vision cục bộ.
pub fn recognize_image(
    image_path: &Path,
    model: &str,
    cancel: &CancelToken,
) -> Result<String, Error> {
    recognize_image_on_port(image_path, model, DEFAULT_OLLAMA_PORT, cancel)
}

pub fn recognize_image_on_port(
    image_path: &Path,
    model: &str,
    port: u16,
    cancel: &CancelToken,
) -> Result<String, Error> {
    let model = model.trim();
    if model.is_empty() || model.len() > 128 || model.chars().any(|c| c.is_control()) {
        return Err(Error::Other("Tên model Ollama Vision không hợp lệ.".into()));
    }
    let bytes = std::fs::read(image_path)
        .map_err(|e| Error::Other(format!("Không đọc được ảnh trang để gửi Ollama: {e}")))?;

    let req = GenerateRequest {
        model,
        prompt: OCR_PROMPT,
        images: vec![base64_encode(&bytes)],
        stream: false,
        options: GenerateOptions { temperature: 0.0 },
    };
    let body = serde_json::to_vec(&req)
        .map_err(|e| Error::Other(format!("Không tạo được yêu cầu JSON cho Ollama: {e}")))?;

    let resp = match http::request("POST", port, "/api/generate", &body, VISION_TIMEOUT, cancel) {
        Ok(r) => r,
        Err(HttpError::Cancelled) => return Err(Error::Cancelled),
        Err(HttpError::Timeout) => {
            return Err(Error::Other(
                "Quá thời gian chờ Ollama Vision (3 phút).".into(),
            ));
        }
        Err(HttpError::Connect(_)) => {
            return Err(Error::Other(
                "Không kết nối được Ollama tại 127.0.0.1:11434. Hãy mở Ollama trước.".into(),
            ));
        }
        Err(HttpError::Protocol(m)) => {
            return Err(Error::Other(format!("Lỗi phản hồi Ollama: {m}")));
        }
    };

    parse_vision_response(resp.status, &resp.body, model)
}

pub fn parse_vision_response(status: u16, body: &[u8], model: &str) -> Result<String, Error> {
    let parsed: Result<GenerateResponse, _> = serde_json::from_slice(body);
    if status == 404 {
        return Err(Error::Other(format!(
            "Chưa có model '{model}' trong Ollama. Hãy mở Terminal chạy: ollama pull {model}"
        )));
    }
    if !(200..=299).contains(&status) {
        let msg = parsed
            .ok()
            .and_then(|p| p.error)
            .unwrap_or_else(|| format!("HTTP {status}"));
        return Err(Error::Other(format!("Ollama báo lỗi: {msg}")));
    }
    let res = parsed
        .map_err(|e| Error::Other(format!("Không đọc được JSON phản hồi từ Ollama: {e}")))?;
    if let Some(err) = res.error {
        return Err(Error::Other(format!("Ollama báo lỗi: {err}")));
    }
    Ok(res.response.trim().to_string())
}

/// Mã hóa Base64 chuẩn (RFC 4648), không cần thêm crate.
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut chunks = input.chunks_exact(3);
    for c in &mut chunks {
        let n = ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push(TABLE[(n & 63) as usize] as char);
    }
    let rem = chunks.remainder();
    match rem.len() {
        1 => {
            let n = (rem[0] as u32) << 16;
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push('=');
            out.push('=');
        }
        2 => {
            let n = ((rem[0] as u32) << 16) | ((rem[1] as u32) << 8);
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn parse_vision_response_handles_ok_and_missing_model() {
        let ok = parse_vision_response(
            200,
            r#"{"response":"  Xin chào  "}"#.as_bytes(),
            "qwen2.5vl:7b",
        )
        .unwrap();
        assert_eq!(ok, "Xin chào");

        let missing = parse_vision_response(404, b"{}", "qwen2.5vl:7b").unwrap_err();
        assert!(missing.to_string().contains("ollama pull qwen2.5vl:7b"));
    }
}
