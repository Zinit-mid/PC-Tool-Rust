//! Cắt, ghép và đổi định dạng video bằng FFmpeg/ffprobe (cài riêng bằng winget, gói Gyan.FFmpeg).
//! PCTool chỉ gọi chúng với danh sách tham số riêng từng cái, không qua shell.
//! Viết lại từ PCTool.Core/Video/VideoOps.cs (C#), kèm cải tiến: đọc thông số bằng ffprobe
//! trước khi ghép, chèn tiếng im lặng, chọn kích thước/tốc độ khung hình (dọc, 4K), kiểm tra
//! file kết quả, file tạm + dọn file dở, nút Dừng, % tiến độ.
//!
//! Mọi thao tác ghi file đều là một [`crate::framework::Fix`] chạy qua `FixExecutor`.

pub mod convert;
pub mod cut;
pub mod encode;
pub mod info;
pub mod job;
pub mod merge;
pub mod natural;
pub mod pages;
pub mod probe;

pub use convert::VideoConvertFix;
pub use cut::VideoCutFix;
pub use encode::{EncodeSettings, FrameRate, Orientation, Resolution, Target};
pub use job::FfmpegTools;
pub use merge::{MergeCheck, VideoMergeFix};
pub use probe::MediaInfo;

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod real_ffmpeg_tests;
