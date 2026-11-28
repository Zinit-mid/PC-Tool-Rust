//! Gọi Ollama chạy trên máy này (http://127.0.0.1:11434). Không gửi gì ra mạng.
//! Cách gọi API theo tài liệu Ollama; CHƯA thử với Ollama thật (CI không có Ollama).

use std::time::Duration;

use serde_json::{Value, json};

use super::http::{self, HttpError};
use crate::framework::CancelToken;

pub const DEFAULT_PORT: u16 = 11434;
pub const DEFAULT_MODEL: &str = "qwen3:14b";
pub const DEFAULT_NUM_CTX: u32 = 8192;
/// Model 14B trên máy thường có thể trả lời chậm; cho tối đa 5 phút mỗi lần hỏi.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OllamaConfig {
    pub model: String,
    pub num_ctx: u32,
    pub timeout: Duration,
}

impl Default for OllamaConfig {
    fn default() -> Self {
        Self {
            model: DEFAULT_MODEL.into(),
            num_ctx: DEFAULT_NUM_CTX,
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

/// Tên model hợp lệ, ví dụ `qwen3:14b`, `llama3.1:8b-instruct-q4_K_M`, `namespace/model:tag`.
pub fn is_valid_model(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-' | b':' | b'/'))
        && !name.contains("..")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiError {
    /// Ollama chưa chạy hoặc không kết nối được.
    NotRunning(String),
    ModelMissing(String),
    Timeout,
    Cancelled,
    /// Ollama trả lỗi hoặc phản hồi không đọc được.
    Failed(String),
}

impl AiError {
    /// Lý do tiếng Việt để hiện cho người dùng.
    pub fn explain(&self) -> String {
        match self {
            AiError::NotRunning(_) => "Ollama chưa chạy trên máy này (http://127.0.0.1:11434). Kết quả quét vẫn đầy đủ, chỉ chưa có giải thích của AI.".into(),
            AiError::ModelMissing(m) => format!("Ollama chưa có model \"{m}\". Hãy tải model (ví dụ: ollama pull {m}) hoặc chọn model khác."),
            AiError::Timeout => "AI trả lời quá lâu nên đã dừng chờ.".into(),
            AiError::Cancelled => "Đã dừng theo yêu cầu.".into(),
            AiError::Failed(m) => format!("Ollama báo lỗi: {m}"),
        }
    }
}

impl From<HttpError> for AiError {
    fn from(e: HttpError) -> Self {
        match e {
            HttpError::Connect(m) => AiError::NotRunning(m),
            HttpError::Timeout => AiError::Timeout,
            HttpError::Cancelled => AiError::Cancelled,
            HttpError::Protocol(m) => AiError::Failed(m),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatRequest {
    pub system: String,
    pub user: String,
    /// Mẫu JSON (JSON Schema) gửi trong trường `format`.
    pub schema: Value,
}

/// Cách nói chuyện với AI. Bản thật là [`OllamaClient`]; test dùng bản giả.
pub trait LlmClient: Send + Sync {
    /// Trả nội dung chữ AI trả lời (chưa kiểm tra).
    fn chat(&self, req: &ChatRequest, cancel: &CancelToken) -> Result<String, AiError>;
    /// Xả VRAM: yêu cầu Ollama nhả model khỏi bộ nhớ ngay.
    fn unload(&self, cancel: &CancelToken) -> Result<(), AiError>;
    /// Kiểm tra Ollama có chạy không và có model chưa.
    fn status(&self, cancel: &CancelToken) -> Result<OllamaStatus, AiError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OllamaStatus {
    pub version: String,
    pub has_model: bool,
}

pub struct OllamaClient {
    port: u16,
    config: OllamaConfig,
}

impl OllamaClient {
    /// Luôn là 127.0.0.1:11434. Trả lỗi nếu tên model không hợp lệ.
    pub fn new(config: OllamaConfig) -> Result<Self, AiError> {
        Self::with_port(DEFAULT_PORT, config)
    }

    /// Chỉ đổi cổng (vẫn là 127.0.0.1), dùng cho kiểm thử.
    pub fn with_port(port: u16, mut config: OllamaConfig) -> Result<Self, AiError> {
        if !is_valid_model(&config.model) {
            return Err(AiError::Failed("Tên model không hợp lệ.".into()));
        }
        config.num_ctx = config.num_ctx.clamp(2048, 131_072);
        Ok(Self { port, config })
    }

    pub fn config(&self) -> &OllamaConfig {
        &self.config
    }

    pub fn chat_body(&self, req: &ChatRequest) -> Value {
        json!({
            "model": self.config.model,
            "messages": [
                { "role": "system", "content": req.system },
                { "role": "user", "content": req.user },
            ],
            "stream": false,
            "think": false,
            "format": req.schema,
            "options": { "num_ctx": self.config.num_ctx, "temperature": 0 },
        })
    }

    fn post(
        &self,
        path: &str,
        body: &Value,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> Result<Value, AiError> {
        let bytes = serde_json::to_vec(body).map_err(|e| AiError::Failed(e.to_string()))?;
        let r = http::request("POST", self.port, path, &bytes, timeout, cancel)?;
        self.read_json(r)
    }

    fn read_json(&self, r: http::HttpResponse) -> Result<Value, AiError> {
        let v: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
        if r.status == 404 {
            return Err(AiError::ModelMissing(self.config.model.clone()));
        }
        if r.status != 200 {
            let msg = v["error"]
                .as_str()
                .unwrap_or("lỗi không rõ")
                .chars()
                .take(200)
                .collect::<String>();
            return Err(AiError::Failed(format!("HTTP {}: {msg}", r.status)));
        }
        if let Some(e) = v["error"].as_str() {
            return Err(AiError::Failed(e.chars().take(200).collect()));
        }
        Ok(v)
    }
}

impl LlmClient for OllamaClient {
    fn chat(&self, req: &ChatRequest, cancel: &CancelToken) -> Result<String, AiError> {
        let v = self.post(
            "/api/chat",
            &self.chat_body(req),
            self.config.timeout,
            cancel,
        )?;
        v["message"]["content"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| AiError::Failed("phản hồi thiếu nội dung".into()))
    }

    fn unload(&self, cancel: &CancelToken) -> Result<(), AiError> {
        // keep_alive = 0 và không có prompt: Ollama nhả model khỏi bộ nhớ.
        let body = json!({ "model": self.config.model, "keep_alive": 0 });
        self.post("/api/generate", &body, Duration::from_secs(30), cancel)
            .map(|_| ())
    }

    fn status(&self, cancel: &CancelToken) -> Result<OllamaStatus, AiError> {
        let r = http::request(
            "GET",
            self.port,
            "/api/version",
            b"",
            Duration::from_secs(5),
            cancel,
        )?;
        let version = self.read_json(r)?["version"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let r = http::request(
            "GET",
            self.port,
            "/api/tags",
            b"",
            Duration::from_secs(5),
            cancel,
        )?;
        let tags = self.read_json(r)?;
        let want = self.config.model.as_str();
        let has_model = tags["models"].as_array().is_some_and(|list| {
            list.iter().any(|m| {
                let n = m["name"].as_str().or(m["model"].as_str()).unwrap_or("");
                n == want || (!want.contains(':') && n == format!("{want}:latest"))
            })
        });
        Ok(OllamaStatus { version, has_model })
    }
}

#[cfg(test)]
mod tests {
    use super::super::http::test_server::{FakeServer, closed_port};
    use super::*;

    fn req() -> ChatRequest {
        ChatRequest {
            system: "s".into(),
            user: "u".into(),
            schema: json!({"type":"object"}),
        }
    }

    #[test]
    fn model_names() {
        assert!(is_valid_model("qwen3:14b"));
        assert!(is_valid_model("library/llama3.1:8b-instruct-q4_K_M"));
        assert!(!is_valid_model(""));
        assert!(!is_valid_model("a b"));
        assert!(!is_valid_model("../x"));
        assert!(!is_valid_model("x\"y"));
        assert!(
            OllamaClient::new(OllamaConfig {
                model: "bad name".into(),
                ..Default::default()
            })
            .is_err()
        );
    }

    #[test]
    fn chat_body_has_required_fields() {
        let c = OllamaClient::new(OllamaConfig::default()).unwrap();
        let b = c.chat_body(&req());
        assert_eq!(b["model"], "qwen3:14b");
        assert_eq!(b["stream"], false);
        assert_eq!(b["options"]["num_ctx"], 8192);
        assert_eq!(b["format"]["type"], "object");
        assert_eq!(b["messages"][0]["role"], "system");
    }

    #[test]
    fn chat_returns_content_from_fake_ollama() {
        let srv = FakeServer::start(vec![FakeServer::json(
            200,
            r#"{"message":{"role":"assistant","content":"{\"van_de\":[]}"},"done":true}"#,
        )]);
        let c = OllamaClient::with_port(srv.port, OllamaConfig::default()).unwrap();
        assert_eq!(
            c.chat(&req(), &CancelToken::new()).unwrap(),
            r#"{"van_de":[]}"#
        );
        let sent = srv.requests.lock().unwrap()[0].clone();
        assert!(sent.starts_with("POST /api/chat "));
        assert!(sent.contains("\"num_ctx\":8192"));
    }

    #[test]
    fn ollama_not_running_is_reported() {
        let c = OllamaClient::with_port(closed_port(), OllamaConfig::default()).unwrap();
        let e = c.chat(&req(), &CancelToken::new()).unwrap_err();
        assert!(matches!(e, AiError::NotRunning(_)));
        assert!(e.explain().contains("Ollama chưa chạy"));
    }

    #[test]
    fn missing_model_and_error_status() {
        let srv = FakeServer::start(vec![
            FakeServer::json(404, r#"{"error":"model 'qwen3:14b' not found"}"#),
            FakeServer::json(500, r#"{"error":"out of memory"}"#),
        ]);
        let c = OllamaClient::with_port(srv.port, OllamaConfig::default()).unwrap();
        assert_eq!(
            c.chat(&req(), &CancelToken::new()),
            Err(AiError::ModelMissing("qwen3:14b".into()))
        );
        assert!(
            matches!(c.chat(&req(), &CancelToken::new()), Err(AiError::Failed(m)) if m.contains("out of memory"))
        );
    }

    #[test]
    fn unload_sends_keep_alive_zero() {
        let srv = FakeServer::start(vec![FakeServer::json(
            200,
            r#"{"done":true,"done_reason":"unload"}"#,
        )]);
        let c = OllamaClient::with_port(srv.port, OllamaConfig::default()).unwrap();
        c.unload(&CancelToken::new()).unwrap();
        let sent = srv.requests.lock().unwrap()[0].clone();
        assert!(sent.starts_with("POST /api/generate "));
        assert!(sent.contains("\"keep_alive\":0"));
    }

    #[test]
    fn status_checks_version_and_model() {
        let srv = FakeServer::start(vec![
            FakeServer::json(200, r#"{"version":"0.12.0"}"#),
            FakeServer::json(
                200,
                r#"{"models":[{"name":"qwen3:14b"},{"name":"llama3:latest"}]}"#,
            ),
        ]);
        let c = OllamaClient::with_port(srv.port, OllamaConfig::default()).unwrap();
        let s = c.status(&CancelToken::new()).unwrap();
        assert_eq!(
            s,
            OllamaStatus {
                version: "0.12.0".into(),
                has_model: true
            }
        );
    }
}
