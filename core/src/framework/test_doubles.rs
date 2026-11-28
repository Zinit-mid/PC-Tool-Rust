//! Đồ giả dùng cho kiểm thử (giống TestDoubles.cs).

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::restore_point::RestorePoints;
use super::*;

type ExecFn = Box<dyn Fn() -> Result<FixResult, Error> + Send + Sync>;
type VerifyFn = Box<dyn Fn() -> Result<bool, Error> + Send + Sync>;

/// Cách sửa giả. Đếm số lần được gọi.
pub struct FakeFix {
    pub title: String,
    pub actions: Vec<String>,
    pub requires_restore_point: bool,
    pub is_undoable: bool,
    pub on_execute: ExecFn,
    pub on_verify: VerifyFn,
    pub execute_calls: AtomicUsize,
    pub verify_calls: AtomicUsize,
}

impl Default for FakeFix {
    fn default() -> Self {
        Self {
            title: "Sửa thử".into(),
            actions: vec!["Việc 1".into(), "Việc 2".into()],
            requires_restore_point: false,
            is_undoable: true,
            on_execute: Box::new(|| Ok(FixResult::succeeded("Xong"))),
            on_verify: Box::new(|| Ok(true)),
            execute_calls: AtomicUsize::new(0),
            verify_calls: AtomicUsize::new(0),
        }
    }
}

impl FakeFix {
    pub fn execute_calls(&self) -> usize {
        self.execute_calls.load(Ordering::SeqCst)
    }
    pub fn verify_calls(&self) -> usize {
        self.verify_calls.load(Ordering::SeqCst)
    }
}

impl Fix for FakeFix {
    fn title(&self) -> &str {
        &self.title
    }
    fn actions(&self) -> Vec<String> {
        self.actions.clone()
    }
    fn requires_restore_point(&self) -> bool {
        self.requires_restore_point
    }
    fn is_undoable(&self) -> bool {
        self.is_undoable
    }
    fn execute(
        &self,
        _progress: &mut dyn FnMut(&str),
        _cancel: &CancelToken,
    ) -> Result<FixResult, Error> {
        self.execute_calls.fetch_add(1, Ordering::SeqCst);
        (self.on_execute)()
    }
    fn verify(&self, _cancel: &CancelToken) -> Result<bool, Error> {
        self.verify_calls.fetch_add(1, Ordering::SeqCst);
        (self.on_verify)()
    }
}

pub struct FakeRestorePoints {
    result: Result<RestorePointResult, Error>,
    calls: AtomicUsize,
    last_description: Mutex<Option<String>>,
}

impl Default for FakeRestorePoints {
    fn default() -> Self {
        Self::returning(RestorePointResult::new(RestorePointStatus::Created, "ok"))
    }
}

impl FakeRestorePoints {
    pub fn returning(r: RestorePointResult) -> Self {
        Self {
            result: Ok(r),
            calls: AtomicUsize::new(0),
            last_description: Mutex::new(None),
        }
    }
    pub fn cancelling() -> Self {
        Self {
            result: Err(Error::Cancelled),
            ..Self::default()
        }
    }
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
    pub fn last_description(&self) -> Option<String> {
        self.last_description.lock().unwrap().clone()
    }
}

impl RestorePoints for FakeRestorePoints {
    fn create(
        &self,
        description: &str,
        _cancel: &CancelToken,
    ) -> Result<RestorePointResult, Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.last_description.lock().unwrap() = Some(description.to_string());
        self.result.clone()
    }
}

type CheckFn = Box<dyn Fn() -> Result<Vec<Finding>, Error> + Send + Sync>;

pub struct FakeCheck {
    id: String,
    name: String,
    run: CheckFn,
}

impl FakeCheck {
    pub fn new(
        id: &str,
        run: impl Fn() -> Result<Vec<Finding>, Error> + Send + Sync + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            name: format!("Kiểm tra {id}"),
            run: Box::new(run),
        }
    }
}

impl Check for FakeCheck {
    fn id(&self) -> &str {
        &self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn run(&self, _cancel: &CancelToken) -> Result<Vec<Finding>, Error> {
        (self.run)()
    }
}

pub fn make_finding(title: &str, severity: Severity) -> Finding {
    Finding::new(format!("test.{title}"), title, "Nguyên nhân thử", severity)
}
