//! Dọn dẹp: dọn rác, dọn thư mục thông minh (file trùng, sắp xếp theo loại), file cứng đầu / quyền.
//! Viết lại từ PCTool.Core/Optimize (CleanupScanner, CleanupFramework), PCTool.Core/Folders/SmartFolder.cs
//! và PCTool.Core/Stubborn/Stubborn.cs (C#).
//!
//! Mọi thao tác xóa/chuyển/đổi quyền đều là một `Fix` và chỉ chạy qua `FixExecutor`
//! (Chế độ an toàn → chạy thử → điểm khôi phục → thực hiện → kiểm tra lại → nhật ký).
//! Chỉ dọn rác (file tạm/cache) và "Dọn thùng PCTool" là xóa thật; mọi thứ khác chỉ CHUYỂN chỗ.

pub mod duplicates;
pub mod folder_guard;
pub(crate) mod fs_util;
pub mod junk;
mod junk_fix;
pub mod organize;
pub mod stubborn;
pub mod trash;

pub use duplicates::{DuplicateGroup, DuplicateMoveFix, DuplicateTrashFix, FileEntry, KeepRule};
pub use junk::{CleanupItem, CleanupResult, JunkKind, RecycleBin, ScanSize, WindowsRecycleBin};
pub use junk_fix::{CleanupCheck, CleanupFix};
pub use organize::{FileCategory, MoveItem, OrganizeFix};
pub use stubborn::{EmptyTrashFix, GrantFullAccessFix, StubbornDirs, StubbornMoveToTrashFix};
pub use trash::{Trasher, WindowsTrash};

/// Tiền tố thư mục/file do PCTool tạo; bị bỏ qua khi quét để không tự quét lại chính mình.
pub const FOLDER_PREFIX: &str = "_PCTool_";

/// Đuôi file chạy được / bộ cài / thư viện chương trình. Dọn rác không xóa, "File trùng" không
/// đưa vào danh sách, để app tự viết (.exe để rải rác) không bao giờ bị mất vì dọn dẹp.
pub const PROGRAM_EXT: [&str; 18] = [
    "exe", "msi", "msix", "msp", "appx", "dll", "sys", "com", "scr", "cpl", "ocx", "bat", "cmd",
    "ps1", "vbs", "js", "jar", "py",
];

/// File có phải chương trình / script (theo đuôi, không phân biệt hoa thường) không.
pub fn is_program_file(path: &std::path::Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|e| PROGRAM_EXT.contains(&e.as_str()))
}

/// Dung lượng dạng ngắn cho phần thư mục thông minh: `1.5 GB`, `2.0 MB`, `3 KB`, `10 B`
/// (giống C# `SizeText.Of`).
pub fn size_text(bytes: u64) -> String {
    const KB: u64 = 1 << 10;
    const MB: u64 = 1 << 20;
    const GB: u64 = 1 << 30;
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.0} KB", bytes as f64 / KB as f64)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_text_matches_csharp_format() {
        assert_eq!(size_text(10), "10 B");
        assert_eq!(size_text(2048), "2 KB");
        assert_eq!(size_text(3 * 1024 * 1024 / 2), "1.5 MB");
        assert_eq!(size_text(1 << 30), "1.0 GB");
    }

    #[test]
    fn program_files_are_recognised_by_extension() {
        use std::path::Path;
        for f in [
            "app.exe",
            r"C:\x\Tool.EXE",
            "a.msi",
            "b.dll",
            "c.bat",
            "d.Cmd",
            "e.ps1",
            "f.jar",
        ] {
            assert!(is_program_file(Path::new(f)), "{f}");
        }
        for f in ["a.tmp", "b.log", "exe", "c.exe.txt", "d", "e.db"] {
            assert!(!is_program_file(Path::new(f)), "{f}");
        }
    }
}
