use std::env::consts::{EXE_EXTENSION, EXE_SUFFIX};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use ask2clip_core::composite::{CompositeClipInput, CompositeExportParams, run_composite_export};
use ask2clip_core::dto::{
    Cut, DurationPrecision, ExportFormat, JobItemState, JobKind, JobState, JobSummary, Platform,
    PreviewTier, Quality,
};
use ask2clip_core::edl::{
    Aspect, AudioCodec, Clip, ClipEdl, Composite, Container, ExportMode, ExportSettings, Fit, Fps,
    Frame, Origin, Source, VideoCodec,
};
use ask2clip_core::engine::ffmpeg::Encoder;
use ask2clip_core::jobs::{
    ItemOutcome, JobEngine, JobRequest, JobSnapshot, JobSnapshotItem, SlotKind,
};
use ask2clip_core::look_ahead::LookAhead;
use ask2clip_core::media_pipeline::{
    QuickExportParams, SavedLookup, SourceDescriptor, ToolRuntime, run_queued_export,
};
use ask2clip_core::storage::StoragePaths;
use ask2clip_core::storage::cache::CacheStore;
use ask2clip_core::storage::log::{LogRing, RedactionConfig};
use ask2clip_core::time::{Fade, Speed};

const HARNESS: &str = env!("CARGO_BIN_EXE_ask2clip-harness");
const THREE_CLIPS: [(u64, u64); 3] = [(5_000, 6_500), (15_000, 16_500), (25_000, 26_500)];
const FOUR_CLIPS: [(u64, u64); 4] = [
    (5_000, 6_500),
    (15_000, 16_500),
    (25_000, 26_500),
    (35_000, 36_500),
];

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
                speed: Speed::NORMAL,
                fade: Fade::NONE,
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
                let later: Vec<_> = ctx
                    .later_item_indices()
                    .map(|index| &self.clips[index as usize])
                    .collect();
                run_queued_export(ctx, &cache, clip, &later, &mut look_ahead)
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
        self.assert_cleared();
    }

    /// No process, job file or lease of a cached file is left over.
    fn assert_cleared(&self) {
        let lock = File::open(self.log.with_extension("lock")).unwrap();
        assert!(lock.try_lock().is_ok(), "a downloader still runs");
        if let Ok(second) = File::open(self.log.with_extension("lock2")) {
            assert!(second.try_lock().is_ok(), "a second downloader still runs");
        }
        assert!(!self.paths.job_dir(&self.job_id).exists());
        assert!(!self.paths.journal_file(&self.job_id).exists());
        let cache = CacheStore::new(self.paths.clone());
        assert_eq!(cache.clear(None).unwrap().kept_in_use, 0);
    }

    /// The downloader answers as if a lookup had been saved and were still valid, or not.
    fn with_saved_lookup(mut self, is_fresh: bool) -> Self {
        for clip in &mut self.clips {
            clip.source.saved_lookup = SavedLookup::Known {
                renew: Arc::new(|_| Ok(b"{}".to_vec())),
                is_fresh: Arc::new(move || is_fresh),
            };
        }
        self
    }

    /// Delays, and errors of the first call, for the sections around these seconds of the video.
    fn script(&self, sections: &[(u64, u64, Option<&str>)]) {
        let file = self.root.join("yt-dlp.fake.json");
        let mut spec: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        for &(second, delay_ms, error) in sections {
            spec["download"]["sections"][second.to_string()] =
                serde_json::json!({ "delay_ms": delay_ms, "error": error });
        }
        fs::write(file, spec.to_string()).unwrap();
    }

    fn log(&self) -> Vec<String> {
        let log = fs::read_to_string(&self.log).unwrap_or_default();
        log.lines().map(str::to_owned).collect()
    }

    fn has_line(&self, line: &str) -> bool {
        self.log().iter().any(|other| other == line)
    }

    fn states(&self) -> Vec<JobItemState> {
        let summary = self.engine.summary(&self.job_id).unwrap();
        summary.items.iter().map(|item| item.state).collect()
    }

    fn wait_until(&self, condition: impl Fn(&Self) -> bool) {
        let began = Instant::now();
        while !condition(self) {
            assert!(
                began.elapsed() < Duration::from_secs(60),
                "{:?}",
                self.log()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Cancels the running job and waits for it to end.
    fn cancel(&self, job: thread::ScopedJoinHandle<'_, JobSummary>) -> Vec<JobItemState> {
        let cancelled = Instant::now();
        assert!(self.engine.cancel(&self.job_id));
        let summary = job.join().unwrap();
        let stopped_after = cancelled.elapsed();
        assert!(stopped_after < Duration::from_secs(10), "{stopped_after:?}");
        summary.items.iter().map(|item| item.state).collect()
    }

    /// Runs `while_held` in another job of the same app that has a download slot.
    fn hold_a_slot(&self, while_held: impl FnOnce()) {
        let item = JobSnapshotItem {
            index: 0,
            clip_id: None,
            source_key: None,
            output_dir: self.output.clone(),
            output_name: "other.mp4".into(),
            estimated_bytes: None,
            payload: "{}".into(),
        };
        let request = JobRequest {
            idempotency_key: None,
            parent_job_id: None,
            snapshot: JobSnapshot {
                kind: JobKind::QuickExport,
                edl_rev: None,
                items: vec![item],
            },
            available_space_override: None,
        };
        let (job_id, _) = self.engine.register(&request).unwrap();
        let mut while_held = Some(while_held);
        self.engine.execute_registered(&job_id, None, |ctx, _| {
            let _slot = ctx.acquire_slot(SlotKind::Download)?;
            if let Some(while_held) = while_held.take() {
                while_held();
            }
            Ok(ItemOutcome {
                output_name: None,
                actual_in_ms: None,
                actual_out_ms: None,
                qc: None,
            })
        });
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

#[test]
fn two_sections_are_fetched_at_once_and_never_three() {
    let board = Board::new("two", &FOUR_CLIPS, &[], &[]).with_saved_lookup(true);
    board.script(&[
        (5, 1_500, None),
        (15, 1_500, None),
        (25, 1_500, None),
        (35, 1_500, None),
    ]);
    let summary = board.run();
    assert_eq!(summary.state, JobState::Completed, "{:?}", summary.items);
    assert!(board.has_line("overlap"), "{:?}", board.log());
    assert!(!board.has_line("third"), "{:?}", board.log());
    assert_eq!(board.starts().len(), 4);
    board.assert_cleared();
}

#[test]
fn a_clip_is_complete_before_a_later_fetch_has_ended() {
    let board = Board::new("early", &THREE_CLIPS, &[], &[]).with_saved_lookup(true);
    board.script(&[(25, 60_000, None)]);
    thread::scope(|scope| {
        let job = scope.spawn(|| board.run());
        use JobItemState::{Cancelled, Completed, Running};
        board.wait_until(|board| board.states() == [Completed, Completed, Running]);
        assert!(board.has_line("section 25 start"), "{:?}", board.log());
        assert!(!board.has_line("section 25 end"));
        assert_eq!(board.cancel(job), [Completed, Completed, Cancelled]);
    });
    board.assert_cleared();
}

#[test]
fn cancel_stops_both_fetches() {
    let board = Board::new("cancel-two", &THREE_CLIPS, &[], &[]).with_saved_lookup(true);
    board.script(&[(15, 60_000, None), (25, 60_000, None)]);
    thread::scope(|scope| {
        let job = scope.spawn(|| board.run());
        board.wait_until(|board| {
            board.output.join("clip0.mp4").is_file()
                && board.has_line("section 15 start")
                && board.has_line("section 25 start")
        });
        use JobItemState::{Cancelled, Completed};
        assert_eq!(board.cancel(job), [Completed, Cancelled, Cancelled]);
    });
    assert_eq!(board.starts().len(), 3);
    board.assert_cleared();
}

#[test]
fn the_second_download_gives_way_to_a_job_that_waits_for_a_slot() {
    let board = Board::new("way", &THREE_CLIPS, &[], &[]).with_saved_lookup(true);
    board.script(&[(5, 3_000, None)]);
    let mut seen = Vec::new();
    let summary = thread::scope(|scope| {
        let (holding, held) = channel();
        let (release, released) = channel::<()>();
        // One slot is taken for the whole run; the job's first download gets the other one.
        let board = &board;
        scope.spawn(move || {
            board.hold_a_slot(|| {
                holding.send(()).unwrap();
                let _ = released.recv();
            });
        });
        held.recv().unwrap();
        let job = scope.spawn(|| board.run());
        board.wait_until(|board| !board.starts().is_empty());
        // In the queue while the first clip downloads, so the slot that frees then is for this.
        board.hold_a_slot(|| {
            thread::sleep(Duration::from_millis(500));
            seen = board.starts();
        });
        let summary = job.join().unwrap();
        release.send(()).unwrap();
        summary
    });
    assert_eq!(seen, ["1 0"]);
    assert_eq!(summary.state, JobState::Completed, "{:?}", summary.items);
    board.assert_nothing_left();
}

#[test]
fn a_refused_address_is_renewed_alone_and_ends_the_overlap() {
    let error = "ERROR: unable to download video data: HTTP Error 403: Forbidden";
    let board = Board::new("refused", &FOUR_CLIPS, &[], &[]).with_saved_lookup(true);
    board.script(&[(5, 2_000, None), (15, 200, Some(error))]);
    let summary = board.run();
    assert_eq!(summary.state, JobState::Completed, "{:?}", summary.items);
    let log = board.log();
    let at = |line: &str| log.iter().position(|other| other == line).unwrap();
    let retry = log.iter().rposition(|line| line == "section 15 start");
    assert!(retry.unwrap() > at("section 5 end"), "{log:?}");
    let after = &log[at("section 15 end")..];
    assert!(!after.contains(&"overlap".to_owned()), "{log:?}");
    assert_eq!(board.starts().len(), 5);
    board.assert_cleared();
}

#[test]
fn one_download_at_a_time_and_none_early_after_a_rate_limit_beside_another() {
    let error = "ERROR: [youtube] aaaaaaaaaaa: HTTP Error 429: Too Many Requests";
    let board = Board::new("limit-two", &FOUR_CLIPS, &[], &[]).with_saved_lookup(true);
    board.script(&[(5, 2_000, None), (15, 200, Some(error))]);
    let summary = board.run();
    assert_eq!(summary.state, JobState::Completed, "{:?}", summary.items);
    let log = board.log();
    let limited = log
        .iter()
        .position(|line| line == "section 15 end")
        .unwrap();
    assert!(!log[limited..].contains(&"overlap".to_owned()), "{log:?}");
    // The failed clip again, then each later one only when it has its turn.
    assert_eq!(board.starts(), ["1 0", "2 0", "3 1", "4 2", "5 3"]);
    board.assert_cleared();
}

#[test]
fn an_expired_lookup_keeps_one_download_at_a_time() {
    let delays = [(1, 1_000), (2, 1_000), (3, 1_000)];
    let board = Board::new("expired", &THREE_CLIPS, &delays, &[]).with_saved_lookup(false);
    let summary = board.run();
    assert_eq!(summary.state, JobState::Completed, "{:?}", summary.items);
    assert_eq!(board.starts().len(), 3);
    board.assert_nothing_left();
}

#[test]
fn a_section_that_two_later_clips_need_is_fetched_once() {
    let ranges = [THREE_CLIPS[0], THREE_CLIPS[1], THREE_CLIPS[1]];
    let board = Board::new("twice", &ranges, &[], &[]).with_saved_lookup(true);
    board.script(&[(5, 1_000, None), (15, 1_000, None)]);
    let summary = board.run();
    assert_eq!(summary.state, JobState::Completed, "{:?}", summary.items);
    assert_eq!(board.starts().len(), 2);
    board.assert_cleared();
}

/// The strongest of red, green and blue in the picture at `second`.
fn colour_at(ffmpeg: &Path, video: &Path, second: f64) -> usize {
    let output = Command::new(ffmpeg)
        .args(["-v", "error", "-ss", &second.to_string(), "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-vf", "scale=1:1", "-pix_fmt", "rgb24"])
        .args(["-f", "rawvideo", "-"])
        .output()
        .unwrap();
    let pixel = output.stdout;
    (0..3).max_by_key(|&channel| pixel[channel]).unwrap()
}

#[test]
fn a_joined_video_fetches_two_at_once_and_keeps_the_order_of_its_clips() {
    let ranges = [THREE_CLIPS[1], THREE_CLIPS[0], THREE_CLIPS[2]];
    let board = Board::new("joined", &ranges, &[], &[]).with_saved_lookup(true);
    let ffmpeg = board.clips[0].tools.ffmpeg.clone();
    // Red for ten seconds, then green for ten, then blue.
    let mut args = Command::new(&ffmpeg);
    args.args(["-v", "error", "-y"]);
    for colour in ["red:d=10", "lime:d=10", "blue:d=20"] {
        args.args([
            "-f",
            "lavfi",
            "-i",
            &format!("color=s=640x360:r=30:c={colour}"),
        ]);
    }
    let status = args
        .args(["-f", "lavfi", "-i", "sine=sample_rate=48000:duration=40"])
        .args(["-filter_complex", "[0][1][2]concat=n=3:v=1:a=0[v]"])
        .args(["-map", "[v]", "-map", "3:a", "-c:v", "libx264", "-g", "30"])
        .args(["-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac"])
        .arg(board.root.join("video.mp4"))
        .status()
        .unwrap();
    assert!(status.success());
    // The first clip arrives last.
    board.script(&[(15, 3_000, None), (25, 0, None)]);

    let source = &board.clips[0].source;
    let ids = ["one", "two", "three"];
    let params = CompositeExportParams {
        edl: ClipEdl {
            schema: "ask2clip/clip-edl".into(),
            schema_version: 1,
            edl_id: "edl".into(),
            rev: 1,
            sources: vec![Source {
                source_id: "source".into(),
                platform: source.platform,
                url: source.canonical_url.clone(),
                media_id: source.media_id.clone(),
                title: source.title.clone(),
                duration_ms: source.duration_ms,
                login_required: false,
            }],
            clips: ids
                .iter()
                .zip(ranges)
                .map(|(&id, (in_ms, out_ms))| Clip {
                    clip_id: id.into(),
                    source_id: "source".into(),
                    in_ms,
                    out_ms,
                    origin: Origin::User,
                    label: id.into(),
                    ai: None,
                })
                .collect(),
            sequence: ids.map(str::to_owned).to_vec(),
            export: ExportSettings {
                mode: ExportMode::Composite,
                cut: Cut::Precise,
                quality: Quality::Original,
                composite: Some(Composite {
                    frame: Frame::Fixed {
                        aspect: Aspect::Wide,
                        width: 640,
                        height: 360,
                    },
                    fps: Fps::Fixed { num: 30, den: 1 },
                    fit: Fit::BlurPad,
                    video_codec: VideoCodec::H264,
                    audio_codec: AudioCodec::Aac,
                    container: Container::Mp4,
                }),
                normalize_loudness: None,
            },
        },
        clips: ids
            .iter()
            .zip(&board.clips)
            .zip(ranges)
            .map(|((&id, clip), (in_ms, out_ms))| CompositeClipInput {
                clip_id: id.into(),
                source: clip.source.clone(),
                in_ms,
                out_ms,
                cookie_file: None,
            })
            .collect(),
        output_dir: board.output.clone(),
        tools: board.clips[0].tools.clone(),
        paths: board.paths.clone(),
    };
    let item = JobSnapshotItem {
        index: 0,
        clip_id: None,
        source_key: None,
        output_dir: board.output.clone(),
        output_name: "joined.mp4".into(),
        estimated_bytes: None,
        payload: "{}".into(),
    };
    let request = JobRequest {
        idempotency_key: None,
        parent_job_id: None,
        snapshot: JobSnapshot {
            kind: JobKind::BoardComposite,
            edl_rev: Some(1),
            items: vec![item],
        },
        available_space_override: None,
    };
    let (job_id, _) = board.engine.register(&request).unwrap();
    let cache = CacheStore::new(board.paths.clone());
    let summary = board.engine.execute_registered(&job_id, None, |ctx, _| {
        run_composite_export(ctx, &cache, &params)
    });
    assert_eq!(summary.state, JobState::Completed, "{:?}", summary.items);

    let log = board.log();
    let at = |line: &str| log.iter().position(|other| other == line).unwrap();
    assert!(at("section 25 start") < at("section 15 end"), "{log:?}");
    assert!(board.has_line("overlap"), "{log:?}");
    assert!(!board.has_line("third"), "{log:?}");
    assert_eq!(board.starts().len(), 3);
    let joined = board
        .output
        .join(summary.items[0].output_name.as_ref().unwrap());
    let colours = [0.75, 2.25, 3.75].map(|second| colour_at(&ffmpeg, &joined, second));
    assert_eq!(colours, [1, 0, 2]);
}
