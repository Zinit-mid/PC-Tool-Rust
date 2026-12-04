# Tăng tốc Tool PC cho máy yếu (bản Rust)

Đưa sang từ bản C# (docs/TANG-TOC-MAY-YEU.md của repo Tool-c-i-win-d-n-d-p-PC). Không thêm crate nào:
API Windows (kernel32, advapi32) khai báo tay trong `core/src/perf/win.rs` và `core/src/system/registry.rs`.

## Đo hiệu năng
- `core/src/perf/timer.rs` (`PerfTimer`): mỗi tác vụ ghi một dòng `[ĐO] tên: thời gian, RAM app ... (đỉnh ...)`
  vào nhật ký. Chỉ ghi trên máy.
- Điểm đo: mở app, đọc cấu hình máy, mọi việc sửa qua FixExecutor, quét rác, file trùng, sắp xếp thư mục,
  Bác sĩ quét máy, phần cứng, OCR, đếm trang PDF, danh sách phần mềm, tàn dư, máy in, tình trạng máy,
  thông số video, mở file xem, danh sách khởi động.

## Xếp hạng máy và Chế độ máy yếu
Giống bản C#: **Yếu** nếu RAM < 6 GB, hoặc ổ hệ thống HDD, hoặc CPU ≤ 2 luồng, hoặc CPU ≤ 4 luồng và RAM < 8 GB.
**Mạnh** nếu CPU ≥ 8 luồng, RAM ≥ 15 GB, ổ SSD. Còn lại Trung bình.
Công tắc "Máy yếu" ở thanh trên: Tự động / Luôn bật / Tắt (lưu `lowEndMode` trong settings.json). Khi bật:
- FFmpeg, ffprobe, Tesseract, PowerShell (và DISM/robocopy/oscdimg do nó gọi) chạy ưu tiên "dưới bình thường"
  + EcoQoS. Không đổi gì vĩnh viễn.
- Tesseract 1 luồng; libx264 chừa 1 luồng CPU.
- Quét rác và tìm file trùng chạy ở chế độ nền của Windows (ưu tiên đọc đĩa thấp).

## Đã làm
| Việc | Thay đổi |
|---|---|
| Nhật ký | Giữ file log mở thay vì mở/đóng mỗi dòng |
| File trùng | Lọc 3 tầng: cùng dung lượng → 64 KB đầu + cuối → mới băm SHA256 cả file |
| Gỡ phần mềm | Đọc thẳng Registry bằng API Windows thay cho PowerShell (không đọc được thì quay về PowerShell) |
| Video | Dò bộ mã hóa phần cứng (NVENC → QSV → AMF, mã hóa thử 0,2 giây ra null); card lỗi thì tự chạy lại bằng CPU |
| Khởi động | Trang mới: khóa Run, thư mục Startup, tác vụ hẹn giờ khi đăng nhập; tắt / bật lại như Task Manager |
| Test thiết bị | Trang mới: bàn phím, chuột (nút, đúp, con lăn), loa trái / phải |
| Gỡ ứng dụng | Nút "Tick app rác gợi ý" (danh sách Win11Debloat, MIT) |

Bản Rust đã có sẵn từ trước (không phải làm lại): % tiến độ FFmpeg, kiểm tra định dạng bằng ffprobe trước khi ghép
nhanh, OCR từng trang, lấy chữ có sẵn trong PDF (qua pdfium, thay cho PdfPig), Bác sĩ quét gộp ít lệnh PowerShell,
dọn rác lấy dung lượng ngay khi duyệt thư mục.

Chưa có trong bản Rust nên chưa áp dụng: tạo ISO (DISM), sao lưu robocopy (số luồng `robocopy_threads` đã tính sẵn
trong `WorkPlan`). Không làm: Velopack (bản C# còn đang thử).

## Checklist thử trên máy yếu (Win 10, 4 GB RAM, HDD)
1. Mở Tool PC, đợi 10 giây. Thanh trên phải hiện "Máy yếu: Tự động · đang BẬT · máy Yếu".
2. Nhật ký: có dòng `Cấu hình máy: ... → máy Yếu` và `Chế độ máy yếu: BẬT`, và dòng `[ĐO] Mở app ...`.
3. Dọn dẹp: quét rác, tìm file trùng thư mục Downloads; trong lúc chạy kéo cửa sổ vẫn mượt.
4. Gỡ ứng dụng: "Tải danh sách" ra trong vài giây, đủ app như trước. Bấm "Tick app rác gợi ý".
5. Video: cắt 1 đoạn có mã hóa lại; nhật ký ghi "Mã hóa video sẽ dùng: ...".
6. Khởi động cùng Windows: đọc danh sách, tắt thử 1 app, bật lại.
7. Test phím, chuột, loa: bấm thử, nghe loa trái / phải.
8. Đổi công tắc "Máy yếu" sang Tắt rồi Tự động: nhật ký ghi trạng thái mới.
