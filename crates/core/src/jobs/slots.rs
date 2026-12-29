use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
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
    queue: Mutex<Queue>,
    changed: Condvar,
}

/// Slots go to those who wait in the order in which they came.
#[derive(Debug)]
struct Queue {
    available: usize,
    waiting: VecDeque<u64>,
    next_ticket: u64,
}

impl SlotCounter {
    fn new(capacity: usize) -> Self {
        Self {
            queue: Mutex::new(Queue {
                available: capacity,
                waiting: VecDeque::new(),
                next_ticket: 0,
            }),
            changed: Condvar::new(),
        }
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn acquire(self: &Arc<Self>, cancel: &CancelToken) -> Result<SlotPermit, AppError> {
        let mut queue = self.queue();
        let ticket = queue.next_ticket;
        queue.next_ticket += 1;
        queue.waiting.push_back(ticket);
        loop {
            if cancel.is_cancelled() {
                queue.waiting.retain(|&other| other != ticket);
                self.changed.notify_all();
                return Err(AppError {
                    code: ErrorCode::JobCancelled,
                    retryable: false,
                    detail_redacted: "cancelled while waiting for slot".into(),
                });
            }
            if queue.available > 0 && queue.waiting.front() == Some(&ticket) {
                queue.waiting.pop_front();
                queue.available -= 1;
                // There may be a slot for the next one too.
                self.changed.notify_all();
                return Ok(SlotPermit {
                    counter: Arc::clone(self),
                });
            }
            let (next, _) = self
                .changed
                .wait_timeout(queue, WAIT_STEP)
                .unwrap_or_else(|e| e.into_inner());
            queue = next;
        }
    }

    /// A slot that is free and that nobody waits for.
    fn try_acquire(self: &Arc<Self>) -> Option<SlotPermit> {
        let mut queue = self.queue();
        if queue.available == 0 || !queue.waiting.is_empty() {
            return None;
        }
        queue.available -= 1;
        Some(SlotPermit {
            counter: Arc::clone(self),
        })
    }

    fn release(&self) {
        self.queue().available += 1;
        self.changed.notify_all();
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
        self.counter(kind).acquire(cancel)
    }

    /// For work that can do without: it never takes a slot that somebody waits for.
    pub fn try_acquire(&self, kind: SlotKind) -> Option<SlotPermit> {
        self.counter(kind).try_acquire()
    }

    fn counter(&self, kind: SlotKind) -> &Arc<SlotCounter> {
        match kind {
            SlotKind::Download => &self.download,
            SlotKind::ExportEncode => &self.export_encode,
            SlotKind::PreviewProxy => &self.preview_proxy,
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

    fn until_waiting(counter: &SlotCounter, count: usize) {
        while counter.queue().waiting.len() != count {
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn waiting_threads_get_a_slot_in_the_order_in_which_they_came() {
        let pool = SlotPool::new();
        let cancel = CancelToken::default();
        let first = pool.acquire(SlotKind::Download, &cancel).unwrap();
        let _second = pool.acquire(SlotKind::Download, &cancel).unwrap();
        let (got, order) = std::sync::mpsc::channel();
        let waiters: Vec<_> = (0..3)
            .map(|number| {
                let (pool_clone, got) = (pool.clone(), got.clone());
                let waiter = thread::spawn(move || {
                    let cancel = CancelToken::default();
                    let _permit = pool_clone.acquire(SlotKind::Download, &cancel).unwrap();
                    got.send(number).unwrap();
                });
                until_waiting(&pool.download, number + 1);
                waiter
            })
            .collect();
        drop(first);
        for waiter in waiters {
            waiter.join().unwrap();
        }
        assert_eq!(order.try_iter().collect::<Vec<_>>(), [0, 1, 2]);
    }

    #[test]
    fn a_slot_is_not_taken_in_front_of_a_waiting_thread() {
        let pool = SlotPool::new();
        let first = pool.try_acquire(SlotKind::Download).unwrap();
        drop(first);
        // Free, and somebody is in the queue for it.
        pool.download.queue().waiting.push_back(u64::MAX);
        assert!(pool.try_acquire(SlotKind::Download).is_none());
        pool.download.queue().waiting.clear();

        let _first = pool.try_acquire(SlotKind::Download).unwrap();
        let _second = pool.try_acquire(SlotKind::Download).unwrap();
        assert!(pool.try_acquire(SlotKind::Download).is_none());
        let waiter_cancel = CancelToken::default();
        waiter_cancel.cancel();
        assert!(pool.acquire(SlotKind::Download, &waiter_cancel).is_err());
        assert!(pool.download.queue().waiting.is_empty());
    }
}
