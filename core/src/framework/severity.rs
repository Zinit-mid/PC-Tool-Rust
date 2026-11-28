/// Mức độ của một vấn đề. Giao diện luôn hiển thị kèm chữ, không chỉ dựa vào màu.
/// Thứ tự: Info < Warning < Critical.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// Chỉ để biết, không cần làm gì.
    Info = 0,
    /// Nên xem và xử lý.
    Warning = 1,
    /// Ảnh hưởng nặng đến việc dùng máy.
    Critical = 2,
}

impl Severity {
    /// Chữ hiển thị tiếng Việt.
    pub fn label(self) -> &'static str {
        match self {
            Severity::Info => "Thông tin",
            Severity::Warning => "Cảnh báo",
            Severity::Critical => "Nghiêm trọng",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thu_tu_muc_do() {
        assert!(Severity::Info < Severity::Warning);
        assert!(Severity::Warning < Severity::Critical);
    }
}
