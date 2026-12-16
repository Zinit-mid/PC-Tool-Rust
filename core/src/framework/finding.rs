use super::{CancelToken, Error, FixResult, Severity};

/// Một phép kiểm tra chỉ ĐỌC thông tin (không được thay đổi máy) và trả về các vấn đề tìm thấy.
pub trait Check: Send + Sync {
    /// Mã ổn định, ví dụ "network.dns".
    fn id(&self) -> &str;

    /// Tên hiển thị tiếng Việt, ví dụ "Kiểm tra mạng".
    fn name(&self) -> &str;

    fn run(&self, cancel: &CancelToken) -> Result<Vec<Finding>, Error>;
}

/// Một cách sửa lỗi. Chỉ được chạy qua [`super::FixExecutor`] (chạy thử, Chế độ an toàn,
/// điểm khôi phục, kiểm tra lại đều do FixExecutor lo).
pub trait Fix: Send + Sync {
    /// Tên việc sẽ làm, ví dụ "Tắt 5 ứng dụng khởi động cùng Windows".
    fn title(&self) -> &str;

    /// Danh sách việc CỤ THỂ sẽ làm, hiện trong hộp xác nhận và nhật ký chạy thử.
    /// Phải đầy đủ và đúng, vì người dùng dựa vào đây để đồng ý.
    fn actions(&self) -> Vec<String>;

    /// Có nên tạo điểm khôi phục Windows trước khi sửa không.
    fn requires_restore_point(&self) -> bool;

    /// Chỉ cho phép đề xuất lần chạy mới sau khi bị chặn trước execute.
    /// Người dùng phải xem và xác nhận lại. Mặc định không cho phép.
    fn retry_after_restore_failure(self: Box<Self>) -> Option<Box<dyn Fix>> {
        None
    }

    /// Sửa xong có hoàn tác được không (ví dụ xóa file tạm thì không).
    fn is_undoable(&self) -> bool;

    /// Thực hiện thật. Không bao giờ được gọi khi đang chạy thử hay Chế độ an toàn.
    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error>;

    /// Kiểm tra lại sau khi sửa: `Ok(true)` nghĩa là vấn đề đã hết.
    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error>;
}

/// Một vấn đề do một [`Check`] phát hiện. Giao diện chỉ cần vẽ các trường này
/// và hỏi xác nhận, không cần biết lỗi cụ thể là gì.
pub struct Finding {
    /// Mã ổn định để ghi nhật ký/báo cáo, ví dụ "startup.too-many".
    pub id: String,
    /// Tên lỗi bằng tiếng Việt dễ hiểu.
    pub title: String,
    /// Nguyên nhân bằng tiếng Việt dễ hiểu.
    pub cause: String,
    pub severity: Severity,
    /// Các cách sửa người dùng có thể chọn. Rỗng nghĩa là app chỉ báo, không sửa được.
    pub fixes: Vec<Box<dyn Fix>>,
    /// Chi tiết kỹ thuật (hiện trong phần thu gọn, để gửi cho người hỗ trợ).
    pub technical_detail: Option<String>,
}

impl Finding {
    /// Tạo vấn đề chưa có cách sửa và chi tiết kỹ thuật.
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        cause: impl Into<String>,
        severity: Severity,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            cause: cause.into(),
            severity,
            fixes: Vec::new(),
            technical_detail: None,
        }
    }
}

impl std::fmt::Debug for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Finding")
            .field("id", &self.id)
            .field("title", &self.title)
            .field("severity", &self.severity)
            .field("fixes", &self.fixes.len())
            .finish()
    }
}
