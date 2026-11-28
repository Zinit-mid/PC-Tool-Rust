use std::panic::{AssertUnwindSafe, catch_unwind};

use super::{CancelToken, Check, Error, Finding, logger};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanProgress {
    pub index: usize,
    pub total: usize,
    pub check_name: String,
}

/// Một phép kiểm tra bị lỗi khi chạy (không làm hỏng cả đợt quét).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckFailure {
    pub check_id: String,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct ScanReport {
    /// Các vấn đề tìm thấy, nặng nhất lên đầu.
    pub findings: Vec<Finding>,
    /// Các phép kiểm tra không chạy được. Giao diện nên báo để người dùng biết kết quả chưa đầy đủ.
    pub failures: Vec<CheckFailure>,
}

/// Chạy lần lượt các phép kiểm tra. Chỉ trả `Err(Error::Cancelled)` khi người dùng dừng;
/// lỗi của từng phép kiểm tra được ghi vào `failures`.
pub fn run_scan(
    checks: &[&dyn Check],
    progress: &mut dyn FnMut(ScanProgress),
    cancel: &CancelToken,
) -> Result<ScanReport, Error> {
    let mut report = ScanReport::default();

    for (i, check) in checks.iter().enumerate() {
        cancel.check()?;
        progress(ScanProgress {
            index: i,
            total: checks.len(),
            check_name: check.name().to_string(),
        });
        logger::info(&format!("Đang kiểm tra: {}", check.name()));

        let message = match catch_unwind(AssertUnwindSafe(|| check.run(cancel))) {
            Ok(Ok(found)) => {
                report.findings.extend(found);
                continue;
            }
            Ok(Err(Error::Cancelled)) if cancel.is_cancelled() => return Err(Error::Cancelled),
            Ok(Err(e)) => e.to_string(),
            Err(_) => "lỗi bất ngờ trong phép kiểm tra".to_string(),
        };
        // Một phép kiểm tra lỗi không được làm hỏng cả đợt quét.
        logger::error(&format!("Kiểm tra '{}' bị lỗi: {message}", check.name()));
        report.failures.push(CheckFailure {
            check_id: check.id().to_string(),
            message,
        });
    }

    // Nặng nhất lên đầu, cùng mức thì theo tên.
    report.findings.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.title.cmp(&b.title))
    });
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framework::Severity;
    use crate::framework::test_doubles::{FakeCheck, make_finding};

    fn scan(checks: &[FakeCheck]) -> Result<ScanReport, Error> {
        let refs: Vec<&dyn Check> = checks.iter().map(|c| c as &dyn Check).collect();
        run_scan(&refs, &mut |_| {}, &CancelToken::new())
    }

    #[test]
    fn findings_are_sorted_most_severe_first() {
        let checks = [
            FakeCheck::new("a", || {
                Ok(vec![
                    make_finding("B nhẹ", Severity::Info),
                    make_finding("A cảnh báo", Severity::Warning),
                ])
            }),
            FakeCheck::new("b", || Ok(vec![make_finding("C nặng", Severity::Critical)])),
        ];

        let report = scan(&checks).unwrap();

        let sev: Vec<Severity> = report.findings.iter().map(|f| f.severity).collect();
        assert_eq!(sev, [Severity::Critical, Severity::Warning, Severity::Info]);
        assert!(report.failures.is_empty());
    }

    #[test]
    fn one_check_failing_does_not_stop_the_others_and_is_recorded() {
        let checks = [
            FakeCheck::new("tot-1", || {
                Ok(vec![make_finding("Vấn đề 1", Severity::Warning)])
            }),
            FakeCheck::new("hong", || Err(Error::other("không đọc được"))),
            FakeCheck::new("tot-2", || {
                Ok(vec![make_finding("Vấn đề 2", Severity::Info)])
            }),
        ];

        let report = scan(&checks).unwrap();

        assert_eq!(report.findings.len(), 2);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].check_id, "hong");
        assert!(report.failures[0].message.contains("không đọc được"));
    }

    #[test]
    fn one_check_panicking_does_not_stop_the_others() {
        let checks = [
            FakeCheck::new("hong", || panic!("bất ngờ")),
            FakeCheck::new("tot", || Ok(vec![make_finding("Vấn đề", Severity::Info)])),
        ];

        let report = scan(&checks).unwrap();

        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.failures[0].check_id, "hong");
    }

    #[test]
    fn cancellation_propagates() {
        let checks = [FakeCheck::new("a", || Ok(vec![]))];
        let refs: Vec<&dyn Check> = checks.iter().map(|c| c as &dyn Check).collect();
        let cancel = CancelToken::new();
        cancel.cancel();

        assert!(matches!(
            run_scan(&refs, &mut |_| {}, &cancel),
            Err(Error::Cancelled)
        ));
    }

    #[test]
    fn check_saying_cancelled_without_user_cancel_is_recorded_as_failure() {
        let checks = [FakeCheck::new("a", || Err(Error::Cancelled))];

        let report = scan(&checks).unwrap();

        assert_eq!(report.failures.len(), 1);
    }

    #[test]
    fn progress_is_reported_for_every_check_in_order() {
        let checks = [
            FakeCheck::new("a", || Ok(vec![])),
            FakeCheck::new("b", || Ok(vec![])),
        ];
        let refs: Vec<&dyn Check> = checks.iter().map(|c| c as &dyn Check).collect();
        let mut items = Vec::new();

        run_scan(&refs, &mut |p| items.push(p), &CancelToken::new()).unwrap();

        assert_eq!(items.len(), 2);
        assert_eq!(items.iter().map(|p| p.index).collect::<Vec<_>>(), [0, 1]);
        assert!(items.iter().all(|p| p.total == 2));
    }

    #[test]
    fn no_checks_returns_empty_report() {
        let report = scan(&[]).unwrap();
        assert!(report.findings.is_empty());
        assert!(report.failures.is_empty());
    }
}
