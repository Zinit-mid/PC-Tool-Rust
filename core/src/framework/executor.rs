use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use super::restore_point::{RestorePointStatus, RestorePoints};
use super::{CancelToken, Error, Fix, FixOutcome, FixResult, logger};

/// Tùy chọn chạy một cách sửa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixOptions {
    /// Chạy thử: chỉ ghi nhật ký, KHÔNG thay đổi gì. Mặc định bật cho an toàn.
    pub dry_run: bool,
    /// Chế độ an toàn (máy công ty): khóa mọi thao tác sửa.
    pub safe_mode: bool,
    /// Có tạo điểm khôi phục trước khi sửa (nếu cách sửa yêu cầu) không.
    pub create_restore_point: bool,
}

impl Default for FixOptions {
    fn default() -> Self {
        Self {
            dry_run: true,
            safe_mode: false,
            create_restore_point: true,
        }
    }
}

/// Cổng duy nhất để chạy một [`Fix`]. Luồng: Chế độ an toàn → chạy thử →
/// điểm khôi phục → sửa → kiểm tra lại → ghi nhật ký. Mọi quy tắc an toàn nằm ở đây
/// nên từng cách sửa không thể "quên" tuân thủ.
pub struct FixExecutor {
    restore_points: Arc<dyn RestorePoints>,
}

/// Lấy thông báo từ một panic (lỗi bất ngờ trong code cách sửa).
fn panic_message(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "lỗi không rõ".to_string()
    }
}

impl FixExecutor {
    pub fn new(restore_points: Arc<dyn RestorePoints>) -> Self {
        Self { restore_points }
    }

    pub fn run(
        &self,
        fix: &dyn Fix,
        options: FixOptions,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> FixResult {
        self.run_with_restore_notice(fix, options, progress, cancel, || {})
    }

    /// Báo đúng lỗi chặn trước khi chạy. Không suy luận từ nội dung lỗi của trình gỡ.
    pub fn run_with_restore_notice(
        &self,
        fix: &dyn Fix,
        options: FixOptions,
        progress: &mut dyn FnMut(&str),
        cancel: &CancelToken,
        mut on_restore_blocked: impl FnMut(),
    ) -> FixResult {
        let title = fix.title().to_string();
        let say = |text: &str, progress: &mut dyn FnMut(&str)| {
            logger::info(text);
            progress(text);
        };

        // 1. Chế độ an toàn khóa tất cả, kể cả chạy thử.
        if options.safe_mode {
            logger::warn(&format!("Chế độ an toàn đang bật, không chạy: {title}"));
            return FixResult::blocked("Đã khóa vì Chế độ an toàn đang bật.");
        }

        // 2. Chạy thử: KHÔNG gọi execute, chỉ liệt kê việc sẽ làm. Nhờ vậy chạy thử luôn an toàn
        //    dù từng cách sửa được viết thế nào.
        if options.dry_run {
            say(&format!("[CHẠY THỬ] {title}"), progress);
            for action in fix.actions() {
                say(&format!("[CHẠY THỬ] Sẽ làm: {action}"), progress);
            }
            return FixResult::simulated("Chạy thử xong, máy chưa bị thay đổi gì.");
        }

        // 3 + 4. Điểm khôi phục rồi sửa thật. Lỗi bất ngờ (panic) cũng được bắt lại.
        let step = catch_unwind(AssertUnwindSafe(|| -> Result<FixResult, Error> {
            cancel.check()?;
            say(&format!("Bắt đầu: {title}"), progress);

            if fix.requires_restore_point() && options.create_restore_point {
                let rp = self
                    .restore_points
                    .create(&format!("Tool PC: {title}"), cancel)?;
                match rp.status {
                    RestorePointStatus::Created => say("Đã tạo điểm khôi phục Windows.", progress),
                    RestorePointStatus::Skipped => {
                        logger::warn(&format!("Bỏ qua điểm khôi phục: {}", rp.message));
                        progress(&format!("Chưa tạo điểm khôi phục mới: {}", rp.message));
                    }
                    RestorePointStatus::Failed => {
                        if !fix.is_undoable() {
                            logger::error(&format!(
                                "Không tạo được điểm khôi phục, dừng: {}",
                                rp.message
                            ));
                            cancel.check()?;
                            on_restore_blocked();
                            return Ok(FixResult::failed(format!(
                                "Chưa sửa gì cả vì không tạo được điểm khôi phục, mà cách sửa này không hoàn tác được. Chi tiết: {}",
                                rp.message
                            )));
                        }
                        logger::warn(&format!(
                            "Không tạo được điểm khôi phục, vẫn tiếp tục vì cách sửa này hoàn tác được: {}",
                            rp.message
                        ));
                        progress(
                            "Không tạo được điểm khôi phục, nhưng cách sửa này hoàn tác được nên vẫn tiếp tục.",
                        );
                    }
                }
            }

            fix.execute(progress, cancel)
        }));

        let result = match step {
            Ok(Ok(r)) => r,
            Ok(Err(Error::Cancelled)) => {
                logger::warn(&format!("Đã dừng: {title}"));
                return FixResult::cancelled(
                    "Đã dừng theo yêu cầu. Việc đang làm dở có thể chưa xong, hãy quét lại để kiểm tra.",
                );
            }
            Ok(Err(Error::Other(msg))) => {
                logger::error(&format!("Lỗi khi sửa '{title}': {msg}"));
                return FixResult::failed(format!("Không sửa được: {msg}"));
            }
            Err(p) => {
                let msg = panic_message(p.as_ref());
                logger::error(&format!("Lỗi bất ngờ khi sửa '{title}': {msg}"));
                return FixResult::failed(format!("Không sửa được: {msg}"));
            }
        };

        // Bản C# đã kiểm tra trường hợp này: bị dừng hoặc lỗi thì trả nguyên kết quả, không kiểm tra lại.
        if result.outcome != FixOutcome::Succeeded {
            logger::warn(&format!(
                "Kết quả '{title}': {:?} - {}",
                result.outcome, result.message
            ));
            return result;
        }

        // 5. Kiểm tra lại: chỉ khi chắc chắn mới báo "đã hết lỗi".
        match catch_unwind(AssertUnwindSafe(|| fix.verify(cancel))) {
            Ok(Ok(true)) => {
                say(&format!("Đã sửa và kiểm tra lại: {title}"), progress);
                result
            }
            Ok(Ok(false)) => {
                logger::warn(&format!("Sửa xong nhưng kiểm tra lại vẫn còn lỗi: {title}"));
                FixResult::still_present(
                    "Đã chạy xong nhưng kiểm tra lại thấy vấn đề vẫn còn. Bạn thử khởi động lại máy rồi quét lại.",
                )
            }
            Ok(Err(Error::Cancelled)) => FixResult::unverified(
                "Đã sửa nhưng bị dừng trước khi kiểm tra lại, hãy quét lại để chắc chắn.",
            ),
            Ok(Err(Error::Other(msg))) => {
                logger::error(&format!("Không kiểm tra lại được '{title}': {msg}"));
                FixResult::unverified(format!(
                    "Đã sửa nhưng chưa kiểm tra lại được ({msg}). Hãy quét lại để chắc chắn."
                ))
            }
            Err(p) => {
                let msg = panic_message(p.as_ref());
                logger::error(&format!("Không kiểm tra lại được '{title}': {msg}"));
                FixResult::unverified(format!(
                    "Đã sửa nhưng chưa kiểm tra lại được ({msg}). Hãy quét lại để chắc chắn."
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framework::RestorePointResult;
    use crate::framework::test_doubles::{FakeFix, FakeRestorePoints};

    const REAL: FixOptions = FixOptions {
        dry_run: false,
        safe_mode: false,
        create_restore_point: true,
    };

    fn create(rp: FakeRestorePoints) -> (FixExecutor, Arc<FakeRestorePoints>) {
        let rp = Arc::new(rp);
        (FixExecutor::new(rp.clone()), rp)
    }

    fn run(ex: &FixExecutor, fix: &FakeFix, options: FixOptions) -> FixResult {
        ex.run(fix, options, &mut |_| {}, &CancelToken::new())
    }

    #[test]
    fn default_options_are_dry_run_and_safe_mode_off() {
        let o = FixOptions::default();
        assert!(o.dry_run);
        assert!(!o.safe_mode);
        assert!(o.create_restore_point);
    }

    #[test]
    fn dry_run_never_executes_nor_creates_restore_point_and_reports_actions() {
        let (ex, rp) = create(FakeRestorePoints::default());
        let fix = FakeFix {
            requires_restore_point: true,
            ..FakeFix::default()
        };
        let mut lines = Vec::new();

        let r = ex.run(
            &fix,
            FixOptions {
                dry_run: true,
                ..FixOptions::default()
            },
            &mut |s| lines.push(s.to_string()),
            &CancelToken::new(),
        );

        assert_eq!(r.outcome, FixOutcome::Simulated);
        assert_eq!(fix.execute_calls(), 0);
        assert_eq!(fix.verify_calls(), 0);
        assert_eq!(rp.calls(), 0);
        assert!(lines.iter().any(|s| s.contains("Việc 1")));
        assert!(lines.iter().any(|s| s.contains("Việc 2")));
    }

    #[test]
    fn safe_mode_blocks_even_real_run() {
        let (ex, rp) = create(FakeRestorePoints::default());
        let fix = FakeFix {
            requires_restore_point: true,
            ..FakeFix::default()
        };

        let r = run(
            &ex,
            &fix,
            FixOptions {
                safe_mode: true,
                ..REAL
            },
        );

        assert_eq!(r.outcome, FixOutcome::Blocked);
        assert_eq!(fix.execute_calls(), 0);
        assert_eq!(rp.calls(), 0);
    }

    #[test]
    fn safe_mode_blocks_dry_run_too() {
        let (ex, _) = create(FakeRestorePoints::default());
        let fix = FakeFix::default();

        let r = run(
            &ex,
            &fix,
            FixOptions {
                safe_mode: true,
                dry_run: true,
                ..REAL
            },
        );

        assert_eq!(r.outcome, FixOutcome::Blocked);
    }

    #[test]
    fn real_run_success_verifies_and_reports_succeeded() {
        let (ex, rp) = create(FakeRestorePoints::default());
        let fix = FakeFix {
            requires_restore_point: true,
            ..FakeFix::default()
        };

        let r = run(&ex, &fix, REAL);

        assert_eq!(r.outcome, FixOutcome::Succeeded);
        assert_eq!(fix.execute_calls(), 1);
        assert_eq!(fix.verify_calls(), 1);
        assert_eq!(rp.calls(), 1);
        assert!(rp.last_description().unwrap().contains(&fix.title));
    }

    #[test]
    fn real_run_fix_not_requiring_restore_point_does_not_create_one() {
        let (ex, rp) = create(FakeRestorePoints::default());
        let fix = FakeFix {
            requires_restore_point: false,
            ..FakeFix::default()
        };

        run(&ex, &fix, REAL);

        assert_eq!(rp.calls(), 0);
    }

    #[test]
    fn real_run_user_disabled_restore_point_does_not_create_one() {
        let (ex, rp) = create(FakeRestorePoints::default());
        let fix = FakeFix {
            requires_restore_point: true,
            ..FakeFix::default()
        };

        let r = run(
            &ex,
            &fix,
            FixOptions {
                create_restore_point: false,
                ..REAL
            },
        );

        assert_eq!(r.outcome, FixOutcome::Succeeded);
        assert_eq!(rp.calls(), 0);
    }

    #[test]
    fn verify_false_reports_still_present_not_succeeded() {
        let (ex, _) = create(FakeRestorePoints::default());
        let fix = FakeFix {
            on_verify: Box::new(|| Ok(false)),
            ..FakeFix::default()
        };

        let r = run(&ex, &fix, REAL);

        assert_eq!(r.outcome, FixOutcome::StillPresent);
        assert!(!r.is_success());
    }

    #[test]
    fn verify_error_reports_unverified_not_succeeded() {
        let (ex, _) = create(FakeRestorePoints::default());
        let fix = FakeFix {
            on_verify: Box::new(|| Err(Error::other("hỏng"))),
            ..FakeFix::default()
        };

        let r = run(&ex, &fix, REAL);

        assert_eq!(r.outcome, FixOutcome::Unverified);
        assert!(!r.is_success());
    }

    #[test]
    fn verify_panic_reports_unverified() {
        let (ex, _) = create(FakeRestorePoints::default());
        let fix = FakeFix {
            on_verify: Box::new(|| panic!("hỏng nặng")),
            ..FakeFix::default()
        };

        let r = run(&ex, &fix, REAL);

        assert_eq!(r.outcome, FixOutcome::Unverified);
        assert!(r.message.contains("hỏng nặng"));
    }

    #[test]
    fn restore_point_failed_and_fix_not_undoable_aborts_without_executing() {
        let (ex, _) = create(FakeRestorePoints::returning(RestorePointResult::new(
            RestorePointStatus::Failed,
            "Bảo vệ hệ thống đang tắt",
        )));
        let fix = FakeFix {
            requires_restore_point: true,
            is_undoable: false,
            ..FakeFix::default()
        };

        let r = run(&ex, &fix, REAL);

        assert_eq!(r.outcome, FixOutcome::Failed);
        assert_eq!(fix.execute_calls(), 0);
        assert!(r.message.contains("Bảo vệ hệ thống đang tắt"));
    }

    #[test]
    fn restore_point_failed_but_fix_undoable_still_executes() {
        let (ex, _) = create(FakeRestorePoints::returning(RestorePointResult::new(
            RestorePointStatus::Failed,
            "lỗi",
        )));
        let fix = FakeFix {
            requires_restore_point: true,
            is_undoable: true,
            ..FakeFix::default()
        };

        let r = run(&ex, &fix, REAL);

        assert_eq!(r.outcome, FixOutcome::Succeeded);
        assert_eq!(fix.execute_calls(), 1);
    }

    #[test]
    fn restore_point_skipped_still_executes() {
        let (ex, _) = create(FakeRestorePoints::returning(RestorePointResult::new(
            RestorePointStatus::Skipped,
            "đã có điểm trong 24 giờ",
        )));
        let fix = FakeFix {
            requires_restore_point: true,
            is_undoable: false,
            ..FakeFix::default()
        };

        let r = run(&ex, &fix, REAL);

        assert_eq!(r.outcome, FixOutcome::Succeeded);
        assert_eq!(fix.execute_calls(), 1);
    }

    #[test]
    fn execute_error_returns_failed_and_does_not_verify() {
        let (ex, _) = create(FakeRestorePoints::default());
        let fix = FakeFix {
            on_execute: Box::new(|| Err(Error::other("không có quyền"))),
            ..FakeFix::default()
        };

        let r = run(&ex, &fix, REAL);

        assert_eq!(r.outcome, FixOutcome::Failed);
        assert!(r.message.contains("không có quyền"));
        assert_eq!(fix.verify_calls(), 0);
    }

    #[test]
    fn execute_panic_returns_failed_instead_of_crashing() {
        let (ex, _) = create(FakeRestorePoints::default());
        let fix = FakeFix {
            on_execute: Box::new(|| panic!("không có quyền")),
            ..FakeFix::default()
        };

        let r = run(&ex, &fix, REAL);

        assert_eq!(r.outcome, FixOutcome::Failed);
        assert!(r.message.contains("không có quyền"));
        assert_eq!(fix.verify_calls(), 0);
    }

    #[test]
    fn execute_returns_failed_is_returned_as_is_without_verify() {
        let (ex, _) = create(FakeRestorePoints::default());
        let fix = FakeFix {
            on_execute: Box::new(|| Ok(FixResult::failed("dịch vụ không khởi động"))),
            ..FakeFix::default()
        };

        let r = run(&ex, &fix, REAL);

        assert_eq!(r.outcome, FixOutcome::Failed);
        assert_eq!(r.message, "dịch vụ không khởi động");
        assert_eq!(fix.verify_calls(), 0);
    }

    #[test]
    fn execute_cancelled_returns_cancelled() {
        let (ex, _) = create(FakeRestorePoints::default());
        let fix = FakeFix {
            on_execute: Box::new(|| Err(Error::Cancelled)),
            ..FakeFix::default()
        };

        let r = run(&ex, &fix, REAL);

        assert_eq!(r.outcome, FixOutcome::Cancelled);
        assert_eq!(fix.verify_calls(), 0);
    }

    #[test]
    fn already_cancelled_token_does_not_execute() {
        let (ex, rp) = create(FakeRestorePoints::default());
        let fix = FakeFix {
            requires_restore_point: true,
            ..FakeFix::default()
        };
        let cancel = CancelToken::new();
        cancel.cancel();

        let r = ex.run(&fix, REAL, &mut |_| {}, &cancel);

        assert_eq!(r.outcome, FixOutcome::Cancelled);
        assert_eq!(fix.execute_calls(), 0);
        assert_eq!(rp.calls(), 0);
    }

    #[test]
    fn restore_point_cancelled_returns_cancelled_without_executing() {
        let (ex, _) = create(FakeRestorePoints::cancelling());
        let fix = FakeFix {
            requires_restore_point: true,
            ..FakeFix::default()
        };

        let r = run(&ex, &fix, REAL);

        assert_eq!(r.outcome, FixOutcome::Cancelled);
        assert_eq!(fix.execute_calls(), 0);
    }
}
