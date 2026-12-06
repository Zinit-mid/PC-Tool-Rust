# Kiểm thử GitHub Manager

Trên Linux chạy `cargo fmt --all --check`, `cargo clippy --workspace --locked`, `cargo test --workspace --locked` và `node --check app/ui/app.js`. Test của module kiểm tra Link pagination, định dạng token truyền qua stdin, mã hóa tên package, phân loại lỗi HTTP và tránh đưa nội dung lỗi hoặc URL chuyển hướng về giao diện. Test xem trước cache kiểm tra số mục giữ lại, nhánh mặc định, kho đã lưu trữ và mục thiếu dữ liệu. Test cấu hình hiện có kiểm tra quyền Tauri khớp danh sách IPC.

Test xem trước Actions và Artifacts kiểm tra lượt đang chạy, bảo vệ nhánh mặc định, trạng thái thiếu, nhóm theo workflow, ID ghim và xử lý dung lượng chưa xác định.

Test Release kiểm tra thứ tự ngày công bố, lưu giữ theo kênh, Latest, kho PC Tool và tệp updater. Test Packages kiểm tra phiên bản ghim, tag, thiếu thời gian hoặc trạng thái tag và cảnh báo về digest.

Test sao lưu kiểm tra streaming SHA-256, kích thước sai, hủy, URL chuyển hướng, tên tệp nguồn, manifest và quy tắc không ghi đè trên Windows. Khi thử với PAT chỉ đọc trên Windows, chọn bản phát hành có asset, mở manifest, so kích thước và chạy `Get-FileHash -Algorithm SHA256` với tệp lưu.

Test xóa Cache dùng bộ thực thi giả lập để kiểm tra xác nhận, hết hạn, sai tài khoản, phát hiện thay đổi cache, dừng, Chế độ an toàn và xác minh sau xóa. DELETE thật chỉ dùng kho thử nghiệm riêng khi có ủy quyền.

Test phục hồi Release kiểm tra manifest giả, tên trùng hoặc dành riêng, tệp thiếu, sai kích thước/SHA-256 và phục hồi cục bộ với tên hợp lệ. Kiểm tra symlink/reparse point và hard link trước khi đọc các tệp cục bộ.

Test Artifact kiểm tra tiêu đề ZIP, manifest khớp ID, SHA-256 và hostname chuyển hướng. Test nhật ký đọc đúng phạm vi tệp, lọc sự kiện, escape HTML và ngăn công thức trong CSV.

Kiểm thử xóa Artifact sử dụng luồng giả lập, bao gồm bảo vệ lượt đang chạy hoặc phát hành, ZIP thiếu/sai SHA-256, dừng và xác nhận trước khi gọi DELETE.

Kiểm thử ZIP log kiểm tra giới hạn kích thước, checksum cục bộ và tên tệp theo ID. Luồng xóa lượt chạy chỉ thử bằng mô phỏng cho đến khi có kho thử nghiệm được cấp quyền.

Test quy tắc xóa tài sản Release giữ bộ cài, manifest, chữ ký, checksum, tệp đã có lượt tải và trạng thái lượt tải chưa xác định.

Test lưu trữ kho kiểm tra bảo vệ PC Tool, trạng thái không đổi, đúng tài khoản và chuỗi xác nhận theo thao tác. Chỉ thử PATCH thật trên kho thử nghiệm khi có ủy quyền.

Test tổng quan kiểm tra số mục từ đúng liên kết phân trang GitHub và giữ dữ liệu thiếu dưới dạng null.

Test lịch xác minh khoảng chạy, bỏ qua các kỳ đã lỡ mà không chạy dồn và từ chối kho, tài khoản hoặc khoảng ngày không hợp lệ.

Trên Windows x64 chạy workflow CI hiện hữu để biên dịch EXE và tự kiểm WebView2. Với PAT chỉ đọc tạo cho kho thử nghiệm, xác minh kết nối, mở lại app, chuyển giữa hai tài khoản, phân trang, hiển thị nhóm dữ liệu, lỗi quyền/giới hạn và gỡ kết nối. Kiểm tra Credential Manager, nhật ký và tham số tiến trình để xác minh vị trí lưu và truyền token. Dùng kho thử nghiệm đủ hơn 100 mục nhằm kiểm tra nút trang tiếp.

Bản ghi kết quả từng môi trường nằm trong [tiến độ](GITHUB_MANAGER_PROGRESS.md).
