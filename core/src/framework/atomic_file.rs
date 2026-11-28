//! Ghi file dữ liệu an toàn (CLAUDE.md quy tắc 6): ghi `.tmp` rồi đổi tên đè lên file chính,
//! trước đó xoay vòng 3 bản sao lưu `.bak1` (mới nhất) → `.bak2` → `.bak3`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// `path` + `suffix`, ví dụ `apps.user.json` + `.bak1`.
pub fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Ghi nguyên tử. Trên Windows, `fs::rename` thay thế file đích nếu đã có.
pub fn write_atomic(path: &Path, content: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }

    if path.exists() {
        let bak = |n: u8| with_suffix(path, &format!(".bak{n}"));
        match fs::remove_file(bak(3)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        if bak(2).exists() {
            fs::rename(bak(2), bak(3))?;
        }
        if bak(1).exists() {
            fs::rename(bak(1), bak(2))?;
        }
        fs::copy(path, bak(1))?;
    }

    let tmp = with_suffix(path, ".tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(content)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}
