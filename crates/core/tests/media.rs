//! Runs the generated arguments with the real FFmpeg and checks the results as docs/02 §6.3 asks.
//! The videos come from `npm run media:gen`. Without them or without FFmpeg the tests fail.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use ask2clip_core::composite::{ChapterClip, chapter_metadata};
use ask2clip_core::dto::ErrorCode;
use ask2clip_core::edl::Fit;
use ask2clip_core::engine::Args;
use ask2clip_core::engine::failure::{Private, Stage, ffmpeg_error};
use ask2clip_core::engine::ffmpeg::{
    self, Canvas, ClipLength, Color, Encoder, Fades, SoundCodec, Source,
};
use ask2clip_core::engine::ffprobe::{self, MediaInfo, StreamKind, VideoStream};
use ask2clip_core::engine::progress::{EncodeProgress, Encoded};
use ask2clip_core::geometry::display_ratio;
use ask2clip_core::media_pipeline::extract_preview_waveform;
use ask2clip_core::process::{CancelToken, Finished, Running};
use ask2clip_core::time::{Fade, FrameRate, PreciseCut, Speed, precise_cut};

const X264: Encoder = Encoder::Libx264;
const SECOND: i64 = 1_000_000;

fn find(tool: &str) -> PathBuf {
    let folders = env::var_os("PATH").unwrap();
    let mut files = env::split_paths(&folders).map(|folder| folder.join(tool));
    let file = files.find_map(|file| {
        let file = file.with_extension(env::consts::EXE_EXTENSION);
        file.is_file().then_some(file)
    });
    file.unwrap_or_else(|| panic!("{tool} is not installed"))
}

const TOOL_LIMIT: Duration = Duration::from_secs(120);

fn start(tool: &str, args: Args) -> Finished {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let running = Running::start(&find(tool), args.clone(), folder).unwrap();
    // A tool that hangs must name its command instead of holding up the whole run.
    let finished = running.wait_for_output(&CancelToken::default(), Some(TOOL_LIMIT));
    finished.unwrap_or_else(|error| panic!("{tool} {args:?}\n{error:?}"))
}

fn run(tool: &str, args: Args) -> Vec<u8> {
    let output = start(tool, args.clone());
    let errors = &output.log;
    assert!(output.status.success(), "{args:?}\n{errors}");
    assert_eq!(errors, "", "{args:?}");
    output.stdout
}

/// Returns the last progress block.
fn ffmpeg_run(args: Args) -> Encoded {
    let output = String::from_utf8(run("ffmpeg", args)).unwrap();
    let mut progress = EncodeProgress::default();
    let last = output.lines().filter_map(|line| progress.line(line)).last();
    let last = last.expect("a progress block");
    assert!(last.is_last && last.total_size > 0, "{last:?}");
    last
}

/// An empty folder for the results of one test.
fn job(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// A file and everything that a cut needs to know about it.
struct Media {
    file: PathBuf,
    info: MediaInfo,
    /// On the clock of the file, in the order in which the frames are shown.
    ticks: Vec<i64>,
    /// The same in microseconds, rounded down.
    times: Vec<i64>,
    /// Brightness in the middle of every frame. It differs by at least 7 between neighbours.
    levels: Vec<u8>,
}

impl Media {
    fn test(name: &str) -> Self {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-media");
        let is_ready = folder.join("recipe.txt").exists();
        assert!(is_ready, "run `npm run media:gen` first");
        Self::open(folder.join(name))
    }

    fn open(file: PathBuf) -> Self {
        let info = ffprobe::read_info(&run("ffprobe", ffprobe::info(&file))).unwrap();
        let base = info.video[0].time_base;
        let frames = Self::packets(&file, None);
        let mut ticks: Vec<_> = frames.iter().map(|frame| frame.pts).collect();
        ticks.sort_unstable();
        let micros = |tick| tick * i64::from(base.num) * SECOND / i64::from(base.den);
        let times: Vec<_> = ticks.iter().copied().map(micros).collect();

        let mut decode = Command::new("ffmpeg");
        decode.args(["-v", "error", "-i"]).arg(&file);
        decode.args(["-map", "0:v:0", "-vf", "crop=2:2,extractplanes=y"]);
        decode.args(["-fps_mode", "passthrough", "-f", "rawvideo", "-"]);
        let pixels = decode.output().unwrap().stdout;
        let is_deep = info.video[0].pixel_format.as_deref() == Some("yuv420p10le");
        let frame_size = if is_deep { 8 } else { 4 };
        let levels: Vec<_> = pixels.chunks(frame_size).map(|frame| frame[0]).collect();
        assert_eq!(levels.len(), times.len(), "{}", file.display());
        Self {
            file,
            info,
            ticks,
            times,
            levels,
        }
    }

    fn packets(file: &Path, around: Option<(u64, u64)>) -> Vec<ask2clip_core::time::SourceFrame> {
        let csv = run("ffprobe", ffprobe::frames(file, around));
        ffprobe::read_frames(std::str::from_utf8(&csv).unwrap()).unwrap()
    }

    fn video(&self) -> &VideoStream {
        &self.info.video[0]
    }

    fn source(&self) -> Source<'_> {
        Source::new(&self.file, &self.info).unwrap()
    }

    fn start_us(&self) -> i64 {
        self.info.start_us.unwrap()
    }

    fn plan(&self, range: (u64, u64)) -> Option<PreciseCut> {
        precise_cut(
            Self::packets(&self.file, Some(range)),
            self.video().time_base,
            self.start_us(),
            self.video().average_rate,
            range,
        )
    }

    /// The frames whose time lies in the range.
    fn within(&self, range: (u64, u64)) -> std::ops::Range<usize> {
        let at = |ms: u64| self.times.partition_point(|&time| time < ms as i64 * 1000);
        at(range.0)..at(range.1)
    }
}

#[track_caller]
fn assert_near(actual: i64, expected: i64, tolerance: i64, what: &str) {
    let off = actual - expected;
    assert!(off.abs() <= tolerance, "{what}: {actual}, not {expected}");
}

#[track_caller]
fn assert_same_pictures(actual: &[u8], expected: &[u8]) {
    let off = |(a, b): (&u8, &u8)| a.abs_diff(*b);
    let worst = actual.iter().zip(expected).map(off).max();
    assert_eq!(actual.len(), expected.len());
    assert!(worst.unwrap() <= 3, "{actual:?}\n{expected:?}");
}

/// The rows "all outputs" and "precise cut" of docs/02 §6.3.
#[track_caller]
fn check_encoded(output: PathBuf, has_audio: bool, frames: u64, length_us: u64) -> Media {
    ffmpeg_run_check(&output);
    let result = Media::open(output);
    let info = &result.info;
    assert_eq!((info.video.len(), info.audio.len()), (1, has_audio.into()));
    assert_eq!(result.times.len() as u64, frames);
    let video = result.video();
    assert_near(video.start_us.unwrap(), 0, 1000, "start of the video");
    if let Some(audio) = info.audio.first() {
        assert_near(audio.start_us.unwrap(), 0, 1000, "start of the audio");
        let two_blocks = 2 * 1024 * SECOND / i64::from(audio.sample_rate.unwrap());
        let length = audio.duration_us.unwrap();
        assert_near(length, length_us as i64, two_blocks, "length of the audio");
    }
    assert_eq!(video.codec, "h264");
    assert_eq!(video.pixel_format.as_deref(), Some("yuv420p"));
    let colors = &video.colors;
    for tag in [&colors.matrix, &colors.transfer, &colors.primaries] {
        assert_eq!(tag.as_deref(), Some("bt709"));
    }
    assert_eq!(colors.range.as_deref(), Some("tv"));
    result
}

fn ffmpeg_run_check(file: &Path) {
    run("ffmpeg", ffmpeg::decode_check(file));
}

fn check_precise_cuts(source: &Media, name: &str, ranges: &[(u64, u64)]) {
    let job = job(name);
    for &range in ranges {
        let cut = source.plan(range).unwrap();
        assert_eq!(cut.held, None, "{range:?}");
        let output = job.join(format!("{}.mp4", range.0));
        let done = ffmpeg_run(ffmpeg::precise_cut(&source.source(), &cut, X264, &output));
        assert_near(
            done.out_time_us as i64,
            cut.length_us as i64,
            100_000,
            "progress",
        );

        let has_audio = !source.info.audio.is_empty();
        let result = check_encoded(output, has_audio, cut.frames, cut.length_us);
        let kept = source.within(range);
        if source.source().color != Color::Hdr {
            assert_same_pictures(&result.levels, &source.levels[kept.clone()]);
        }
        for (time, original) in result.times.iter().zip(&source.times[kept.clone()]) {
            assert_near(*time, original - source.times[kept.start], 20, "frame time");
        }
    }
}

const RANGES: [(u64, u64); 4] = [(0, 700), (1510, 2510), (2999, 4321), (5300, 9000)];

#[test]
fn precise_cuts_of_steady_video() {
    check_precise_cuts(&Media::test("cfr.mp4"), "precise-cfr", &RANGES);
}

#[test]
fn precise_cuts_of_uneven_video() {
    let source = Media::test("vfr.mkv");
    assert_eq!(source.source().color, Color::AssumeBt601);
    check_precise_cuts(&source, "precise-vfr", &RANGES);
}

#[test]
fn precise_cuts_of_vp9_with_an_odd_size() {
    let source = Media::test("vp9.mkv");
    assert_eq!(source.video().size, (321, 181));
    check_precise_cuts(&source, "precise-vp9", &RANGES);
}

#[test]
fn precise_cuts_where_the_sound_starts_late_and_ends_early() {
    check_precise_cuts(&Media::test("gaps.mp4"), "precise-gaps", &RANGES);
}

#[test]
fn precise_cuts_without_sound() {
    let ranges = [(0, 700), (1510, 2510)];
    check_precise_cuts(&Media::test("silent.mp4"), "precise-silent", &ranges);
}

#[test]
fn precise_cuts_of_hdr_video() {
    let source = Media::test("hdr.mp4");
    assert_eq!(source.source().color, Color::Hdr);
    check_precise_cuts(&source, "precise-hdr", &[(1510, 2510)]);
}

#[test]
fn precise_cuts_of_a_downloaded_section() {
    let source = Media::test("section.mkv");
    assert!(source.start_us() > SECOND, "{}", source.start_us());
    check_precise_cuts(&source, "precise-section", &[(2510, 3510), (4000, 5000)]);
}

#[test]
fn precise_cuts_of_mpeg_ts() {
    let source = Media::test("transport.ts");
    assert!(source.info.is_mpeg_ts);
    let copy = job("copy-ts").join("source.mp4");
    ffmpeg_run(ffmpeg::copy(&source.file, &copy));
    let copy = Media::open(copy);
    assert_same_pictures(&copy.levels, &source.levels);
    check_precise_cuts(&copy, "precise-ts", &RANGES);
}

#[test]
fn precise_cuts_keep_a_picture_that_stays_for_long() {
    let source = Media::test("slides.mp4");
    let job = job("precise-held");
    let [first, second, third, last] = source.levels[..] else {
        panic!("{:?}", source.levels)
    };
    for (range, pictures) in [
        ((400, 1400), vec![(30, first)]),
        ((1000, 4000), vec![(30, first), (45, second), (15, third)]),
        ((4800, 5100), vec![(6, third), (3, last)]),
    ] {
        let cut = source.plan(range).unwrap();
        assert!(cut.held.is_some(), "{range:?}");
        let output = job.join(format!("{}.mp4", range.0));
        ffmpeg_run(ffmpeg::precise_cut(&source.source(), &cut, X264, &output));
        let result = check_encoded(output, true, cut.frames, (range.1 - range.0) * 1000);
        let expected = pictures.iter().flat_map(|&(n, level)| vec![level; n]);
        assert_same_pictures(&result.levels, &expected.collect::<Vec<_>>());
    }
}

#[test]
fn fast_cuts_cover_the_range() {
    let job = job("fast");
    for name in ["cfr.mp4", "vfr.mkv", "vp9.mkv", "gaps.mp4", "section.mkv"] {
        let source = Media::test(name);
        for range in [(2600, 3600), (3010, 4510), (4400, 5400)] {
            let from = range.0 * 1000 - source.start_us() as u64;
            let output = job.join(format!("{}-{name}", range.0));
            let length = (range.1 - range.0) * 1000;
            ffmpeg_run(ffmpeg::fast_cut(&source.file, from, length, &output));
            ffmpeg_run_check(&output);

            let result = Media::open(output);
            assert_eq!((result.info.video.len(), result.info.audio.len()), (1, 1));
            assert!(result.info.duration_us.unwrap() >= length as i64);
            let wanted = source.within(range);
            let first = (0..=wanted.start)
                .rev()
                .find(|&n| source.levels[n].abs_diff(result.levels[0]) <= 1);
            let kept = first.unwrap()..first.unwrap() + result.levels.len();
            assert!(
                kept.end >= wanted.end,
                "{name} {range:?}: {kept:?} {wanted:?}"
            );
            let kept = kept.start..wanted.end;
            assert_same_pictures(&result.levels[..kept.len()], &source.levels[kept]);
        }
    }
}

#[test]
fn copies_keep_all_frames() {
    let job = job("copy");
    for (name, output) in [
        ("cfr.mp4", "cfr.mp4"),
        ("vfr.mkv", "vfr.mkv"),
        ("vp9.mkv", "vp9.webm"),
        ("silent.mp4", "silent.mp4"),
    ] {
        let source = Media::test(name);
        let output = job.join(output);
        ffmpeg_run(ffmpeg::copy(&source.file, &output));
        ffmpeg_run_check(&output);
        let copy = Media::open(output);
        assert_eq!(copy.info.audio.len(), source.info.audio.len());
        assert_eq!(copy.video().codec, source.video().codec);
        assert_same_pictures(&copy.levels, &source.levels);
    }
}

#[test]
fn turned_and_stretched_pictures_keep_their_shape() {
    let job = job("turned");
    for size in ["320x180", "321x181"] {
        for ratio in ["1-1", "4-3"] {
            for turn in ["", "-90", "-180", "-270"] {
                let name = format!("turn-{size}-{ratio}{turn}.mp4");
                let source = Media::test(&name);
                let cut = source.plan((0, 400)).unwrap();
                let output = job.join(&name);
                ffmpeg_run(ffmpeg::precise_cut(&source.source(), &cut, X264, &output));
                let result = check_encoded(output, false, 10, 400_000);
                let extra = source.video().size.0 % 2;
                let (width, height) = result.video().size;
                let size = (width - extra, height - extra);
                let shape = display_ratio(size, result.video().pixel_ratio, 0);
                assert_eq!(shape, Some(source.source().shape), "{name}");

                let output = job.join(format!("preview-{name}"));
                ffmpeg_run(ffmpeg::proxy(&source.source(), X264, &output).unwrap());
                let preview = Media::open(output);
                let (width, height) = preview.video().size;
                assert_eq!(width.min(height), 180, "{name}");
                assert_eq!(preview.video().pixel_ratio, (1, 1));
                let (w, h) = source.source().shape;
                let long = 180.0 * w.max(h) as f64 / w.min(h) as f64;
                assert!((f64::from(width.max(height)) - long).abs() <= 1.0, "{name}");
                assert_eq!(width > height, w > h, "{name}");
            }
        }
    }
}

#[test]
fn previews_keep_all_frames() {
    let job = job("preview");
    for name in ["vfr.mkv", "vp9.mkv", "gaps.mp4", "hdr.mp4", "silent.mp4"] {
        let source = Media::test(name);
        let output = job.join(name).with_extension("mp4");
        ffmpeg_run(ffmpeg::proxy(&source.source(), X264, &output).unwrap());
        ffmpeg_run_check(&output);
        let preview = Media::open(output);
        assert_eq!(preview.info.audio.len(), source.info.audio.len());
        assert_eq!(preview.video().codec, "h264");
        assert_eq!(preview.video().pixel_format.as_deref(), Some("yuv420p"));
        assert_eq!(preview.times.len(), source.times.len());
        if name != "hdr.mp4" {
            assert_same_pictures(&preview.levels, &source.levels);
        }
    }
}

#[test]
fn copied_sections_start_at_zero() {
    let job = job("section");
    for name in ["gaps.mp4", "vp9.mkv"] {
        let source = Media::test(name);
        let shifted = job.join(format!("shifted-{name}"));
        let mut shift = Command::new("ffmpeg");
        shift.args(["-v", "error", "-y", "-i"]).arg(&source.file);
        shift.args(["-c", "copy", "-output_ts_offset", "43"]);
        assert!(shift.arg(&shifted).status().unwrap().success());
        let section = Media::open(shifted);
        assert!(section.start_us() >= 43 * SECOND, "{name}");

        let output = job.join(name);
        ffmpeg_run(ffmpeg::copy(&section.file, &output));
        let copy = Media::open(output);
        assert_eq!(copy.start_us(), 0, "{name}");
        assert_same_pictures(&copy.levels, &source.levels);
    }
}

#[test]
fn waveform_extracts_peaks_and_handles_silent_media() {
    let dir = job("waveform");
    let ffmpeg = find("ffmpeg");
    let cancel = CancelToken::default();

    let with_audio = Media::test("cfr.mp4");
    let wf = extract_preview_waveform(&ffmpeg, &with_audio.file, 1_500, &dir, &cancel)
        .expect("audio file should yield waveform peaks");
    assert_eq!(wf.start_ms, 1_500);
    assert!(wf.end_ms > 2_000, "unexpected end_ms: {}", wf.end_ms);
    assert!(!wf.peaks.is_empty());
    assert!(wf.peaks.iter().any(|&p| p >= 900));

    let silent = Media::test("silent.mp4");
    assert!(
        extract_preview_waveform(&ffmpeg, &silent.file, 0, &dir, &cancel).is_none(),
        "video-only file must return None cleanly"
    );
}

/// Mono sound from an FFmpeg source expression. `t` is the time in seconds.
fn make_sound(dir: &Path, name: &str, expression: &str, seconds: u32) -> PathBuf {
    let file = dir.join(name);
    let source = format!("aevalsrc='{expression}':s=48000:d={seconds}");
    let status = Command::new(find("ffmpeg"))
        .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", &source])
        .args(["-c:a", "pcm_s16le"])
        .arg(&file)
        .status()
        .unwrap();
    assert!(status.success(), "{source}");
    file
}

#[test]
fn pauses_are_found_in_quiet_and_loud_material() {
    let dir = job("silences");
    let ffmpeg = find("ffmpeg");
    let cancel = CancelToken::default();
    let find_in = |file: &Path, origin_ms: u64| {
        extract_preview_waveform(&ffmpeg, file, origin_ms, &dir, &cancel)
            .map(|wf| wf.silences)
            .unwrap_or_default()
    };
    // Bursts over a faint hiss, with gaps at 1.0-1.6 s, 3.0-3.3 s and 4.5-5.0 s.
    let gaps = [(1_000, 1_600), (3_000, 3_300), (4_500, 5_000)];
    let speaking = "(1-between(t,1,1.6)-between(t,3,3.3)-between(t,4.5,5))";
    for (name, level, hiss) in [("quiet.wav", 0.03, 0.0002), ("loud.wav", 0.8, 0.004)] {
        let expression = format!("{level}*sin(2*PI*300*t)*{speaking}+{hiss}*(random(0)*2-1)");
        let file = make_sound(&dir, name, &expression, 6);
        let found = find_in(&file, 10_000);
        assert_eq!(found.len(), gaps.len(), "{name}: {found:?}");
        for (span, (start, end)) in found.iter().zip(gaps) {
            assert!(
                span.start_ms.abs_diff(10_000 + start) <= 40,
                "{name}: {found:?}"
            );
            assert!(
                span.end_ms.abs_diff(10_000 + end) <= 40,
                "{name}: {found:?}"
            );
        }
    }

    // A gap shorter than 250 ms is none.
    let short = make_sound(
        &dir,
        "short.wav",
        "0.5*sin(2*PI*300*t)*(1-between(t,1,1.15))",
        3,
    );
    assert_eq!(find_in(&short, 0), []);
    for level in [0.5, 0.001] {
        let tone = make_sound(&dir, "tone.wav", &format!("{level}*sin(2*PI*300*t)"), 3);
        assert_eq!(find_in(&tone, 0), []);
        fs::remove_file(tone).unwrap();
    }
    let still = make_sound(&dir, "still.wav", "0", 3);
    assert_eq!(find_in(&still, 0), []);
    assert_eq!(find_in(&Media::test("silent.mp4").file, 0), []);

    cancel.cancel();
    assert_eq!(find_in(&short, 0), []);
}

/// Every chapter begins on the frame of its clip and keeps its title, and the file has no other
/// tags of its own.
fn check_chapters(file: &Path, rate: FrameRate, titles: &[String], lengths: &[u64]) {
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-of",
            "json",
            "-show_chapters",
            "-show_format",
        ])
        .arg(file)
        .output()
        .unwrap();
    assert!(probe.status.success(), "{probe:?}");
    let probe: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
    let chapters = probe["chapters"].as_array().unwrap();
    assert_eq!(chapters.len(), titles.len(), "{probe}");
    let mut frames = 0;
    for ((chapter, title), length) in chapters.iter().zip(titles).zip(lengths) {
        assert_eq!(chapter["tags"]["title"], title.as_str(), "{chapter}");
        let start: f64 = chapter["start_time"].as_str().unwrap().parse().unwrap();
        let expected = (frames * u64::from(rate.den())) as f64 / f64::from(rate.num());
        // An MP4 keeps chapter times in milliseconds.
        assert!((start - expected).abs() <= 0.001, "{start} {expected}");
        frames += length;
    }
    assert_eq!(probe["format"]["tags"]["title"], serde_json::Value::Null);
}

/// Joins parts of the files and checks the row "composite" of docs/02 §6.3.
fn check_composite(name: &str, encoder: Encoder, canvas: Canvas, clips: &[(&str, (u64, u64))]) {
    let job = job(name);
    let rate = canvas.rate;
    let mut total = 0;
    let mut lengths = Vec::new();
    let mut expected = Vec::new();
    for (index, &(file, range)) in clips.iter().enumerate() {
        let source = Media::test(file);
        let cut = source.plan(range).unwrap();
        let frames = rate.frames(range.1 - range.0);
        let length = ClipLength {
            frames,
            samples: rate.sample_at(total + frames) - rate.sample_at(total),
            fades: Fades {
                start: true,
                end: true,
            },
        };
        total += frames;
        lengths.push(frames);
        let output = job.join(ffmpeg::clip_name(index));
        let args =
            ffmpeg::composite_clip(&source.source(), &cut, length, &canvas, encoder, &output);
        ffmpeg_run(args.unwrap());

        let place = |ticks: i64, num: u32, den: u32| {
            let step = i64::from(num) * i64::from(rate.num());
            let whole = i64::from(den) * i64::from(rate.den());
            (2 * ticks * step + whole).div_euclid(2 * whole)
        };
        let begin = source.start_us() + cut.seek_us as i64;
        let first = source.ticks[source.times.partition_point(|&time| time < begin)];
        let base = source.video().time_base;
        let skip = cut.held.map_or(0, |held| held.skip_us as i64);
        let skip = place(skip, 1, SECOND as u32);
        for at in skip..skip + frames as i64 {
            let is_shown = |&tick: &i64| place(tick - first, base.num, base.den) <= at;
            let next = source.ticks.partition_point(is_shown);
            expected.push(source.levels[next - 1]);
        }
    }

    let list = job.join("list.txt");
    fs::write(&list, ffmpeg::clip_list(rate, &lengths)).unwrap();
    let output = job.join("joined.mp4");
    let titles: Vec<String> = (0..lengths.len())
        .map(|index| format!("part {index}; a=b #\\ \u{ac00}"))
        .collect();
    let marks: Vec<ChapterClip<'_>> = titles
        .iter()
        .zip(&lengths)
        .map(|(label, &frames)| ChapterClip {
            label,
            source_title: "",
            source_key: "",
            in_ms: 0,
            out_ms: 0,
            frames,
        })
        .collect();
    let chapters = job.join("chapters.txt");
    fs::write(&chapters, chapter_metadata(rate, &marks).unwrap()).unwrap();
    ffmpeg_run(ffmpeg::join_clips(&list, Some(&chapters), &output));
    check_chapters(&output, rate, &titles, &lengths);

    let samples = rate.sample_at(total);
    let result = check_encoded(output, true, total, samples * 1000 / 48);
    let video = result.video();
    assert_eq!((video.size, video.pixel_ratio), (canvas.size, (1, 1)));
    assert_eq!(video.average_rate, (rate.num(), rate.den()));
    let audio = &result.info.audio[0];
    assert_eq!(audio.codec, "aac");
    assert_eq!((audio.sample_rate, audio.channels), (Some(48_000), Some(2)));

    assert_eq!(video.time_base.den, 120_000);
    let tick = i64::from(120_000 * rate.den() / rate.num());
    let is_even = |pair: &[i64]| pair[1] - pair[0] == tick;
    assert!(result.ticks.windows(2).all(is_even), "{:?}", result.ticks);
    let span = |stream| {
        let csv = run("ffprobe", ffprobe::span(&result.file, stream));
        ffprobe::read_span(std::str::from_utf8(&csv).unwrap()).unwrap()
    };
    let video_samples = span(StreamKind::Video).1 * 48 / 120;
    assert_near(span(StreamKind::Audio).1, video_samples, 1024, "samples");
    assert_same_pictures(&result.levels, &expected);
}

/// 16:9 at 29.97, 9:16 at 60, 1:1 without sound, 4:3 BT.601 at 25 and 21:9 at 23.976 frames.
const MIXED: [(&str, (u64, u64)); 5] = [
    ("cfr.mp4", (1510, 2510)),
    ("tall.mp4", (700, 1433)),
    ("silent.mp4", (0, 900)),
    ("old.mp4", (1010, 1777)),
    ("wide.mp4", (500, 1501)),
];

#[test]
fn composite_with_blurred_borders() {
    let canvas = Canvas {
        size: (180, 320),
        fit: Fit::BlurPad,
        rate: FrameRate::new(30, 1).unwrap(),
    };
    check_composite("composite-blur", X264, canvas, &MIXED);
}

#[test]
fn composite_with_black_borders() {
    let canvas = Canvas {
        size: (320, 180),
        fit: Fit::Letterbox,
        rate: FrameRate::new(24_000, 1001).unwrap(),
    };
    check_composite("composite-letterbox", X264, canvas, &MIXED);
}

#[test]
fn composite_that_fills_the_canvas() {
    let canvas = Canvas {
        size: (240, 240),
        fit: Fit::CropCenter,
        rate: FrameRate::new(60_000, 1001).unwrap(),
    };
    check_composite("composite-crop", X264, canvas, &MIXED);
}

#[test]
fn composite_of_difficult_sources() {
    let canvas = Canvas {
        size: (320, 180),
        fit: Fit::Letterbox,
        rate: FrameRate::new(30, 1).unwrap(),
    };
    let clips = [
        ("slides.mp4", (1000, 4000)),
        ("gaps.mp4", (0, 1500)),
        ("vp9.mkv", (3000, 4000)),
        ("section.mkv", (3010, 4010)),
        ("gaps.mp4", (4000, 5500)),
    ];
    check_composite("composite-difficult", X264, canvas, &clips);
}

#[test]
fn a_crop_keeps_the_chosen_part() {
    let job = job("crop");
    let (flat, turned) = (job.join("flat.mp4"), job.join("turned.mp4"));
    let make = |args: &[&str], output: &Path| {
        let mut ffmpeg = Command::new("ffmpeg");
        ffmpeg.args(["-v", "error"]).args(args).arg(output);
        assert!(ffmpeg.status().unwrap().success());
    };
    let picture = "testsrc2=size=320x180:rate=30:duration=3,format=yuv420p";
    make(&["-f", "lavfi", "-i", picture, "-c:v", "libx264"], &flat);
    let flat_name = flat.to_str().unwrap();
    let copy = ["-display_rotation", "90", "-i", flat_name, "-c", "copy"];
    make(&copy, &turned);
    for (file, ratio, position, size) in [
        (&flat, (9, 16), 0, (102, 180)),
        (&flat, (9, 16), 1000, (102, 180)),
        (&turned, (1, 1), 300, (180, 180)),
        (&turned, (4, 5), 1000, (180, 226)),
    ] {
        let source = Media::open(file.clone());
        let cut = source.plan((1000, 2000)).unwrap();
        let cropped = source.source().cropped(&source.info, ratio, position);
        let cropped = cropped.unwrap();
        let output = job.join(format!("{}-{position}.mp4", size.1));
        ffmpeg_run(ffmpeg::precise_cut(&cropped, &cut, X264, &output));
        let result = Media::open(output.clone());
        assert_eq!(result.video().size, size, "{file:?} {position}");
        assert_eq!(result.times.len() as u64, cut.frames);

        let area = cropped.crop.unwrap();
        let mut compare = Command::new("ffmpeg");
        compare.args(["-v", "info", "-ss", &format!("{}us", cut.seek_us), "-i"]);
        compare.arg(&source.file).arg("-i").arg(&output);
        let kept = format!("{}:{}:{}:{}", area.width, area.height, area.x, area.y);
        compare.arg("-lavfi").arg(format!(
            "[0:v]trim=end_frame=5,crop={kept}[a];[1:v]trim=end_frame=5[b];[a][b]psnr"
        ));
        let log = compare.args(["-f", "null", "-"]).output().unwrap().stderr;
        let log = String::from_utf8_lossy(&log);
        let average = log.split("average:").nth(1).unwrap_or_default();
        let average = average.split_whitespace().next().unwrap_or_default();
        let average = average.replace("inf", "99").parse::<f64>().unwrap_or(0.0);
        assert!(average > 28.0, "{file:?} {position}: {average}");
    }
}

#[test]
fn a_join_in_the_middle_of_a_wave_does_not_click() {
    let job = job("fades");
    let source = Media::test("cfr.mp4");
    let canvas = Canvas {
        size: (320, 180),
        fit: Fit::Letterbox,
        rate: FrameRate::new(30, 1).unwrap(),
    };
    let sound = |name: &str, range, has_fades: bool| -> Vec<i32> {
        let length = ClipLength {
            frames: 30,
            samples: 48_000,
            fades: Fades {
                start: has_fades,
                end: has_fades,
            },
        };
        let (cut, output) = (source.plan(range).unwrap(), job.join(name));
        let args = ffmpeg::composite_clip(&source.source(), &cut, length, &canvas, X264, &output);
        ffmpeg_run(args.unwrap());
        let mut decode = Command::new("ffmpeg");
        decode.args(["-v", "error", "-i"]).arg(&output);
        decode.args(["-map", "0:a:0", "-ac", "1", "-f", "s16le", "-"]);
        let bytes = decode.output().unwrap().stdout;
        let (samples, _) = bytes.as_chunks::<2>();
        samples
            .iter()
            .map(|&two| i16::from_le_bytes(two).into())
            .collect()
    };
    let (left, right) = ((1510, 2510), (3277, 4277));
    let plain = [sound("a.mov", left, false), sound("b.mov", right, false)];
    let faded = [sound("c.mov", left, true), sound("d.mov", right, true)];
    let jump = |clips: &[Vec<i32>; 2]| (clips[1][0] - clips[0][47_999]).abs();
    let steps = plain[0].windows(2).map(|two| (two[1] - two[0]).abs());
    let usual = steps.max().unwrap();
    assert!(jump(&plain) > 2 * usual, "{} {usual}", jump(&plain));
    assert!(jump(&faded) <= usual, "{} {usual}", jump(&faded));
    for (plain, faded) in plain.iter().zip(&faded) {
        assert_eq!(faded.len(), 48_000);
        assert_eq!(plain[240..47_760], faded[240..47_760]);
    }
}

/// The sound of a file as mono samples at 48 kHz.
fn samples(file: &Path) -> Vec<i16> {
    let mut decode = Command::new("ffmpeg");
    decode.args(["-v", "error", "-i"]).arg(file);
    decode.args([
        "-map", "0:a:0", "-ac", "1", "-ar", "48000", "-f", "s16le", "-",
    ]);
    let bytes = decode.output().unwrap().stdout;
    let (samples, _) = bytes.as_chunks::<2>();
    samples.iter().map(|&two| i16::from_le_bytes(two)).collect()
}

/// Where the middle of the tone in `sound` is, and how often it swings per second.
fn tone_middle_and_pitch(sound: &[i16]) -> (i64, f64) {
    let is_loud = |s: &i16| s.unsigned_abs() > 3000;
    let start = sound.iter().position(is_loud).unwrap();
    let end = sound.iter().rposition(is_loud).unwrap();
    // Away from both ends of the tone.
    let steady = &sound[start + 2400..end - 2400];
    let rises: Vec<_> = steady
        .windows(2)
        .enumerate()
        .filter(|(_, two)| two[0] < 0 && two[1] >= 0)
        .map(|(at, _)| at)
        .collect();
    let span = rises[rises.len() - 1] - rises[0];
    let pitch = (rises.len() - 1) as f64 * 48_000.0 / span as f64;
    ((start + end) as i64 / 2 * SECOND / 48_000, pitch)
}

/// Three seconds at 30 frames per second, with a tone of 440 Hz from 1.0 to 1.5 seconds.
fn marked_source(dir: &Path) -> Media {
    let file = dir.join("marked.mp4");
    let picture = "nullsrc=s=320x180:r=30:d=3,format=yuv420p,\
        geq=lum='16+mod(N*7,211)':cb=128:cr=128,\
        setparams=colorspace=bt709:color_trc=bt709:color_primaries=bt709:range=tv";
    let tone = "aevalsrc='between(t,1,1.5)*0.5*sin(2*PI*440*t)':s=48000:d=3";
    let status = Command::new(find("ffmpeg"))
        .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", picture])
        .args(["-f", "lavfi", "-i", tone])
        .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "12"])
        .args(["-c:a", "aac", "-b:a", "128k"])
        .arg(&file)
        .status()
        .unwrap();
    assert!(status.success());
    Media::open(file)
}

#[test]
fn another_speed_keeps_picture_and_sound_together_and_the_pitch() {
    let job = job("speed");
    let source = marked_source(&job);
    let cut = source.plan((0, 2000)).unwrap();
    assert_eq!((cut.frames, cut.length_us), (60, 2_000_000));
    for (pct, frames, length_us) in [(200, 30, 1_000_000), (50, 120, 4_000_000)] {
        let speed = Speed::new(pct).unwrap();
        let output = job.join(format!("{pct}.mp4"));
        let retimed = source.source().at_speed(&source.info, speed);
        let done = ffmpeg_run(ffmpeg::precise_cut(&retimed, &cut, X264, &output));
        let out_time = done.out_time_us as i64;
        assert_near(out_time, length_us as i64, 100_000, "progress");

        let result = check_encoded(output.clone(), true, frames, length_us);
        assert_eq!(result.video().average_rate, (30, 1), "{pct}");
        // Every picture tells which frame of the source it is.
        let shown: Vec<_> = (0..frames as usize)
            .map(|n| source.levels[n * pct as usize / 100])
            .collect();
        assert_same_pictures(&result.levels, &shown);
        for (n, &time) in result.times.iter().enumerate() {
            assert_near(time, n as i64 * SECOND / 30, 20, "frame time");
        }

        let sound_only = job.join(format!("{pct}.m4a"));
        ffmpeg_run(ffmpeg::sound(
            &source.file,
            &source.info,
            0,
            cut.length_us,
            speed,
            SoundCodec::Aac,
            None,
            Fade::NONE,
            &sound_only,
        ));
        // The middle of the tone was 1.25 seconds into the source.
        let expected = SECOND * 125 / i64::from(pct);
        for file in [&output, &sound_only] {
            let sound = samples(file);
            let (middle, pitch) = tone_middle_and_pitch(&sound);
            assert_near(middle, expected, SECOND / 30, "middle of the tone");
            assert!((pitch - 440.0).abs() <= 8.8, "{pct}: {pitch} Hz");
            let length = sound.len() as i64 * SECOND / 48_000;
            assert_near(length, length_us as i64, SECOND / 20, "length");
        }
    }
}

#[test]
fn sound_with_a_low_sample_rate_stays_in_its_place() {
    let job = job("low-rate");
    let source = job.join("source.wav");
    let tone = "aevalsrc='between(t,1,1.5)*0.5*sin(2*PI*440*t)':s=22050:d=3";
    let status = Command::new(find("ffmpeg"))
        .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", tone])
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());
    let info = ffprobe::read_info(&run("ffprobe", ffprobe::info(&source))).unwrap();
    for (name, codec) in [("mp3", SoundCodec::Mp3), ("m4a", SoundCodec::Aac)] {
        let output = job.join(format!("sound.{name}"));
        let length_us = 3_000_000;
        ffmpeg_run(ffmpeg::sound(
            &source,
            &info,
            0,
            length_us,
            Speed::NORMAL,
            codec,
            None,
            Fade::NONE,
            &output,
        ));
        let (middle, _) = tone_middle_and_pitch(&samples(&output));
        assert_near(middle, SECOND * 5 / 4, 5_000, name);
    }
}

/// The loudness of the samples from `from_ms` on for `length_ms`.
fn rms(sound: &[i16], from_ms: usize, length_ms: usize) -> f64 {
    let part = &sound[from_ms * 48..(from_ms + length_ms) * 48];
    let power: f64 = part.iter().map(|&s| f64::from(s).powi(2)).sum();
    (power / part.len() as f64).sqrt()
}

/// The faded sound is quiet at both ends and unchanged in the middle.
fn assert_soft_ends(plain: &[i16], faded: &[i16], length_us: u64, name: &str) {
    let length_ms = length_us as usize / 1000;
    for from_ms in [0, length_ms - 60] {
        let (before, after) = (rms(plain, from_ms, 40), rms(faded, from_ms, 40));
        assert!(before > 500.0, "{name}: {before} at {from_ms} ms");
        assert!(
            after < before * 0.25,
            "{name}: {after} of {before} at {from_ms} ms"
        );
    }
    let middle = length_ms / 2;
    let (before, after) = (rms(plain, middle, 100), rms(faded, middle, 100));
    assert!(
        (after / before - 1.0).abs() < 0.05,
        "{name}: {after} of {before}"
    );
}

#[test]
fn a_fade_softens_the_start_and_the_end_of_picture_and_sound() {
    let job = job("fade");
    let source = Media::test("cfr.mp4");
    // Starts and ends on bright pictures at both speeds.
    let cut = source.plan((900, 2900)).unwrap();
    for (name, pct) in [("normal", 100), ("double", 200)] {
        let speed = Speed::new(pct).unwrap();
        let retimed = source.source().at_speed(&source.info, speed);
        let (frames, length_us) = retimed.output_length(&cut);
        let cut_to = |fade: Fade| {
            let output = job.join(format!("{name}-{}.mp4", fade.ms()));
            let args = ffmpeg::precise_cut(&retimed.faded(fade), &cut, X264, &output);
            ffmpeg_run(args);
            check_encoded(output, true, frames, length_us)
        };
        let (plain, faded) = (cut_to(Fade::NONE), cut_to(Fade::MS_500));
        let (first, last) = (0, frames as usize - 1);
        // The pictures of this range are bright at both ends, and black is 16.
        assert!(
            plain.levels[first] > 100 && plain.levels[last] > 100,
            "{name}"
        );
        assert!(faded.levels[first] <= 20, "{name}: {}", faded.levels[first]);
        assert!(
            faded.levels[last] < 16 + (plain.levels[last] - 16) / 4,
            "{name}: {} of {}",
            faded.levels[last],
            plain.levels[last]
        );
        let middle = frames as usize / 2;
        assert_near(
            i64::from(faded.levels[middle]),
            i64::from(plain.levels[middle]),
            2,
            name,
        );
        assert_soft_ends(
            &samples(&plain.file),
            &samples(&faded.file),
            length_us,
            name,
        );
    }

    for (name, codec) in [("m4a", SoundCodec::Aac), ("mp3", SoundCodec::Mp3)] {
        let save = |fade: Fade| {
            let output = job.join(format!("sound-{}.{name}", fade.ms()));
            ffmpeg_run(ffmpeg::sound(
                &source.file,
                &source.info,
                0,
                cut.length_us,
                Speed::NORMAL,
                codec,
                None,
                fade,
                &output,
            ));
            run("ffmpeg", ffmpeg::sound_decode_check(&output));
            samples(&output)
        };
        let (plain, faded) = (save(Fade::NONE), save(Fade::MS_500));
        let length = faded.len() as i64 * SECOND / 48_000;
        assert_near(length, cut.length_us as i64, SECOND / 20, name);
        assert_soft_ends(&plain, &faded, cut.length_us, name);
    }
}

#[test]
fn a_picture_that_stays_for_long_can_change_its_speed() {
    let source = Media::test("slides.mp4");
    let job = job("speed-held");
    let cut = source.plan((400, 1400)).unwrap();
    assert!(cut.held.is_some());
    for (pct, frames) in [(200, 15), (50, 60)] {
        let retimed = source
            .source()
            .at_speed(&source.info, Speed::new(pct).unwrap());
        let output = job.join(format!("{pct}.mp4"));
        ffmpeg_run(ffmpeg::precise_cut(&retimed, &cut, X264, &output));
        let length_us = frames * 1_000_000 / 30;
        let result = check_encoded(output, true, frames, length_us);
        let still = vec![source.levels[0]; frames as usize];
        assert_same_pictures(&result.levels, &still);
    }
}

#[test]
fn failures_are_noticed() {
    let job = job("failures");
    let source = Media::test("cfr.mp4");
    let fail = |args, stage| {
        let output = start("ffmpeg", args);
        assert!(!output.status.success());
        let stderr = output.log;
        ffmpeg_error(&stderr, stage, &Private::default()).code
    };

    let nowhere = job.join("missing").join("out.mp4");
    let code = fail(ffmpeg::copy(&source.file, &nowhere), Stage::Write);
    assert_eq!(code, ErrorCode::OutputWriteFailed);

    let mut bytes = fs::read(&source.file).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle..middle + 2000].fill(0x55);
    let damaged = job.join("damaged.mp4");
    fs::write(&damaged, bytes).unwrap();
    let code = fail(ffmpeg::decode_check(&damaged), Stage::Verify);
    assert_eq!(code, ErrorCode::OutputVerifyFailed);
}

#[test]
#[ignore = "depends on the graphics card: checks the other encoders that work here"]
fn other_encoders() {
    let job = job("encoders");
    let source = Media::test("cfr.mp4");
    let range = (1510, 2510);
    let cut = source.plan(range).unwrap();
    for encoder in Encoder::ALL {
        let name = encoder.name();
        let output = job.join(format!("{name}.mp4"));
        let args = ffmpeg::precise_cut(&source.source(), &cut, encoder, &output);
        let result = start("ffmpeg", args);
        if !result.status.success() {
            let errors = result.log;
            println!("{name}: {}", errors.lines().next().unwrap_or(""));
            continue;
        }
        let result = check_encoded(output, true, cut.frames, cut.length_us);
        assert_same_pictures(&result.levels, &source.levels[source.within(range)]);

        let output = job.join(format!("{name}-preview.mp4"));
        ffmpeg_run(ffmpeg::proxy(&source.source(), encoder, &output).unwrap());
        assert_same_pictures(&Media::open(output).levels, &source.levels);

        let canvas = Canvas {
            size: (320, 180),
            fit: Fit::BlurPad,
            rate: FrameRate::new(30_000, 1001).unwrap(),
        };
        check_composite(&format!("composite-{name}"), encoder, canvas, &MIXED);
        println!("{name}: works");
    }
}
