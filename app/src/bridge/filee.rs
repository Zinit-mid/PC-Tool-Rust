//! Cầu nối cho màn hình Chuyển đổi file đa năng (gọi `filee` CLI).

use std::sync::Arc;

use pctool_core::filee::{
    FileeConflictPolicy, FileeConvertFix, FileeConvertRequest, FileeStatus, InstallFileeFix,
    POPULAR_FORMATS, check_status,
};
use pctool_core::framework::CancelToken;
use pctool_core::system::ProcessRunner;
use serde::Serialize;

use super::AppState;
use super::fixes::{self, FixPreview};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileePageStatus {
    pub status: FileeStatus,
    pub popular_formats: Vec<&'static str>,
}

pub fn status(runner: &dyn ProcessRunner) -> FileePageStatus {
    FileePageStatus {
        status: check_status(runner, &CancelToken::new()),
        popular_formats: POPULAR_FORMATS.to_vec(),
    }
}

pub fn preview_install(state: &AppState, runner: Arc<dyn ProcessRunner>) -> FixPreview {
    fixes::preview(state, Box::new(InstallFileeFix::new(runner)))
}

pub fn preview_convert(
    state: &AppState,
    runner: Arc<dyn ProcessRunner>,
    inputs: Vec<String>,
    target_format: String,
    output_dir: Option<String>,
    quality: Option<u8>,
    overwrite: bool,
) -> Result<FixPreview, String> {
    let st = check_status(runner.as_ref(), &CancelToken::new());
    if !st.installed {
        return Err("Máy chưa cài Filee. Hãy bấm \"Cài Filee (WinGet)\" trước.".to_string());
    }
    let exe = st
        .executable
        .unwrap_or_else(pctool_core::filee::find_filee_executable);
    let req = FileeConvertRequest {
        inputs,
        target_format,
        output_dir,
        quality,
        conflict: if overwrite {
            FileeConflictPolicy::Overwrite
        } else {
            FileeConflictPolicy::Skip
        },
    };
    let fix = FileeConvertFix::build(exe, &req, runner).map_err(|e| e.to_string())?;
    Ok(fixes::preview(state, Box::new(fix)))
}
