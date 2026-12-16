//! Nhiều thao tác chạy thành MỘT việc nền: lần lượt từng mục, Dừng được giữa các mục.
//! Dùng cho Dọn rác, Cài nhanh, Gỡ ứng dụng.

use pctool_core::framework::{CancelToken, Error, Fix, FixOutcome, FixResult, logger};

#[derive(PartialEq, Eq)]
enum RestorePolicy {
    Normal,
    OfferUninstallRetry,
    ConfirmedRetry,
}

pub struct BatchFix {
    restore: RestorePolicy,
    title: String,
    /// Động từ trong thông báo: "dọn", "cài", "gỡ".
    verb: &'static str,
    /// Tên mục + cách sửa của mục đó.
    skipped: Vec<String>,
    items: Vec<(String, Box<dyn Fix>)>,
}

impl BatchFix {
    pub fn new(title: String, verb: &'static str, items: Vec<(String, Box<dyn Fix>)>) -> Self {
        Self {
            title,
            verb,
            items,
            skipped: Vec::new(),
            restore: RestorePolicy::Normal,
        }
    }

    pub(super) fn uninstall(title: String, items: Vec<(String, Box<dyn Fix>)>) -> Self {
        let mut batch = Self::new(title, "gỡ", items);
        batch.restore = RestorePolicy::OfferUninstallRetry;
        batch
    }

    pub fn with_skipped(mut self, skipped: Vec<String>) -> Self {
        self.skipped = skipped;
        self
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

impl Fix for BatchFix {
    fn title(&self) -> &str {
        &self.title
    }

    fn actions(&self) -> Vec<String> {
        self.items
            .iter()
            .flat_map(|(name, f)| f.actions().into_iter().map(move |a| format!("{name}: {a}")))
            .chain(self.skipped.iter().map(|s| format!("Bỏ qua: {s}")))
            .collect()
    }

    fn requires_restore_point(&self) -> bool {
        self.restore != RestorePolicy::ConfirmedRetry
            && self.items.iter().any(|(_, f)| f.requires_restore_point())
    }

    fn retry_after_restore_failure(mut self: Box<Self>) -> Option<Box<dyn Fix>> {
        if self.restore != RestorePolicy::OfferUninstallRetry {
            return None;
        }
        self.restore = RestorePolicy::ConfirmedRetry;
        self.title = format!("{} không có điểm khôi phục mới", self.title);
        Some(self)
    }

    fn is_undoable(&self) -> bool {
        self.items.iter().all(|(_, f)| f.is_undoable())
    }

    fn execute(
        &self,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        if self.restore == RestorePolicy::ConfirmedRetry {
            cancel.check()?;
            let notice = "Người dùng đã xác nhận gỡ lần này không có điểm khôi phục mới.";
            logger::warn(notice);
            progress(notice);
        }
        let verb = self.verb;
        let n = self.items.len();
        let mut done = Vec::new();
        let mut failed = self.skipped.clone();
        let mut uncertain = Vec::new();
        for (i, (name, f)) in self.items.iter().enumerate() {
            if cancel.is_cancelled() {
                // Báo rõ mục nào đã xong trước khi dừng (nhật ký + tiến độ).
                logger::info(&format!(
                    "Đã dừng sau {} / {n} mục. Đã {verb}: {}",
                    i,
                    if done.is_empty() {
                        "chưa mục nào".to_string()
                    } else {
                        done.join("; ")
                    }
                ));
                return Err(Error::Cancelled);
            }
            progress(&format!(
                "Đang {verb} mục {}/{n}: {name} ({}%)",
                i + 1,
                i * 100 / n.max(1)
            ));
            let r = match f.execute(progress, cancel) {
                Ok(r) => r,
                Err(Error::Other(m)) if verb == "gỡ" => FixResult::failed(m),
                Err(e) => return Err(e),
            };
            if r.outcome == FixOutcome::Cancelled {
                return Err(Error::Cancelled);
            }
            if verb == "gỡ" && r.outcome == FixOutcome::Succeeded {
                progress(&format!("Đang kiểm tra {name}…"));
                let issue = match f.verify(cancel) {
                    Ok(true) => None,
                    Ok(false) => {
                        Some("vẫn còn trong danh sách, có thể cần khởi động lại".to_owned())
                    }
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(Error::Other(m)) => Some(m),
                };
                if let Some(reason) = issue {
                    let line = format!("{name}: {reason} ({})", r.message);
                    logger::info(&line);
                    progress(&line);
                    uncertain.push(line);
                    continue;
                }
                done.push(format!("{name}: đã xác minh"));
                progress(&format!("Đã xác minh gỡ {name}"));
                continue;
            }
            if verb == "gỡ"
                && matches!(r.outcome, FixOutcome::Unverified | FixOutcome::StillPresent)
            {
                uncertain.push(format!("{name}: {}", r.message));
                continue;
            }
            let line = format!("{name}: {}", r.message);
            logger::info(&format!("Xong mục {}/{n}: {line}", i + 1));
            if r.outcome == FixOutcome::Succeeded {
                progress(&format!("Xong mục {}/{n}: {line}", i + 1));
                done.push(line);
            } else {
                failed.push(line);
            }
        }
        let mut msg = format!("Đã {verb} {} mục. {}", done.len(), done.join("; "));
        if !uncertain.is_empty() {
            msg.push_str(&format!(" Chưa xác nhận gỡ: {}", uncertain.join("; ")));
            if failed.is_empty() {
                return Ok(FixResult::new(FixOutcome::Unverified, msg));
            }
        }
        if !failed.is_empty() {
            msg.push_str(&format!(" Không {verb} được: {}", failed.join("; ")));
            return Ok(FixResult::failed(msg));
        }
        Ok(FixResult::succeeded(msg))
    }

    fn verify(&self, cancel: &CancelToken) -> Result<bool, Error> {
        // Gỡ đã xác minh ngay trong execute trước khi chạy mục kế tiếp.
        cancel.check()?;
        if self.verb == "gỡ" {
            return Ok(true);
        }
        let mut all = true;
        for (_, f) in &self.items {
            all &= f.verify(cancel)?;
        }
        Ok(all)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// Mục giả: đếm số lần chạy, có thể báo lỗi hoặc bấm Dừng giữa chừng.
    struct Step {
        runs: Arc<AtomicUsize>,
        ok: bool,
        verified: bool,
        cancel_after: bool,
    }

    impl Fix for Step {
        fn title(&self) -> &str {
            "bước"
        }
        fn actions(&self) -> Vec<String> {
            vec!["làm".into()]
        }
        fn requires_restore_point(&self) -> bool {
            false
        }
        fn is_undoable(&self) -> bool {
            true
        }
        fn execute(&self, _p: &mut dyn FnMut(&str), c: &CancelToken) -> Result<FixResult, Error> {
            self.runs.fetch_add(1, Ordering::SeqCst);
            if self.cancel_after {
                c.cancel();
            }
            Ok(if self.ok {
                FixResult::succeeded("ổn")
            } else {
                FixResult::failed("hỏng")
            })
        }
        fn verify(&self, _c: &CancelToken) -> Result<bool, Error> {
            Ok(self.verified)
        }
    }

    fn step(ok: bool, cancel_after: bool) -> (Box<dyn Fix>, Arc<AtomicUsize>) {
        let runs = Arc::new(AtomicUsize::new(0));
        let f = Step {
            runs: Arc::clone(&runs),
            ok,
            verified: true,
            cancel_after,
        };
        (Box::new(f), runs)
    }

    #[test]
    fn runs_items_in_order_and_names_each_in_actions_and_message() {
        let (a, ra) = step(true, false);
        let (b, rb) = step(true, false);
        let batch = BatchFix::new(
            "Cài 2 mục".into(),
            "cài",
            vec![("A".into(), a), ("B".into(), b)],
        );
        assert_eq!(batch.actions(), vec!["A: làm", "B: làm"]);
        let mut lines = Vec::new();
        let r = batch
            .execute(&mut |l| lines.push(l.to_string()), &CancelToken::new())
            .unwrap();
        assert_eq!(r.outcome, FixOutcome::Succeeded);
        assert_eq!(r.message, "Đã cài 2 mục. A: ổn; B: ổn");
        assert_eq!(
            (ra.load(Ordering::SeqCst), rb.load(Ordering::SeqCst)),
            (1, 1)
        );
        assert!(lines.iter().any(|l| l == "Đang cài mục 2/2: B (50%)"));
    }

    #[test]
    fn still_present_is_not_counted_as_removed() {
        let pending = Step {
            runs: Arc::new(AtomicUsize::new(0)),
            ok: true,
            verified: false,
            cancel_after: false,
        };
        let (next, ran) = step(true, false);
        let batch = BatchFix::new(
            "Gỡ".into(),
            "gỡ",
            vec![("A".into(), Box::new(pending)), ("B".into(), next)],
        );
        let result = batch.execute(&mut |_| {}, &CancelToken::new()).unwrap();
        assert_eq!(result.outcome, FixOutcome::Unverified);
        assert!(result.message.contains("Đã gỡ 1 mục"));
        assert!(result.message.contains("A: vẫn còn"));
        assert_eq!(ran.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn one_failed_item_fails_the_batch_but_others_still_run() {
        let (a, _) = step(false, false);
        let (b, rb) = step(true, false);
        let batch = BatchFix::new("Gỡ".into(), "gỡ", vec![("A".into(), a), ("B".into(), b)]);
        let r = batch.execute(&mut |_| {}, &CancelToken::new()).unwrap();
        assert_eq!(r.outcome, FixOutcome::Failed);
        assert_eq!(rb.load(Ordering::SeqCst), 1);
        assert!(
            r.message.contains("Không gỡ được: A: hỏng"),
            "{}",
            r.message
        );
    }

    #[test]
    fn stop_during_an_item_skips_the_rest() {
        let (a, ra) = step(true, true);
        let (b, rb) = step(true, false);
        let batch = BatchFix::new("Cài".into(), "cài", vec![("A".into(), a), ("B".into(), b)]);
        let r = batch.execute(&mut |_| {}, &CancelToken::new());
        assert_eq!(r.unwrap_err(), Error::Cancelled);
        assert_eq!(ra.load(Ordering::SeqCst), 1);
        assert_eq!(rb.load(Ordering::SeqCst), 0, "mục sau không chạy");
    }
}
