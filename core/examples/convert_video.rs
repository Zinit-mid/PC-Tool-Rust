//! cargo run -p pctool-core --example convert_video -- "D:/Clip.mkv" "D:/Ket qua" mp4
//! Đối số thứ hai là thư mục có sẵn hoặc đường dẫn file đích.
use pctool_core::video::convert::{
    CancelToken, TargetFormat, can_remux, convert_video, probe_video,
};
use std::path::PathBuf;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let input = PathBuf::from(args.next().ok_or("Thiếu video đầu vào")?);
    let src = probe_video(&input).await?;
    println!(
        "{} · {} · {} · {}×{} · {:.2} giây",
        src.container,
        src.video_codec,
        src.audio_codec.as_deref().unwrap_or("không tiếng"),
        src.resolution.0,
        src.resolution.1,
        src.duration_secs
    );
    let output = PathBuf::from(args.next().ok_or("Thiếu nơi lưu")?);
    let choice = args.next().unwrap_or_else(|| "mp4".into());
    // Với UI, đưa TargetFormat::all() vào danh sách và hiển thị bằng Display.
    let target = TargetFormat::all()
        .iter()
        .copied()
        .find(|f| choice.eq_ignore_ascii_case(f.extension()))
        .ok_or("Chọn mp4, mkv, mov, webm, avi hoặc mp3")?;
    println!(
        "Đích {target}, có thể sao chép luồng: {}",
        can_remux(&src, target)
    );

    // UI giữ một bản token.clone() cho nút Dừng và gọi token.cancel().
    let token = CancelToken::new();
    let result = convert_video(&input, output, target, true, true, &token, |p| {
        println!(
            "{:?} · {:.1}% · {:.2} giây",
            p.mode, p.percent, p.processed_secs
        );
    })
    .await?;
    println!("Đã lưu {}", result.output_path.display());
    Ok(())
}
