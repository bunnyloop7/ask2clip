use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::sync::Arc;

use crate::dto::{AppError, ErrorCode, PreviewTier};
use crate::remote_media::RemoteMedia;
use crate::storage::encode_hex;

pub const MAX_THUMB_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_RANGE_CHUNK_BYTES: u64 = 4 * 1024 * 1024;
pub const S_TIER_MAX_DURATION_MS: u64 = 180_000;
pub const S_TIER_MAX_BYTES: u64 = 200 * 1024 * 1024;

pub fn generate_media_token() -> Result<String, AppError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| AppError {
        code: ErrorCode::InternalStateError,
        retryable: false,
        detail_redacted: "failed to generate cryptographic media token".into(),
    })?;
    Ok(encode_hex(&bytes))
}

pub fn preview_mime_for_ext(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "mp4" | "m4v" | "mov" => Some("video/mp4"),
        "webm" => Some("video/webm"),
        _ => None,
    }
}

pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => is_blocked_v6(v6),
    }
}

fn is_blocked_v4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 0
        || a == 10
        || (a == 100 && (64..=127).contains(&b))
        || a == 127
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || a >= 224
}

fn is_blocked_v6(ip: Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_blocked_v4(mapped);
    }
    let segs = ip.segments();
    if ip.is_unspecified() || ip.is_loopback() {
        return true;
    }
    if (segs[0] & 0xfe00) == 0xfc00 {
        return true;
    }
    if (segs[0] & 0xffc0) == 0xfe80 {
        return true;
    }
    if (segs[0] & 0xff00) == 0xff00 {
        return true;
    }
    if segs[0] == 0x0064
        && segs[1] == 0xff9b
        && segs[2] == 0
        && segs[3] == 0
        && segs[4] == 0
        && segs[5] == 0
    {
        return true;
    }
    false
}

pub fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.is_empty() || bytes.len() > MAX_THUMB_BYTES {
        return None;
    }
    if bytes.len() >= 3 && bytes[0..3] == [0xff, 0xd8, 0xff] {
        return Some("image/jpeg");
    }
    if bytes.len() >= 8 && bytes[0..8] == [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a] {
        return Some("image/png");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    pub start: u64,
    pub end_inclusive: u64,
    pub partial: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeError {
    NotSatisfiable,
}

pub fn parse_range_header(
    header: Option<&str>,
    total_len: u64,
    max_chunk: u64,
) -> Result<ByteRange, RangeError> {
    if total_len == 0 || max_chunk == 0 {
        return Err(RangeError::NotSatisfiable);
    }
    let Some(raw) = header else {
        let end = total_len.min(max_chunk) - 1;
        return Ok(ByteRange {
            start: 0,
            end_inclusive: end,
            partial: false,
        });
    };

    let spec = raw
        .trim()
        .strip_prefix("bytes=")
        .ok_or(RangeError::NotSatisfiable)?;
    if spec.contains(',') {
        return Err(RangeError::NotSatisfiable);
    }
    let (start_str, end_str) = spec.split_once('-').ok_or(RangeError::NotSatisfiable)?;
    let (start, requested_end) = if start_str.is_empty() {
        let suffix: u64 = end_str.parse().map_err(|_| RangeError::NotSatisfiable)?;
        if suffix == 0 {
            return Err(RangeError::NotSatisfiable);
        }
        let start = total_len.saturating_sub(suffix);
        (start, total_len - 1)
    } else {
        let start: u64 = start_str.parse().map_err(|_| RangeError::NotSatisfiable)?;
        if start >= total_len {
            return Err(RangeError::NotSatisfiable);
        }
        let end = if end_str.is_empty() {
            total_len - 1
        } else {
            let parsed: u64 = end_str.parse().map_err(|_| RangeError::NotSatisfiable)?;
            if parsed < start {
                return Err(RangeError::NotSatisfiable);
            }
            parsed.min(total_len - 1)
        };
        (start, end)
    };

    let capped_end = requested_end.min(start.saturating_add(max_chunk - 1));
    Ok(ByteRange {
        start,
        end_inclusive: capped_end,
        partial: true,
    })
}

pub fn validate_media_request(
    method: &str,
    host: Option<&str>,
    origin: Option<&str>,
    allowed_origins: &[&str],
) -> Result<(), u16> {
    if !matches!(method, "GET" | "HEAD") {
        return Err(405);
    }
    let Some(host_val) = host else {
        return Err(403);
    };
    let host_only = host_val.split(':').next().unwrap_or("");
    if !matches!(host_only, "a2cmedia.localhost" | "localhost") {
        return Err(403);
    }
    if let Some(orig) = origin
        && !allowed_origins.contains(&orig)
    {
        return Err(403);
    }
    Ok(())
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Debug, Clone)]
pub enum MediaFile {
    Local(PathBuf),
    Remote(Arc<RemoteMedia>),
}

#[derive(Debug, Clone)]
pub struct MediaEntry {
    pub file: MediaFile,
    pub mime: &'static str,
    pub session_id: String,
}

#[derive(Debug, Default)]
pub struct MediaTokenStore {
    entries: HashMap<String, MediaEntry>,
}

impl MediaTokenStore {
    pub fn insert(&mut self, token: String, entry: MediaEntry) -> Result<(), AppError> {
        if token.len() < 32 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(AppError {
                code: ErrorCode::InternalStateError,
                retryable: false,
                detail_redacted: "media token must be at least 128-bit hex".into(),
            });
        }
        self.entries.insert(token, entry);
        Ok(())
    }

    pub fn lookup(&self, candidate: &str) -> Option<&MediaEntry> {
        let mut found = None;
        for (token, entry) in &self.entries {
            if constant_time_eq(token.as_bytes(), candidate.as_bytes()) {
                found = Some(entry);
            }
        }
        found
    }

    pub fn remove(&mut self, token: &str) {
        self.entries.remove(token);
    }

    pub fn revoke_session(&mut self, session_id: &str) {
        self.entries
            .retain(|_, entry| entry.session_id != session_id);
    }
}

pub fn classify_preview_tier(duration_ms: u64, est_bytes: Option<u64>) -> PreviewTier {
    if duration_ms <= S_TIER_MAX_DURATION_MS
        && est_bytes.is_none_or(|bytes| bytes <= S_TIER_MAX_BYTES)
    {
        PreviewTier::S
    } else {
        PreviewTier::L
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewPath {
    Native,
    RemuxWebm,
    ProxyH264,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodecSupport {
    pub mp4_h264: bool,
    pub mp4_hevc: bool,
    pub mp4_av1: bool,
    pub mp4_aac: bool,
    pub webm_vp9: bool,
    pub webm_av1: bool,
    pub webm_opus: bool,
}

impl CodecSupport {
    pub fn from_probe_list(supported: &[String]) -> Self {
        let has = |needle: &str| supported.iter().any(|item| item.contains(needle));
        Self {
            mp4_h264: has("avc1"),
            mp4_hevc: has("hvc1") || has("hev1"),
            mp4_av1: supported
                .iter()
                .any(|item| item.starts_with("video/mp4") && item.contains("av01")),
            mp4_aac: has("mp4a"),
            webm_vp9: has("vp9") || has("vp09"),
            webm_av1: supported
                .iter()
                .any(|item| item.starts_with("video/webm") && item.contains("av01")),
            webm_opus: has("opus"),
        }
    }
}

pub fn decide_preview_path(
    container: &str,
    vcodec: &str,
    acodec: Option<&str>,
    support: &CodecSupport,
) -> PreviewPath {
    let ext = container.to_ascii_lowercase();
    let v = vcodec.to_ascii_lowercase();
    let a = acodec.map(str::to_ascii_lowercase);

    if ext == "mp4" || ext == "m4v" || ext == "mov" {
        let video_ok = (v.starts_with("h264") || v.starts_with("avc1")) && support.mp4_h264
            || (v.starts_with("hevc") || v.starts_with("h265") || v.starts_with("hvc1"))
                && support.mp4_hevc
            || (v.starts_with("av1") || v.starts_with("av01")) && support.mp4_av1;
        let audio_ok = match a.as_deref() {
            None => true,
            Some(codec) => {
                (codec.starts_with("aac") || codec.starts_with("mp4a")) && support.mp4_aac
            }
        };
        if video_ok && audio_ok {
            return PreviewPath::Native;
        }
        return PreviewPath::ProxyH264;
    }

    if ext == "webm" || ext == "mkv" {
        let video_webm_ok = (v.starts_with("vp9") || v.starts_with("vp09") || v.starts_with("vp8"))
            && support.webm_vp9
            || (v.starts_with("av1") || v.starts_with("av01")) && support.webm_av1;
        let audio_webm_ok = match a.as_deref() {
            None => true,
            Some(codec) => (codec == "opus" || codec == "vorbis") && support.webm_opus,
        };
        if video_webm_ok && audio_webm_ok {
            return if ext == "webm" {
                PreviewPath::Native
            } else {
                PreviewPath::RemuxWebm
            };
        }
    }

    PreviewPath::ProxyH264
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssrf_blocks_all_private_special_ipv4_and_ipv6_ranges() {
        let blocked = [
            "0.0.0.1",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.1.1",
            "224.0.0.1",
            "240.0.0.1",
            "::",
            "::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "ff02::1",
            "64:ff9b::1.1.1.1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
        ];
        for raw in blocked {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(is_blocked_ip(ip), "expected blocked: {raw}");
        }

        let public = [
            "1.1.1.1",
            "8.8.8.8",
            "142.250.190.78",
            "2606:4700:4700::1111",
        ];
        for raw in public {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(!is_blocked_ip(ip), "expected public: {raw}");
        }
    }

    #[test]
    fn media_request_and_range_validation_enforce_security_and_4mib_cap() {
        let origins = ["tauri://localhost", "http://tauri.localhost"];
        assert!(validate_media_request("GET", Some("a2cmedia.localhost"), None, &origins).is_ok());
        assert!(
            validate_media_request(
                "HEAD",
                Some("localhost"),
                Some("tauri://localhost"),
                &origins
            )
            .is_ok()
        );
        assert_eq!(
            validate_media_request("POST", Some("localhost"), None, &origins),
            Err(405)
        );
        assert_eq!(
            validate_media_request("GET", Some("evil.example"), None, &origins),
            Err(403)
        );
        assert_eq!(
            validate_media_request(
                "GET",
                Some("localhost"),
                Some("https://evil.example"),
                &origins
            ),
            Err(403)
        );

        let ten_mb = 10 * 1024 * 1024;
        assert_eq!(
            parse_range_header(Some("bytes=0-10485759"), ten_mb, MAX_RANGE_CHUNK_BYTES),
            Ok(ByteRange {
                start: 0,
                end_inclusive: MAX_RANGE_CHUNK_BYTES - 1,
                partial: true
            })
        );
        assert_eq!(
            parse_range_header(Some("bytes=99999999-"), ten_mb, MAX_RANGE_CHUNK_BYTES),
            Err(RangeError::NotSatisfiable)
        );
        assert_eq!(
            parse_range_header(Some("bytes=500-100"), ten_mb, MAX_RANGE_CHUNK_BYTES),
            Err(RangeError::NotSatisfiable)
        );
    }

    #[test]
    fn token_store_and_image_magic_bytes_work() {
        assert_eq!(
            detect_image_mime(&[0xff, 0xd8, 0xff, 0xe0]),
            Some("image/jpeg")
        );
        assert_eq!(
            detect_image_mime(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]),
            Some("image/png")
        );
        assert_eq!(detect_image_mime(b"RIFF1234WEBP"), Some("image/webp"));
        assert_eq!(detect_image_mime(b"<html>not image</html>"), None);

        let mut store = MediaTokenStore::default();
        assert!(
            store
                .insert(
                    "short".into(),
                    MediaEntry {
                        file: MediaFile::Local(PathBuf::from("a.mp4")),
                        mime: "video/mp4",
                        session_id: "s1".into(),
                    }
                )
                .is_err()
        );
        let token = "0123456789abcdef0123456789abcdef".to_owned();
        store
            .insert(
                token.clone(),
                MediaEntry {
                    file: MediaFile::Local(PathBuf::from("a.mp4")),
                    mime: "video/mp4",
                    session_id: "s1".into(),
                },
            )
            .unwrap();
        assert!(store.lookup(&token).is_some());
        assert!(store.lookup("0123456789abcdef0123456789abcde0").is_none());
        store.revoke_session("s1");
        assert!(store.lookup(&token).is_none());
    }

    #[test]
    fn codec_planner_routes_all_six_media_variants() {
        let mac_support = CodecSupport::from_probe_list(&[
            "video/mp4; codecs=\"avc1.640028\"".into(),
            "video/mp4; codecs=\"hvc1.1.6.L120.90\"".into(),
            "video/webm; codecs=\"vp9\"".into(),
            "video/mp4; codecs=\"av01.0.08M.08\"".into(),
            "video/webm; codecs=\"av01.0.08M.08\"".into(),
            "audio/mp4; codecs=\"mp4a.40.2\"".into(),
            "audio/webm; codecs=\"opus\"".into(),
        ]);
        assert_eq!(
            decide_preview_path("mp4", "h264", Some("aac"), &mac_support),
            PreviewPath::Native
        );
        assert_eq!(
            decide_preview_path("mp4", "hevc", Some("aac"), &mac_support),
            PreviewPath::Native
        );
        assert_eq!(
            decide_preview_path("mkv", "vp9", Some("opus"), &mac_support),
            PreviewPath::RemuxWebm
        );
        assert_eq!(
            decide_preview_path("mkv", "av1", Some("opus"), &mac_support),
            PreviewPath::RemuxWebm
        );
        assert_eq!(
            decide_preview_path("mp4", "h264", None, &mac_support),
            PreviewPath::Native
        );

        let minimal = CodecSupport::from_probe_list(&[
            "video/mp4; codecs=\"avc1.640028\"".into(),
            "audio/mp4; codecs=\"mp4a.40.2\"".into(),
        ]);
        assert_eq!(
            decide_preview_path("mkv", "vp9", Some("opus"), &minimal),
            PreviewPath::ProxyH264
        );
        assert_eq!(
            decide_preview_path("mp4", "hevc", Some("aac"), &minimal),
            PreviewPath::ProxyH264
        );
    }
}
