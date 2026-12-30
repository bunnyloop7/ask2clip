//! Which downloads of one job may run at the same time. The slots limit how many run at all.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use crate::dto::{AppError, ErrorCode};
use crate::process::CancelToken;

const WAIT_STEP: Duration = Duration::from_millis(10);
const MOST_AT_ONCE: usize = 2;

#[derive(Debug, Default)]
pub struct FetchGate {
    state: Mutex<Running>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct Running {
    all: usize,
    /// Those that have to be the only one, because they ask the platform.
    alone: usize,
    /// An address was refused: one at a time from then on.
    is_refused: bool,
    /// Downloads that wait to be the only one. Nothing new starts meanwhile: what starts may wait
    /// for a slot, and the one that waits here holds a slot.
    waiting_alone: usize,
}

/// A download that counts as running until this is dropped.
#[derive(Debug)]
pub struct FetchTurn {
    gate: Arc<FetchGate>,
    may_share: bool,
}

impl Drop for FetchTurn {
    fn drop(&mut self) {
        let mut state = self.gate.state();
        state.all -= 1;
        state.alone -= usize::from(!self.may_share);
        self.gate.changed.notify_all();
    }
}

fn cancelled() -> AppError {
    AppError {
        code: ErrorCode::JobCancelled,
        retryable: false,
        detail_redacted: "cancelled while waiting to download".into(),
    }
}

impl FetchGate {
    fn state(&self) -> MutexGuard<'_, Running> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait<'a>(&self, state: MutexGuard<'a, Running>) -> MutexGuard<'a, Running> {
        let waited = self.changed.wait_timeout(state, WAIT_STEP);
        waited.unwrap_or_else(|e| e.into_inner()).0
    }

    fn admit(self: &Arc<Self>, state: &mut Running, may_share: bool) -> Option<FetchTurn> {
        let is_beside =
            may_share && !state.is_refused && state.alone == 0 && state.all < MOST_AT_ONCE;
        let is_free = state.waiting_alone == 0 && (state.all == 0 || is_beside);
        is_free.then(|| {
            state.all += 1;
            state.alone += usize::from(!may_share);
            FetchTurn {
                gate: Arc::clone(self),
                may_share,
            }
        })
    }

    pub fn is_idle(&self) -> bool {
        let state = self.state();
        state.all == 0 && state.waiting_alone == 0
    }

    /// One download at a time from now on.
    pub fn stop_sharing(&self) {
        self.state().is_refused = true;
    }

    /// `may_share` says that the download can run beside another one.
    pub fn try_enter(self: &Arc<Self>, may_share: bool) -> Option<FetchTurn> {
        self.admit(&mut self.state(), may_share)
    }

    pub fn enter(
        self: &Arc<Self>,
        may_share: bool,
        cancel: &CancelToken,
    ) -> Result<FetchTurn, AppError> {
        let mut state = self.state();
        loop {
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            if let Some(turn) = self.admit(&mut state, may_share) {
                return Ok(turn);
            }
            state = self.wait(state);
        }
    }
}

impl FetchTurn {
    /// For a download whose address was refused, before it asks for a new one: returns once no
    /// other download of the job runs, so that this never happens twice at once.
    pub fn go_alone(&self, cancel: &CancelToken) -> Result<(), AppError> {
        let gate = &self.gate;
        let mut state = gate.state();
        state.is_refused = true;
        // Not counted while it waits, or two that wait would wait for each other.
        state.all -= 1;
        state.waiting_alone += 1;
        gate.changed.notify_all();
        while state.all > 0 && !cancel.is_cancelled() {
            state = gate.wait(state);
        }
        state.waiting_alone -= 1;
        state.all += 1;
        if cancel.is_cancelled() {
            Err(cancelled())
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_run_at_once_only_if_both_may_share() {
        let gate = Arc::new(FetchGate::default());
        let first = gate.try_enter(true).unwrap();
        let _second = gate.try_enter(true).unwrap();
        assert!(gate.try_enter(true).is_none());
        drop(first);
        assert!(gate.try_enter(false).is_none());

        let gate = Arc::new(FetchGate::default());
        let first = gate.try_enter(false).unwrap();
        assert!(gate.try_enter(true).is_none());
        drop(first);
        assert!(gate.try_enter(true).is_some());
    }

    #[test]
    fn a_refused_address_is_renewed_alone_and_ends_the_sharing() {
        let gate = Arc::new(FetchGate::default());
        let cancel = CancelToken::default();
        let first = gate.try_enter(true).unwrap();
        let second = gate.try_enter(true).unwrap();
        let (renewed, order) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            for turn in [first, second] {
                let (cancel, renewed) = (&cancel, renewed.clone());
                scope.spawn(move || {
                    turn.go_alone(cancel).unwrap();
                    renewed.send("in").unwrap();
                    std::thread::sleep(Duration::from_millis(30));
                    renewed.send("out").unwrap();
                    drop(turn);
                });
            }
        });
        assert_eq!(
            order.try_iter().collect::<Vec<_>>(),
            ["in", "out", "in", "out"]
        );
        let _only = gate.try_enter(true).unwrap();
        assert!(gate.try_enter(true).is_none());
    }

    #[test]
    fn nothing_starts_in_front_of_a_download_that_waits_to_be_alone() {
        let gate = Arc::new(FetchGate::default());
        let cancel = CancelToken::default();
        let first = gate.try_enter(true).unwrap();
        let second = gate.try_enter(true).unwrap();
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| first.go_alone(&cancel));
            while gate.state().waiting_alone == 0 && !waiter.is_finished() {
                std::thread::sleep(Duration::from_millis(1));
            }
            drop(second);
            assert!(gate.try_enter(false).is_none());
            waiter.join().unwrap().unwrap();
        });
    }
}
