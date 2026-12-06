# Kiểm thử GitHub Manager

Trên Linux chạy `cargo fmt --all --check`, `cargo clippy --workspace --locked`, `cargo test --workspace --locked` và `node --check app/ui/app.js`. Test của module kiểm tra Link pagination, định dạng token truyền qua stdin, mã hóa tên package, phân loại lỗi HTTP và tránh đưa nội dung lỗi hoặc URL chuyển hướng về giao diện. Test xem trước cache kiểm tra số mục giữ lại, nhánh mặc định, kho đã lưu trữ và mục thiếu dữ liệu. Test cấu hình hiện có kiểm tra quyền Tauri khớp danh sách IPC.

Test xem trước Actions và Artifacts kiểm tra lượt đang chạy, bảo vệ nhánh mặc định, trạng thái thiếu, nhóm theo workflow, ID ghim và xử lý dung lượng chưa xác định.

Test Release kiểm tra thứ tự ngày công bố, lưu giữ theo kênh, Latest, kho PC Tool và tệp updater. Test Packages kiểm tra phiên bản ghim, tag, thiếu thời gian hoặc trạng thái tag và cảnh báo về digest.

Trên Windows x64 chạy workflow CI hiện hữu để biên dịch EXE và tự kiểm WebView2. Với PAT chỉ đọc tạo cho kho thử nghiệm, xác minh kết nối, mở lại app, chuyển giữa hai tài khoản, phân trang, hiển thị nhóm dữ liệu, lỗi quyền/giới hạn và gỡ kết nối. Kiểm tra Credential Manager, nhật ký và tham số tiến trình để xác minh vị trí lưu và truyền token. Dùng kho thử nghiệm đủ hơn 100 mục nhằm kiểm tra nút trang tiếp.

Bản ghi kết quả từng môi trường nằm trong [tiến độ](GITHUB_MANAGER_PROGRESS.md).
