//! Bộ chuyển tiếp cho FixExecutor của Tool PC. Chỉ gọi từ luồng tác vụ nền.
use super::super::info::{check_dav, check_video, file_name};
use super::{
    CancelToken, ConversionError, ConversionMode, ConversionOptions, ConversionProgress,
    FfmpegTools, destination, source_path,
};
use crate::framework::{Error, Fix, FixResult};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct VideoConvertFix {
    tools: FfmpegTools,
    input: PathBuf,
    output: PathBuf,
    options: ConversionOptions,
    created: Mutex<Option<PathBuf>>,
}

impl VideoConvertFix {
    pub fn new(
        tools: FfmpegTools,
        input: &Path,
        save_to: Option<&Path>,
        options: ConversionOptions,
    ) -> Result<Self, String> {
        let invalid = if input
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("dav"))
        {
            check_dav(input)
        } else {
            check_video(Some(input))
        };
        if let Some(e) = invalid {
            return Err(e);
        }
        let input = source_path(input).map_err(|e| e.to_string())?;
        let output = destination(&input, save_to.unwrap_or(&input), options.target_format)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            tools,
            input,
            output,
            options,
            created: Mutex::new(None),
        })
    }

    pub fn created_path(&self) -> Option<PathBuf> {
        self.created
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl Fix for VideoConvertFix {
    fn title(&self) -> &str {
        "Đổi định dạng video"
    }
    fn actions(&self) -> Vec<String> {
        let mut actions = vec![
            format!(
                "Chuyển {} sang {}.",
                file_name(&self.input),
                self.options.target_format
            ),
            if self.options.prefer_remux {
                "Ưu tiên sao chép luồng tương thích để giữ chất lượng. Nếu cần, ứng dụng sẽ mã hóa lại.".into()
            } else {
                "Mã hóa lại theo định dạng đã chọn.".into()
            },
            format!(
                "Lưu file mới tại {}. Giữ nguyên file gốc và các file đã có.",
                self.output.display()
            ),
        ];
        if self.options.use_hw_accel && self.options.target_format.supports_nvenc() {
            actions.push("Khi cần mã hóa H.264, thử NVIDIA NVENC trước. Nếu không dùng được sẽ chuyển sang CPU.".into());
        }
        actions
    }
    fn requires_restore_point(&self) -> bool {
        false
    }
    fn is_undoable(&self) -> bool {
        false
    }
    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress("Đang đọc thông số video...");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| Error::other(e.to_string()))?;
        let update = |event: ConversionProgress| {
            let label = match event.mode {
                ConversionMode::Remux => "Sao chép luồng",
                ConversionMode::CopyVideo => "Giữ hình và đổi tiếng sang AAC",
                ConversionMode::Nvenc => "Mã hóa bằng NVIDIA NVENC",
                ConversionMode::Software => "Mã hóa bằng CPU",
            };
            if event.duration_secs > 0.0 || event.percent == 100.0 {
                progress(&format!("{label}: {:.0}%", event.percent));
            } else {
                progress(&format!("{label} · {:.1} giây", event.processed_secs));
            }
        };
        match runtime.block_on(self.tools.convert_video(
            &self.input,
            &self.output,
            self.options,
            cancel,
            update,
        )) {
            Ok(done) => {
                let message = format!(
                    "Đã tạo {} tại {}",
                    self.options.target_format,
                    done.output_path.display()
                );
                *self.created.lock().unwrap_or_else(|e| e.into_inner()) = Some(done.output_path);
                Ok(FixResult::succeeded(message))
            }
            Err(ConversionError::Cancelled) => Err(Error::Cancelled),
            Err(e) => Ok(FixResult::failed(e.to_string())),
        }
    }
    fn verify(&self, _: &CancelToken) -> Result<bool, Error> {
        Ok(self
            .created_path()
            .and_then(|p| p.metadata().ok())
            .is_some_and(|m| m.is_file() && m.len() > 0))
    }
}
