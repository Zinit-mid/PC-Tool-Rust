# PCTool – Tóm tắt và bàn giao dự án

Cập nhật: 28/11/2026 · Bản phát hành mới nhất: v0.1.113 · Repo: https://github.com/Zinit-mid/tool-c-i-win-d-n-d-p-pc

> **Không có mã khóa (token) nào trong file này, và cố ý như vậy.** Xem mục 4 để tự tạo mã khóa của riêng bạn.

## 1. Dự án là gì

App Windows cá nhân (C# .NET 8 WPF, luôn chạy quyền Administrator, giao diện tiếng Việt) để dọn dẹp, chẩn đoán/sửa lỗi, xem phần cứng, cài nhanh ứng dụng, gỡ phần mềm, cài lại Windows, PDF/OCR, cắt ghép video. Mọi thao tác thay đổi máy đều hỏi xác nhận, có chế độ chạy thử và chế độ an toàn.

**Mức kiểm chứng (nói thật):**
1. Đã viết: tất cả.
2. Đã build: tất cả (GitHub Actions, windows-latest).
3. Đã test tự động: 982 bài xUnit pass, dùng lệnh giả (không chạm máy thật).
4. **Đã thử trên Windows thật (Win 10 + Win 11): CHƯA có mục nào đạt hoàn toàn.** Bảng việc thử tay nằm trong claude/KIEM-THU-PCTool.md (Project).

## 2. Tính năng hiện có (các ô trên Trang chủ)

- **Máy:** Quét lỗi máy, Thông số phần cứng, Dung lượng ổ, Chương trình khởi động, Báo cáo và bản quyền, Phân vùng ổ cứng.
- **Dọn dẹp:** Dọn rác, Dọn thư mục thông minh, File cứng đầu/Quyền, **Gỡ ứng dụng** (kiểu Windows: icon, ô tick, gỡ hàng loạt, có cả app Microsoft Store, quét thư mục sót rồi chuyển đi, không xóa hẳn).
- **Cài lại Windows:** Tạo ISO tùy chỉnh, Tạo USB cài Windows, Cài lại Win trực tiếp, Sao lưu Driver/Wi-Fi, Sao lưu/Khôi phục app, Quét driver thiếu, Việc sau cài Win, Khôi phục sau cài Win.
- **Cài đặt và tiện ích:** Cài nhanh ứng dụng (winget, lưới nhóm có icon), Tiện ích khác, Cắt/ghép video (FFmpeg, ghép đúng thứ tự có đánh số).
- **Sửa lỗi và bảo vệ:** Chẩn đoán máy in, Sửa lỗi Word/Excel, Windows Update (tạm dừng hẹn giờ), Windows Defender (tắt tạm hẹn giờ tự bật lại).
- **PDF/OCR:** Công cụ PDF, Xem PDF, Đọc chữ từ ảnh/PDF (Tesseract, tiếng Việt + Anh).
- **Chưa làm:** dọn Registry sót sau khi gỡ app (đã bàn: liệt kê, bạn tự tick, xuất bản sao lưu .reg rồi mới xóa).

## 3. Cách vào mã nguồn

**Lấy mã về máy (Windows):**
```
git clone https://github.com/Zinit-mid/tool-c-i-win-d-n-d-p-pc.git
cd tool-c-i-win-d-n-d-p-pc
```
Repo riêng tư thì cần đăng nhập GitHub trước (mục 4).

**Cấu trúc:**
```
PCTool.sln
├─ PCTool.App/     giao diện WPF: MainWindow, Views/*.xaml(.cs), Services/UpdateService.cs (tự cập nhật)
├─ PCTool.Core/    toàn bộ logic, KHÔNG có giao diện (đây là phần cần viết lại bằng Rust)
│   ├─ Framework/    Check, Finding, IFix, FixExecutor, SettingsService, Logger, RestorePointService
│   ├─ Windows/      PowerShellRunner (-EncodedCommand), ScriptRunner
│   ├─ AppInstaller/ winget, danh mục app, ProcessRunner
│   ├─ Uninstall/    đọc Registry, gỡ app, app Store, tàn dư
│   ├─ Reinstall/ IsoBuild/ Backup/ Restore/ Drivers/ ...   (cài lại Windows)
│   ├─ Ocr/ Pdf/ Video/ Tools/ Printer/ Defender/ Optimize/ ... (từng module)
│   └─ Update/UpdateValidator.cs  (kiểm tra bản cập nhật: SHA256 + chỉ github.com)
├─ PCTool.Tests/   xUnit, ~8.400 dòng, mọi logic mới đều có test
├─ docs/QUY-UOC.md quy ước
└─ .github/workflows/build.yml  CI: build, test, publish 1 file exe, tạo Release
```
Quy mô: khoảng 15.000 dòng C# (không tính test).

**Mở và chạy:** cài Visual Studio 2022 (workload ".NET desktop") hoặc VS Code + .NET 8 SDK. Mở `PCTool.sln`, chạy project PCTool.App. Lệnh: `dotnet build`, `dotnet test`. App cần quyền Administrator (manifest đã đặt).

**Mô hình cốt lõi (đọc trước khi viết lại):** Check chỉ đọc → Finding → Fix. Mọi thay đổi hệ thống đi qua `FixExecutor`: Chế độ an toàn → chạy thử (không bao giờ gọi ExecuteAsync) → điểm khôi phục → thực hiện → kiểm tra lại → nhật ký.

**Dữ liệu app:** `%ProgramData%\PCTool\` (settings.json, apps.user.json, defender-timer.json, logs). Ghi nguyên tử (file tạm rồi đổi tên), giữ 3 bản .bak, file hỏng đổi tên .corrupt.

## 4. Mã khóa để cập nhật lên GitHub (tự tạo, đừng gửi cho ai)

Tôi (Claude) không đưa mã khóa vào file, và bạn cũng không nên dán mã khóa vào chat hay vào file dự án: ai có mã là sửa được repo của bạn. Mã trong phiên làm việc của tôi là mã tạm của phiên, không phải của bạn và không dùng được ngoài phiên đó.

**Cách 1 (dễ nhất): đăng nhập bằng GitHub CLI, không cần tự giữ mã**
1. Cài GitHub CLI: `winget install GitHub.cli`
2. Chạy `gh auth login`, chọn GitHub.com, HTTPS, đăng nhập bằng trình duyệt.
3. Từ đó `git push` chạy được. Windows tự lưu đăng nhập trong Credential Manager.

**Cách 2: tạo mã khóa (Personal Access Token)**
1. GitHub → Settings → Developer settings → Personal access tokens → **Fine-grained tokens** → Generate new token.
2. Chọn đúng repo `tool-c-i-win-d-n-d-p-pc`, quyền **Contents: Read and write**, **Actions: Read**, **Metadata: Read**. Đặt hạn 30–90 ngày.
3. Khi `git push` hỏi mật khẩu thì dán mã vào ô mật khẩu (tên đăng nhập là Zinit-mid). Windows sẽ lưu lại.
4. Lộ mã thì vào lại trang đó bấm Revoke ngay.

**Quy trình đưa code lên (đang dùng):**
1. Nhánh riêng cho mỗi bước: `git checkout -b buoc-N-ten-viec`.
2. `git push origin buoc-N-ten-viec`, đợi CI xanh (GitHub → tab Actions).
3. Gộp vào `main` (push hoặc Pull Request). Push lên `main` thì CI tự build, test, publish và tạo Release `v0.1.<số lần chạy>` chứa `PCTool.exe`. Máy đang cài tự cập nhật theo bản mới.
4. Bản cập nhật bắt buộc kiểm SHA256 từ GitHub, chỉ tải từ github.com. **Không đổi đường cập nhật khi chưa cân nhắc**, vì đây là cửa sau nguy hiểm nhất của app.

## 5. Viết lại bằng Rust: gợi ý

**Nên làm theo thứ tự:** (1) lõi logic + test trước, (2) giao diện sau, (3) cuối cùng mới tới cài lại Windows (rủi ro nhất).

**Chọn giao diện:** Tauri (giao diện web, dễ làm đẹp), egui (thuần Rust, gọn, hợp công cụ), hoặc Slint. Hợp app kiểu "bảng công cụ" nhất là egui hoặc Tauri.

**Thư viện Rust tương ứng:**
| Việc | C# đang dùng | Rust |
|---|---|---|
| Gọi API Windows, Registry, WinRT (PDF, OCR) | P/Invoke, Microsoft.Win32 | crate `windows`, `winreg` |
| Chạy chương trình ngoài (winget, ffmpeg, tesseract) | IProcessRunner (ArgumentList, không qua shell) | `std::process::Command` bọc trong trait để fake khi test |
| Chạy PowerShell | PowerShellRunner -EncodedCommand | giữ nguyên các script, gọi `powershell.exe -EncodedCommand` |
| JSON, cài đặt | System.Text.Json | `serde`, `serde_json` |
| Bất đồng bộ | async/await | `tokio` |
| SHA256, tải file | HttpClient | `sha2`, `reqwest` hoặc `ureq` |
| Lỗi | exception | `thiserror`, `anyhow` |
| Quyền Administrator | app.manifest | `winres`/`embed-resource` nhúng manifest `requireAdministrator` |
| Test | xUnit + FakeRunner | `cargo test` + trait giả; CI chạy `windows-latest` |

**Việc nên giữ nguyên khi viết lại (đây là phần quý nhất):**
- Khung Check → Finding → Fix và thứ tự của FixExecutor (chạy thử không bao giờ làm thật).
- Quy tắc an toàn: không ghép chuỗi người dùng vào lệnh PowerShell; kiểm tra winget ID `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$`, link https ≤2048 ký tự, nhập file ≤1.000.000 byte; trình gỡ chỉ chạy .exe có thật, cấm cmd/powershell/rundll32...
- Defender: tạo tác vụ hẹn giờ bật lại TRƯỚC khi tắt; chỉ 15/30/60 phút.
- Tự cập nhật: SHA256 bắt buộc, chỉ github.com.
- Các script PowerShell (quét Registry, Get-AppxPackage, v.v.): chép nguyên, đã có test kiểm tra "chỉ đọc".
- **Danh sách bài test** là bản đặc tả sống: mỗi test C# nên có một test Rust tương đương trước khi coi module là xong.

**Cái bẫy cần biết:**
- PDF dựng ảnh và OCR hiện dùng Windows.Data.Pdf (WinRT): gọi được từ crate `windows` nhưng khó hơn C#.
- File exe Rust nhỏ hơn nhiều (hiện bản .NET tự chứa khá nặng), nhưng phần mềm diệt virus có thể báo nhầm exe mới chưa ký; cân nhắc ký số.
- Không thêm thư viện đọc phần cứng cấp thấp (dễ bị diệt virus báo nhầm).
- Viết lại là việc lớn (15.000 dòng). Nên làm từng module, chạy song song với bản C# đến khi Rust đạt đủ.

## 6. Việc còn lại

1. **Thử thật trên Win 10 + Win 11** (bảng việc trong KIEM-THU). Đây là việc quan trọng nhất, chưa mục nào đạt mức 4.
2. Cài lại Windows: thử trên máy ảo trước, nhiều lớp xác nhận trước khi format.
3. Dọn Registry sót khi gỡ app.
4. Cập nhật tài liệu Project (KIEM-THU, CAP-NHAT, PRD mục 9) cho các tính năng từ v0.1.90 đến nay; README trong repo cũng đã cũ.
5. Gộp hai kiểu Finding (máy in có kiểu riêng).

## 7. Rủi ro đã biết (chưa kiểm chứng)

- winget ID và đường dẫn cài của Tesseract, FFmpeg chưa thử thật.
- Dữ liệu ngôn ngữ Tesseract (vie/eng) tải về không kiểm hash (không lấy được hash lúc làm).
- Ghép video: ghép nhanh cần cùng định dạng; ghép mã hóa lại cần video nào cũng có tiếng.
- Lối tắt Desktop: chưa rõ nguyên nhân gốc vì sao có lúc không thấy, bản sửa mang tính phòng thủ.
- Gỡ ứng dụng: chưa thử gỡ thật, kể cả app Store; app Store chưa có icon.
- Không bao giờ làm: kích hoạt/crack Windows hay Office, tắt Defender/UAC/Update bằng cách hạ bảo mật, tắt BitLocker.

## 8. Cách làm việc với Claude trên dự án này

- Quy trình 10 bước: yêu cầu, thiết kế, kiến trúc, dữ liệu, giao diện, code từng tính năng, bảo mật, kiểm thử, triển khai, bảo trì.
- Không nói "xong" khi chưa kiểm chứng; luôn tách 4 mức ở mục 1.
- Gộp vào main khi CI xanh, không hỏi lại (bạn đã dặn). Hỏi trước khi thêm gói NuGet, đổi kiến trúc hoặc làm việc rủi ro.
- Commit viết tiếng Việt. Trả lời tiếng Việt, ngắn, nói điều chưa kiểm chứng trước.
- Skill `pctool` (đã đề xuất cập nhật cùng lúc với file này) chứa các quy ước kỹ thuật chi tiết cho lần làm việc sau.
