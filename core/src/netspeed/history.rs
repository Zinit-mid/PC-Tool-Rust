//! Lịch sử 10 lần đo gần nhất: `%ProgramData%\PCTool\netspeed-history.json`
//! (ghi nguyên tử, giữ 3 bản .bak, theo quy tắc 6).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::SpeedResult;
use crate::framework::atomic_file::write_atomic;
use crate::framework::paths;

/// Giữ tối đa bấy nhiêu lần đo.
pub const MAX_ENTRIES: usize = 10;
/// File lớn hơn thế này coi như hỏng (quy tắc 3).
const MAX_FILE_BYTES: u64 = 1_000_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    /// Ngày giờ dạng "30/11/2026 21:40".
    pub when: String,
    pub ping_ms: f64,
    pub jitter_ms: f64,
    pub download_mbps: f64,
    pub upload_mbps: f64,
    pub server: String,
}

impl HistoryEntry {
    pub fn from_result(when: String, r: &SpeedResult) -> Self {
        Self {
            when,
            ping_ms: r.ping_ms,
            jitter_ms: r.jitter_ms,
            download_mbps: r.download_mbps,
            upload_mbps: r.upload_mbps,
            server: r.server.clone(),
        }
    }
}

pub struct HistoryStore {
    path: PathBuf,
}

impl HistoryStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn default_path() -> PathBuf {
        paths::data_dir().join("netspeed-history.json")
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Mới nhất trước. Không có file, file quá lớn hoặc hỏng: danh sách rỗng (không làm sập app).
    pub fn load(&self) -> Vec<HistoryEntry> {
        let Ok(meta) = std::fs::metadata(&self.path) else {
            return Vec::new();
        };
        if meta.len() > MAX_FILE_BYTES {
            return Vec::new();
        }
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        let mut list: Vec<HistoryEntry> = serde_json::from_str(&text).unwrap_or_default();
        list.retain(|e| {
            [e.ping_ms, e.jitter_ms, e.download_mbps, e.upload_mbps]
                .iter()
                .all(|v| v.is_finite() && *v >= 0.0)
        });
        list.truncate(MAX_ENTRIES);
        list
    }

    /// Thêm lần đo mới lên đầu, bỏ bớt lần cũ cho còn [`MAX_ENTRIES`]. Trả danh sách mới.
    pub fn add(&self, entry: HistoryEntry) -> std::io::Result<Vec<HistoryEntry>> {
        let mut list = self.load();
        list.insert(0, entry);
        list.truncate(MAX_ENTRIES);
        let json = serde_json::to_vec_pretty(&list).map_err(std::io::Error::other)?;
        write_atomic(&self.path, &json)?;
        Ok(list)
    }
}
