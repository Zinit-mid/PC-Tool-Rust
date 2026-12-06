# Quản lý GitHub

Mở **Khác → Quản lý GitHub** trong Tool PC. Bấm **Mở trang tạo token GitHub** để tạo PAT. Với PAT fine-grained, chỉ cấp quyền cho các kho cần xem. Quyền Metadata dùng để đọc kho mã, Actions ở mức đọc dùng cho Artifacts, lượt chạy và Cache, Contents ở mức đọc dùng cho bản phát hành, nhánh và thẻ. Tổ chức có thể yêu cầu phê duyệt hoặc xác thực SSO. [Quyền fine-grained PAT theo endpoint](https://docs.github.com/en/rest/authentication/permissions-required-for-fine-grained-personal-access-tokens)

Dán token vào **Kết nối tài khoản**. Tool PC kiểm tra tài khoản qua GitHub rồi lưu token theo ID tài khoản trong Windows Credential Manager. **Gỡ kết nối** xóa token trên máy. Có thể thu hồi token ở trang GitHub đã tạo token. Nút **Kiểm tra kết nối** hiển thị hạn mức, ngày hết hạn và quyền Classic khi GitHub cung cấp các thông tin đó.

Chọn tài khoản, bấm **Đọc kho mã** rồi chọn một kho. Dùng **Trang trước** và **Trang sau** để đọc tiếp. Ô lọc áp dụng cho danh sách kho mã trên trang đang mở. Trong mỗi kho, chọn Artifacts, lượt chạy Actions, Cache, bản phát hành, nhánh hoặc thẻ. Mở rộng bản phát hành để xem tên tệp, dung lượng và lượt tải. Dung lượng Git của kho và dung lượng tệp hiển thị ở các cột riêng.

Nút **Packages** đọc package và phiên bản theo tài khoản cá nhân hoặc tổ chức. Chọn loại package và bấm vào tên để xem phiên bản. Một số registry hoặc endpoint cần PAT Classic có quyền `read:packages`. [GitHub Packages REST](https://docs.github.com/en/rest/packages/packages)

**Xem trước cache** đọc các trang cache của kho, rồi đánh dấu những mục lâu chưa truy cập và cần xem xét thêm. Mặc định là 30 ngày và giữ tối thiểu 5 cache mới nhất. Báo cáo giữ cache của nhánh mặc định, cache thiếu dữ liệu và cache trong kho đã lưu trữ. Nút **Dừng** dừng trước yêu cầu đọc tiếp theo.

Từ kết quả **Xem trước cache**, bấm **Kiểm tra để xóa** trên một cache cần xem xét. PC Tool chỉ lập kế hoạch nếu cache không ghim, đã quá ngưỡng tuổi, nằm ngoài số cache cần giữ và thuộc nhánh đã biến mất. Lượt chạy chưa hoàn tất có thể khiến thao tác bị chặn. Kiểm tra tên kho và ID trong hộp thoại, rồi gõ chính xác giá trị được yêu cầu. Kế hoạch dùng một lần trong 5 phút và được kiểm tra lại trước khi gửi lệnh xóa. Chế độ an toàn chặn lệnh xóa. PAT fine-grained cần quyền Actions ở mức ghi cho thao tác này. Cache đã xóa không khôi phục được.

Trong **Lượt chạy Actions**, nút **Sao lưu log** tải ZIP của lượt chạy đã hoàn tất và ghi manifest để kiểm tra hoặc phục hồi tệp cục bộ. GitHub không trả digest cho ZIP log, nên PC Tool tự tính SHA-256 khi tải.

**Xem trước lượt chạy Actions** mặc định xem các lượt thất bại hoặc đã hủy lâu hơn 7 ngày. Bảng nêu lý do giữ và giữ tối thiểu 10 lượt thành công mới nhất mỗi workflow theo mặc định.

Trong báo cáo **Xem trước lượt chạy Actions**, nút **Kiểm tra để xóa** chỉ lập kế hoạch cho lượt thất bại hoặc bị hủy của một pull request đã đóng, thuộc diện cần xem xét và không còn Artifact. Sau xác nhận, PC Tool sao lưu ZIP log cùng manifest vào thư mục đã chọn, đọc lại SHA-256 và kiểm tra lại lượt chạy trước khi xóa. GitHub không cung cấp digest cho ZIP log, nên manifest ghi SHA-256 do PC Tool tính. Nếu không tải được log hoặc ZIP vượt 128 MiB, lượt chạy được giữ lại.

**Xem trước artifacts** liên kết artifact với lượt chạy, rồi nhóm theo workflow và tên artifact. Mặc định giữ 2 mục mới nhất trong mỗi nhóm và xem xét các mục cũ hơn 30 ngày. Cả hai báo cáo đều giữ dữ liệu đang chạy, thuộc nhánh mặc định hoặc có dấu hiệu chưa loại trừ việc sử dụng cho phát hành. Có thể nhập ID ghim cho từng lần xem trước. Kết quả chỉ phục vụ xem xét trước khi chọn thao tác dọn dẹp.

**Xem trước bản phát hành** dùng ngày công bố, mặc định giữ 5 bản ổn định và 2 bản thử nghiệm mới nhất, với ngưỡng tuổi 90 ngày. Báo cáo giữ bản Latest, bản ghim, bản nháp và bản có bộ cài hoặc tệp nhận diện được của updater. Mọi bản phát hành của kho PC Tool được giữ để bảo vệ bộ cài và khả năng quay lui. Khi GitHub chưa xác minh được Latest, báo cáo giữ các bản phát hành để xem lại dữ liệu.

Mở kho để tự quét các bản phát hành theo ngày công bố. Chọn **Giữ 5 bản mới nhất** hoặc **Giữ 10 bản mới nhất**, rồi bấm **Xóa bản cũ** và xác nhận danh sách. Bản sao được lưu trong **Downloads**. Có thể chọn bản không kèm tệp hoặc bản có toàn bộ tệp là log hoặc văn bản phụ trợ chưa có lượt tải và có SHA-256 do GitHub cung cấp. PC Tool xác minh bản sao của từng tệp, kiểm tra lại bản Latest và xác minh kết quả sau khi xóa. Tag Git được giữ nguyên. Riêng kho `Zinit-mid/Viet-hoa`, có thể xóa các bản cũ kèm bộ cài và các gói đi cùng đã nhận diện. App vẫn giữ bản Latest và xác minh SHA-256 của mọi tệp.

**Xem trước phiên bản package** mặc định giữ 5 phiên bản mới nhất. Báo cáo giữ các phiên bản có tag container, có ID ghim hoặc thiếu dữ liệu cần thiết. Phiên bản container không có tag có thể vẫn được tham chiếu qua digest. Trạng thái cần xem xét yêu cầu kiểm tra dự án, workflow và deployment đang sử dụng phiên bản đó.

Ở **Bản phát hành**, bấm **Sao lưu** trên dòng cần lưu và chọn một thư mục con trên ổ cục bộ hoặc USB. PC Tool tạo thư mục riêng cho bản sao, kiểm tra dung lượng trống, tải từng tệp và ghi `manifest.json` sau khi tất cả tệp đạt kiểm tra. Manifest ghi tag, metadata, tên tệp gốc, tên lưu cục bộ, kích thước và SHA-256. Cờ `github_digest_verified` cho biết đã đối chiếu với checksum từ GitHub. Khi GitHub không cung cấp checksum, manifest ghi checksum tính từ tệp tải để kiểm tra bản sao về sau. Nút **Dừng** hủy bản sao chưa hoàn tất.

Trong **Artifacts**, nút **Sao lưu** tải ZIP của một Artifact còn hiệu lực. Thư mục bản sao chứa ZIP theo ID và `manifest.json` ghi kho, Artifact, lượt chạy nếu GitHub cung cấp, kích thước và SHA-256. Có thể kiểm tra và phục hồi lại ZIP cục bộ bằng manifest này. Bản sao ZIP không tái tạo được Artifact gốc trên GitHub.

Trong báo cáo **Xem trước artifacts**, bấm **Kiểm tra để xóa** trên một mục cần xem xét. PC Tool chỉ lập kế hoạch cho một Artifact của lượt chạy pull request thất bại hoặc bị hủy, khi pull request đã đóng và GitHub cung cấp SHA-256. Quy tắc giữ theo tuổi, số bản mới nhất, nhánh mặc định và ID ghim vẫn áp dụng. Kho PC Tool được bảo vệ riêng.

Gõ đúng chuỗi xác nhận gồm tên kho, loại và ID ở hộp thoại, rồi chọn thư mục lưu ZIP. PAT fine-grained cần Actions ở mức ghi và Pull requests ở mức đọc. PC Tool ghi manifest, đọc lại ZIP để đối chiếu SHA-256 và kiểm tra lại Artifact, kho, lượt chạy và pull request trước DELETE. Bạn có thể dừng trước khi gửi DELETE. Bản sao vẫn nằm ở thư mục đã chọn nếu việc xóa bị chặn sau khi đã sao lưu.

Bấm **Kiểm tra bản sao GitHub** và mở `manifest.json` để xem tệp nào khớp, thiếu hoặc sai kích thước hay SHA-256. Bấm **Phục hồi tệp GitHub ra thư mục** để tạo bản sao mới của các tệp đã kiểm tra. PC Tool dùng lại tên gốc hợp lệ, giữ tên theo ID nếu trùng hoặc không an toàn và không ghi đè tệp có sẵn. Cả hai thao tác chạy cục bộ và không cần PAT.

Có thể dùng các tệp đã phục hồi để tải lại lên Release khi có quyền. Mã nguồn Git, tag trong kho và lịch sử lượt tải nằm ngoài phạm vi bản sao này. Phạm vi còn lại và tình trạng kiểm thử được cập nhật trong [tiến độ](GITHUB_MANAGER_PROGRESS.md).

## Tổng quan nhiều kho

Đánh dấu một hoặc nhiều kho rồi bấm **Đọc tổng quan kho đã chọn**. Bảng hiển thị dung lượng Git, số Artifacts, lượt chạy, Cache, Releases, nhánh và tag, cùng dung lượng Cache khi GitHub cung cấp. Số liệu thiếu quyền hoặc chưa xác minh được hiển thị **Chưa xác định**. Tổng quan đọc tuần tự và có nút **Dừng**. Bấm **Lịch tổng quan**, nhập chu kỳ theo ngày và lưu các kho đã chọn để PC Tool tự đọc báo cáo khi ứng dụng đang mở. Báo cáo gần nhất được lưu trong cài đặt trên máy. Mục lịch có nút tắt và mặc định tắt.

## Kiểm tra nhánh và tag

Trong **Nhánh**, bấm **Kiểm tra** để xem trạng thái bảo vệ, ruleset, PR mở, deployment và bằng chứng commit đầu nhánh đã nằm trong lịch sử nhánh mặc định. Squash và rebase cần bằng chứng khác nếu phép so sánh commit không xác nhận quan hệ tổ tiên. Trong **Tag**, báo cáo kiểm tra liên kết Release và deployment, rồi yêu cầu kiểm tra thêm updater hoặc tham chiếu ngoài kho khi cần. Các báo cáo kiểm tra chỉ đọc. Khi đã xác minh commit nhánh nằm trong lịch sử nhánh mặc định, nút **Sao lưu ref và kiểm tra để xóa** tạo kế hoạch một lần. PC Tool sao lưu ref và SHA, đọc lại tình trạng bảo vệ và SHA rồi mới xóa. Tag tiếp tục ở chế độ chỉ đọc.

## Lưu trữ kho

Trong danh sách kho, cột **Quản trị** có nút **Lưu trữ** hoặc **Bỏ lưu trữ**. PC Tool xác minh tài khoản có quyền quản trị, yêu cầu gõ đúng tên kho và thao tác, rồi kiểm tra lại ID và trạng thái trước khi đổi. Chế độ an toàn chặn thay đổi. Kho PC Tool được bảo vệ để giữ cập nhật và quay lui. Với fine-grained PAT, GitHub yêu cầu quyền Administration ở mức ghi.

## Nhật ký GitHub

Mở **Nhật ký GitHub** để lọc các thao tác sao lưu Release, sao lưu Artifact, xóa Artifact, xóa lượt chạy Actions, xóa Release, xóa tệp Release và xóa Cache theo kho mã, ngày, loại thao tác và kết quả. Mỗi dòng có thời điểm, tài khoản, ID và dung lượng khi có. Thao tác xóa ghi thêm số kế hoạch. **Xuất nhật ký** tạo CSV, JSON hoặc HTML theo bộ lọc đang chọn. Báo cáo đọc tối đa 1.000 mục trong phần cuối của 30 tệp nhật ký gần nhất.
