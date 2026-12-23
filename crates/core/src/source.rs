//! Video addresses.

use crate::dto::Platform;

/// Whether `url` is exactly the canonical address of `media_id` (docs/02 §3.5).
pub fn is_canonical_url(platform: Platform, media_id: &str, url: &str) -> bool {
    match platform {
        Platform::Youtube => {
            media_id.len() == 11
                && media_id.bytes().all(|b| is_word(b) || b == b'-')
                && url.strip_prefix("https://www.youtube.com/watch?v=") == Some(media_id)
        }
        Platform::Tiktok => {
            is_number(media_id)
                && url
                    .strip_prefix("https://www.tiktok.com/@")
                    .and_then(|rest| rest.split_once("/video/"))
                    .is_some_and(|(user, id)| {
                        id == media_id
                            && !user.is_empty()
                            && user.bytes().all(|b| is_word(b) || b == b'.' || b == b'-')
                    })
        }
        Platform::X => {
            url.strip_prefix("https://x.com/i/status/")
                .is_some_and(|rest| match media_id.split_once('_') {
                    None => is_number(media_id) && rest == media_id,
                    // The first video of a post has no number.
                    Some((post, index)) => {
                        is_number(post)
                            && is_number(index)
                            && index != "1"
                            && rest.split_once("/video/") == Some((post, index))
                    }
                })
        }
        // Not supported until OQ-1 is settled.
        Platform::Threads => false,
    }
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_number(text: &str) -> bool {
    !text.starts_with('0') && !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}
