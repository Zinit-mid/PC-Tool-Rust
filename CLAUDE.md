# PCTool-Rust: viết lại PCTool từ C# sang Rust

Đặt file này tên `CLAUDE.md` ở thư mục gốc repo mới. Claude Code tự đọc mỗi phiên.

## Về người dùng
- Không rành lập trình. Trả lời tiếng Việt, đơn giản, nói điều tiêu cực / chưa kiểm chứng trước.
- Không bao giờ nói "xong" khi chưa kiểm chứng. Tách 4 mức: 1 đã viết, 2 đã build, 3 đã test tự động, 4 đã thử trên Windows thật (Win 10 + Win 11). Hiện chưa mục nào đạt mức 4.

## Mục tiêu
Viết lại app PCTool (dọn dẹp, chẩn đoán/sửa lỗi, phần cứng, cài nhanh, Defender hẹn giờ, gỡ ứng dụng, video, PDF/OCR, tạo USB cài Win) bằng Rust. Chạy luôn với quyền Administrator, chỉ Windows.

## Tài liệu tham khảo (CHỈ ĐỌC, không sửa)
- `BAN-GIAO-PCTool.md` (trong repo này): tổng quan, tính năng, hướng dẫn Rust.
- Repo C# cũ clone ở `../tool-c-i-win-d-n-d-p-pc`. Chỉ đọc đúng module đang viết lại + file test của nó. KHÔNG đọc cả repo (tốn token).
- Test C# là đặc tả: mỗi test cũ phải có test Rust tương đương.

## Quy tắc bắt buộc
1. Mọi thay đổi hệ thống phải đi qua một bộ thực thi duy nhất (như FixExecutor): Chế độ an toàn → chạy thử → điểm khôi phục → thực hiện → kiểm tra lại → nhật ký.
2. Không ghép chuỗi người dùng nhập vào lệnh PowerShell. Tiến trình ngoài dùng danh sách tham số, không qua shell.
3. Kiểm tra dữ liệu vào ở nơi dùng: wingetId `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$`, link https ≤2048, file nhập ≤1.000.000 byte và ≤500 mục.
4. Defender: tạo tác vụ hẹn giờ bật lại TRƯỚC khi tắt; chỉ 15/30/60 phút.
5. Tự cập nhật: bắt buộc SHA256, chỉ từ github.com của repo này.
6. Dữ liệu JSON trong `%ProgramData%\PCTool\`, ghi nguyên tử (tmp rồi move), giữ 3 bản .bak.
7. Không crack/kích hoạt, không tắt tính năng bảo mật, không tắt BitLocker. Tàn dư chỉ chuyển vào quarantine, không xóa thẳng.
8. Không thêm crate mới khi chưa hỏi. Hỏi trước khi làm việc rủi ro hoặc đổi kiến trúc.
9. Không ghi token/khóa GitHub vào file hay chat.

## Môi trường
- Có thể không có Rust/Windows trong sandbox. CI GitHub Actions (windows-latest) là nơi build và test đầu tiên. Đợi CI xanh rồi mới báo, và nói rõ nếu chưa tự chạy cục bộ.
- Nhánh theo bước, gộp vào main khi CI xanh. Commit tiếng Việt, gọn.

## Thứ tự làm (mỗi module một cuộc chat riêng)
1. Khung Check → Finding → Fix + FixExecutor + Settings + Logger (có test).
2. Chạy PowerShell an toàn (EncodedCommand) + ProcessRunner.
3. Dọn dẹp, Gỡ ứng dụng, Defender, Phần cứng, Cài nhanh.
4. Video, PDF/OCR, tạo USB.
5. Giao diện (egui / Tauri / Slint: hỏi tôi chọn trước).
6. Đóng gói, tự cập nhật, Release.

## Cách làm mỗi module
1. Đọc file C# + test của module.
2. Nói tôi nghe: sẽ làm gì, rủi ro gì, chưa kiểm chứng gì.
3. Viết Rust + test tương đương.
4. Push, đợi CI, báo kết quả theo 4 mức.
