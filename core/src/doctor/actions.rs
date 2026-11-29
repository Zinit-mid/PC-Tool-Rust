//! Danh sách mã hành động CHO PHÉP. AI và Sổ tay lỗi chỉ được nhắc tới các mã trong danh sách này;
//! app không bao giờ chạy lệnh do AI viết.
//!
//! Giai đoạn 1 (bản này): CHƯA có nút sửa. Mã hành động chỉ hiện như gợi ý kèm mô tả, rủi ro,
//! cách hoàn tác. Giai đoạn 2 (khi người dùng yêu cầu) mới viết từng `Fix` chạy qua `FixExecutor`.
//! Không có hành động nào xóa file, sửa registry, đụng phân vùng hay tắt bảo mật.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ActionInfo {
    pub code: &'static str,
    pub title: &'static str,
    pub what: &'static str,
    pub risk: &'static str,
    pub undo: &'static str,
}

pub const ACTIONS: &[ActionInfo] = &[
    ActionInfo {
        code: "open_device_manager",
        title: "Mở Trình quản lý thiết bị",
        what: "Mở cửa sổ Device Manager để bạn tự xem thiết bị có dấu chấm than.",
        risk: "Không thay đổi gì, chỉ mở cửa sổ.",
        undo: "Không cần.",
    },
    ActionInfo {
        code: "open_windows_update",
        title: "Mở Windows Update",
        what: "Mở trang Windows Update trong Cài đặt.",
        risk: "Không thay đổi gì, chỉ mở trang.",
        undo: "Không cần.",
    },
    ActionInfo {
        code: "open_storage_settings",
        title: "Mở cài đặt Lưu trữ",
        what: "Mở trang Lưu trữ (Storage) trong Cài đặt để xem và dọn ổ.",
        risk: "Không thay đổi gì, chỉ mở trang.",
        undo: "Không cần.",
    },
    ActionInfo {
        code: "open_startup_apps",
        title: "Mở danh sách app khởi động",
        what: "Mở trang app khởi động cùng Windows để bạn tự tắt app không cần.",
        risk: "Không thay đổi gì, chỉ mở trang.",
        undo: "Không cần.",
    },
    ActionInfo {
        code: "open_sound_troubleshooter",
        title: "Mở cài đặt Âm thanh",
        what: "Mở trang Âm thanh trong Cài đặt.",
        risk: "Không thay đổi gì, chỉ mở trang.",
        undo: "Không cần.",
    },
    ActionInfo {
        code: "open_cleanup",
        title: "Mở Dọn dẹp của Tool PC",
        what: "Chuyển sang trang Dọn dẹp có sẵn (dọn có hỏi xác nhận như bình thường).",
        risk: "Tự trang này không thay đổi gì.",
        undo: "Không cần.",
    },
    ActionInfo {
        code: "run_sfc_scan",
        title: "Kiểm tra và sửa file hệ thống (sfc /scannow)",
        what: "Chạy công cụ System File Checker của Windows để tìm và thay file hệ thống bị hỏng.",
        risk: "Chạy lâu (10–30 phút), không nên tắt máy giữa chừng. Có thay file hệ thống bị hỏng bằng bản đúng.",
        undo: "Có điểm khôi phục Windows tạo trước khi chạy.",
    },
    ActionInfo {
        code: "run_dism_restorehealth",
        title: "Sửa kho thành phần Windows (DISM /RestoreHealth)",
        what: "Chạy DISM /Online /Cleanup-Image /RestoreHealth để sửa kho file mà Windows Update và sfc dùng.",
        risk: "Chạy lâu, cần mạng để tải file từ Windows Update.",
        undo: "Có điểm khôi phục Windows tạo trước khi chạy.",
    },
    ActionInfo {
        code: "run_chkdsk_scan",
        title: "Quét lỗi ổ đĩa trực tuyến (chkdsk /scan)",
        what: "Chạy chkdsk /scan trên ổ NTFS khi máy đang chạy, để tìm lỗi hệ thống file.",
        risk: "Máy có thể chậm trong lúc quét. Không nên ngắt giữa chừng.",
        undo: "Không đổi dữ liệu của bạn; nếu cần sửa sâu, Windows sẽ báo và hỏi riêng.",
    },
    ActionInfo {
        code: "flush_dns",
        title: "Xóa bộ nhớ DNS tạm (ipconfig /flushdns)",
        what: "Xóa danh sách tên miền Windows nhớ tạm để lần sau hỏi lại máy chủ DNS.",
        risk: "Rất thấp. Trang web đầu tiên có thể mở chậm hơn một chút.",
        undo: "Không cần, Windows tự nhớ lại.",
    },
    ActionInfo {
        code: "restart_audio_service",
        title: "Khởi động lại dịch vụ âm thanh",
        what: "Khởi động lại dịch vụ Windows Audio (Audiosrv).",
        risk: "Âm thanh ngắt vài giây.",
        undo: "Không cần.",
    },
];

pub fn find(code: &str) -> Option<&'static ActionInfo> {
    ACTIONS.iter().find(|a| a.code == code)
}

pub fn is_allowed(code: &str) -> bool {
    find(code).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_unique_and_described() {
        let mut seen = std::collections::HashSet::new();
        for a in ACTIONS {
            assert!(seen.insert(a.code), "trùng mã {}", a.code);
            assert!(!a.what.is_empty() && !a.risk.is_empty() && !a.undo.is_empty());
        }
    }

    #[test]
    fn nothing_deletes_edits_registry_partitions_or_security() {
        for a in ACTIONS {
            let t = format!("{} {} {}", a.code, a.title, a.what).to_lowercase();
            for bad in [
                "xóa file",
                "registry",
                "phân vùng",
                "defender",
                "bitlocker",
                "firewall",
                "format",
            ] {
                assert!(!t.contains(bad), "{} chứa '{bad}'", a.code);
            }
        }
    }

    #[test]
    fn unknown_code_is_not_allowed() {
        assert!(is_allowed("flush_dns"));
        assert!(!is_allowed("powershell -c rm -r C:\\"));
        assert!(!is_allowed(""));
    }
}
