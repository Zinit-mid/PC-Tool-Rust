# Khung giao diện (Tauri 2)

Bước 5.1. Kế hoạch đầy đủ: thư mục dự án `plans/giao-dien-tauri.md`.

## Cấu trúc
- `app/ui/`: HTML + CSS + JavaScript thuần (không npm). `app.js` có trang chủ, Cài đặt, Nhật ký,
  hộp xác nhận và khung tiến độ dùng chung (`PCTool.runFix`, `PCTool.watchJob`).
- `app/src/bridge/`: cầu nối Rust thuần, test được không cần cửa sổ.
  - `jobs.rs`: việc chạy nền (mỗi lúc một việc thay đổi máy), tiến độ, Dừng.
  - `fixes.rs`: xem trước → xác nhận → `FixExecutor`.
  - `settings.rs`, `log.rs`.
- `app/src/window.rs` (chỉ Windows): cửa sổ Tauri, lệnh `#[tauri::command]` mỏng.
- `app/src/command_list.rs` + `app/capabilities/main.json`: danh sách lệnh được phép (test kiểm hai nơi khớp nhau).
- `app/pctool.manifest`: luôn chạy quyền Administrator (chỉ chữ không dấu).

## Thêm một màn hình (bước 5.2 trở đi)
1. Lệnh xem trước trong `bridge/<module>.rs`: nhận lựa chọn của người dùng, KIỂM TRA LẠI, dựng `Fix`,
   gọi `fixes::preview` và trả `FixPreview`. Không nhận lệnh hay script từ giao diện.
2. Thêm lệnh vào `window.rs`, `command_list.rs`, `capabilities/main.json`.
3. Trong `app.js`: thêm `render` cho trang, gọi lệnh xem trước rồi `PCTool.runFix(preview, khung)`.
4. Việc chỉ đọc (quét): dùng `Jobs::start(.., JobKind::ReadOnly, ..)` và trả dữ liệu trong `JobOutput.data`.

## Tự kiểm
`pctool.exe --tu-kiem`: mở cửa sổ, giao diện gọi `ping`, `lay_cai_dat`, `lay_nhat_ky` rồi báo
`bao_san_sang`; app thoát mã 0 (đạt), 2 (giao diện lỗi), 3 (quá 120 giây), 1 (không mở được cửa sổ).
CI chạy bước này với bản phát hành và tải `pctool.exe` lên (mục Artifacts của lần chạy).

## Chưa kiểm chứng / hạn chế đã biết
- Kéo thả file từ Explorer vào cửa sổ Administrator có thể bị Windows chặn: dùng nút Chọn file.
- Máy thiếu WebView2: app không mở được cửa sổ, chỉ ghi lỗi vào nhật ký (bước 6 sẽ kèm bộ cài WebView2).
- Exe (kể cả file test của crate app) có manifest Administrator: chạy `cargo test` phải ở cửa sổ quyền Admin.
