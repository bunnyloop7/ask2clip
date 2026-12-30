//! Plays a long video from the address in its lookup, without a download first. Rust fetches only
//! the parts that the player asks for. The address never leaves this module.

use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::pin::pin;
use std::time::{Duration, Instant};

use reqwest::header::{CONTENT_RANGE, LOCATION, RANGE};
use reqwest::{Client, Response, StatusCode};
use serde_json::Value;
use tokio::runtime::Handle;
use url::Url;

use crate::dto::{AppError, ErrorCode};
use crate::net::{
    MAX_IMAGE_REDIRECTS, net_err, resolve_redirect_target, select_pinned_addr, validate_https_url,
};
use crate::process::CancelToken;
use crate::storage::now_utc_secs;

/// About half a minute of the small picture. More would only delay the first frame.
pub const PART_BYTES: u64 = 512 * 1024;
/// Without an answer by then, the usual preview is faster.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Four hours need about 8 MB.
const MAX_INDEX_BYTES: u64 = 32 * 1024 * 1024;
const HOST: &str = ".googlevideo.com";
/// A new address is refused for some seconds. It opens a little before the time that the lookup
/// names, but may also still refuse shortly after it.
const AVAILABLE_GRACE_SECS: u64 = 2;
const RETRY_STEP: Duration = Duration::from_millis(500);
const MAX_OPEN_WAIT: Duration = Duration::from_secs(20);
const CANCEL_STEP: Duration = Duration::from_millis(50);
const REFUSED: &str = "remote media refused the address";

pub struct RemoteMedia {
    runtime: Handle,
    client: Client,
    url: Url,
    length: u64,
    /// The first part and the whole index. The player always starts with them, and many small
    /// requests would take long.
    head: Vec<u8>,
}

/// Without the address: it works like a password for a few hours.
impl fmt::Debug for RemoteMedia {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteMedia")
            .field("length", &self.length)
            .finish_non_exhaustive()
    }
}

/// The H.264 and AAC file with picture and sound. YouTube makes one for nearly every video.
/// With it the Unix time in seconds from which the address works, if the lookup names one.
pub fn single_file_address(lookup: &[u8]) -> Option<(Url, Option<u64>)> {
    let lookup: Value = serde_json::from_slice(lookup).ok()?;
    let formats = lookup.get("formats")?.as_array()?;
    let format = formats.iter().find(|format| {
        let text = |key| format.get(key).and_then(Value::as_str).unwrap_or_default();
        text("format_id") == "18"
            && text("ext") == "mp4"
            && text("protocol") == "https"
            && text("vcodec").starts_with("avc1")
            && text("acodec").starts_with("mp4a")
            && format.get("has_drm").and_then(Value::as_bool) != Some(true)
    })?;
    let url = allowed(validate_https_url(format.get("url")?.as_str()?).ok()?)?;
    let available_at = format.get("available_at").and_then(Value::as_f64);
    Some((url, available_at.map(|secs| secs as u64)))
}

fn allowed(url: Url) -> Option<Url> {
    let is_allowed = url.port().is_none() && url.host_str()?.ends_with(HOST);
    is_allowed.then_some(url)
}

impl RemoteMedia {
    /// Blocks. `runtime` keeps the connection between two reads. Waits for an address that is
    /// refused because it is too new, until `cancel` is set.
    pub fn open(
        runtime: &Handle,
        url: Url,
        available_at: Option<u64>,
        cancel: &CancelToken,
    ) -> Result<Self, AppError> {
        open_when_available(runtime, available_at, cancel, || {
            Self::open_once(runtime.clone(), url.clone())
        })
    }

    async fn open_once(runtime: Handle, url: Url) -> Result<Self, AppError> {
        let connect = Self::connect(runtime, url);
        let mut media = in_time(OPEN_TIMEOUT, connect).await?;
        let index_end = index_end(&media.head).unwrap_or(0).min(media.length);
        let known = media.head.len() as u64;
        if index_end > known {
            if index_end > MAX_INDEX_BYTES {
                return Err(net_err("remote media has a huge index"));
            }
            let rest = in_time(READ_TIMEOUT, media.fetch(known, index_end - 1)).await?;
            media.head.extend(rest);
        }
        Ok(media)
    }

    async fn connect(runtime: Handle, mut url: Url) -> Result<Self, AppError> {
        for _ in 0..=MAX_IMAGE_REDIRECTS {
            let client = pinned_client(&url).await?;
            let response = request(&client, &url, 0, PART_BYTES - 1).await?;
            if !response.status().is_redirection() {
                return Self::from_first_part(runtime, client, url, response).await;
            }
            let location = response.headers().get(LOCATION);
            let location = location
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| net_err("redirect missing location header"))?;
            url = allowed(resolve_redirect_target(&url, location)?)
                .ok_or_else(|| net_err("redirect leaves the allowed host"))?;
        }
        Err(net_err("too many redirects"))
    }

    async fn from_first_part(
        runtime: Handle,
        client: Client,
        url: Url,
        response: Response,
    ) -> Result<Self, AppError> {
        let (start, end, length) = answered_range(&response)?;
        if start != 0 || end >= PART_BYTES {
            return Err(net_err("remote media sent another part"));
        }
        let head = read_exactly(response, end + 1).await?;
        if head.get(4..8) != Some(b"ftyp") {
            return Err(net_err("remote media is not an MP4 file"));
        }
        Ok(Self {
            runtime,
            client,
            url,
            length,
            head,
        })
    }

    pub fn length(&self) -> u64 {
        self.length
    }

    /// The last byte that one answer from `first` to `last` should have.
    pub fn end_of_part(&self, first: u64, last: u64) -> u64 {
        let known = self.head.len() as u64;
        let end = if first < known {
            known
        } else {
            first + PART_BYTES
        };
        last.min(end - 1)
    }

    /// Blocks. `last` is part of the answer.
    pub fn read(&self, first: u64, last: u64) -> Result<Vec<u8>, AppError> {
        if first > last || last >= self.length || self.end_of_part(first, last) != last {
            return Err(net_err("range is outside of the remote media"));
        }
        if last < self.head.len() as u64 {
            return Ok(self.head[first as usize..=last as usize].to_vec());
        }
        // The host sometimes refuses one request and answers the next.
        let two_tries = async {
            match self.fetch(first, last).await {
                Ok(bytes) => Ok(bytes),
                Err(_) => self.fetch(first, last).await,
            }
        };
        self.runtime
            .block_on(async { in_time(READ_TIMEOUT, two_tries).await })
    }

    async fn fetch(&self, first: u64, last: u64) -> Result<Vec<u8>, AppError> {
        let response = request(&self.client, &self.url, first, last).await?;
        if answered_range(&response)? != (first, last, self.length) {
            return Err(net_err("remote media sent another part"));
        }
        read_exactly(response, last - first + 1).await
    }
}

/// Calls `attempt` again for as long as the address is refused and may still open.
fn open_when_available<F>(
    runtime: &Handle,
    available_at: Option<u64>,
    cancel: &CancelToken,
    attempt: impl Fn() -> F,
) -> Result<RemoteMedia, AppError>
where
    F: Future<Output = Result<RemoteMedia, AppError>>,
{
    let started = Instant::now();
    let attempts = async {
        loop {
            let result = attempt().await;
            let refused = matches!(&result, Err(error) if error.detail_redacted == REFUSED);
            if !refused || !may_open_later(available_at, now_utc_secs(), started.elapsed()) {
                return result;
            }
            tokio::time::sleep(RETRY_STEP).await;
        }
    };
    runtime.block_on(async {
        // The limit also covers an attempt that hangs.
        let mut opening = pin!(in_time(MAX_OPEN_WAIT, attempts));
        while !cancel.is_cancelled() {
            if let Ok(result) = tokio::time::timeout(CANCEL_STEP, &mut opening).await {
                return result;
            }
        }
        Err(AppError {
            code: ErrorCode::JobCancelled,
            retryable: false,
            detail_redacted: "job cancelled".into(),
        })
    })
}

/// Whether a refused address is worth another try. `now` is the Unix time in seconds.
fn may_open_later(available_at: Option<u64>, now: u64, waited: Duration) -> bool {
    waited < MAX_OPEN_WAIT
        && available_at.is_some_and(|at| now < at.saturating_add(AVAILABLE_GRACE_SECS))
}

async fn in_time<T>(
    limit: Duration,
    work: impl Future<Output = Result<T, AppError>>,
) -> Result<T, AppError> {
    tokio::time::timeout(limit, work)
        .await
        .map_err(|_| net_err("remote media did not answer in time"))?
}

/// Where the `moov` box ends, if it comes before the picture and the sound.
fn index_end(head: &[u8]) -> Option<u64> {
    let mut at = 0_usize;
    loop {
        let size = u32::from_be_bytes(head.get(at..at + 4)?.try_into().ok()?);
        let end = at.checked_add(size as usize).filter(|_| size >= 8)?;
        match head.get(at + 4..at + 8)? {
            b"moov" => return Some(end as u64),
            b"mdat" => return None,
            _ => at = end,
        }
    }
}

/// No proxy and no other address than the checked one.
async fn pinned_client(url: &Url) -> Result<Client, AppError> {
    let host = url
        .host_str()
        .ok_or_else(|| net_err("URL missing host"))?
        .to_owned();
    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 443))
        .await
        .map_err(|_| net_err("DNS lookup failed"))?
        .collect();
    let any = select_pinned_addr(&addresses)?;
    // The address is only valid for the IP that did the lookup, so stay with IPv4 or IPv6.
    let made_for = url.query_pairs().find(|(key, _)| key == "ip");
    let made_for = made_for.and_then(|(_, ip)| ip.parse::<IpAddr>().ok());
    let pinned = made_for
        .and_then(|ip| addresses.iter().find(|a| a.is_ipv4() == ip.is_ipv4()))
        .copied()
        .unwrap_or(any);
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(OPEN_TIMEOUT)
        .resolve(&host, pinned)
        .build()
        .map_err(|_| net_err("failed to build HTTP client"))
}

async fn request(client: &Client, url: &Url, first: u64, last: u64) -> Result<Response, AppError> {
    let range = format!("bytes={first}-{last}");
    let request = client.get(url.clone()).header(RANGE, range).send();
    request
        .await
        .map_err(|_| net_err("remote media request failed"))
}

/// First byte, last byte and full length, from `Content-Range: bytes 0-9/100`.
fn answered_range(response: &Response) -> Result<(u64, u64, u64), AppError> {
    let parse = || {
        let value = response.headers().get(CONTENT_RANGE)?.to_str().ok()?;
        let (range, length) = value.strip_prefix("bytes ")?.split_once('/')?;
        let (first, last) = range.split_once('-')?;
        let answer: (u64, u64, u64) = (
            first.parse().ok()?,
            last.parse().ok()?,
            length.parse().ok()?,
        );
        (answer.0 <= answer.1 && answer.1 < answer.2).then_some(answer)
    };
    if response.status() == StatusCode::FORBIDDEN {
        return Err(net_err(REFUSED));
    }
    if response.status() != StatusCode::PARTIAL_CONTENT {
        return Err(net_err("remote media refused the range"));
    }
    parse().ok_or_else(|| net_err("remote media sent no valid range"))
}

async fn read_exactly(mut response: Response, length: u64) -> Result<Vec<u8>, AppError> {
    let mut bytes = Vec::with_capacity(length as usize);
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| net_err("failed reading remote media"))?
    {
        if (bytes.len() + chunk.len()) as u64 > length {
            return Err(net_err("remote media sent too much"));
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() as u64 != length {
        return Err(net_err("remote media ended early"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use serde_json::json;

    use super::*;

    fn lookup(changes: Value) -> Vec<u8> {
        let mut format = json!({
            "format_id": "18", "ext": "mp4", "protocol": "https", "vcodec": "avc1.42001E",
            "acodec": "mp4a.40.2", "url": "https://r1.googlevideo.com/videoplayback?ip=1.2.3.4",
        });
        let changes = changes.as_object().unwrap().clone();
        format.as_object_mut().unwrap().extend(changes);
        serde_json::to_vec(&json!({ "formats": [{ "format_id": "137" }, format] })).unwrap()
    }

    #[test]
    fn only_the_single_file_on_the_video_host_is_used() {
        assert!(single_file_address(&lookup(json!({}))).is_some());
        for refused in [
            json!({ "format_id": "22" }),
            json!({ "acodec": "none" }),
            json!({ "protocol": "m3u8_native" }),
            json!({ "has_drm": true }),
            json!({ "url": "http://r1.googlevideo.com/videoplayback" }),
            json!({ "url": "https://r1.googlevideo.com:8443/videoplayback" }),
            json!({ "url": "https://googlevideo.com.example.com/videoplayback" }),
            json!({ "url": "https://user@r1.googlevideo.com/videoplayback" }),
            json!({ "url": "https://127.0.0.1/videoplayback" }),
        ] {
            assert_eq!(
                single_file_address(&lookup(refused.clone())),
                None,
                "{refused}"
            );
        }
        assert_eq!(single_file_address(b"not json"), None);
    }

    /// Answers each request with the next text and the bytes after it.
    fn server(answers: Vec<(String, Vec<u8>)>) -> Url {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/video", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for (head, body) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
                let length = body.len();
                let head = format!(
                    "HTTP/1.1 {head}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(&body).unwrap();
            }
        });
        Url::parse(&url).unwrap()
    }

    fn part(range: &str, body: &[u8]) -> (String, Vec<u8>) {
        let head = format!("206 Partial Content\r\nContent-Range: bytes {range}");
        (head, body.to_vec())
    }

    async fn first_part(runtime: Handle, url: Url) -> Result<RemoteMedia, AppError> {
        let client = Client::builder().no_proxy().build().unwrap();
        let response = request(&client, &url, 0, PART_BYTES - 1).await?;
        RemoteMedia::from_first_part(runtime, client, url, response).await
    }

    /// Like `open`, but the test server has an address that `open` must refuse.
    fn open_locally(runtime: &Handle, url: Url) -> Result<RemoteMedia, AppError> {
        runtime.block_on(first_part(runtime.clone(), url))
    }

    fn open_waiting(
        url: Url,
        available_at: Option<u64>,
        cancel: &CancelToken,
    ) -> Result<RemoteMedia, AppError> {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let handle = runtime.handle();
        open_when_available(handle, available_at, cancel, || {
            first_part(handle.clone(), url.clone())
        })
    }

    fn refusal() -> (String, Vec<u8>) {
        ("403 Forbidden".into(), Vec::new())
    }

    fn video_start() -> (String, Vec<u8>) {
        part("0-11/100", b"\0\0\0\x08ftypabcd")
    }

    #[test]
    fn a_refused_address_is_tried_again_until_it_opens() {
        let url = server(vec![refusal(), refusal(), video_start()]);
        let soon = Some(now_utc_secs() + 10);
        let media = open_waiting(url, soon, &CancelToken::default()).unwrap();
        assert_eq!(media.length(), 100);
    }

    #[test]
    fn an_address_that_stays_refused_is_given_up() {
        let url = server(vec![refusal(); 20]);
        // Leaves less than a second until the deadline.
        let just_reached = Some(now_utc_secs() - 1);
        let started = Instant::now();
        let error = open_waiting(url, just_reached, &CancelToken::default()).unwrap_err();
        assert_eq!(error.detail_redacted, REFUSED);
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    /// The next answer would open the video, so an error shows that there was no second try.
    #[test]
    fn nothing_else_is_waited_for() {
        let soon = Some(now_utc_secs() + 10);
        for (answer, available_at) in [
            (("500 Internal Server Error".to_owned(), Vec::new()), soon),
            (part("0-5/100", b"<html>"), soon),
            (refusal(), None),
            (refusal(), Some(now_utc_secs() - 60)),
        ] {
            let url = server(vec![answer.clone(), video_start()]);
            let result = open_waiting(url, available_at, &CancelToken::default());
            assert!(result.is_err(), "{} {available_at:?}", answer.0);
        }
    }

    #[test]
    fn a_cancelled_job_stops_waiting() {
        // Takes the connection and never answers.
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let silent_url = format!("http://{}/video", silent.local_addr().unwrap());
        let silent_url = Url::parse(&silent_url).unwrap();
        for url in [server(vec![refusal(); 20]), silent_url] {
            let cancel = CancelToken::default();
            let canceller = cancel.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                canceller.cancel();
            });
            let started = Instant::now();
            let next_year = Some(now_utc_secs() + 31_536_000);
            let error = open_waiting(url, next_year, &cancel).unwrap_err();
            assert_eq!(error.code, ErrorCode::JobCancelled);
            assert!(started.elapsed() < Duration::from_secs(1));
        }
    }

    #[test]
    fn waiting_ends_soon_after_the_announced_time_and_is_never_long() {
        let after = |secs| Duration::from_secs(secs);
        assert!(may_open_later(Some(1_010), 1_000, after(0)));
        assert!(may_open_later(Some(1_000), 1_001, after(9)), "just reached");
        assert!(!may_open_later(Some(1_000), 1_002, after(9)));
        assert!(!may_open_later(None, 1_000, after(0)));
        for far in [31_537_000, u64::MAX] {
            assert!(may_open_later(Some(far), 1_000, after(19)));
            assert!(!may_open_later(Some(far), 1_000, after(20)));
        }
    }

    #[test]
    fn the_time_from_which_the_address_works_is_read_from_the_lookup() {
        let available_at = |changes| single_file_address(&lookup(changes)).unwrap().1;
        assert_eq!(
            available_at(json!({ "available_at": 1_800_000_000_u64 })),
            Some(1_800_000_000)
        );
        assert_eq!(available_at(json!({})), None);
        assert_eq!(available_at(json!({ "available_at": "1800000000" })), None);
    }

    #[test]
    fn parts_are_checked_before_the_player_gets_them() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let handle = runtime.handle();
        let head = b"\0\0\0\x08ftypabcd";
        let media = open_locally(
            handle,
            server(vec![
                part("0-11/100", head),
                part("50-53/100", b"wxyz"),
                ("403 Forbidden".into(), Vec::new()),
                part("50-53/100", b"abcd"),
                part("60-63/100", b"wxyz"),
                part("50-53/100", b"wx"),
            ]),
        )
        .unwrap();
        assert_eq!(media.length(), 100);
        assert_eq!(media.read(4, 7).unwrap(), b"ftyp");
        assert_eq!(media.read(50, 53).unwrap(), b"wxyz");
        assert_eq!(media.read(50, 53).unwrap(), b"abcd", "second try");
        assert!(media.read(50, 53).is_err(), "another range, then too short");
        assert!(media.read(98, 100).is_err(), "behind the end");
        assert!(!format!("{media:?}").contains("http"));
    }

    #[test]
    fn the_index_is_found_only_in_front_of_the_content() {
        let boxes = |list: &[(u32, &[u8])]| {
            let mut bytes = Vec::new();
            for (size, name) in list {
                bytes.extend(size.to_be_bytes());
                bytes.extend(*name);
                bytes.resize(bytes.len() + (*size as usize).clamp(8, 32) - 8, 0);
            }
            bytes
        };
        let before = boxes(&[(24, b"ftyp"), (8, b"free"), (9_000_000, b"moov")]);
        assert_eq!(index_end(&before), Some(9_000_032));
        assert_eq!(index_end(&boxes(&[(24, b"ftyp"), (99, b"mdat")])), None);
        assert_eq!(index_end(&boxes(&[(24, b"ftyp"), (0, b"free")])), None);
        assert_eq!(index_end(b"\0\0\0\x18ftyp"), None);
    }

    #[test]
    fn a_wrong_first_answer_is_refused() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        for answer in [
            ("200 OK".to_owned(), b"\0\0\0\x08ftypabcd".to_vec()),
            part("0-5/100", b"<html>"),
            part("0-11/8", b"\0\0\0\x08ftypabcd"),
            part("4-15/100", b"\0\0\0\x08ftypabcd"),
        ] {
            let result = open_locally(runtime.handle(), server(vec![answer.clone()]));
            assert!(result.is_err(), "{}", answer.0);
        }
    }

    #[test]
    fn an_address_that_resolves_to_this_computer_is_refused() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let url = Url::parse("https://localhost/videoplayback").unwrap();
        let cancel = CancelToken::default();
        let error = RemoteMedia::open(runtime.handle(), url, None, &cancel).unwrap_err();
        assert!(error.detail_redacted.contains("blocked IP"), "{error:?}");
    }
}
