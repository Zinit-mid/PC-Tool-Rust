# Quản lý ổ đĩa & phân vùng

Mở **Kiểm tra & sửa lỗi → Quản lý ổ đĩa & phân vùng**. Dùng Windows Storage (Windows 10/11) và quyền quản trị sẵn có của Tool PC.

## Chia ổ C hoặc ổ dữ liệu

1. Sao lưu tài liệu cần giữ sang ổ vật lý khác; lưu khóa khôi phục BitLocker nếu có.
2. Quét ổ vật lý, chọn đúng phân vùng NTFS. Giới hạn do Windows Get-PartitionSupportedSize xác định; chọn **Thu nhỏ / chia ổ** và nhập tổng dung lượng mới bằng MiB (1 GiB = 1024 MiB).
3. Kiểm tra trước/sau, xác nhận đã sao lưu, bấm **Xem trước thay đổi**, kiểm tra hộp xác nhận rồi Đồng ý.
4. Sau khi quét lại, chọn vùng chưa cấp phát và **Tạo phân vùng mới**. Chọn kích thước, ký tự chưa dùng, tên và NTFS/exFAT. Chỉ phân vùng vừa tạo mới được định dạng.
5. Nếu muốn mở rộng một ổ NTFS, chọn **Mở rộng / gộp vùng trống** khi Windows báo dung lượng tối đa lớn hơn hiện tại.

## Phạm vi và bảo vệ

- Hiển thị GPT/MBR, phân vùng, vùng trống, định dạng, dung lượng, sức khỏe và trạng thái mã hóa.
- Đổi nhãn/ký tự ổ chỉ cho phân vùng dữ liệu đủ điều kiện; có thể làm chương trình/lối tắt mất đường dẫn.
- Chặn EFI, Recovery, phân vùng ẩn/hệ thống, ổ offline/chỉ đọc, phân vùng mã hóa hoặc chưa xác minh BitLocker. C: chỉ được resize nếu Windows xác nhận đủ điều kiện.
- Dấu vân tay nhận diện ID đĩa và hình học phân vùng. Kiểm tra lại khi xem trước, ngay trước khi ghi và sau thao tác.
- Qua FixExecutor, xác nhận một lần, nhật ký; không chạy khi điểm khôi phục thất bại. Restore Point không thay thế bản sao lưu phân vùng.
- Không ngắt thao tác đang ghi theo nút Dừng. Không tắt máy/tháo ổ trong quá trình làm.
- Không xóa/format phân vùng hiện hữu, di chuyển Recovery, gộp không liền kề, chuyển GPT/MBR, quản lý RAID/dynamic disk hay dùng công cụ boot.

## Kiểm thử

Test Rust dùng dữ liệu giả: giới hạn resize, mã hóa, bố cục cũ, vùng trống, ký tự trùng, xác minh dung lượng, giới hạn EncodedCommand. Test Windows phân tích cú pháp PowerShell và quét bố cục thật chỉ đọc trên runner, không sửa đĩa CI. Tự kiểm WebView gọi yêu cầu không hợp lệ để kiểm quyền. Chưa thử thực tế phân vùng C/D trên Windows 10 hoặc 11; thử trên VHD/dữ liệu đã sao lưu trước khi sử dụng đĩa thật.
