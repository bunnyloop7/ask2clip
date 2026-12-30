//! docs/03 §3.2 and §3.3, `yt-dlp`.

use std::ffi::OsString;
use std::path::Path;

use super::{Args, from_ms as seconds};
use crate::dto::{JsRuntime, Platform, Quality};
use crate::source::SourceUrl;

/// YouTube marks formats that it enlarged with AI by `-sr`. They are not the original.
const FORMAT: &str = "bv*[format_id!$=-sr]+ba/b[format_id!$=-sr]";
const PREVIEW_FORMAT: &str = "b[ext=mp4][vcodec^=avc1][acodec!=none][height<=480]/\
    bv*[protocol^=m3u8][height<=480]+ba[protocol^=m3u8]/\
    b[height<=480]/bv*[format_id!$=-sr]+ba/b[format_id!$=-sr]";
/// Decides between formats of the same size: those that fit into MP4, and H.264 among them.
const MP4_FIRST: &str = "vext,aext,vcodec:h264";
const CONTAINERS: &str = "mp4/mkv";
/// Read by [`super::progress`].
const PROGRESS: &str = "download:A2CP %(progress.downloaded_bytes)s %(progress.total_bytes)s \
    %(progress.total_bytes_estimate)s %(progress.speed)s %(progress.eta)s";
/// FFmpeg gets sections and says nothing until the end, so their size has to be known before.
const EXPECTED: &str = "before_dl:A2CE %(filesize,filesize_approx)s %(duration)s";
const FINISHED: &str = "after_move:A2CF %(format_id)s %(ext)s";
const SEARCH_RESULTS: u32 = 10;
/// YouTube slows down a single long request. `yt-dlp` asks for pieces of this size itself, but
/// leaves sections to FFmpeg.
const SECTION_REQUEST: &str = "-request_size 10485760";
/// FFmpeg gives up on a lost connection, and may even call the part it has a complete file. With
/// this it goes on where it stopped, but not after an HTTP error.
const SECTION_RECONNECT: &str = "-reconnect 1 -reconnect_delay_max 5";

/// What all runs of `yt-dlp` have in common.
#[derive(Debug, Clone, Copy)]
pub struct YtDlp<'a> {
    /// Without one, YouTube offers fewer formats.
    pub js_runtime: Option<(JsRuntime, &'a Path)>,
    pub allow_remote_components: bool,
    /// The folder with `ffmpeg` and `ffprobe`.
    pub ffmpeg_dir: Option<&'a Path>,
    pub cache_dir: &'a Path,
    pub job_dir: &'a Path,
    /// Pauses between requests, for work that goes through several videos.
    pub paced: bool,
    /// FFmpeg knows `-request_size`.
    pub bounded_requests: bool,
}

/// Which of the formats of a video to take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// For files that keep their streams.
    Copy(Quality),
    /// For files that are encoded again. Prefers SDR over a larger HDR picture.
    Encode(Quality),
    Preview,
}

impl Pick {
    fn format(self) -> &'static str {
        match self {
            Self::Preview => PREVIEW_FORMAT,
            Self::Copy(_) | Self::Encode(_) => FORMAT,
        }
    }

    fn sort(self) -> String {
        let size = |quality| match quality {
            Quality::Original => "res".to_owned(),
            Quality::MaxShortEdge(edge) => format!("res:{}", u32::from(edge)),
        };
        match self {
            Self::Copy(quality) if quality.prefers_mp4() => {
                format!("{},fps,proto,{MP4_FIRST}", size(quality))
            }
            Self::Copy(quality) => format!("{},fps,proto", size(quality)),
            Self::Encode(quality) => format!("hdr:SDR,{},fps,proto", size(quality)),
            Self::Preview => "hdr:SDR,res:480,fps,proto".to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fetch<'a> {
    Whole {
        /// Output of a recent lookup of the same video, to skip looking it up again.
        lookup: Option<&'a Path>,
    },
    Section {
        from_ms: u64,
        to_ms: u64,
        lookup: Option<&'a Path>,
    },
    /// Always the whole file: for a section `yt-dlp` would put the cookies on the command line of
    /// FFmpeg, where other programs can read them.
    WithCookies(&'a Path),
}

impl YtDlp<'_> {
    /// Prints everything known about the video as JSON.
    pub fn lookup(&self, url: &SourceUrl, cookies: Option<&Path>) -> Args {
        let mut args = self
            .common(extractors(url.platform()))
            .with(["-J", "-f", FORMAT, "-S"])
            .value(Pick::Copy(Quality::Original).sort())
            .with(["--merge-output-format", CONTAINERS]);
        if let Some(file) = cookies {
            args = args.option("--cookies", file);
        }
        args.option("--", url.as_str())
    }

    /// `None` if the text holds nothing to search for.
    pub fn search(&self, text: &str) -> Option<Args> {
        let words: Vec<_> = text
            .split(|c: char| c.is_whitespace() || c.is_control())
            .filter(|word| !word.is_empty())
            .collect();
        if words.is_empty() {
            return None;
        }
        let query = format!("ytsearch{SEARCH_RESULTS}:{}", words.join(" "));
        let args = self.common("youtube:search");
        Some(args.with(["-J", "--flat-playlist"]).value(query))
    }

    /// Writes `subs.<language>.vtt`. `None` if `language` is not a plain tag: `yt-dlp` reads the
    /// value as a pattern.
    pub fn subtitles(
        &self,
        url: &SourceUrl,
        language: &str,
        lookup: Option<&Path>,
    ) -> Option<Args> {
        let is_tag = language.starts_with(|c: char| c.is_ascii_alphanumeric())
            && language != "all"
            && language
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        is_tag.then(|| {
            let args = self
                .common(extractors(url.platform()))
                .with(["--skip-download", "--write-subs", "--write-auto-subs"])
                .with(["--sub-langs", language, "--sub-format", "vtt"])
                .with(["--extractor-args", "youtube:skip=translated_subs"])
                .option("-P", self.job_dir)
                .with(["-o", "subs.%(ext)s"]);
            take_from(args, url, lookup)
        })
    }

    /// Writes `source.<extension>`.
    pub fn download(&self, url: &SourceUrl, pick: Pick, fetch: Fetch) -> Args {
        let mut args = self
            .common(extractors(url.platform()))
            .with(["-f", pick.format(), "-S"])
            .value(pick.sort())
            .option("-P", self.job_dir)
            .with(["-o", "source.%(ext)s", "--merge-output-format", CONTAINERS])
            .with(["--newline", "--progress", "--progress-template", PROGRESS])
            .with(["--print", FINISHED])
            // A skipped piece would leave a gap in a file that looks complete.
            .with(["--abort-on-unavailable-fragments"]);
        // Sections are read by FFmpeg, and work that goes through several videos stays slow.
        if !self.paced && !matches!(fetch, Fetch::Section { .. }) {
            args = args.with(["--concurrent-fragments", "4"]);
        }
        let lookup = match fetch {
            Fetch::Whole { lookup } => lookup,
            Fetch::Section {
                from_ms,
                to_ms,
                lookup,
            } => {
                let section = format!("*{}-{}", seconds(from_ms), seconds(to_ms));
                let mut input = format!("ffmpeg_i:{SECTION_RECONNECT}");
                if self.bounded_requests && url.platform() == Platform::Youtube {
                    input = format!("{input} {SECTION_REQUEST}");
                }
                args = args
                    .option("--download-sections", section)
                    .with(["--downloader-args", "ffmpeg_o:-copyts"])
                    .option("--downloader-args", input)
                    .with(["--print", EXPECTED]);
                lookup
            }
            Fetch::WithCookies(file) => {
                args = args
                    .option("--cookies", file)
                    .with(["--downloader", "dash,m3u8:native"]);
                None
            }
        };
        take_from(args, url, lookup)
    }

    fn common(&self, extractors: &str) -> Args {
        let mut args = Args::new([
            "--ignore-config",
            "--no-plugin-dirs",
            "--no-exec",
            "--no-cookies-from-browser",
            "--no-js-runtimes",
        ]);
        if let Some((runtime, program)) = self.js_runtime {
            let mut value = OsString::from(match runtime {
                JsRuntime::Deno => "deno:",
                JsRuntime::Node => "node:",
            });
            value.push(program);
            args = args.option("--js-runtimes", value);
        }
        if !self.allow_remote_components {
            args = args.with(["--no-remote-components"]);
        }
        args = args.option("--cache-dir", self.cache_dir).with([
            "--no-playlist",
            "--use-extractors",
            extractors,
        ]);
        if let Some(folder) = self.ffmpeg_dir {
            args = args.option("--ffmpeg-location", folder);
        }
        args = args
            .with(["--encoding", "utf-8", "--no-mtime"])
            .with(["--socket-timeout", "15", "--retries", "3"])
            .with(["--fragment-retries", "3", "--extractor-retries", "1"]);
        if self.paced {
            args = args.with(["--sleep-requests", "1", "--sleep-subtitles", "2"]);
        }
        args
    }
}

fn take_from(args: Args, url: &SourceUrl, lookup: Option<&Path>) -> Args {
    match lookup {
        Some(file) => args.option("--load-info-json", file),
        None => args.option("--", url.as_str()),
    }
}

/// Only the extractors of the platform itself. Otherwise a post that just links somewhere else
/// would send `yt-dlp` there.
fn extractors(platform: Platform) -> &'static str {
    match platform {
        Platform::Youtube => "youtube",
        Platform::Tiktok => "tiktok,vm.tiktok",
        Platform::X => "twitter",
        // No Threads address is a `SourceUrl` until OQ-1 is settled.
        Platform::Threads => "threads",
    }
}
