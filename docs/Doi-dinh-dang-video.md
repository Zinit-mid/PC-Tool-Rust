# Đổi định dạng video

Trong Tool PC, mở **Cắt / ghép video → Đổi định dạng**. Chọn video, xem thông số nguồn rồi chọn định dạng đích. Mặc định ứng dụng xuất MP4 cạnh file gốc. Khi đổi định dạng đích, hãy chọn lại nơi lưu nếu muốn lưu ở thư mục khác. Tên trùng được thêm số thứ tự.

## Dùng từ Rust

Module nằm trong [pctool_core::video::convert](../core/src/video/convert.rs). Xem [ví dụ chạy được](../core/examples/convert_video.rs). Cần FFmpeg và ffprobe trên PATH hoặc hai đường dẫn do ứng dụng cung cấp. Mỗi lần chạy dùng một CancelToken mới. Trong giao diện, giữ một bản sao của token để gọi `cancel()` từ nút Dừng.

Chạy từ thư mục gốc của repo bằng PowerShell, với thư mục đích đã có sẵn.

```powershell
cargo run --locked -p pctool-core --example convert_video -- "D:\Camera\cong.dav" "D:\KetQua" mp4
cargo run --locked -p pctool-core --example convert_video -- "D:\Video\phim.mkv" "D:\KetQua" mp3
```

Có thể truyền đường dẫn riêng cho cả hai chương trình. Ví dụ sau chạy trong Tokio và trả đường dẫn đã lưu.

```rust
use pctool_core::video::convert::{
    CancelToken, ConversionError, ConversionOptions, FfmpegTools, TargetFormat,
};
use std::path::{Path, PathBuf};

async fn export(input: &Path, dir: &Path, target: TargetFormat, stop: &CancelToken)
    -> Result<PathBuf, ConversionError>
{
    let tools = FfmpegTools {
        ffmpeg: "D:/FFmpeg/bin/ffmpeg.exe".into(),
        ffprobe: "D:/FFmpeg/bin/ffprobe.exe".into(),
    };
    let src = tools.probe_video_cancellable(input, stop).await?;
    println!("{} · {} · {:?}", src.container, src.video_codec, src.audio_codec);
    let options = ConversionOptions {
        target_format: target,
        prefer_remux: true,
        use_hw_accel: true,
    };
    let result = tools.convert_video(input, dir, options, stop, |p| {
        println!("{:?} {:.1}%", p.mode, p.percent);
    }).await?;
    Ok(result.output_path)
}
```

Dùng `TargetFormat::all()` để tạo danh sách chọn. `to_string()` trả nhãn hiển thị, `as_ref()` trả đuôi file không có dấu chấm. Ví dụ MP3 hiển thị “MP3 (chỉ âm thanh)” và gửi giá trị `mp3` cho Rust. Nếu nguồn không có tiếng, `audio_codec` là `None` và MP3 bị khóa.

## Chọn cách chuyển

Khi bật sao chép nhanh, `can_remux` kiểm tra cả luồng hình và tiếng. Nếu tương thích, FFmpeg dùng `-c copy`. Riêng DAV sang MP4 ưu tiên H.264 để dễ xem trên Windows. Với DAV chứa H.264 và tiếng G.711, có thể sao chép hình và chỉ chuyển tiếng sang AAC.

| Đích | Hình khi mã hóa lại | Tiếng khi nguồn có tiếng |
| --- | --- | --- |
| MP4, MOV, MKV | H.264 qua NVIDIA NVENC CQ 21 hoặc libx264 CRF 20 | AAC |
| WebM | VP9 | Opus |
| AVI | MPEG-4 Part 2 | MP3 |
| MP3 | Bỏ hình | MP3 |

Ứng dụng chỉ lấy luồng hình đầu tiên không phải ảnh bìa và luồng âm thanh đầu tiên. Phụ đề, các bản tiếng khác và tệp đính kèm không được sao chép. Khi mã hóa lại video có kích thước lẻ, có thể thêm một điểm ảnh ở cạnh để phù hợp với YUV 4:2:0.

Nếu sao chép thất bại, ứng dụng thử mã hóa lại. Khi bật GPU, ứng dụng thử NVENC cho H.264 và tự dùng CPU nếu không khởi tạo được bộ mã hóa. Tắt sao chép nhanh để buộc mã hóa lại. Các codec cần có trong bản FFmpeg đã cài.

Callback nhận tiến độ từ `out_time_us`. Với nguồn không ghi thời lượng, hiển thị `processed_secs` cho tới khi hoàn tất. Chỉ báo 100% sau khi ffprobe kiểm tra kết quả và ứng dụng đã đặt tên file chính thức. Callback nên chuyển dữ liệu sang UI rồi trả về ngay. Khi hủy, chờ future trả về `ConversionError::Cancelled` để FFmpeg thoát và file tạm được dọn.

## Kiểm thử

```powershell
$env:PCTOOL_REQUIRE_FFMPEG = "1"
cargo test --locked --workspace video::
```

Các bài kiểm thử tự tạo video, bao gồm bản ghi DHAV có và không có tiếng, video cũ AVI và MKV chứa H.264/AAC. Việc chạy thành công trên máy không có NVIDIA xác minh đường dự phòng CPU. Để xác minh GPU thật, kiểm tra `ConversionResult.mode` là `Nvenc` khi tắt sao chép và xuất MP4 trên máy có phần cứng hỗ trợ.
