# Yêu cầu giao diện: Đọc chữ từ ảnh / PDF

Phần lõi nằm ở `core/src/ocr`. Giao diện: bước 5.6 (`app/src/bridge/ocr.rs`, trang "PDF: đọc chữ & Word"). CHƯA làm: hiện ảnh trang bên cạnh chữ.

## Chuẩn bị (hiện ở đầu trang)
- Dòng trạng thái: Tesseract đã cài chưa; dữ liệu tiếng Việt / tiếng Anh có chưa; thư viện đọc PDF (pdfium.dll) có chưa, hoặc có nhưng **sai mã** (`pdfium::library_status()`).
- Nút **Cài Tesseract**: `InstallAppFix` với `tesseract::install_entry()` (winget `UB-Mannheim.TesseractOCR`).
- Nút **Tải dữ liệu Việt + Anh**: `TesseractDataFix::for_this_pc(exe)`.
- Nút **Tải thư viện đọc PDF**: `PdfiumFix::for_this_pc()`.
- Ba nút đều chạy qua FixExecutor (hỏi xác nhận, chạy thử, nhật ký). Hộp xác nhận hiện `actions()`.
- Ô "Chạy thử" mặc định theo Cài đặt.

## Đọc
- Chọn file: ảnh (png, jpg, jpeg, bmp, tif, tiff) hoặc PDF. Kiểm tra bằng `input::check_input`.
- Chọn kiểu đọc (ngôn ngữ): 3 mục cố định của `tesseract::MODES`.
- Nút **Đọc chữ** gọi `job::read_file` trong luồng nền; nút **Dừng** gọi `CancelToken::cancel()`.
- Thanh tiến độ hiện câu từ `progress` ("Đang đọc trang 3/12...").
- PDF chưa có pdfium.dll: báo rõ và chỉ nút "Tải thư viện đọc PDF".
- Chưa có Tesseract: trang có chữ vẫn đọc được; trang cần OCR hiện lỗi riêng của trang đó.

## Kết quả
- Dòng tóm tắt `OcrReport::summary()`: bao nhiêu trang đọc bằng cách nào, trang đọc kém, trang lỗi.
- **Bảng từng trang** (mỗi `PageReport` một hàng): số trang, cách đọc (`method.title()`), lý do (`reason`),
  số ký tự lớp chữ, số chữ OCR, số chữ trùng đã bỏ, độ tin cậy OCR (%), lỗi nếu có.
  Tô màu trang đọc kém (`low_confidence()`) và trang lỗi.
- Bấm một hàng: xem chữ của riêng trang đó; nếu được thì hiện ảnh trang bên cạnh để so.
- Chọn nhiều trang rồi bấm **OCR lại**: hỏi ngôn ngữ và bố cục (`OcrLayout::ALL`: Tự nhận / Một cột / Bảng),
  gọi `job::reocr_pages`. Trang khác giữ nguyên.
- Ô chữ toàn bộ (`OcrReport::text()`), nút **Sao chép** và **Lưu** (`input::save_text`: luôn tạo file MỚI
  `ten-chu.txt`, `ten-chu (2).txt`..., không ghi đè).
- Câu nhắc cố định: "Hãy đọc lại, đặc biệt dấu tiếng Việt, số và tên riêng vì OCR có thể sai. Thứ tự đọc
  ở trang nhiều cột hoặc bảng phức tạp có thể sai."

## Sau này (CHƯA làm, chỉ ghi kế hoạch): AI dọn chữ OCR
- AI chạy trên máy (Ollama), không gửi chữ ra ngoài.
- Hiện **trước / sau** từng chỗ sửa; người dùng duyệt từng chỗ mới áp dụng; luôn giữ bản gốc.
- Tự loại đề xuất nào làm đổi bất kỳ dãy số nào (tiền, ngày, số điện thoại, số thứ tự).
