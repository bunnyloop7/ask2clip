//! Error codes for what `yt-dlp` and `ffmpeg` print (docs/03 §3.4).

use std::path::Path;

use crate::dto::{AppError, ErrorCode};

/// Checked from top to bottom, ignoring case. The flag shows the button for trying again.
const YTDLP: &[(ErrorCode, bool, &[&str])] = &[
    (ErrorCode::SourceBotCheck, true, &["not a bot"]),
    (
        ErrorCode::SourceRateLimited,
        true,
        &[
            "rate-limited",
            "HTTP Error 429",
            "exited with code 3335375624",
        ],
    ),
    (ErrorCode::SourceDrmProtected, false, &["DRM protect"]),
    (
        ErrorCode::SourceGeoBlocked,
        false,
        &[
            "not available from your location",
            "geo restriction",
            "IP address is blocked",
            "made this video available in your country",
            "blocked it in your country",
        ],
    ),
    (
        ErrorCode::SourceLoginRequired,
        false,
        &[
            "confirm your age",
            "age-restricted",
            "registered users",
            "requires authentication",
            "not authorized to view",
            "do not have permission to view",
            "account is private",
            "Private video",
            "members-only content",
            "available to this channel's members",
            "limits who can view their Posts",
        ],
    ),
    (
        ErrorCode::SourceFormatUnavailable,
        false,
        &[
            "Requested format is not available",
            "No video formats found",
            "No video could be found",
            "is not a video",
        ],
    ),
    (
        ErrorCode::JsRuntimeMissing,
        false,
        &["No supported JavaScript runtime"],
    ),
    (
        ErrorCode::UrlUnsupported,
        false,
        &["Unsupported URL", "No suitable extractor"],
    ),
    (
        ErrorCode::SourceLiveUnsupported,
        false,
        &["This live event will begin", "Premieres in"],
    ),
    (
        ErrorCode::SourceUnavailable,
        false,
        &[
            "no longer available",
            "has been removed",
            "Video unavailable",
            "This video is unavailable",
            "isn't available anymore",
            "live stream recording is not available",
            "This video does not exist",
            "Video not available, status code",
            "Requested tweet is unavailable",
            "This Post was deleted",
            "This Post is from an account that no longer exists",
            "This Post is from a suspended account",
            "This live event has ended",
        ],
    ),
    (
        ErrorCode::NetworkUnavailable,
        true,
        &[
            "getaddrinfo",
            "timed out",
            "Connection refused",
            "Connection reset",
            "Network is unreachable",
            // FFmpeg on Windows: input/output, timed out, end of file, reset, aborted.
            "exited with code 4294967291",
            "exited with code 4294967158",
            "exited with code 3753488571",
            "exited with code 4294957242",
            "exited with code 4294957243",
            // The same on macOS, which keeps the last byte only, and refused.
            "exited with code 251",
            "exited with code 196",
            "exited with code 187",
            "exited with code 202",
            "exited with code 203",
            "exited with code 195",
            // A download that lost a piece, after the retries.
            "not found, unable to continue",
            "Giving up after 3 fragment retries",
            "Giving up after 3 retries",
        ],
    ),
    (ErrorCode::DiskSpaceLow, true, &[DISK_FULL]),
];
const DISK_FULL: &str = "No space left";

/// How FFmpeg reports HTTP 403 and 404: Windows keeps the whole number, macOS only its last byte.
const REFUSED: [&str; 3] = ["3436169992", "3419392776", "8"];

/// `stderr` of a run of `yt-dlp` that failed.
pub fn ytdlp_error(stderr: &str, private: &Private) -> AppError {
    let line = last_error(stderr);
    let lower = line.to_ascii_lowercase();
    let is_match = |text: &&str| lower.contains(&text.to_ascii_lowercase());
    let (code, retryable) = YTDLP
        .iter()
        .find(|(_, _, texts)| texts.iter().any(is_match))
        .map_or((ErrorCode::ExtractorFailed, true), |row| (row.0, row.1));
    AppError {
        code,
        retryable,
        detail_redacted: private.redact(line),
    }
}

/// Whether a download failed because its media address no longer works. A new lookup gives a fresh
/// address. Check this before [`ytdlp_error`], and only once for each download.
pub fn is_address_refused(stderr: &str) -> bool {
    let line = last_error(stderr);
    let ffmpeg = line.split_once("ffmpeg exited with code ");
    line.contains("HTTP Error 403")
        || line.contains("HTTP Error 404")
        || ffmpeg.is_some_and(|(_, code)| REFUSED.contains(&code.trim()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Write,
    Verify,
}

/// `stderr` of a run of `ffmpeg` that failed. Only a full disk is told apart by its text.
pub fn ffmpeg_error(stderr: &str, stage: Stage, private: &Private) -> AppError {
    let code = match stage {
        _ if stderr.contains(DISK_FULL) => ErrorCode::DiskSpaceLow,
        Stage::Write => ErrorCode::OutputWriteFailed,
        Stage::Verify => ErrorCode::OutputVerifyFailed,
    };
    AppError {
        code,
        retryable: true,
        detail_redacted: private.redact(last_line(stderr)),
    }
}

fn last_error(stderr: &str) -> &str {
    let mut lines = stderr.lines().rev();
    let error = lines.find(|line| line.starts_with("ERROR:"));
    error.unwrap_or_else(|| last_line(stderr))
}

fn last_line(text: &str) -> &str {
    let mut lines = text.lines().rev();
    lines.find(|line| !line.trim().is_empty()).unwrap_or("")
}

/// What must not appear in messages and logs.
#[derive(Debug, Clone, Copy, Default)]
pub struct Private<'a> {
    pub home: Option<&'a Path>,
    pub cookies: Option<&'a Path>,
}

impl Private<'_> {
    pub fn redact(&self, text: &str) -> String {
        let mut text = shorten_addresses(text);
        for (path, name) in [(self.cookies, "<cookies>"), (self.home, "~")] {
            if let Some(path) = path.and_then(Path::to_str) {
                text = replace_path(&text, path, name);
            }
        }
        text
    }
}

/// Keeps the host only. Media addresses carry their signature in the query or in the path, and a
/// proxy address may hold a password.
fn shorten_addresses(text: &str) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("://") {
        let (before, address) = rest.split_at(start + "://".len());
        result += before;
        let is_end = |c: char| c.is_whitespace() || "\"'`<>()[]{},;".contains(c);
        let (address, after) = address.split_at(address.find(is_end).unwrap_or(address.len()));
        let (host, path) = address.split_at(address.find(['/', '?', '#']).unwrap_or(address.len()));
        result += host.rsplit_once('@').map_or(host, |(_, host)| host);
        if path.len() > 1 {
            result += "/…";
        }
        rest = after;
    }
    result + rest
}

/// Finds `path` in any case, with either kind of slash and with doubled ones.
fn replace_path(text: &str, path: &str, name: &str) -> String {
    let path = path.trim_end_matches(is_slash);
    let mut result = String::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        match strip_path(rest, path) {
            Some(after) if !path.is_empty() => {
                result += name;
                rest = after;
            }
            _ => {
                result.push(first);
                rest = &rest[first.len_utf8()..];
            }
        }
    }
    result
}

/// `text` without `path` at its start.
fn strip_path<'a>(text: &'a str, path: &str) -> Option<&'a str> {
    let mut rest = text;
    for expected in path.chars() {
        rest = if is_slash(expected) {
            let after = rest.trim_start_matches(is_slash);
            (after.len() < rest.len()).then_some(after)?
        } else {
            let found = rest.chars().next()?;
            let is_same = found.to_lowercase().eq(expected.to_lowercase());
            is_same.then(|| &rest[found.len_utf8()..])?
        };
    }
    let is_whole = !rest.starts_with(|c: char| c.is_alphanumeric());
    is_whole.then_some(rest)
}

fn is_slash(c: char) -> bool {
    c == '/' || c == '\\'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(stderr: &str) -> (ErrorCode, bool) {
        let error = ytdlp_error(stderr, &Private::default());
        (error.code, error.retryable)
    }

    #[test]
    fn ytdlp_errors() {
        use ErrorCode::*;
        let mut unused: Vec<_> = YTDLP.iter().flat_map(|row| row.2).collect();
        for (message, expected, retryable) in [
            (
                "[youtube] a: Sign in to confirm you’re not a bot. Use --cookies",
                SourceBotCheck,
                true,
            ),
            (
                "[youtube] a: The current session has been rate-limited by YouTube for up to an hour",
                SourceRateLimited,
                true,
            ),
            (
                "[twitter] 1: Unable to download JSON metadata: HTTP Error 429: Too Many Requests",
                SourceRateLimited,
                true,
            ),
            (
                "ffmpeg exited with code 3335375624",
                SourceRateLimited,
                true,
            ),
            (
                "[youtube] a: This video is DRM protected",
                SourceDrmProtected,
                false,
            ),
            (
                "[youtube] a: This video is not available from your location due to geo restriction",
                SourceGeoBlocked,
                false,
            ),
            (
                "[tiktok] 1: Your IP address is blocked from accessing this post",
                SourceGeoBlocked,
                false,
            ),
            (
                "[youtube] a: Sign in to confirm your age. This video may be inappropriate",
                SourceLoginRequired,
                false,
            ),
            (
                "[youtube] a: This video is age-restricted and YouTube is requiring sign-in",
                SourceLoginRequired,
                false,
            ),
            (
                "[tiktok] 1: This video is only available for registered users",
                SourceLoginRequired,
                false,
            ),
            (
                "[twitter] 1: NSFW tweet requires authentication",
                SourceLoginRequired,
                false,
            ),
            (
                "[twitter] 1: You are not authorized to view this protected tweet",
                SourceLoginRequired,
                false,
            ),
            (
                "[tiktok] 1: You do not have permission to view this post",
                SourceLoginRequired,
                false,
            ),
            (
                "[tiktok] 1: This user's account is private",
                SourceLoginRequired,
                false,
            ),
            (
                "[youtube] a: Private video. Sign in if you've been granted access",
                SourceLoginRequired,
                false,
            ),
            (
                "[youtube] a: Requested format is not available. Use --list-formats",
                SourceFormatUnavailable,
                false,
            ),
            (
                "[tiktok] 1: No video formats found!; please report this issue",
                SourceFormatUnavailable,
                false,
            ),
            (
                "[twitter] 1: No video could be found in this tweet",
                SourceFormatUnavailable,
                false,
            ),
            (
                "[twitter] 1: Media #2 is not a video",
                SourceFormatUnavailable,
                false,
            ),
            (
                "[youtube] a: No supported JavaScript runtime could be found",
                JsRuntimeMissing,
                false,
            ),
            (
                "Unsupported URL: https://example.com/",
                UrlUnsupported,
                false,
            ),
            (
                "No suitable extractor (Youtube) found for URL",
                UrlUnsupported,
                false,
            ),
            (
                "[twitter] 1: This content is no longer available.",
                SourceUnavailable,
                false,
            ),
            (
                "[youtube] a: This video has been removed by the uploader",
                SourceUnavailable,
                false,
            ),
            ("[youtube] a: Video unavailable", SourceUnavailable, false),
            (
                "[youtube] a: The uploader has not made this video available in your country",
                SourceGeoBlocked,
                false,
            ),
            (
                "[youtube] a: This video contains content from X, who has blocked it in your country",
                SourceGeoBlocked,
                false,
            ),
            (
                "[youtube] a: Get access to members-only content",
                SourceLoginRequired,
                false,
            ),
            (
                "[youtube] a: This video is available to this channel's members",
                SourceLoginRequired,
                false,
            ),
            (
                "[twitter] 1: This account owner limits who can view their Posts",
                SourceLoginRequired,
                false,
            ),
            (
                "[youtube] a: This live event will begin in 3 hours",
                SourceLiveUnsupported,
                false,
            ),
            (
                "[youtube] a: Premieres in 2 days",
                SourceLiveUnsupported,
                false,
            ),
            (
                "[youtube] a: This video is unavailable",
                SourceUnavailable,
                false,
            ),
            (
                "[youtube] a: This video isn't available anymore",
                SourceUnavailable,
                false,
            ),
            (
                "[youtube] a: This live stream recording is not available.",
                SourceUnavailable,
                false,
            ),
            (
                "[youtube] a: This video does not exist",
                SourceUnavailable,
                false,
            ),
            (
                "[tiktok] 1: Video not available, status code 10204",
                SourceUnavailable,
                false,
            ),
            (
                "[twitter] 1: Requested tweet is unavailable",
                SourceUnavailable,
                false,
            ),
            (
                "[twitter] 1: This Post was deleted",
                SourceUnavailable,
                false,
            ),
            (
                "[twitter] 1: This Post is from an account that no longer exists",
                SourceUnavailable,
                false,
            ),
            (
                "[twitter] 1: This Post is from a suspended account",
                SourceUnavailable,
                false,
            ),
            (
                "[youtube] a: This live event has ended",
                SourceUnavailable,
                false,
            ),
            (
                "[youtube] a: Unable to download webpage: [Errno 11001] getaddrinfo failed",
                NetworkUnavailable,
                true,
            ),
            (
                "[youtube] a: Unable to download webpage: The read operation timed out",
                NetworkUnavailable,
                true,
            ),
            (
                "Unable to connect: [Errno 61] Connection refused",
                NetworkUnavailable,
                true,
            ),
            (
                "Unable to download video: [WinError 10054] Connection reset by peer",
                NetworkUnavailable,
                true,
            ),
            (
                "Unable to download webpage: [Errno 51] Network is unreachable",
                NetworkUnavailable,
                true,
            ),
            (
                "ffmpeg exited with code 4294967291",
                NetworkUnavailable,
                true,
            ),
            (
                "ffmpeg exited with code 4294967158",
                NetworkUnavailable,
                true,
            ),
            (
                "ffmpeg exited with code 3753488571",
                NetworkUnavailable,
                true,
            ),
            (
                "ffmpeg exited with code 4294957242",
                NetworkUnavailable,
                true,
            ),
            (
                "ffmpeg exited with code 4294957243",
                NetworkUnavailable,
                true,
            ),
            ("ffmpeg exited with code 251", NetworkUnavailable, true),
            ("ffmpeg exited with code 196", NetworkUnavailable, true),
            ("ffmpeg exited with code 187", NetworkUnavailable, true),
            ("ffmpeg exited with code 202", NetworkUnavailable, true),
            ("ffmpeg exited with code 203", NetworkUnavailable, true),
            ("ffmpeg exited with code 195", NetworkUnavailable, true),
            (
                "fragment 12 not found, unable to continue",
                NetworkUnavailable,
                true,
            ),
            (
                "[download] Got error: HTTP Error 503. Giving up after 3 fragment retries",
                NetworkUnavailable,
                true,
            ),
            (
                "[download] Got error: 5 bytes read, 7 more expected. Giving up after 3 retries",
                NetworkUnavailable,
                true,
            ),
            (
                "[download] Got error: HTTP Error 429: Too Many Requests. Giving up after 3 retries",
                SourceRateLimited,
                true,
            ),
            (
                "unable to write data: [Errno 28] No space left on device",
                DiskSpaceLow,
                true,
            ),
            (
                "[youtube] a: Something new went wrong",
                ExtractorFailed,
                true,
            ),
            (
                "[youtube] a: Unable to download webpage: HTTP Error 500",
                ExtractorFailed,
                true,
            ),
            (
                "[youtube] a: Private video. This video is DRM protected",
                SourceDrmProtected,
                false,
            ),
        ] {
            let line = format!("ERROR: {message}");
            assert_eq!(code(&line), (expected, retryable), "{message}");
            assert_eq!(
                code(&line.to_uppercase()),
                (expected, retryable),
                "{message}"
            );
            unused.retain(|text| !message.contains(**text));
        }
        assert_eq!(unused, [&""; 0]);
    }

    #[test]
    fn what_platforms_say_about_a_video_they_do_not_hand_out() {
        use ErrorCode::*;
        for (expected, messages) in [
            (
                SourceUnavailable,
                &[
                    "[youtube] a: This video is unavailable",
                    "[youtube] a: Video unavailable. This video is not available",
                    "[youtube] a: This live stream recording is not available.",
                    "[youtube] a: This video isn't available anymore",
                    "[youtube] a: This video has been removed by the uploader",
                    "[youtube] a: This video is no longer available because the YouTube account associated with this video has been terminated.",
                    "[youtube] a: This video does not exist",
                    "[tiktok] 1: Video not available, status code 10204",
                    "[twitter] 1: Requested tweet is unavailable",
                    "[twitter] 1: Twitter API says: This Post was deleted by the Post author",
                    "[twitter] 1: Twitter API says: This Post is from an account that no longer exists",
                    "[twitter] 1: Twitter API says: This Post is from a suspended account",
                    "[youtube] a: This live event has ended",
                ][..],
            ),
            (
                SourceGeoBlocked,
                &[
                    "[youtube] a: The uploader has not made this video available in your country",
                    "[youtube] a: Video unavailable. This video contains content from Example, who has blocked it in your country on copyright grounds",
                ],
            ),
            (
                SourceLoginRequired,
                &[
                    "[youtube] a: Private video. If the owner of this video has granted you access, please sign in. Use --cookies",
                    "[youtube] a: Join this channel to get access to members-only content like this video, and other exclusive perks.",
                    "[youtube] a: This video is available to this channel's members on level: Gold",
                    "[twitter] 1: Twitter API says: You're unable to view this Post because this account owner limits who can view their Posts",
                ],
            ),
            (
                SourceLiveUnsupported,
                &[
                    "[youtube] a: This live event will begin in 3 hours",
                    "[youtube] a: Premieres in 2 days",
                ],
            ),
            (
                SourceFormatUnavailable,
                &["[youtube] a: Requested format is not available. Use --list-formats"],
            ),
        ] {
            for message in messages {
                let line = format!("ERROR: {message}");
                assert_eq!(code(&line), (expected, false), "{message}");
            }
        }
    }

    #[test]
    fn the_last_error_line_counts() {
        let stderr = "ERROR: Video unavailable\n\
            WARNING: [youtube] This video is DRM protected\n\
            ERROR: [twitter] 1: No video could be found in this tweet\r\n\
            WARNING: timed out\n  File \"x.py\", line 1\n";
        let error = ytdlp_error(stderr, &Private::default());
        assert_eq!(error.code, ErrorCode::SourceFormatUnavailable);
        let detail = "ERROR: [twitter] 1: No video could be found in this tweet";
        assert_eq!(error.detail_redacted, detail);

        let crash = ytdlp_error("Traceback\nMemoryError\n\n", &Private::default());
        assert_eq!(crash.code, ErrorCode::ExtractorFailed);
        assert_eq!(crash.detail_redacted, "MemoryError");
        assert_eq!(code(""), (ErrorCode::ExtractorFailed, true));
    }

    #[test]
    fn refused_addresses() {
        for (line, expected) in [
            (
                "ERROR: unable to download video data: HTTP Error 403: Forbidden",
                true,
            ),
            (
                "ERROR: unable to download video data: HTTP Error 404: Not Found",
                true,
            ),
            ("ERROR: ffmpeg exited with code 3436169992", true),
            ("ERROR: ffmpeg exited with code 3419392776\n", true),
            ("ERROR: ffmpeg exited with code 8", true),
            ("ERROR: ffmpeg exited with code 3335375624", false),
            ("ERROR: ffmpeg exited with code 183", false),
            ("ERROR: ffmpeg exited with code 1", false),
            ("ERROR: HTTP Error 429: Too Many Requests", false),
            ("WARNING: HTTP Error 403\nERROR: Video unavailable", false),
        ] {
            assert_eq!(is_address_refused(line), expected, "{line}");
        }
    }

    #[test]
    fn ffmpeg_errors() {
        let code = |stderr, stage| ffmpeg_error(stderr, stage, &Private::default()).code;
        let broken = "[h264] error while decoding MB 3 4\nConversion failed!\n";
        assert_eq!(code(broken, Stage::Write), ErrorCode::OutputWriteFailed);
        assert_eq!(code(broken, Stage::Verify), ErrorCode::OutputVerifyFailed);
        let full = "av_interleaved_write_frame(): No space left on device\nConversion failed!";
        assert_eq!(code(full, Stage::Write), ErrorCode::DiskSpaceLow);
        let error = ffmpeg_error(broken, Stage::Write, &Private::default());
        assert_eq!(error.detail_redacted, "Conversion failed!");
    }

    #[test]
    fn private_text_is_removed() {
        let private = Private {
            home: Some(Path::new(r"C:\People\Kim Min")),
            cookies: Some(Path::new(r"C:\People\Kim Min\jobs\7\cookies.txt")),
        };
        for (text, expected) in [
            (r"open C:\People\Kim Min\a.mp4", r"open ~\a.mp4"),
            (r"open 'c:/people/kim min/a.mp4'", r"open '~/a.mp4'"),
            (r"'C:\\People\\Kim Min\\a.mp4'", r"'~\\a.mp4'"),
            (r"C:\People\Kim Min", "~"),
            (r"C:\People\Kim Mina\a.mp4", r"C:\People\Kim Mina\a.mp4"),
            (
                r"bad file C:\People\Kim Min\jobs\7\cookies.txt: x",
                "bad file <cookies>: x",
            ),
            (
                "GET https://a.example/v?sig=1&e=2 failed",
                "GET https://a.example/… failed",
            ),
            (
                "(https://a.example/sig/1/), https://b.example/",
                "(https://a.example/…), https://b.example",
            ),
            (
                "proxy http://me:pass@10.0.0.1:80 refused",
                "proxy http://10.0.0.1:80 refused",
            ),
            (
                "영상 없음: https://a.example?t=1",
                "영상 없음: https://a.example/…",
            ),
        ] {
            assert_eq!(private.redact(text), expected);
        }
        assert_eq!(Private::default().redact("/srv/me"), "/srv/me");
    }
}
