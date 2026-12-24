use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::dto::{AppError, ErrorCode};
use crate::process::CancelToken;

const WAIT_STEP: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SlotKind {
    Download,
    ExportEncode,
    PreviewProxy,
}

#[derive(Debug)]
struct SlotCounter {
    available: Mutex<usize>,
    changed: Condvar,
}

impl SlotCounter {
    fn new(capacity: usize) -> Self {
        Self {
            available: Mutex::new(capacity),
            changed: Condvar::new(),
        }
    }

    fn acquire(self: &Arc<Self>, cancel: &CancelToken) -> Result<SlotPermit, AppError> {
        let mut guard = self.available.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if cancel.is_cancelled() {
                return Err(AppError {
                    code: ErrorCode::JobCancelled,
                    retryable: false,
                    detail_redacted: "cancelled while waiting for slot".into(),
                });
            }
            if *guard > 0 {
                *guard -= 1;
                return Ok(SlotPermit {
                    counter: Arc::clone(self),
                });
            }
            let (next, _) = self
                .changed
                .wait_timeout(guard, WAIT_STEP)
                .unwrap_or_else(|e| e.into_inner());
            guard = next;
        }
    }

    fn release(&self) {
        let mut guard = self.available.lock().unwrap_or_else(|e| e.into_inner());
        *guard += 1;
        self.changed.notify_one();
    }
}

#[derive(Debug)]
pub struct SlotPermit {
    counter: Arc<SlotCounter>,
}

impl Drop for SlotPermit {
    fn drop(&mut self) {
        self.counter.release();
    }
}

#[derive(Debug, Clone)]
pub struct SlotPool {
    download: Arc<SlotCounter>,
    export_encode: Arc<SlotCounter>,
    preview_proxy: Arc<SlotCounter>,
}

impl Default for SlotPool {
    fn default() -> Self {
        Self::new()
    }
}

impl SlotPool {
    pub fn new() -> Self {
        Self {
            download: Arc::new(SlotCounter::new(2)),
            export_encode: Arc::new(SlotCounter::new(1)),
            preview_proxy: Arc::new(SlotCounter::new(1)),
        }
    }

    pub fn acquire(&self, kind: SlotKind, cancel: &CancelToken) -> Result<SlotPermit, AppError> {
        match kind {
            SlotKind::Download => self.download.acquire(cancel),
            SlotKind::ExportEncode => self.export_encode.acquire(cancel),
            SlotKind::PreviewProxy => self.preview_proxy.acquire(cancel),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn enforces_capacities_and_preview_does_not_block_on_encode() {
        let pool = SlotPool::new();
        let cancel = CancelToken::default();
        let _d1 = pool.acquire(SlotKind::Download, &cancel).unwrap();
        let _d2 = pool.acquire(SlotKind::Download, &cancel).unwrap();
        let _enc = pool.acquire(SlotKind::ExportEncode, &cancel).unwrap();
        let _proxy = pool.acquire(SlotKind::PreviewProxy, &cancel).unwrap();

        let waiter_cancel = CancelToken::default();
        let pool_clone = pool.clone();
        let cancel_clone = waiter_cancel.clone();
        let handle = thread::spawn(move || pool_clone.acquire(SlotKind::Download, &cancel_clone));
        thread::sleep(Duration::from_millis(30));
        assert!(!handle.is_finished());
        waiter_cancel.cancel();
        assert_eq!(
            handle.join().unwrap().unwrap_err().code,
            ErrorCode::JobCancelled
        );
    }
}
