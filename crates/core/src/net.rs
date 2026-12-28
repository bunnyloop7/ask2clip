use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use reqwest::redirect::Policy;
use url::Url;

use crate::dto::{AppError, ErrorCode};
use crate::preview::{MAX_THUMB_BYTES, detect_image_mime, is_blocked_ip};

pub const MAX_IMAGE_REDIRECTS: usize = 3;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedImage {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}

pub fn validate_https_url(raw: &str) -> Result<Url, AppError> {
    let parsed = Url::parse(raw.trim()).map_err(|_| net_err("invalid remote URL"))?;
    if parsed.scheme() != "https" {
        return Err(net_err("only https URLs are permitted"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(net_err("credentials in URL are rejected"));
    }
    let Some(host) = parsed.host_str() else {
        return Err(net_err("URL missing host"));
    };
    if let Ok(ip) = host
        .trim_matches(|c| c == '[' || c == ']')
        .parse::<IpAddr>()
        && is_blocked_ip(ip)
    {
        return Err(net_err("blocked IP address"));
    }
    Ok(parsed)
}

pub fn select_pinned_addr(addrs: &[SocketAddr]) -> Result<SocketAddr, AppError> {
    if addrs.is_empty() {
        return Err(net_err("host resolved to no addresses"));
    }
    if addrs.iter().any(|addr| is_blocked_ip(addr.ip())) {
        return Err(net_err("resolved address falls in a blocked IP range"));
    }
    Ok(addrs[0])
}

pub fn resolve_redirect_target(base: &Url, location: &str) -> Result<Url, AppError> {
    let next = base
        .join(location.trim())
        .map_err(|_| net_err("invalid redirect location"))?;
    validate_https_url(next.as_str())
}

pub fn validate_image_payload(bytes: Vec<u8>, max_bytes: usize) -> Result<FetchedImage, AppError> {
    if bytes.is_empty() || bytes.len() > max_bytes {
        return Err(net_err("image size out of allowed bounds"));
    }
    let Some(mime) = detect_image_mime(&bytes) else {
        return Err(net_err("unsupported or invalid image magic bytes"));
    };
    Ok(FetchedImage { bytes, mime })
}

pub fn fetch_pinned_image_blocking(raw_url: &str) -> Result<FetchedImage, AppError> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| net_err("failed to initialize async runtime"))?;
    rt.block_on(fetch_pinned_image(raw_url, MAX_THUMB_BYTES))
}

pub async fn fetch_pinned_image(raw_url: &str, max_bytes: usize) -> Result<FetchedImage, AppError> {
    let mut current = validate_https_url(raw_url)?;
    for hop in 0..=MAX_IMAGE_REDIRECTS {
        let host = current
            .host_str()
            .ok_or_else(|| net_err("URL missing host"))?
            .to_owned();
        let port = current.port_or_known_default().unwrap_or(443);
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
            .await
            .map_err(|_| net_err("DNS lookup failed"))?
            .collect();
        let pinned = select_pinned_addr(&addrs)?;

        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .resolve(&host, pinned)
            .build()
            .map_err(|_| net_err("failed to build HTTP client"))?;

        let mut response = client
            .get(current.clone())
            .send()
            .await
            .map_err(|_| net_err("remote image request failed"))?;

        let status = response.status();
        if status.is_redirection() {
            if hop >= MAX_IMAGE_REDIRECTS {
                return Err(net_err("too many redirects"));
            }
            let loc = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|val| val.to_str().ok())
                .ok_or_else(|| net_err("redirect missing location header"))?;
            current = resolve_redirect_target(&current, loc)?;
            continue;
        }
        if !status.is_success() {
            return Err(net_err("remote image returned non-success status"));
        }
        if let Some(len) = response.content_length()
            && len > max_bytes as u64
        {
            return Err(net_err("remote image exceeds size limit"));
        }

        let mut buf = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| net_err("failed reading image stream"))?
        {
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                return Err(net_err("remote image exceeded byte limit"));
            }
            buf.extend_from_slice(&chunk);
        }
        return validate_image_payload(buf, max_bytes);
    }
    Err(net_err("too many redirects"))
}

pub(crate) fn net_err(detail: &str) -> AppError {
    AppError {
        code: ErrorCode::NetworkUnavailable,
        retryable: true,
        detail_redacted: detail.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_https_only_and_rejects_blocked_ip_literals() {
        assert!(validate_https_url("https://i.ytimg.com/vi/abc/hqdefault.jpg").is_ok());
        assert!(validate_https_url("http://i.ytimg.com/vi/abc/hqdefault.jpg").is_err());
        assert!(validate_https_url("https://user:pass@i.ytimg.com/a.jpg").is_err());
        assert!(validate_https_url("https://127.0.0.1/a.jpg").is_err());
        assert!(validate_https_url("https://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_https_url("https://[::1]/a.jpg").is_err());
        assert!(validate_https_url("https://[::ffff:127.0.0.1]/a.jpg").is_err());
    }

    #[test]
    fn select_pinned_addr_rejects_any_private_or_empty_resolution() {
        let public: SocketAddr = "93.184.216.34:443".parse().unwrap();
        let private: SocketAddr = "10.0.0.1:443".parse().unwrap();
        let v6_loopback: SocketAddr = "[::1]:443".parse().unwrap();

        assert_eq!(select_pinned_addr(&[public]).unwrap(), public);
        assert!(select_pinned_addr(&[]).is_err());
        assert!(select_pinned_addr(&[public, private]).is_err());
        assert!(select_pinned_addr(&[v6_loopback]).is_err());
    }

    #[test]
    fn redirect_target_and_image_payload_enforce_ssrf_and_magic_bytes() {
        let base = Url::parse("https://i.ytimg.com/vi/abc/hqdefault.jpg").unwrap();
        assert!(resolve_redirect_target(&base, "https://127.0.0.1/secret.jpg").is_err());
        assert!(resolve_redirect_target(&base, "http://i.ytimg.com/a.jpg").is_err());
        assert_eq!(
            resolve_redirect_target(&base, "/vi/abc/maxresdefault.jpg")
                .unwrap()
                .as_str(),
            "https://i.ytimg.com/vi/abc/maxresdefault.jpg"
        );

        let jpeg = vec![0xff, 0xd8, 0xff, 0xe0, 0x00];
        let ok = validate_image_payload(jpeg.clone(), 16).unwrap();
        assert_eq!(ok.mime, "image/jpeg");
        assert!(validate_image_payload(jpeg, 3).is_err());
        assert!(validate_image_payload(b"<html>not image</html>".to_vec(), 64).is_err());
    }
}
