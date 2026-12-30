//! Fetches sources of a job before their turn: the next one while a clip is processed, and two at
//! once if none of those downloads asks the platform.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use crate::dto::{AppError, Cut, ErrorCode, ExportFormat, JobState, PreviewTier};
use crate::engine::ytdlp::Pick;
use crate::jobs::workspace::check_disk_space;
use crate::jobs::{FetchGate, FetchTurn, ItemContext, SlotKind, SlotPermit};
use crate::media_pipeline::{
    QuickExportParams, SourceDescriptor, ToolRuntime, acquire_source_for_cut, check_params,
    export_pick,
};
use crate::process::CancelToken;
use crate::storage::StoragePaths;
use crate::storage::cache::{CacheLease, CacheStore};

const WAIT_STEP: Duration = Duration::from_millis(10);
/// The clips after the current one whose sources are fetched early, if they are saved one by one.
pub(crate) const CLIPS_AHEAD: usize = 2;
const HELPER_FOLDERS: [&str; 2] = ["ahead_a", "ahead_b"];

/// The file that a clip is cut from, with the lease that keeps it in the cache.
pub(crate) type Fetched = (PathBuf, Option<CacheLease>);

/// What decides which file a download delivers.
type Need = (String, Option<((u64, u64), Cut)>, Pick);

/// One download of a source, owned so that a helper thread can run it.
#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub source: SourceDescriptor,
    pub range: Option<(u64, u64)>,
    pub cut: Cut,
    pub pick: Pick,
    pub cookie_file: Option<PathBuf>,
    pub tools: ToolRuntime,
    pub paths: StoragePaths,
}

impl Request {
    pub(crate) fn of(params: &QuickExportParams) -> Self {
        Self {
            source: params.source.clone(),
            range: params.range,
            cut: params.cut,
            pick: export_pick(params),
            cookie_file: params.cookie_file.clone(),
            tools: params.tools.clone(),
            paths: params.paths.clone(),
        }
    }

    fn need(&self) -> Need {
        let is_whole = self.source.login_required || self.source.preview_tier == PreviewTier::S;
        let section = self
            .range
            .filter(|_| !is_whole)
            .map(|range| (range, self.cut));
        (self.source.source_key.clone(), section, self.pick)
    }

    pub(crate) fn is_same_file(&self, other: &Self) -> bool {
        self.need() == other.need()
    }

    /// Whether it can run beside another download: it then asks nothing of the platform.
    fn may_share(&self) -> bool {
        !self.source.login_required && self.source.saved_lookup.is_fresh()
    }

    fn run(&self, ctx: &mut ItemContext<'_>, cache: &CacheStore) -> Result<Fetched, AppError> {
        acquire_source_for_cut(
            ctx,
            cache,
            &self.source,
            self.range,
            self.cut,
            self.pick,
            self.cookie_file.as_deref(),
            &self.tools,
            &self.paths,
        )
    }
}

/// How far ahead of the current clip a job fetches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ahead {
    /// Clips saved one by one: the next two, or only the next one, while this one is processed,
    /// if its download asks the platform.
    Clips,
    /// A joined video needs everything: all of it, two at a time, or nothing early.
    Joined,
}

/// The downloads that the helpers may start, in order, each with whether it could share when it
/// was offered. `None` in `later` is a clip for which nothing is fetched early.
fn wanted(later: &[Option<Request>], ahead: Ahead, has_file: bool) -> Vec<(Request, bool)> {
    let is_one_step = ahead == Ahead::Clips && has_file;
    later
        .iter()
        .map(|next| next.as_ref().map(|next| (next, next.may_share())))
        .enumerate()
        .take_while(|&(steps, next)| {
            next.is_none_or(|(_, may_share)| may_share || (is_one_step && steps == 0))
        })
        .filter_map(|(_, next)| next.map(|(next, may_share)| (next.clone(), may_share)))
        .collect()
}

#[derive(Debug, Clone)]
enum Stored {
    Coming,
    Here(Arc<Fetched>),
    /// Not tried again early: the clip is fetched as usual when its turn comes.
    Failed,
}

#[derive(Debug, Default)]
struct Stock {
    files: Vec<(Need, Stored)>,
    wanted: Vec<(Request, bool)>,
    is_rate_limited: bool,
    is_closed: bool,
}

impl Stock {
    fn get(&self, need: &Need) -> Option<&Stored> {
        let file = self.files.iter().find(|(other, _)| other == need);
        file.map(|(_, stored)| stored)
    }

    fn put(&mut self, need: Need, stored: Stored) {
        self.remove(&need);
        self.files.push((need, stored));
    }

    fn remove(&mut self, need: &Need) {
        self.files.retain(|(other, _)| other != need);
    }
}

#[derive(Debug, Default)]
struct Shelf {
    stock: Mutex<Stock>,
    changed: Condvar,
}

impl Shelf {
    fn stock(&self) -> MutexGuard<'_, Stock> {
        self.stock.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait(&self, stock: MutexGuard<'_, Stock>) {
        drop(self.changed.wait_timeout(stock, WAIT_STEP));
    }

    fn put(&self, need: Need, stored: Stored) {
        self.stock().put(need, stored);
        self.changed.notify_all();
    }
}

/// Carried from clip to clip of one job.
#[derive(Debug, Default)]
pub struct LookAhead {
    shelf: Arc<Shelf>,
    gate: Arc<FetchGate>,
    has_helpers: bool,
}

impl Drop for LookAhead {
    fn drop(&mut self) {
        self.shelf.stock().is_closed = true;
        self.shelf.changed.notify_all();
    }
}

/// After a rate limit nothing is asked of the platform before its turn.
fn note(shelf: &Shelf, gate: &FetchGate, error: &AppError) {
    if error.code == ErrorCode::SourceRateLimited {
        let mut stock = shelf.stock();
        stock.is_rate_limited = true;
        stock.wanted.clear();
        gate.stop_sharing();
    }
}

impl LookAhead {
    pub(crate) fn note(&mut self, error: &AppError) {
        note(&self.shelf, &self.gate, error);
    }

    pub(crate) fn is_wanted(&self, current: &QuickExportParams, next: &QuickExportParams) -> bool {
        !self.shelf.stock().is_rate_limited
            && next.format == ExportFormat::Video
            && !next.source.login_required
            && !Request::of(next).is_same_file(&Request::of(current))
            && check_params(next).is_ok()
    }

    /// For work that fetches by its own rules: no other download of the job runs until the turn
    /// is dropped.
    pub(crate) fn hold_back(&mut self, ctx: &ItemContext<'_>) -> Result<FetchTurn, AppError> {
        self.shelf.stock().wanted.clear();
        self.gate.enter(false, ctx.cancel_token())
    }

    /// The file of `request`, whether a helper has fetched it or it is fetched now. `later` has,
    /// for each clip that follows, what may be fetched early meanwhile. A file that a later clip
    /// needs too is kept for it.
    pub(crate) fn fetch(
        &mut self,
        ctx: &mut ItemContext<'_>,
        cache: &CacheStore,
        request: &Request,
        later: &[Option<Request>],
        ahead: Ahead,
        is_needed_again: bool,
    ) -> Result<Arc<Fetched>, AppError> {
        let need = request.need();
        let mut has_waited = false;
        let found = loop {
            ctx.check_cancelled()?;
            let mut stock = self.shelf.stock();
            match stock.get(&need).cloned() {
                Some(Stored::Here(file)) => break Some(file),
                Some(Stored::Coming) => {
                    drop(stock);
                    if !has_waited {
                        has_waited = true;
                        ctx.report_progress(JobState::Fetching, None, None, None);
                        self.offer(ctx, cache, wanted(later, ahead, false));
                    }
                    self.shelf.wait(self.shelf.stock());
                }
                Some(Stored::Failed) | None => {
                    stock.put(need.clone(), Stored::Coming);
                    // Nothing else starts before this download has its slot.
                    stock.wanted.clear();
                    break None;
                }
            }
        };

        let file = match found {
            Some(file) => file,
            None => {
                let result = self.own_turn(ctx, request.may_share()).and_then(|permit| {
                    self.offer(ctx, cache, wanted(later, ahead, false));
                    let result = request.run(ctx, cache);
                    drop(permit);
                    result
                });
                ctx.set_fetch_turn(None);
                match result {
                    Ok(file) => {
                        let file = Arc::new(file);
                        self.shelf
                            .put(need.clone(), Stored::Here(Arc::clone(&file)));
                        file
                    }
                    Err(error) => {
                        self.shelf.stock().remove(&need);
                        self.note(&error);
                        return Err(error);
                    }
                }
            }
        };
        if !is_needed_again {
            self.shelf.stock().remove(&need);
        }
        self.offer(ctx, cache, wanted(later, ahead, true));
        Ok(file)
    }

    /// A download slot for the clip itself. It waits in line only while it would be the only
    /// download of the job: a second one takes a slot that nobody else wants.
    fn own_turn(&self, ctx: &mut ItemContext<'_>, may_share: bool) -> Result<SlotPermit, AppError> {
        loop {
            ctx.check_cancelled()?;
            if self.gate.is_idle() {
                let permit = ctx.acquire_slot(SlotKind::Download)?;
                if let Some(turn) = self.gate.try_enter(may_share) {
                    ctx.set_fetch_turn(Some(turn));
                    return Ok(permit);
                }
            } else if let Some(turn) = self.gate.try_enter(may_share)
                && let Some(permit) = ctx.try_acquire_slot(SlotKind::Download)
            {
                ctx.set_fetch_turn(Some(turn));
                return Ok(permit);
            }
            thread::sleep(WAIT_STEP);
        }
    }

    fn offer(&mut self, ctx: &ItemContext<'_>, cache: &CacheStore, wanted: Vec<(Request, bool)>) {
        let has_work = {
            let mut stock = self.shelf.stock();
            stock.wanted = if stock.is_rate_limited {
                Vec::new()
            } else {
                wanted
            };
            !stock.wanted.is_empty()
        };
        self.shelf.changed.notify_all();
        if !has_work || self.has_helpers {
            return;
        }
        for folder in HELPER_FOLDERS {
            let cache = cache.clone();
            let (shelf, gate) = (Arc::clone(&self.shelf), Arc::clone(&self.gate));
            let job = ctx.cancel_token().clone();
            self.has_helpers |= ctx.start_helper(
                folder,
                Box::new(move |helper| help(helper, &cache, &shelf, &gate, &job)),
            );
        }
    }
}

/// Marks a download that did not deliver, however it ended, so that nobody waits for it.
struct Claim<'a> {
    shelf: &'a Shelf,
    need: Option<Need>,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if let Some(need) = self.need.take() {
            self.shelf.put(need, Stored::Failed);
        }
    }
}

/// The first wanted download that nobody has started, if the job and the slots have room for it.
fn claim(
    ctx: &ItemContext<'_>,
    stock: &mut Stock,
    gate: &Arc<FetchGate>,
) -> Option<(Request, FetchTurn, SlotPermit)> {
    let mut open = stock
        .wanted
        .iter()
        .filter(|(request, _)| stock.get(&request.need()).is_none());
    let (request, may_share) = open.find_map(|(request, was_shared)| {
        let may_share = request.may_share();
        // Offered to run beside others, and by now it would ask the platform: not early.
        (may_share || !was_shared).then(|| (request.clone(), may_share))
    })?;
    let turn = gate.try_enter(may_share)?;
    let permit = ctx.try_acquire_slot(SlotKind::Download)?;
    stock.put(request.need(), Stored::Coming);
    Some((request, turn, permit))
}

/// Fetches what is wanted until the job is over. A failed fetch is dropped.
fn help(
    ctx: &mut ItemContext<'_>,
    cache: &CacheStore,
    shelf: &Shelf,
    gate: &Arc<FetchGate>,
    job: &CancelToken,
) {
    let mut fetches = 0u32;
    while !job.is_cancelled() && !ctx.cancel_token().is_cancelled() {
        let mut stock = shelf.stock();
        if stock.is_closed {
            break;
        }
        let Some((request, turn, permit)) = claim(ctx, &mut stock, gate) else {
            shelf.wait(stock);
            continue;
        };
        drop(stock);

        let mut claimed = Claim {
            shelf,
            need: Some(request.need()),
        };
        fetches += 1;
        let dir = ctx.workspace_dir().join(format!("{fetches:04}"));
        let mut own = ctx.ahead(dir.clone());
        own.set_fetch_turn(Some(turn));
        // A cached file is checked by a tool that starts in this folder.
        let result = fs::create_dir_all(&dir)
            .map_err(|_| AppError {
                code: ErrorCode::OutputWriteFailed,
                retryable: true,
                detail_redacted: "failed to prepare download workspace".into(),
            })
            .and_then(|()| check_disk_space(&dir, None, None))
            .and_then(|_| request.run(&mut own, cache));
        drop(permit);
        match result {
            Ok(file) => {
                if let Some(need) = claimed.need.take() {
                    shelf.put(need, Stored::Here(Arc::new(file)));
                }
            }
            Err(error) => {
                tracing::warn!(code = ?error.code, "could not fetch a source early");
                note(shelf, gate, &error);
                let _ = fs::remove_dir_all(&dir);
            }
        }
    }
    // The job is over: leases of files that nobody took are given back.
    shelf.stock().files.clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::Quality;
    use crate::media_pipeline::tests::{long_source, offline_tools};
    use crate::time::{Fade, Speed};

    #[test]
    fn only_a_public_video_clip_with_its_own_section_is_fetched_early() {
        let root = std::env::temp_dir().join("ask2clip_look_ahead");
        let current = QuickExportParams {
            source: long_source(),
            range: Some((1_000, 2_000)),
            at_ms: None,
            cut: Cut::Precise,
            quality: Quality::Original,
            format: ExportFormat::Video,
            target_size: None,
            crop: None,
            speed: Speed::NORMAL,
            fade: Fade::NONE,
            normalize_loudness: false,
            cookie_file: None,
            output_dir: root.clone(),
            output_name: "clip.mp4".into(),
            tools: offline_tools(),
            paths: StoragePaths::under_root(&root),
        };
        let mut next = current.clone();
        next.range = Some((60_000, 61_000));
        let mut ahead = LookAhead::default();
        assert!(ahead.is_wanted(&current, &next));
        assert!(!ahead.is_wanted(&current, &current));

        let mut private = next.clone();
        private.source.login_required = true;
        assert!(!ahead.is_wanted(&current, &private));
        let mut invalid = next.clone();
        invalid.range = Some((60_000, 60_000));
        assert!(!ahead.is_wanted(&current, &invalid));

        ahead.note(&AppError {
            code: ErrorCode::SourceRateLimited,
            retryable: true,
            detail_redacted: "limit".into(),
        });
        assert!(!ahead.is_wanted(&current, &next));
    }
}
