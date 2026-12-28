use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use ask2clip_core::preview::{
    ByteRange, MAX_RANGE_CHUNK_BYTES, MediaFile, MediaTokenStore, parse_range_header,
    validate_media_request,
};
use ask2clip_core::remote_media::RemoteMedia;
use ask2clip_core::storage::safe_fs::open_file_no_follow;
use tauri::http::{Request, Response, StatusCode, header};

const ALLOWED_ORIGINS: &[&str] = &[
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
    "http://localhost:1420",
];

enum Body<'a> {
    Local(File),
    Remote(&'a RemoteMedia),
}

impl Body<'_> {
    fn length(&self) -> Option<u64> {
        match self {
            Self::Local(file) => file.metadata().ok().map(|meta| meta.len()),
            Self::Remote(media) => Some(media.length()),
        }
    }

    fn end_of_part(&self, first: u64, last: u64) -> u64 {
        match self {
            Self::Local(_) => last,
            Self::Remote(media) => media.end_of_part(first, last),
        }
    }

    fn read(&mut self, first: u64, last: u64) -> Option<Vec<u8>> {
        match self {
            Self::Local(file) => {
                file.seek(SeekFrom::Start(first)).ok()?;
                let mut bytes = vec![0; usize::try_from(last - first + 1).ok()?];
                file.read_exact(&mut bytes).ok()?;
                Some(bytes)
            }
            Self::Remote(media) => media.read(first, last).ok(),
        }
    }
}

pub fn handle_media_request(
    store: &MediaTokenStore,
    request: &Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    let method = request.method().as_str();
    let host = request.uri().host().or_else(|| {
        request
            .headers()
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
    });
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok());

    if let Err(status) = validate_media_request(method, host, origin, ALLOWED_ORIGINS) {
        return empty_response(status);
    }

    let token = request.uri().path().trim_start_matches('/');
    let Some(entry) = store.lookup(token).cloned() else {
        return empty_response(403);
    };

    serve_resolved_media_entry(&entry, request)
}

pub fn validate_and_lookup_media(
    store: &MediaTokenStore,
    request: &Request<Vec<u8>>,
) -> Result<ask2clip_core::preview::MediaEntry, Response<Vec<u8>>> {
    let method = request.method().as_str();
    let host = request.uri().host().or_else(|| {
        request
            .headers()
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
    });
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok());

    if let Err(status) = validate_media_request(method, host, origin, ALLOWED_ORIGINS) {
        return Err(empty_response(status));
    }

    let token = request.uri().path().trim_start_matches('/');
    store
        .lookup(token)
        .cloned()
        .ok_or_else(|| empty_response(403))
}

pub fn serve_resolved_media_entry(
    entry: &ask2clip_core::preview::MediaEntry,
    request: &Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    let method = request.method().as_str();
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok());

    let mut body = match &entry.file {
        MediaFile::Local(path) => match open_file_no_follow(path) {
            Ok(file) => Body::Local(file),
            Err(_) => return empty_response(404),
        },
        MediaFile::Remote(media) => Body::Remote(media),
    };
    let Some(total_len) = body.length() else {
        return empty_response(404);
    };

    let range_header = request
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());

    let range = match parse_range_header(range_header, total_len, MAX_RANGE_CHUNK_BYTES) {
        Ok(r) => r,
        Err(_) => {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{total_len}"))
                .header(header::CACHE_CONTROL, "no-store")
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .body(Vec::new())
                .unwrap_or_else(|_| empty_response(416));
        }
    };

    let range = ByteRange {
        end_inclusive: body.end_of_part(range.start, range.end_inclusive),
        ..range
    };
    let len = (range.end_inclusive - range.start + 1) as usize;
    let bytes = if method == "HEAD" {
        Vec::new()
    } else {
        match body.read(range.start, range.end_inclusive) {
            Some(bytes) => bytes,
            None => return empty_response(502),
        }
    };

    let mut builder = Response::builder()
        .status(if range.partial {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        })
        .header(header::CONTENT_TYPE, entry.mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, len.to_string())
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");

    if range.partial {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{total_len}", range.start, range.end_inclusive),
        );
    }
    if let Some(orig) = origin {
        builder = builder.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, orig);
    }

    builder.body(bytes).unwrap_or_else(|_| empty_response(500))
}

fn empty_response(code: u16) -> Response<Vec<u8>> {
    Response::builder()
        .status(code)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Vec::new())
        .unwrap_or_default()
}
