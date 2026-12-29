//! Fetches the source of the next clip of a job while the current one is processed. Exactly one
//! step ahead, and never next to another download of the same job.

use std::fs;
use std::path::PathBuf;
use std::thread;

use crate::dto::{AppError, Cut, ErrorCode, ExportFormat};
use crate::engine::ytdlp::Pick;
use crate::jobs::workspace::check_disk_space;
use crate::jobs::{ItemContext, SlotKind};
use crate::media_pipeline::{QuickExportParams, acquire_source_for_cut, check_params, export_pick};
use crate::storage::cache::{CacheLease, CacheStore};

/// The file that a clip is cut from, with the lease that keeps it in the cache.
type Fetched = (PathBuf, Option<CacheLease>);

/// What decides which file a clip needs.
type Need = (String, Option<(u64, u64)>, Cut, Pick);

fn need(params: &QuickExportParams) -> Need {
    let key = params.source.source_key.clone();
    (key, params.range, params.cut, export_pick(params))
}

/// Carried from clip to clip of one job.
#[derive(Debug, Default)]
pub struct LookAhead {
    fetched: Option<(Need, Fetched)>,
    is_rate_limited: bool,
}

impl LookAhead {
    /// The file that was fetched for this clip. It is used even if it is too large for the cache,
    /// so that nothing is downloaded twice.
    pub(crate) fn take(&mut self, params: &QuickExportParams) -> Option<Fetched> {
        let (needed, fetched) = self.fetched.take()?;
        (needed == need(params)).then_some(fetched)
    }

    /// After a rate limit nothing is asked of the platform before its turn.
    pub(crate) fn note(&mut self, error: &AppError) {
        self.is_rate_limited |= error.code == ErrorCode::SourceRateLimited;
    }

    fn is_wanted(&self, current: &QuickExportParams, next: &QuickExportParams) -> bool {
        !self.is_rate_limited
            && next.format == ExportFormat::Video
            && !next.source.login_required
            && need(next) != need(current)
            && check_params(next).is_ok()
    }

    /// Runs `process` and meanwhile fetches what `next` needs. Both have ended on return. A failed
    /// fetch is dropped: the clip is fetched as usual when its turn comes.
    pub(crate) fn run_beside<T>(
        &mut self,
        ctx: &mut ItemContext<'_>,
        cache: &CacheStore,
        current: &QuickExportParams,
        next: Option<&QuickExportParams>,
        process: impl FnOnce(&mut ItemContext<'_>) -> T,
    ) -> T {
        let Some(next) = next.filter(|next| {
            self.is_wanted(current, next)
                && check_disk_space(ctx.workspace_dir(), None, None).is_ok()
        }) else {
            return process(ctx);
        };
        let dir = ctx
            .workspace_dir()
            .join(format!("ahead_{:04}", ctx.item_index()));
        let mut ahead = ctx.ahead(dir.clone());
        thread::scope(|scope| {
            let worker = scope.spawn(move || fetch(&mut ahead, cache, next));
            let result = process(ctx);
            match worker.join() {
                Ok(Ok(fetched)) => self.fetched = Some((need(next), fetched)),
                Ok(Err(error)) => {
                    tracing::warn!(code = ?error.code, "could not fetch the next clip early");
                    self.note(&error);
                    let _ = fs::remove_dir_all(&dir);
                }
                Err(_) => tracing::warn!("fetching the next clip early stopped unexpectedly"),
            }
            result
        })
    }
}

fn fetch(
    ctx: &mut ItemContext<'_>,
    cache: &CacheStore,
    params: &QuickExportParams,
) -> Result<Fetched, AppError> {
    // A cached file is checked by a tool that starts in this folder.
    fs::create_dir_all(ctx.workspace_dir()).map_err(|_| AppError {
        code: ErrorCode::OutputWriteFailed,
        retryable: true,
        detail_redacted: "failed to prepare download workspace".into(),
    })?;
    let _net_permit = ctx.acquire_slot(SlotKind::Download)?;
    acquire_source_for_cut(
        ctx,
        cache,
        &params.source,
        params.range,
        params.cut,
        export_pick(params),
        None,
        &params.tools,
        &params.paths,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::Quality;
    use crate::media_pipeline::tests::{long_source, offline_tools};
    use crate::storage::StoragePaths;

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
