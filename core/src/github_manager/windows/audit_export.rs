//! Xuất các dòng nhật ký GitHub phù hợp bộ lọc vào thư mục người dùng chọn.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

use super::super::audit::{self, AuditFilter, AuditFormat};

pub fn export_audit(
    directory: &str,
    filter: &AuditFilter,
    format: AuditFormat,
) -> Result<String, String> {
    let directory = crate::cleanup::folder_guard::check(directory)?;
    let directory = Path::new(&directory);
    let _locks = super::backup::lock_local_folder(directory).map_err(|error| error.to_string())?;
    let entries = audit::recent(&crate::framework::paths::log_dir(), filter)
        .map_err(|error| format!("Không đọc được nhật ký GitHub: {error}"))?;
    let output = audit::render(&entries, format).map_err(|_| "Không tạo được báo cáo nhật ký.")?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "Giờ hệ thống không hợp lệ.")?
        .as_nanos();
    let target = directory.join(format!(
        "pctool-github-audit-{stamp}.{}",
        format.extension()
    ));
    let temp = directory.join(format!("pctool-github-audit-{stamp}.tmp"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(&temp)
        .map_err(|error| format!("Không tạo được tệp xuất: {error}"))?;
    let write_result = file
        .write_all(output.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let result = write_result
        .map_err(|error| format!("Không ghi được tệp xuất: {error}"))
        .and_then(|()| {
            super::backup::publish_manifest(&temp, &target).map_err(|error| error.to_string())
        });
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result.map(|()| target.to_string_lossy().into_owned())
}
