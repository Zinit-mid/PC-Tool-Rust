use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::Error;

/// Cờ dừng dùng chung giữa giao diện (nút "Dừng") và việc đang chạy.
/// Thay cho CancellationToken của C#. Bản sao (clone) cùng trỏ tới một cờ.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Yêu cầu dừng.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Trả về `Err(Error::Cancelled)` nếu đã yêu cầu dừng (giống ThrowIfCancellationRequested).
    pub fn check(&self) -> Result<(), Error> {
        if self.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}
