use std::io::{Read, Seek, SeekFrom};

use ask2clip_core::preview::{
    MAX_RANGE_CHUNK_BYTES, MediaTokenStore, parse_range_header, validate_media_request,
};
use ask2clip_core::storage::safe_fs::open_file_no_follow;
use tauri::http::{Request, Response, StatusCode, header};

const ALLOWED_ORIGINS: &[&str] = &[
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
    "http://localhost:1420",
];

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

    let Ok(mut file) = open_file_no_follow(&entry.path) else {
        return empty_response(404);
    };
    let Ok(meta) = file.metadata() else {
        return empty_response(404);
    };
    let total_len = meta.len();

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

    let len = (range.end_inclusive - range.start + 1) as usize;
    let body = if method == "HEAD" {
        Vec::new()
    } else {
        if file.seek(SeekFrom::Start(range.start)).is_err() {
            return empty_response(500);
        }
        let mut buf = vec![0u8; len];
        if file.read_exact(&mut buf).is_err() {
            return empty_response(500);
        }
        buf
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

    builder.body(body).unwrap_or_else(|_| empty_response(500))
}

fn empty_response(code: u16) -> Response<Vec<u8>> {
    Response::builder()
        .status(code)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Vec::new())
        .unwrap_or_default()
}
