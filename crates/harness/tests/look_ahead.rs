use std::env::consts::{EXE_EXTENSION, EXE_SUFFIX};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use ask2clip_core::dto::{
    Cut, DurationPrecision, ExportFormat, JobItemState, JobKind, JobState, JobSummary, Platform,
    PreviewTier, Quality,
};
use ask2clip_core::engine::ffmpeg::Encoder;
use ask2clip_core::jobs::{JobEngine, JobRequest, JobSnapshot, JobSnapshotItem};
use ask2clip_core::look_ahead::LookAhead;
use ask2clip_core::media_pipeline::{
    QuickExportParams, SavedLookup, SourceDescriptor, ToolRuntime, run_queued_export,
};
use ask2clip_core::storage::StoragePaths;
use ask2clip_core::storage::cache::CacheStore;
use ask2clip_core::storage::log::{LogRing, RedactionConfig};

const HARNESS: &str = env!("CARGO_BIN_EXE_ask2clip-harness");
const THREE_CLIPS: [(u64, u64); 3] = [(5_000, 6_500), (15_000, 16_500), (25_000, 26_500)];

fn find_tool(name: &str) -> PathBuf {
    let paths = std::env::var_os("PATH").unwrap();
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name).with_extension(EXE_EXTENSION))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("{name} not found on PATH"))
}

/// A job that exports clips of one video through a fake downloader.
struct Board {
    root: PathBuf,
    output: PathBuf,
    log: PathBuf,
    engine: JobEngine,
    paths: StoragePaths,
    job_id: String,
    clips: Vec<QuickExportParams>,
}

impl Board {
    fn new(
        name: &str,
        ranges: &[(u64, u64)],
        delay_ms: &[(u32, u64)],
        errors: &[(u32, &str)],
    ) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ahead-{name}"));
        let _ = fs::remove_dir_all(&root);
        let output = root.join("output");
        fs::create_dir_all(&output).unwrap();
        let ffmpeg = find_tool("ffmpeg");
        let video = root.join("video.mp4");
        let status = Command::new(&ffmpeg)
            .args(["-v", "error", "-y"])
            .args([
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=640x360:rate=30:duration=40",
            ])
            .args(["-f", "lavfi", "-i", "sine=sample_rate=48000:duration=40"])
            .args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ])
            .args(["-g", "30", "-c:a", "aac"])
            .arg(&video)
            .status()
            .unwrap();
        assert!(status.success());

        let yt_dlp = root.join(format!("yt-dlp{EXE_SUFFIX}"));
        fs::copy(HARNESS, &yt_dlp).unwrap();
        let log = root.join("calls.log");
        let by_call = |list: Vec<(u32, serde_json::Value)>| {
            serde_json::Value::Object(list.into_iter().map(|(n, v)| (n.to_string(), v)).collect())
        };
        let spec = serde_json::json!({ "download": {
            "source": video,
            "log": log,
            "watched": output,
            "delay_ms": by_call(delay_ms.iter().map(|&(n, ms)| (n, ms.into())).collect()),
            "errors": by_call(errors.iter().map(|&(n, text)| (n, text.into())).collect()),
        }});
        fs::write(root.join("yt-dlp.fake.json"), spec.to_string()).unwrap();

        let paths = StoragePaths::under_root(&root);
        let tools = ToolRuntime {
            yt_dlp,
            ffmpeg,
            ffprobe: find_tool("ffprobe"),
            js_runtime: None,
            allow_remote_components: false,
            preferred_encoder: Some(Encoder::Libx264),
            hardware_encoder: None,
            hdr_available: false,
            loudnorm_available: false,
            missing_qc_filters: Vec::new(),
            bounded_requests: false,
        };
        let source = SourceDescriptor {
            source_key: "youtube:aaaaaaaaaaa".into(),
            platform: Platform::Youtube,
            media_id: "aaaaaaaaaaa".into(),
            canonical_url: "https://www.youtube.com/watch?v=aaaaaaaaaaa".into(),
            title: "Test".into(),
            duration_ms: 40_000,
            duration_precision: DurationPrecision::Exact,
            preview_tier: PreviewTier::L,
            login_required: false,
            has_hdr: Some(false),
            saved_lookup: SavedLookup::Missing,
        };
        let clips: Vec<_> = ranges
            .iter()
            .enumerate()
            .map(|(index, &range)| QuickExportParams {
                source: source.clone(),
                range: Some(range),
                at_ms: None,
                cut: Cut::Precise,
                quality: Quality::Original,
                format: ExportFormat::Video,
                target_size: None,
                crop: None,
                normalize_loudness: false,
                cookie_file: None,
                output_dir: output.clone(),
                output_name: format!("clip{index}.mp4"),
                tools: tools.clone(),
                paths: paths.clone(),
            })
            .collect();

        let engine = JobEngine::new(paths.clone(), LogRing::new(RedactionConfig::default()));
        let items = (0u32..)
            .zip(&clips)
            .map(|(index, clip)| JobSnapshotItem {
                index,
                clip_id: None,
                source_key: None,
                output_dir: output.clone(),
                output_name: clip.output_name.clone(),
                estimated_bytes: None,
                payload: "{}".into(),
            })
            .collect();
        let request = JobRequest {
            idempotency_key: None,
            parent_job_id: None,
            snapshot: JobSnapshot {
                kind: JobKind::BoardIndividual,
                edl_rev: Some(1),
                items,
            },
            available_space_override: None,
        };
        let (job_id, _) = engine.register(&request).unwrap();
        Self {
            root,
            output,
            log,
            engine,
            paths,
            job_id,
            clips,
        }
    }

    fn run(&self) -> JobSummary {
        let cache = CacheStore::new(self.paths.clone());
        let mut look_ahead = LookAhead::default();
        self.engine
            .execute_registered(&self.job_id, None, |ctx, item| {
                let clip = &self.clips[item.index as usize];
                let next = ctx
                    .next_item_index()
                    .and_then(|index| self.clips.get(index as usize));
                run_queued_export(ctx, &cache, clip, next, &mut look_ahead)
            })
    }

    /// The `start` lines without the word: the number of the call and the clips saved by then.
    fn starts(&self) -> Vec<String> {
        let log = fs::read_to_string(&self.log).unwrap_or_default();
        log.lines()
            .filter_map(|line| line.strip_prefix("start ").map(str::to_owned))
            .collect()
    }

    fn assert_nothing_left(&self) {
        let log = fs::read_to_string(&self.log).unwrap();
        assert!(!log.contains("overlap"), "two downloads at once:\n{log}");
        let lock = File::open(self.log.with_extension("lock")).unwrap();
        assert!(lock.try_lock().is_ok(), "a downloader still runs");
        assert!(!self.paths.job_dir(&self.job_id).exists());
        assert!(!self.paths.journal_file(&self.job_id).exists());
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        if !thread::panicking() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[test]
fn fetches_the_next_clip_while_the_current_one_is_processed() {
    // The second call takes longer than a clip does, so the job has to wait for it.
    let board = Board::new("order", &THREE_CLIPS, &[(2, 4_000)], &[]);
    let summary = board.run();
    assert_eq!(summary.state, JobState::Completed, "{:?}", summary.items);
    // One call for each clip. The later ones began before the clip in front of them was saved.
    assert_eq!(board.starts(), ["1 0", "2 0", "3 1"]);
    board.assert_nothing_left();
}

#[test]
fn a_failed_early_fetch_is_repeated_when_the_clip_has_its_turn() {
    let error = "ERROR: [youtube] aaaaaaaaaaa: Video unavailable";
    let board = Board::new("error", &THREE_CLIPS, &[], &[(2, error)]);
    let summary = board.run();
    assert_eq!(summary.state, JobState::Completed, "{:?}", summary.items);
    assert_eq!(board.starts(), ["1 0", "2 0", "3 1", "4 1"]);
    board.assert_nothing_left();
}

#[test]
fn nothing_is_fetched_early_after_a_rate_limit() {
    let error = "ERROR: [youtube] aaaaaaaaaaa: HTTP Error 429: Too Many Requests";
    let board = Board::new("limit", &THREE_CLIPS, &[], &[(2, error)]);
    let summary = board.run();
    assert_eq!(summary.state, JobState::Completed, "{:?}", summary.items);
    // The third clip is asked for only after the second one was saved.
    assert_eq!(board.starts(), ["1 0", "2 0", "3 1", "4 2"]);
    board.assert_nothing_left();
}

#[test]
fn cancel_stops_the_early_fetch() {
    let board = Board::new("cancel", &THREE_CLIPS, &[(2, 60_000)], &[]);
    let (summary, stopped_after) = thread::scope(|scope| {
        let job = scope.spawn(|| board.run());
        let began = Instant::now();
        // The first clip is saved and the job waits for the second fetch.
        while !(board.starts().len() == 2 && board.output.join("clip0.mp4").is_file()) {
            assert!(
                began.elapsed() < Duration::from_secs(60),
                "{:?}",
                board.starts()
            );
            thread::sleep(Duration::from_millis(10));
        }
        let cancelled = Instant::now();
        assert!(board.engine.cancel(&board.job_id));
        (job.join().unwrap(), cancelled.elapsed())
    });
    assert!(stopped_after < Duration::from_secs(10), "{stopped_after:?}");
    let states: Vec<_> = summary.items.iter().map(|item| item.state).collect();
    use JobItemState::{Cancelled, Completed};
    assert_eq!(states, [Completed, Cancelled, Cancelled]);
    assert_eq!(board.starts().len(), 2);
    board.assert_nothing_left();
}

#[test]
fn a_clip_that_needs_the_same_section_is_not_fetched_early() {
    let board = Board::new("same", &[THREE_CLIPS[0], THREE_CLIPS[0]], &[], &[]);
    let summary = board.run();
    assert_eq!(summary.state, JobState::Completed, "{:?}", summary.items);
    assert_eq!(board.starts(), ["1 0"]);
    board.assert_nothing_left();
}
