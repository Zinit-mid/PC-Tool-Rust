# Yêu cầu giao diện: Chuyển Word <-> PDF

Phần lõi nằm ở `core/src/word`. Chưa có giao diện Rust (bước 5), file này ghi lại những gì giao diện phải có.

## Chuẩn bị
- Dòng nhắc: "Cần cài Microsoft Word trên máy. PC Tool mở Word chạy ẩn để chuyển."
- Muốn có xem trước và kiểm tra kết quả thì cần thư viện đọc PDF (pdfium.dll) như mục Đọc chữ.
  Chưa có thì vẫn chuyển được; kết quả ghi rõ "chưa so được số trang và chữ" và chỉ nút "Tải thư viện đọc PDF".

## Chọn file
- Hai nút: **Word sang PDF** (nhận .doc, .docx) và **PDF sang Word** (nhận .pdf). Kiểm tra bằng `word::input::check_input`.
- Chọn thư mục lưu (mặc định cạnh file gốc). Kiểm tra bằng `word::input::check_output_dir`
  (không lưu vào Windows / Program Files, không đường dẫn mạng).
- Ghi rõ: "Luôn tạo file MỚI, không sửa file gốc."

## PDF sang Word: xem trước trước khi chuyển
- Gọi `word::precheck_pdf` trong luồng nền.
  - `Err`: file có mật khẩu / hỏng. Hiện lỗi, không cho chuyển.
  - `Ok(None)`: chưa có thư viện đọc PDF. Cho chuyển, kèm câu "không xem trước được".
  - `Ok(Some(pre))`: hiện `pre.summary()` và danh sách `pre.warnings` (số trang + câu giải thích).
- Có cảnh báo thì hỏi: **Vẫn chuyển** / **Thôi**. Trang scan: gợi ý mở mục Đọc chữ PDF.
- Không có cảnh báo vẫn hiện câu của `summary()` (không hứa "chắc chắn đẹp").

## Đang chuyển
- Gọi `word::convert` trong luồng nền với `PowerShellWordRunner` và `PdfiumOpener`.
- Thanh tiến độ chạy liên tục, hiện câu từ `progress` (có số phút chờ tối đa).
- Nút **Dừng** gọi `CancelToken::cancel()`. Lõi tự đóng đúng Word do PC Tool mở và xóa file dở.
- Trong lúc chuyển khóa hai nút chuyển (mỗi lần một file).

## Kết quả
- Thành công: hiện `ConvertResult::summary()`.
  - `verify.verdict == NoIssueFound`: màu xanh nhạt, câu "Không thấy chỗ lệch trong những gì kiểm tra được".
  - `Suspect`: màu vàng, danh sách `verify.issues` (chỗ `important` in đậm, có số trang nếu có).
  - Luôn có dòng "Bố cục, hình ảnh, phông chữ chưa kiểm tra được, hãy mở file xem lại."
  - KHÔNG được viết "giữ nguyên 100%" hay "chuyển hoàn hảo" ở bất kỳ đâu.
- Nút **Mở file** và **Mở thư mục**.
- `shared_word == true`: thêm dòng "PC Tool đã dùng chung Word đang mở trên máy nên không đóng Word đó."
- Lỗi / quá giờ / dừng: hiện câu lỗi (đã kèm việc đóng Word, ví dụ "Đã đóng Word chạy ẩn do PC Tool mở").
- Ghi nhật ký: lõi đã tự ghi (`Word/PDF: ...`).
