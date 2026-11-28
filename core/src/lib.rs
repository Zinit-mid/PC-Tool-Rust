//! Logic của PCTool (không có giao diện).

/// Tên app, dùng chung cho core và app.
pub const APP_NAME: &str = "PCTool";

/// Hàm mẫu để kiểm tra CI chạy được test. Sẽ xóa khi có logic thật.
pub fn cong(a: i32, b: i32) -> i32 {
    a + b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cong_hai_so() {
        assert_eq!(cong(2, 3), 5);
    }
}
