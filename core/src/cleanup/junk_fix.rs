//! Dọn rác qua khung chung (FixExecutor): có chạy thử, Chế độ an toàn, nhật ký, kiểm tra lại.
//! Viết lại từ PCTool.Core/Optimize/CleanupFramework.cs.

use std::sync::{Arc, Mutex};

use super::junk::{self, CleanupItem, JunkKind, RecycleBin, ScanSize, WindowsRecycleBin};
use crate::framework::{CancelToken, Check, Error, Finding, Fix, FixResult, Severity};

/// Từ 2 GB trở lên thì báo mức Cảnh báo.
const WARN_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Dọn một loại rác.
pub struct CleanupFix {
    item: CleanupItem,
    bin: Arc<dyn RecycleBin>,
    title: String,
    /// Dung lượng lúc quét (trước khi dọn).
    before: ScanSize,
    /// Dung lượng sau lần quét gần nhất (cập nhật khi kiểm tra lại).
    last: Mutex<ScanSize>,
}

impl CleanupFix {
    /// `scanned` là kết quả [`junk::scan`] ngay trước đó.
    pub fn new(item: CleanupItem, scanned: ScanSize, bin: Arc<dyn RecycleBin>) -> Self {
        Self {
            title: format!("Dọn {}", item.name),
            item,
            bin,
            before: scanned,
            last: Mutex::new(scanned),
        }
    }

    pub fn item(&self) -> &CleanupItem {
        &self.item
    }

    /// Dung lượng còn lại theo lần quét gần nhất.
    pub fn last_size(&self) -> ScanSize {
        *self.last.lock().unwrap()
    }
}

impl Fix for CleanupFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        let size = junk::format_size(self.before.bytes);
        if self.item.kind == JunkKind::RecycleBin {
            return vec![format!(
                "Dọn sạch thùng rác trên mọi ổ ({size}) — không thể khôi phục sau khi dọn"
            )];
        }
        let places: Vec<String> = self
            .item
            .paths
            .iter()
            .map(|p| p.display().to_string())
            .filter(|p| !p.trim().is_empty())
            .collect();
        vec![
            format!(
                "Xóa {} file ({size}) trong: {}",
                self.before.files,
                places.join("; ")
            ),
            "File đang được dùng sẽ được bỏ qua, không ảnh hưởng file cá nhân".into(),
        ]
    }

    /// Chỉ là file tạm/cache, tự tạo lại khi cần: không cần điểm khôi phục.
    fn requires_restore_point(&self) -> bool {
        false
    }

    /// Đã xóa thì không khôi phục được.
    fn is_undoable(&self) -> bool {
        false
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        progress(&format!("Đang dọn: {}", self.item.name));
        let r = junk::clean(&self.item, self.before, self.bin.as_ref(), false, cancel)?;
        let mut msg = format!(
            "{} file, {}",
            r.deleted_files,
            junk::format_size(r.freed_bytes)
        );
        if r.skipped_files > 0 {
            msg.push_str(&format!(", bỏ qua {} file đang dùng", r.skipped_files));
        }
        Ok(FixResult::succeeded(msg))
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        if self.before.bytes == 0 {
            return Ok(true);
        }
        let now = junk::scan(&self.item, self.bin.as_ref(), cancel)?;
        *self.last.lock().unwrap() = now;
        Ok(now.bytes < self.before.bytes)
    }
}

type ItemsFn = Box<dyn Fn() -> Vec<CleanupItem> + Send + Sync>;

/// Quét các loại rác (chỉ đọc), đưa ra từng loại có rác kèm cách dọn.
pub struct CleanupCheck {
    items: ItemsFn,
    bin: Arc<dyn RecycleBin>,
}

impl Default for CleanupCheck {
    fn default() -> Self {
        Self::new()
    }
}

impl CleanupCheck {
    pub fn new() -> Self {
        Self::with(junk::build_items, Arc::new(WindowsRecycleBin))
    }

    pub fn with(
        items: impl Fn() -> Vec<CleanupItem> + Send + Sync + 'static,
        bin: Arc<dyn RecycleBin>,
    ) -> Self {
        Self {
            items: Box::new(items),
            bin,
        }
    }
}

impl Check for CleanupCheck {
    fn id(&self) -> &str {
        "optimize.cleanup"
    }

    fn name(&self) -> &str {
        "Kiểm tra rác trong máy"
    }

    fn run(&self, cancel: &CancelToken) -> Result<Vec<Finding>, Error> {
        let mut findings = Vec::new();
        for item in (self.items)() {
            cancel.check()?;
            let size = junk::scan(&item, self.bin.as_ref(), cancel)?;
            if size.bytes == 0 {
                continue;
            }
            let text = junk::format_size(size.bytes);
            let id = if item.id.is_empty() {
                &item.name
            } else {
                &item.id
            };
            let mut f = Finding::new(
                format!("cleanup.{id}"),
                format!("{}: {text}", item.name),
                format!(
                    "{}. Có thể dọn {} mục để giải phóng {text}.",
                    item.description, size.files
                ),
                if size.bytes >= WARN_BYTES {
                    Severity::Warning
                } else {
                    Severity::Info
                },
            );
            f.fixes
                .push(Box::new(CleanupFix::new(item, size, self.bin.clone())));
            findings.push(f);
        }
        Ok(findings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::fs_util::test_support::TestDir;
    use crate::cleanup::junk::test_bins::FakeBin;
    use crate::framework::test_doubles::FakeRestorePoints;
    use crate::framework::{FixExecutor, FixOptions, FixOutcome};

    const REAL: FixOptions = FixOptions {
        dry_run: false,
        safe_mode: false,
        create_restore_point: false,
    };

    fn bin() -> Arc<dyn RecycleBin> {
        Arc::new(FakeBin::default())
    }

    fn item(t: &TestDir, id: &str) -> CleanupItem {
        CleanupItem::files(id, &format!("Thử {id}"), "Thư mục thử", [t.path.clone()])
    }

    fn scanned(item: CleanupItem) -> CleanupFix {
        let s = junk::scan(&item, &FakeBin::default(), &CancelToken::new()).unwrap();
        CleanupFix::new(item, s, bin())
    }

    fn exec() -> FixExecutor {
        FixExecutor::new(Arc::new(FakeRestorePoints::default()))
    }

    fn run(fix: &CleanupFix, o: FixOptions) -> FixResult {
        exec().run(fix, o, &mut |_| {}, &CancelToken::new())
    }

    #[test]
    fn actions_name_the_folder_and_size() {
        let t = TestDir::new("jf-actions");
        t.file("a.tmp", 2048, 0);
        let fix = scanned(item(&t, "t"));
        let root = t.path.display().to_string();
        assert!(
            fix.actions()
                .iter()
                .any(|a| a.contains(&root) && a.contains("2 KB"))
        );
        assert!(!fix.requires_restore_point());
        assert!(!fix.is_undoable());
    }

    #[test]
    fn dry_run_deletes_nothing() {
        let t = TestDir::new("jf-dry");
        let a = t.file("a.tmp", 100, 0);
        let r = run(
            &scanned(item(&t, "t")),
            FixOptions {
                dry_run: true,
                ..FixOptions::default()
            },
        );
        assert_eq!(r.outcome, FixOutcome::Simulated);
        assert!(a.exists());
    }

    #[test]
    fn safe_mode_deletes_nothing() {
        let t = TestDir::new("jf-safe");
        let a = t.file("a.tmp", 100, 0);
        let r = run(
            &scanned(item(&t, "t")),
            FixOptions {
                safe_mode: true,
                ..REAL
            },
        );
        assert_eq!(r.outcome, FixOutcome::Blocked);
        assert!(a.exists());
    }

    #[test]
    fn real_run_deletes_files_and_verifies() {
        let t = TestDir::new("jf-real");
        t.file("a.tmp", 100, 0);
        t.file("b.tmp", 200, 0);
        let fix = scanned(item(&t, "t"));
        let r = run(&fix, REAL);
        assert_eq!(r.outcome, FixOutcome::Succeeded, "{}", r.message);
        assert_eq!(std::fs::read_dir(&t.path).unwrap().count(), 0);
        assert_eq!(fix.last_size().bytes, 0);
    }

    #[test]
    fn real_run_only_touches_its_own_folder() {
        let t = TestDir::new("jf-own");
        let other = TestDir::new("jf-other");
        let keep = other.file("keep.txt", 10, 0);
        t.file("a.tmp", 100, 0);
        run(&scanned(item(&t, "t")), REAL);
        assert!(keep.exists());
    }

    #[test]
    fn check_reports_only_non_empty_items_and_does_not_delete() {
        let t = TestDir::new("jf-check");
        let a = t.file("a.tmp", 5000, 0);
        let has = item(&t, "has-files");
        let empty = CleanupItem::files("none", "Trống", "d", [t.join("empty-root")]);
        let check = CleanupCheck::with(move || vec![has.clone(), empty.clone()], bin());

        let findings = check.run(&CancelToken::new()).unwrap();

        assert_eq!(findings.len(), 1);
        let f = &findings[0];
        assert_eq!(f.id, "cleanup.has-files");
        assert_eq!(f.severity, Severity::Info);
        assert_eq!(f.fixes.len(), 1);
        assert_eq!(f.fixes[0].title(), "Dọn Thử has-files");
        assert!(a.exists());
    }

    #[test]
    fn check_cancellation_propagates() {
        let t = TestDir::new("jf-cancel");
        let it = item(&t, "t");
        let c = CancelToken::new();
        c.cancel();
        let r = CleanupCheck::with(move || vec![it.clone()], bin()).run(&c);
        assert!(matches!(r, Err(Error::Cancelled)));
    }

    #[test]
    fn recycle_bin_actions_warn_it_is_permanent() {
        let it = junk::build_items()
            .into_iter()
            .find(|i| i.kind == JunkKind::RecycleBin)
            .unwrap();
        let fix = CleanupFix::new(
            it,
            ScanSize {
                bytes: 10,
                files: 1,
            },
            bin(),
        );
        assert!(fix.actions()[0].contains("không thể khôi phục"));
    }
}
