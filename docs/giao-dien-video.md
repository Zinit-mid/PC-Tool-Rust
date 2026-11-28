# Yêu cầu giao diện: Cắt / Ghép video

Phần lõi nằm ở `core/src/video/`. Giao diện (bước 5) cần làm đúng các điểm dưới đây.
Bản C# cũ: `PCTool.App/Views/VideoToolView.xaml(.cs)`.

## Chung
- Dòng trạng thái FFmpeg: dùng `FfmpegTools::find()`. Chưa có thì hiện "FFmpeg: CHƯA cài" và nút
  "Cài FFmpeg" (chạy `InstallAppFix` với `video::info::install_entry()` qua `FixExecutor`).
  Có ffmpeg nhưng thiếu ffprobe cũng coi là chưa cài.
- Ô "Chạy thử" lấy mặc định từ Cài đặt (giống bản cũ).
- Mọi việc cắt/ghép chạy qua `FixExecutor::run` ở luồng nền, app không được đơ.
- **Nút "Dừng"** (bản C# KHÔNG có): bấm thì gọi `CancelToken::cancel()`. Lõi tự dừng ffmpeg và
  xóa file làm dở. Khi đang chạy, khóa các nút Cắt/Ghép/Cài.
- Thanh tiến độ: dòng báo dạng "Đang ghép video: 42%" đến qua `progress`; đọc số % để vẽ.
  Lúc đọc thông số/kiểm tra kết quả thì để thanh chạy không xác định.
- Nút "Mở thư mục chứa file kết quả": dùng `created_path()` (tên thật có thể là "(2)" nếu tên dự kiến
  vừa bị chiếm), không dùng `output_path()`.

## Cắt
- Chọn 1 file (bộ lọc theo `video::info::EXTENSIONS`), kiểm tra bằng `check_video`.
- Ô "Bắt đầu", "Kết thúc" (nhận 90, 1:30, 01:02:03, 00:01:30.5). Lỗi nhập hiện ngay bằng chữ của lõi.
- Ô "Cắt nhanh (không mã hóa lại)" kèm lời giải thích điểm cắt có thể lệch vài giây.

## Ghép
- Danh sách có số thứ tự "1. tên file", rê chuột thấy đường dẫn đầy đủ. Nút: Thêm, Bỏ mục chọn,
  Lên, Xuống, Xếp theo tên (`sort_by_name`, xếp tên có dấu kiểu tiếng Việt), Xếp theo ngày
  (`sort_by_date`). File mới thêm được xếp theo tên rồi nối vào cuối. Bỏ file trùng. Tối đa 50 file.
- Ô "Ghép nhanh (không mã hóa lại)".
- Khi KHÔNG ghép nhanh, hiện 3 ô chọn (chỉ chọn trong danh sách, không gõ tay):
  - Độ phân giải: Như file đầu / 720p / 1080p (mặc định) / 1440p / 4K
  - Khung: Theo file đầu (mặc định) / Ngang / Dọc
  - Tốc độ khung hình: Như file đầu / 24 / 25 / 30 (mặc định) / 50 / 60
- Trước khi hỏi xác nhận: gọi `VideoMergeFix::check()` (chỉ đọc). Hiện thông số từng file
  (`MediaInfo::summary()`), `problems` (chặn, kèm gợi ý bỏ chọn Ghép nhanh) và `notes`
  (ví dụ "File 2 không có tiếng: sẽ chèn tiếng im lặng"). Có `problems` thì không cho bấm Ghép.
- Kết quả lỗi kiểm tra (sai thời lượng, thiếu tiếng/hình) hiện nguyên văn để người dùng hiểu.

## Trang web công cụ
- 3 nút mở trang trong `video::pages::ALL` bằng `pages::open` (chỉ các địa chỉ cố định).
