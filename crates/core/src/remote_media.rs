//! Plays a long video from the address in its lookup, without a download first. Rust fetches only
//! the parts that the player asks for. The address never leaves this module.

use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use reqwest::header::{CONTENT_RANGE, LOCATION, RANGE};
use reqwest::{Client, Response, StatusCode};
use serde_json::Value;
use tokio::runtime::Handle;
use url::Url;

use crate::dto::AppError;
use crate::net::{
    MAX_IMAGE_REDIRECTS, net_err, resolve_redirect_target, select_pinned_addr, validate_https_url,
};

/// About half a minute of the small picture. More would only delay the first frame.
pub const PART_BYTES: u64 = 512 * 1024;
/// Without an answer by then, the usual preview is faster.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Four hours need about 8 MB.
const MAX_INDEX_BYTES: u64 = 32 * 1024 * 1024;
const HOST: &str = ".googlevideo.com";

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
pub fn single_file_address(lookup: &[u8]) -> Option<Url> {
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
    allowed(validate_https_url(format.get("url")?.as_str()?).ok()?)
}

fn allowed(url: Url) -> Option<Url> {
    let is_allowed = url.port().is_none() && url.host_str()?.ends_with(HOST);
    is_allowed.then_some(url)
}

impl RemoteMedia {
    /// Blocks. `runtime` keeps the connection between two reads.
    pub fn open(runtime: &Handle, url: Url) -> Result<Self, AppError> {
        runtime.block_on(async {
            let connect = Self::connect(runtime.clone(), url);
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
        })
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

    /// Like `open`, but the test server has an address that `open` must refuse.
    fn open_locally(runtime: &Handle, url: Url) -> Result<RemoteMedia, AppError> {
        let client = Client::builder().no_proxy().build().unwrap();
        runtime.block_on(async {
            let response = request(&client, &url, 0, PART_BYTES - 1).await?;
            RemoteMedia::from_first_part(runtime.clone(), client, url, response).await
        })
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
        let error = RemoteMedia::open(runtime.handle(), url).unwrap_err();
        assert!(error.detail_redacted.contains("blocked IP"), "{error:?}");
    }
}
