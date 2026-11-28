/// Kết quả chạy một cách sửa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixOutcome {
    /// Đã sửa và kiểm tra lại: vấn đề đã hết.
    Succeeded,
    /// Chạy thử: máy không bị thay đổi.
    Simulated,
    /// Bị khóa (Chế độ an toàn).
    Blocked,
    /// Không sửa được.
    Failed,
    /// Người dùng dừng giữa chừng.
    Cancelled,
    /// Đã chạy xong nhưng kiểm tra lại thấy vấn đề vẫn còn.
    StillPresent,
    /// Đã chạy nhưng chưa kiểm tra lại được, nên chưa dám nói là đã hết lỗi.
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixResult {
    pub outcome: FixOutcome,
    pub message: String,
}

impl FixResult {
    pub fn new(outcome: FixOutcome, message: impl Into<String>) -> Self {
        Self {
            outcome,
            message: message.into(),
        }
    }

    /// Có thể coi là "không có sự cố" (đã sửa xong hoặc chỉ chạy thử).
    pub fn is_success(&self) -> bool {
        matches!(self.outcome, FixOutcome::Succeeded | FixOutcome::Simulated)
    }

    pub fn succeeded(m: impl Into<String>) -> Self {
        Self::new(FixOutcome::Succeeded, m)
    }
    pub fn simulated(m: impl Into<String>) -> Self {
        Self::new(FixOutcome::Simulated, m)
    }
    pub fn blocked(m: impl Into<String>) -> Self {
        Self::new(FixOutcome::Blocked, m)
    }
    pub fn failed(m: impl Into<String>) -> Self {
        Self::new(FixOutcome::Failed, m)
    }
    pub fn cancelled(m: impl Into<String>) -> Self {
        Self::new(FixOutcome::Cancelled, m)
    }
    pub fn still_present(m: impl Into<String>) -> Self {
        Self::new(FixOutcome::StillPresent, m)
    }
    pub fn unverified(m: impl Into<String>) -> Self {
        Self::new(FixOutcome::Unverified, m)
    }
}
