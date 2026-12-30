//! Fixes every argument of docs/03 §3.3. The files in `tests/fixtures/arguments/` hold one argument
//! per line.

use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

use ask2clip_core::dto::{JsRuntime, Platform, Quality, ShortEdge};
use ask2clip_core::edl::Fit;
use ask2clip_core::engine::Args;
use ask2clip_core::engine::ffmpeg::{
    self, Budget, BudgetPass, Canvas, ClipLength, Color, Encoder, Fades, GifSize, SoundCodec,
    Source,
};
use ask2clip_core::engine::ffprobe::{self, AudioStream, MediaInfo, StreamKind};
use ask2clip_core::engine::ytdlp::{Fetch, Pick, YtDlp};
use ask2clip_core::geometry::CropArea;
use ask2clip_core::source::SourceUrl;
use ask2clip_core::time::{Fade, FrameRate, HeldFrame, PreciseCut, Retime, Speed};

type Cases = Vec<(String, Args)>;

fn case(name: impl Into<String>, args: Args) -> (String, Args) {
    (name.into(), args)
}

fn with_sound(sample_rate: u32) -> MediaInfo {
    MediaInfo {
        is_mpeg_ts: false,
        is_matroska: false,
        start_us: None,
        duration_us: None,
        video: Vec::new(),
        audio: vec![AudioStream {
            codec: "aac".into(),
            sample_rate: Some(sample_rate),
            channels: Some(2),
            start_us: None,
            duration_us: None,
        }],
    }
}

fn ytdlp_cases() -> Cases {
    let tool = YtDlp {
        js_runtime: Some((JsRuntime::Deno, Path::new("<deno>"))),
        allow_remote_components: false,
        ffmpeg_dir: Some(Path::new("<ffmpeg folder>")),
        cache_dir: Path::new("<cache>/yt-dlp"),
        job_dir: Path::new("<job>"),
        paced: false,
        bounded_requests: false,
    };
    let url = |platform, id, url| SourceUrl::new(platform, id, url).unwrap();
    let youtube = url(
        Platform::Youtube,
        "aaaaaaaaaaa",
        "https://www.youtube.com/watch?v=aaaaaaaaaaa",
    );
    let tiktok = url(
        Platform::Tiktok,
        "7",
        "https://www.tiktok.com/@user/video/7",
    );
    let x = url(Platform::X, "9", "https://x.com/i/status/9");
    let saved = Some(Path::new("<job>/lookup.json"));
    let cookies = Path::new("<job>/cookies.txt");
    let whole = |lookup| Fetch::Whole { lookup };
    let section = |lookup| Fetch::Section {
        from_ms: 605_250,
        to_ms: 642_500,
        lookup,
    };
    let limit = Quality::MaxShortEdge(ShortEdge::P1080);
    let original = Quality::Original;
    vec![
        case("lookup", tool.lookup(&youtube, None)),
        case("lookup, TikTok", tool.lookup(&tiktok, None)),
        case("lookup, X, with cookies", tool.lookup(&x, Some(cookies))),
        case("lookup, one of several, no JavaScript or FFmpeg", {
            let bare = YtDlp {
                js_runtime: None,
                ffmpeg_dir: None,
                paced: true,
                ..tool
            };
            bare.lookup(&youtube, None)
        }),
        case("lookup, Node.js, remote components", {
            let open = YtDlp {
                js_runtime: Some((JsRuntime::Node, Path::new("<node>"))),
                allow_remote_components: true,
                ..tool
            };
            open.lookup(&youtube, None)
        }),
        case(
            "search",
            tool.search(" --exec  battery\n\u{0}recycling 재활용 ")
                .unwrap(),
        ),
        case(
            "subtitles, one of several",
            YtDlp {
                paced: true,
                ..tool
            }
            .subtitles(&youtube, "zh-Hans", None)
            .unwrap(),
        ),
        case(
            "subtitles, looked up before",
            tool.subtitles(&youtube, "en", saved).unwrap(),
        ),
        case(
            "whole video",
            tool.download(&youtube, Pick::Copy(original), whole(None)),
        ),
        case(
            "whole video, 1080p, saved lookup",
            tool.download(&youtube, Pick::Copy(limit), whole(saved)),
        ),
        case(
            "whole video for encoding, 1080p",
            tool.download(&youtube, Pick::Encode(limit), whole(None)),
        ),
        case(
            "whole video, one of several",
            YtDlp {
                paced: true,
                ..tool
            }
            .download(&youtube, Pick::Copy(original), whole(None)),
        ),
        case(
            "section",
            tool.download(&youtube, Pick::Copy(original), section(None)),
        ),
        case(
            "section for encoding, saved lookup",
            tool.download(&youtube, Pick::Encode(original), section(saved)),
        ),
        case(
            "preview section",
            tool.download(&youtube, Pick::Preview, section(None)),
        ),
        case("section, bounded requests", {
            let bounded = YtDlp {
                bounded_requests: true,
                ..tool
            };
            bounded.download(&youtube, Pick::Copy(original), section(None))
        }),
        case("section, TikTok, bounded requests", {
            let bounded = YtDlp {
                bounded_requests: true,
                ..tool
            };
            bounded.download(&tiktok, Pick::Copy(original), section(None))
        }),
        case(
            "whole video with cookies",
            tool.download(&x, Pick::Copy(original), Fetch::WithCookies(cookies)),
        ),
    ]
}

fn ffprobe_cases() -> Cases {
    let file = Path::new("<job>/source.mkv");
    vec![
        case("file", ffprobe::info(file)),
        case("frames", ffprobe::frames(file, None)),
        case(
            "frames around a cut",
            ffprobe::frames(file, Some((615_250, 642_500))),
        ),
        case(
            "frames around a cut near the start",
            ffprobe::frames(file, Some((4000, 9000))),
        ),
        case("range of the video", ffprobe::span(file, StreamKind::Video)),
        case("range of the audio", ffprobe::span(file, StreamKind::Audio)),
    ]
}

fn ffmpeg_cases() -> Cases {
    let rate = |num, den| FrameRate::new(num, den).unwrap();
    let source = Source {
        file: Path::new("<job>/source.mp4"),
        shape: (16, 9),
        short_edge: 1080,
        color: Color::Tagged,
        has_audio: true,
        is_mono: false,
        crop: None,
        retime: None,
        fade: Fade::NONE,
    };
    let silent = Source {
        has_audio: false,
        ..source
    };
    let cut = PreciseCut {
        seek_us: 10_010_000,
        frames: 150,
        length_us: 5_005_000,
        held: None,
    };
    let held = PreciseCut {
        seek_us: 8_000_000,
        frames: 150,
        length_us: 5_000_000,
        held: Some(HeldFrame {
            skip_us: 2_010_000,
            rate: rate(30, 1),
        }),
    };
    let mp4 = Path::new("<job>/out.mp4");
    let mkv = Path::new("<job>/source.mkv");
    let x264 = Encoder::Libx264;
    let mut cases = vec![
        case("whole video", ffmpeg::copy(source.file, mp4)),
        case(
            "whole video, MKV",
            ffmpeg::copy(mkv, Path::new("<job>/out.mkv")),
        ),
        case(
            "MKV to WebM",
            ffmpeg::copy(mkv, Path::new("<job>/preview.webm")),
        ),
        case(
            "MPEG-TS to MP4",
            ffmpeg::copy(Path::new("<job>/source.ts"), Path::new("<job>/source.mp4")),
        ),
        case(
            "fast cut",
            ffmpeg::fast_cut(source.file, 10_250_000, 5_000_000, mp4),
        ),
        case(
            "fast cut, MKV",
            ffmpeg::fast_cut(mkv, 10_250_000, 5_000_000, Path::new("<job>/out.mkv")),
        ),
        case(
            "precise cut, no audio",
            ffmpeg::precise_cut(&silent, &cut, x264, mp4),
        ),
        case(
            "precise cut, held frame",
            ffmpeg::precise_cut(&source, &held, x264, mp4),
        ),
    ];
    for (name, color) in [
        ("BT.601 assumed", Color::AssumeBt601),
        ("BT.709 assumed", Color::AssumeBt709),
        ("HDR", Color::Hdr),
    ] {
        let source = Source { color, ..source };
        cases.push(case(
            format!("precise cut, {name}"),
            ffmpeg::precise_cut(&source, &cut, x264, mp4),
        ));
    }

    let cropped = Source {
        shape: (76, 135),
        short_edge: 608,
        crop: Some(CropArea {
            width: 608,
            height: 1080,
            x: 1312,
            y: 0,
        }),
        ..source
    };
    cases.push(case(
        "precise cut, cropped",
        ffmpeg::precise_cut(&cropped, &cut, x264, mp4),
    ));
    cases.push(case(
        "precise cut, cropped, held frame",
        ffmpeg::precise_cut(&cropped, &held, x264, mp4),
    ));

    let whole = Budget {
        video_bps: 4_000_000,
        audio_bps: 128_000,
        size: None,
    };
    let smaller = Budget {
        video_bps: 150_000,
        audio_bps: 64_000,
        size: Some((640, 360)),
    };
    let write = |audio_norm_filter| BudgetPass::Write {
        audio_norm_filter,
        output: mp4,
    };
    let within = |source, cut, budget, pass| ffmpeg::precise_cut_within(source, cut, budget, pass);
    cases.extend([
        case(
            "precise cut, target size, first pass",
            within(&source, &cut, &whole, BudgetPass::Measure),
        ),
        case(
            "precise cut, target size, second pass",
            within(&source, &cut, &whole, write(None)),
        ),
        case(
            "precise cut, target size, smaller picture, held frame, loudness",
            within(&source, &held, &smaller, write(Some("<loudness>"))),
        ),
        case(
            "precise cut, target size, no audio",
            within(&silent, &cut, &smaller, write(None)),
        ),
    ]);

    let clip = |source: &Source, cut, fit, rate| {
        let canvas = Canvas {
            size: (1080, 1920),
            fit,
            rate,
        };
        let length = ClipLength {
            frames: 150,
            samples: 240_240,
            fades: Fades {
                start: true,
                end: true,
            },
        };
        let output = PathBuf::from(format!("<job>/{}", ffmpeg::clip_name(0)));
        ffmpeg::composite_clip(source, cut, length, &canvas, x264, &output).unwrap()
    };
    let gif = |source| {
        let size = GifSize {
            width: 480,
            height: 270,
            rate: 15,
        };
        ffmpeg::gif(
            source,
            10_250_000,
            5_000_000,
            size,
            Path::new("<job>/out.gif"),
        )
    };
    let ntsc = rate(30_000, 1001);
    let hdr = Source {
        color: Color::Hdr,
        ..source
    };
    cases.extend([
        case("clip, letterbox", clip(&source, &cut, Fit::Letterbox, ntsc)),
        case(
            "clip, crop, no audio",
            clip(&silent, &cut, Fit::CropCenter, ntsc),
        ),
        case(
            "clip, blur, held frame, 25 fps",
            clip(&source, &held, Fit::BlurPad, rate(25, 1)),
        ),
        case("clip, blur, HDR", clip(&hdr, &cut, Fit::BlurPad, ntsc)),
        case(
            "joined clips",
            ffmpeg::join_clips(Path::new("<job>/list.txt"), None, mp4),
        ),
        case(
            "joined clips, with chapters",
            ffmpeg::join_clips(
                Path::new("<job>/list.txt"),
                Some(Path::new("<job>/chapters.txt")),
                mp4,
            ),
        ),
        case("decode check", ffmpeg::decode_check(mp4)),
        case(
            "sound, M4A",
            ffmpeg::sound(
                source.file,
                &with_sound(48_000),
                10_250_000,
                5_000_000,
                Speed::NORMAL,
                SoundCodec::Aac,
                None,
                Fade::NONE,
                Path::new("<job>/out.m4a"),
            ),
        ),
        case(
            "sound, MP3, loudness",
            ffmpeg::sound(
                source.file,
                &with_sound(48_000),
                10_250_000,
                5_000_000,
                Speed::NORMAL,
                SoundCodec::Mp3,
                Some("<loudness>"),
                Fade::NONE,
                Path::new("<job>/out.mp3"),
            ),
        ),
        case(
            "sound, MP3, low sample rate",
            ffmpeg::sound(
                source.file,
                &with_sound(22_050),
                10_250_000,
                5_000_000,
                Speed::NORMAL,
                SoundCodec::Mp3,
                None,
                Fade::NONE,
                Path::new("<job>/out.mp3"),
            ),
        ),
        case(
            "decode check, sound",
            ffmpeg::sound_decode_check(Path::new("<job>/out.mp3")),
        ),
        case("GIF", gif(&source)),
        case("GIF, HDR", gif(&hdr)),
        case(
            "picture",
            ffmpeg::still(
                &source,
                10_250_000,
                (1920, 1080),
                Path::new("<job>/out.png"),
            ),
        ),
        case(
            "picture, cropped, HDR",
            ffmpeg::still(
                &Source {
                    color: Color::Hdr,
                    ..cropped
                },
                10_250_000,
                (608, 1080),
                Path::new("<job>/out.png"),
            ),
        ),
        case(
            "preview copy, no audio, HDR",
            ffmpeg::proxy(
                &Source {
                    has_audio: false,
                    ..hdr
                },
                x264,
                mp4,
            )
            .unwrap(),
        ),
    ]);
    for encoder in Encoder::ALL {
        let name = encoder.name();
        cases.extend([
            case(
                format!("precise cut, {name}"),
                ffmpeg::precise_cut(&source, &cut, encoder, mp4),
            ),
            case(
                format!("preview copy, {name}"),
                ffmpeg::proxy(&source, encoder, mp4).unwrap(),
            ),
        ]);
    }

    let speed = |pct| Speed::new(pct).unwrap();
    let retimed = |source: Source<'static>, pct| Source {
        retime: Retime::new(speed(pct), (30_000, 1001)),
        ..source
    };
    let faster = retimed(source, 200);
    let slower = retimed(source, 50);
    let sped_sound = |pct, codec, norm| {
        ffmpeg::sound(
            Path::new("<job>/source.mp4"),
            &with_sound(48_000),
            10_250_000,
            5_000_000,
            speed(pct),
            codec,
            norm,
            Fade::NONE,
            Path::new("<job>/out.mp3"),
        )
    };
    cases.extend([
        case(
            "precise cut, one audio channel",
            ffmpeg::precise_cut(
                &Source {
                    is_mono: true,
                    ..source
                },
                &cut,
                x264,
                mp4,
            ),
        ),
        case(
            "precise cut, 2x",
            ffmpeg::precise_cut(&faster, &cut, x264, mp4),
        ),
        case(
            "precise cut, 0.5x, held frame",
            ffmpeg::precise_cut(&slower, &held, x264, mp4),
        ),
        case(
            "precise cut, 1.25x, no audio",
            ffmpeg::precise_cut(&retimed(silent, 125), &cut, x264, mp4),
        ),
        case(
            "precise cut, 0.75x, target size, loudness",
            ffmpeg::precise_cut_within(
                &retimed(source, 75),
                &cut,
                &whole,
                BudgetPass::Write {
                    audio_norm_filter: Some("<loudness>"),
                    output: mp4,
                },
            ),
        ),
        case(
            "sound, 1.5x, loudness",
            sped_sound(150, SoundCodec::Mp3, Some("<loudness>")),
        ),
        case("GIF, 2x", gif(&faster)),
        case("GIF, 0.5x, HDR", gif(&retimed(hdr, 50))),
        case(
            "precise cut, fade 0.5s",
            ffmpeg::precise_cut(&source.faded(Fade::MS_500), &cut, x264, mp4),
        ),
        case(
            "precise cut, 0.5x, held frame, fade 1s",
            ffmpeg::precise_cut(&slower.faded(Fade::MS_1000), &held, x264, mp4),
        ),
        case(
            "sound, M4A, fade 0.5s",
            ffmpeg::sound(
                source.file,
                &with_sound(48_000),
                10_250_000,
                5_000_000,
                Speed::NORMAL,
                SoundCodec::Aac,
                None,
                Fade::MS_500,
                Path::new("<job>/out.m4a"),
            ),
        ),
        case(
            "sound, MP3, 1.5x, loudness, fade 1s",
            ffmpeg::sound(
                Path::new("<job>/source.mp4"),
                &with_sound(48_000),
                10_250_000,
                2_400_000,
                speed(150),
                SoundCodec::Mp3,
                Some("<loudness>"),
                Fade::MS_1000,
                Path::new("<job>/out.mp3"),
            ),
        ),
    ]);
    cases
}

fn file(tool: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    root.join(format!("tests/fixtures/arguments/{tool}.txt"))
}

fn render(cases: Cases) -> Vec<String> {
    let render = |(name, args): (String, Args)| {
        let mut text = format!("# {name}\n");
        for arg in args {
            writeln!(text, "{}", arg.to_str().unwrap()).unwrap();
        }
        text
    };
    cases.into_iter().map(render).collect()
}

fn check(tool: &str, cases: Cases) {
    let expected = fs::read_to_string(file(tool)).unwrap_or_default();
    let expected: Vec<_> = expected.split_inclusive("\n\n").collect();
    let actual = render(cases);
    for (actual, expected) in actual.iter().zip(&expected) {
        assert_eq!(actual.trim_end(), expected.trim_end());
    }
    assert_eq!(actual.len(), expected.len(), "number of cases");
}

#[test]
fn ytdlp() {
    check("yt-dlp", ytdlp_cases());
}

#[test]
fn ffprobe() {
    check("ffprobe", ffprobe_cases());
}

#[test]
fn ffmpeg() {
    check("ffmpeg", ffmpeg_cases());
}

#[test]
#[ignore = "writes the files after a wanted change: compare them with docs/03 §3.3"]
fn write_arguments() {
    for (tool, cases) in [
        ("yt-dlp", ytdlp_cases()),
        ("ffprobe", ffprobe_cases()),
        ("ffmpeg", ffmpeg_cases()),
    ] {
        fs::write(file(tool), render(cases).join("\n")).unwrap();
    }
}

#[test]
fn text_that_is_not_an_argument() {
    let folder = Path::new("<job>");
    let tool = YtDlp {
        js_runtime: None,
        allow_remote_components: false,
        ffmpeg_dir: None,
        cache_dir: folder,
        job_dir: folder,
        paced: false,
        bounded_requests: false,
    };
    assert_eq!(tool.search(" \t\n"), None);

    let address = "https://x.com/i/status/9";
    let url = SourceUrl::new(Platform::X, "9", address).unwrap();
    for language in ["", "all", "-en", "en.*", "en,ko", "en US", "한국어"] {
        assert_eq!(tool.subtitles(&url, language, None), None, "{language}");
    }
    assert!(tool.subtitles(&url, "en-nP7-2PuUl7o", None).is_some());

    for (id, address) in [
        ("9", "--exec=calc"),
        ("9", "http://x.com/i/status/9"),
        ("9", "https://x.com/i/status/9 --exec"),
        ("8", address),
    ] {
        assert_eq!(SourceUrl::new(Platform::X, id, address), None, "{address}");
    }
}

#[test]
fn clip_lists() {
    let rate = FrameRate::new(24_000, 1001).unwrap();
    assert_eq!(
        ffmpeg::clip_list(rate, &[7, 7]),
        "file 'clip_000.mov'\nduration 0.291958\nfile 'clip_001.mov'\nduration 0.291959\n"
    );
}
