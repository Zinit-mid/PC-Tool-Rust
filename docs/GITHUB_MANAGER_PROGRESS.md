# Tiến độ GitHub Manager

Nhánh `codex/github-manager` bắt đầu từ `main` tại commit `c7b214f7f613c25232a4dc03d340bd810e00582c`.

## Đã viết

- `core/src/github_manager/` chứa mô hình, xác thực Windows Credential Manager, gọi GitHub chỉ đọc và phân trang.
- `app/src/window.rs`, `command_list.rs`, `app/capabilities/main.json` nối IPC. `app/ui/app.js` thêm mục Quản lý GitHub với chọn tài khoản, danh sách kho và nhóm dữ liệu.
- Hiện đọc Artifacts, Actions, Cache, Releases và tài sản, Branches, Tags, Packages và phiên bản package. Danh sách kho có tìm trên trang, cột dung lượng Git và hiển thị hạn mức API.

- Báo cáo xem trước Cache đọc các trang, kiểm tra số mục và ID trùng, giữ cache mới nhất, cache nhánh mặc định và dữ liệu không rõ, có nút Dừng.

- Báo cáo xem trước Actions và Artifacts giữ lượt đang chạy, nhóm theo workflow, bảo vệ nhánh mặc định và dữ liệu thiếu liên kết. Preview Actions không ước lượng bytes để tránh cộng trùng với Artifacts.

- Báo cáo xem trước Releases giữ riêng các kênh ổn định và thử nghiệm, xác minh Latest và bảo vệ tệp bộ cài/updater đã nhận diện. Báo cáo Packages giữ theo tuổi phiên bản, ID ghim và tag container.

- Sao lưu từng GitHub Release gồm metadata và tệp đính kèm, SHA-256, kiểm tra dung lượng, chặn đường dẫn reparse và manifest trên ổ cục bộ.

- Thực thi xóa thủ công một Cache của nhánh đã biến mất, theo kế hoạch dùng một lần, có xác nhận, kiểm tra lại trước/sau và ghi nhật ký.

- Kiểm tra và phục hồi tệp Release cục bộ từ manifest, xác minh SHA-256 và dùng tên gốc hợp lệ khi không trùng.

- Sao lưu Artifact còn hiệu lực thành ZIP có manifest, kiểm tra kích thước/SHA-256 và hỗ trợ xác minh, phục hồi ZIP cục bộ.
- Nhật ký lưu sự kiện sao lưu Release/Artifact và xóa Cache, lọc tối đa 30 tệp nhật ký gần nhất và xuất CSV/JSON/HTML.

- Bước 1 đang thực hiện. Đã thêm xóa một Artifact có xác nhận, bắt buộc sao lưu và đối chiếu SHA-256, bảo vệ kho PC Tool, ghi nhật ký và xác minh sau xóa.

- Xóa một lượt chạy Actions lỗi hoặc bị hủy có xác nhận. Chỉ áp dụng cho pull request đã đóng và lượt chạy không còn Artifact. Bắt buộc lưu ZIP log và manifest trước khi xóa.

- Bước 1 có xóa Release không có tệp đính kèm hoặc xóa một tệp log/văn bản phụ trợ, bắt buộc sao lưu, giữ tag Git và bảo vệ Latest, updater và kho PC Tool.

- Bước 2 đã bắt đầu với kiểm tra nhánh và tag chỉ đọc. Đọc ruleset, PR mở, deployment, quan hệ commit với nhánh mặc định và liên kết tag/Release.

- Bước 2 đã có lưu trữ/bỏ lưu trữ kho, xác minh quyền quản trị, xác nhận một lần, kiểm tra lại ID kho và ghi nhật ký.

- Bước 2 có xóa một nhánh đã chứng minh merge, lưu ref và SHA cục bộ và xác minh lại PR, deployment, ruleset, SHA trước khi xóa. Tag vẫn chỉ đọc.

- Bước 3 đã có tổng quan nhiều kho theo lựa chọn, quét chỉ đọc, cho dừng, hiển thị dữ liệu chưa biết và hạn mức API.

- Bước 3 hỗ trợ lịch tổng quan chỉ đọc theo chu kỳ ngày khi PC Tool mở. Lưu lần chạy tiếp theo và báo cáo gần nhất.

- Bước 4 có tải ZIP log Actions trực tiếp từ lượt chạy đã hoàn tất và phục hồi tệp cục bộ qua manifest.

## Kiểm chứng

- Linux: kiểm tra cú pháp JavaScript và định dạng các tệp Rust đã sửa. `cargo fmt --all --check` báo định dạng có sẵn trong `core/src/system/process.rs`. Clippy có một cảnh báo có sẵn trong `core/src/perf/machine.rs`. Chạy kiểm thử workspace với quyền mở socket loopback cho test AI hiện có.
- Biên dịch chéo: chạy `cargo check --workspace --locked --target x86_64-pc-windows-gnu` với GNU windres và bộ tiền xử lý cài cục bộ.
- Chưa thử PAT thật, Windows Credential Manager và WebView2 trên Windows 10/11.

## Còn lại

- Biểu đồ và lịch sử tổng quan nhiều kho, chi tiết bảo vệ/updater/quan hệ giữa đối tượng, điều phối API dùng chung và lịch sử lượt quét.
- Policy engine thực thi, Dry Run cho các nhóm còn lại, xác nhận lại dữ liệu/quyền, mở rộng phạm vi xóa Release và xác minh phụ thuộc trước khi xóa phiên bản Packages, tạm dừng, nhật ký các tác vụ còn lại và chính sách lưu giữ, lập lịch khi app đóng và dọn tự động theo chính sách đã duyệt, sao lưu Git mirror và quản trị ref/kho còn lại và phục hồi qua API GitHub.
- Mock HTTP nhiều tình huống, kiểm thử an toàn với repo thử nghiệm được cấp quyền và kiểm thử đóng gói/updater Windows. CI hiện có tạo EXE, manifest SHA-256 và phát hành theo số lượt chạy khi `main` đạt CI.
