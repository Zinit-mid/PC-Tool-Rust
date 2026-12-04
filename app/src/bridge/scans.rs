//! Kết quả quét / danh sách đang giữ trong Rust theo mã. Giao diện chỉ gửi lại mã (và số dòng /
//! mã mục), không gửi danh sách file hay chương trình, nên không thể nhờ giao diện đụng vào thứ khác.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use pctool_core::cleanup::{CleanupItem, DuplicateGroup, MoveItem, ScanSize};
use pctool_core::doctor::DoctorScan;
use pctool_core::doctor::ai::AiOutcome;
use pctool_core::ocr::OcrReport;
use pctool_core::uninstall::{AppActivity, InstalledProgram, LeftoverFolder};
use pctool_core::video::EncodeSettings;

use super::lock;
use super::uninstall::ProgramEntry;

/// Giữ tối đa bấy nhiêu kết quả; quá thì bỏ cái cũ nhất.
pub const MAX_SCANS: usize = 10;

pub const SCAN_EXPIRED: &str = "Kết quả quét đã cũ hoặc không còn. Hãy bấm quét lại.";

/// Mỗi mục rác kèm dung lượng lúc quét.
pub type ScannedItems = Vec<(CleanupItem, ScanSize)>;

/// Kết quả đang giữ.
#[derive(Clone)]
pub enum ScanData {
    Junk(ScannedItems),
    Duplicates {
        root: String,
        groups: Vec<DuplicateGroup>,
    },
    Organize {
        root: String,
        plan: Vec<MoveItem>,
    },
    /// Danh sách chương trình đúng thứ tự các dòng giao diện đang hiện.
    Programs(Vec<ProgramEntry>),
    /// Tiến trình / dịch vụ đang chạy của một chương trình.
    Activity {
        program: Box<InstalledProgram>,
        activity: AppActivity,
    },
    /// Danh sách ghép video đã qua bước Kiểm tra (không có vấn đề).
    VideoMerge {
        inputs: Vec<std::path::PathBuf>,
        lossless: bool,
        settings: EncodeSettings,
    },
    /// Kết quả đọc chữ của một file (ảnh / PDF).
    Ocr {
        path: std::path::PathBuf,
        report: OcrReport,
    },
    /// Kết quả quét Bác sĩ máy tính (+ câu trả lời AI đã kiểm tra, nếu có).
    Doctor {
        scan: Box<DoctorScan>,
        ai: Option<AiOutcome>,
    },
    /// Danh sách mục khởi động cùng Windows (đúng thứ tự giao diện đang hiện).
    Startup(Vec<pctool_core::startup::StartupItem>),
    /// Thư mục còn sót của một chương trình đã gỡ.
    Leftovers {
        program_name: String,
        folders: Vec<LeftoverFolder>,
    },
}

#[derive(Default)]
pub struct ScanStore {
    next: AtomicU64,
    map: Mutex<BTreeMap<u64, ScanData>>,
}

impl ScanStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Lấy mã mới (trước khi chạy việc quét).
    pub fn reserve(&self) -> u64 {
        self.next.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn put(&self, token: u64, data: ScanData) {
        let mut map = lock(&self.map);
        map.insert(token, data);
        while map.len() > MAX_SCANS {
            map.pop_first();
        }
    }

    pub fn get(&self, token: u64) -> Option<ScanData> {
        lock(&self.map).get(&token).cloned()
    }

    pub fn len(&self) -> usize {
        lock(&self.map).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
