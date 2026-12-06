# GitHub Manager REST và Tauri IPC

| Lệnh Tauri | GitHub REST hoặc tác vụ cục bộ |
|---|---|
| `github_token_settings` | Mở trang tạo PAT của GitHub bằng trình duyệt Windows |
| `github_connect` | `GET /user`, lưu token theo ID GitHub |
| `github_check_account` | `GET /user` bằng token đã lưu, đối chiếu ID và đọc header xác thực/hạn mức |
| `github_accounts` | Đọc tên và ID từ Windows Credential Manager |
| `github_disconnect` | Xóa mục Credential Manager của ID đã chọn |
| `github_repositories` | `GET /user/repos` |
| `github_inventory` | `GET /repos/{owner}/{repo}/actions/artifacts`, `/actions/runs`, `/actions/caches`, `/releases`, `/branches` hoặc `/tags` |
| `github_packages` | `GET /user/packages` hoặc `GET /orgs/{org}/packages` và endpoint `versions` tương ứng |
| `github_preview_actions` | Đọc kho, lượt chạy và khi cần Artifacts. Báo cáo chính sách giữ theo workflow, tuổi và ID ghim. |
| `github_prepare_release_delete` | Kiểm tra Release ngoài diện bảo vệ và lập kế hoạch cho một bản hoặc một tệp phụ trợ. |
| `github_execute_release_delete` | Sao lưu, xác minh bằng chứng, gửi DELETE đúng loại đối tượng và đọc lại. Khi xóa Release, xác minh tag Git vẫn trỏ đến cùng đối tượng. |
| `github_prepare_repo_archive` | Đọc tài khoản, ID, trạng thái và quyền quản trị của kho để lập kế hoạch dùng một lần. |
| `github_apply_repo_archive` | Kiểm tra lại rồi `PATCH /repos/{owner}/{repo}` với trường `archived` duy nhất. Đọc lại để đối chiếu. |
| `github_prepare_branch_delete` | Lập kế hoạch một nhánh khi kiểm tra thấy commit đã merge và không có bảo vệ. |
| `github_execute_branch_delete` | Lưu tên ref và SHA cục bộ, kiểm tra lại, `DELETE /repos/{owner}/{repo}/git/refs/heads/{branch}` rồi đọc lại ref. |
| `github_schedule_status`, `github_schedule_set`, `github_schedule_stop` | Đọc hoặc cập nhật lịch tổng quan trong cài đặt. Worker báo cáo chỉ đọc khi PC Tool mở. |
| `github_repositories_overview` | Đọc số liệu tuần tự, giữ giá trị thiếu dưới dạng null và ghi hạn mức thực từ header GitHub. |
| `github_review_ref` | Đọc ref, ruleset, PR mở, deployment, quan hệ commit hoặc Release theo loại đã chọn. |
| `github_preview_releases` | Đọc các trang bản phát hành và đối chiếu Latest trước/sau lượt quét. |
| `github_preview_packages` | Đọc và phân loại các trang phiên bản của một package thuộc tài khoản hoặc tổ chức đã chọn. |
| `github_verify_release_backup` | Mở manifest bằng hộp thoại Windows, đọc và đối chiếu kích thước/SHA-256 của từng tệp cục bộ. |
| `github_recover_release_backup` | Chọn manifest và thư mục, sau đó phục hồi các tệp đã xác minh vào thư mục mới. |
| `github_prepare_actions_delete` | Quét chỉ đọc theo loại Artifact hoặc lượt chạy. Xác minh quy tắc giữ và pull request đã đóng. |
| `github_execute_actions_delete` | Tiêu thụ kế hoạch dùng một lần. Với Artifact, xác minh ZIP theo digest GitHub. Với lượt chạy, xác minh danh sách Artifact trống và đọc lại ZIP log theo checksum tính khi tải. Sau kiểm tra lại, gửi DELETE theo ID và xác minh kết quả. |
| `github_backup_workflow_run` | Tải ZIP log cho một lượt đã hoàn tất qua GitHub API và ghi manifest cục bộ. |
| `github_backup_artifact` | Chọn thư mục, đọc metadata Artifact và tải ZIP từ `GET /repos/{owner}/{repo}/actions/artifacts/{id}/zip`. |
| `github_audit` | Đọc các sự kiện GitHub đã lưu trong nhật ký PC Tool theo bộ lọc. |
| `github_export_audit` | Xuất CSV, JSON hoặc HTML sang thư mục được chọn. |
| `github_backup_release` | Chọn thư mục bằng hộp thoại Windows, tải metadata và các asset theo ID, cuối cùng ghi manifest cục bộ. |
| `github_prepare_cache_delete` | Chỉ đọc tài khoản, kho, Cache, Actions và Branches để lập kế hoạch một ID. |
| `github_execute_cache_delete` | Tiêu thụ kế hoạch đã xác nhận, đọc lại toàn bộ điều kiện, `DELETE /repos/{owner}/{repo}/actions/caches/{cache_id}` và đọc lại để xác minh. |
| `github_discard_cache_delete` | Bỏ kế hoạch và vô hiệu hóa lượt lập kế hoạch đang chạy. |
| `github_preview_caches` | Đọc kho và toàn bộ trang cache, phân loại trong tác vụ đọc có thể dừng |

Backend tạo URL từ endpoint cố định và hai thành phần tên kho đã kiểm tra, đọc số trang kế tiếp từ tiêu đề Link và dựng lại URL cho request tiếp theo. Mỗi lượt lấy tối đa 100 mục. Giới hạn API dựa trên header thật do GitHub trả về. Giá trị thiếu được biểu diễn bằng null. [Phân trang GitHub REST](https://docs.github.com/en/rest/using-the-rest-api/using-pagination-in-the-rest-api)

Rust gọi bản curl trong System32 với argv riêng và truyền header xác thực qua stdin. Tắt đọc cấu hình curl, sử dụng HTTPS và để curl trả về phản hồi chuyển hướng để báo lỗi. Lỗi gửi về giao diện dùng mã HTTP hay thông báo cố định. [Giới hạn GitHub REST](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api)

Sao lưu tệp dùng `GET /repos/{owner}/{repo}/releases/{id}/assets` để đọc danh sách, rồi `GET /repos/{owner}/{repo}/releases/assets/{asset_id}` với media type nhị phân. Nếu API trả HTTP 302, Rust kiểm tra hostname và mở một yêu cầu riêng tới kho tệp GitHub qua HTTPS. Chỉ yêu cầu tới GitHub API mang PAT. [REST release assets](https://docs.github.com/en/rest/releases/assets)

Kế hoạch xóa Cache giữ ID kho, tài khoản, dấu vân tay token và dữ liệu cache trong bộ nhớ. Nhật ký dùng các ID của kế hoạch, tài khoản, kho và cache. Lỗi mạng khi gửi DELETE có thể để lại trạng thái chưa xác định, nên PC Tool yêu cầu quét lại và không tự thử DELETE lần nữa. [REST Actions cache](https://docs.github.com/en/rest/actions/cache)

Endpoint tải Artifact dùng `application/vnd.github+json` để lấy chuyển hướng. Yêu cầu tải ZIP tiếp theo chỉ gửi đến máy chủ lưu trữ đã được kiểm tra. PAT chỉ dùng cho GitHub API. [REST Actions artifact](https://docs.github.com/en/rest/actions/artifacts#download-an-artifact)
