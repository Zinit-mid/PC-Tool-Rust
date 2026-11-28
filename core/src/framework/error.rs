/// Lỗi chung của các phép kiểm tra / cách sửa.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Người dùng bấm dừng.
    #[error("Đã dừng theo yêu cầu")]
    Cancelled,

    /// Lỗi khác, kèm thông báo dễ hiểu.
    #[error("{0}")]
    Other(String),
}

impl Error {
    pub fn other(message: impl Into<String>) -> Self {
        Error::Other(message.into())
    }
}
