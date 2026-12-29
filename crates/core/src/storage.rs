pub mod atomic;
pub mod cache;
pub mod journal;
pub mod log;
pub mod safe_fs;
pub mod settings;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoragePaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_base_dir: PathBuf,
}

impl StoragePaths {
    pub fn new(
        config_dir: impl Into<PathBuf>,
        data_dir: impl Into<PathBuf>,
        cache_base_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            config_dir: config_dir.into(),
            data_dir: data_dir.into(),
            cache_base_dir: cache_base_dir.into(),
        }
    }

    pub fn under_root(root: &Path) -> Self {
        Self {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            cache_base_dir: root.join("cache_base"),
        }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    pub fn board_dir(&self) -> PathBuf {
        self.data_dir.join("board")
    }

    pub fn board_file(&self) -> PathBuf {
        self.board_dir().join("board.json")
    }

    pub fn board_backup_file(&self) -> PathBuf {
        self.board_dir().join("board.json.bak")
    }

    pub fn journal_dir(&self) -> PathBuf {
        self.data_dir.join("journal")
    }

    pub fn journal_file(&self, job_id: &str) -> PathBuf {
        self.journal_dir().join(format!("{job_id}.json"))
    }

    pub fn tools_file(&self) -> PathBuf {
        self.data_dir.join("tools.json")
    }

    pub fn windows_file(&self) -> PathBuf {
        self.data_dir.join("windows.json")
    }

    pub fn consent_file(&self) -> PathBuf {
        self.data_dir.join("consent.json")
    }

    pub fn cache_root(&self) -> PathBuf {
        self.cache_base_dir.join("cache")
    }

    pub fn jobs_dir(&self) -> PathBuf {
        self.cache_root().join("jobs")
    }

    pub fn job_dir(&self, job_id: &str) -> PathBuf {
        self.jobs_dir().join(job_id)
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.cache_root().join("sessions")
    }

    pub fn session_dir(&self, session_id: &str) -> PathBuf {
        self.sessions_dir().join(session_id)
    }

    pub fn sources_cache_dir(&self) -> PathBuf {
        self.cache_root().join("sources")
    }

    pub fn proxies_cache_dir(&self) -> PathBuf {
        self.cache_root().join("proxies")
    }

    pub fn transcripts_cache_dir(&self) -> PathBuf {
        self.cache_root().join("transcripts")
    }

    pub fn ytdlp_cache_dir(&self) -> PathBuf {
        self.cache_root().join("yt-dlp")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtcTimestamp {
    pub secs: u64,
    pub micros: Option<u32>,
}

impl UtcTimestamp {
    pub fn matches(&self, actual_secs: u64, actual_micros: u32) -> bool {
        self.secs == actual_secs && self.micros.is_none_or(|micros| micros == actual_micros)
    }
}

pub fn now_utc_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

pub fn now_utc_rfc3339() -> String {
    format_utc_secs(now_utc_secs())
}

pub fn now_compact_timestamp() -> String {
    let secs = now_utc_secs();
    let (year, month, day, hour, minute, second) = decompose_utc(secs);
    format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}Z")
}

pub fn format_utc_secs(secs: u64) -> String {
    let (year, month, day, hour, minute, second) = decompose_utc(secs);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

pub fn format_utc_micros(secs: u64, micros: u32) -> String {
    let (year, month, day, hour, minute, second) = decompose_utc(secs);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{micros:06}Z")
}

pub fn parse_utc_timestamp(text: &str) -> Option<UtcTimestamp> {
    let body = text.strip_suffix('Z')?;
    let (datetime, micros) = match body.split_once('.') {
        Some((dt, frac)) => {
            if frac.is_empty() || frac.len() > 6 || !frac.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let mut value = frac.parse::<u32>().ok()?;
            for _ in frac.len()..6 {
                value *= 10;
            }
            (dt, Some(value))
        }
        None => (body, None),
    };
    if datetime.len() != 19 {
        return None;
    }
    let bytes = datetime.as_bytes();
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year: i64 = datetime[0..4].parse().ok()?;
    let month: u32 = datetime[5..7].parse().ok()?;
    let day: u32 = datetime[8..10].parse().ok()?;
    let hour: u32 = datetime[11..13].parse().ok()?;
    let minute: u32 = datetime[14..16].parse().ok()?;
    let second: u32 = datetime[17..19].parse().ok()?;
    if !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let max_day = days_in_month(year, month);
    if day < 1 || day > max_day {
        return None;
    }
    let days = days_from_civil(year, month, day);
    if days < 0 {
        return None;
    }
    let secs = (days as u64)
        .checked_mul(86_400)?
        .checked_add(u64::from(hour) * 3_600 + u64::from(minute) * 60 + u64::from(second))?;
    Some(UtcTimestamp { secs, micros })
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    encode_hex(&digest)
}

pub fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn decompose_utc(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = (secs % 86_400) as u32;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;
    let (year, month, day) = civil_from_days(days);
    (year, month, day, hour, minute, second)
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_round_trip_and_leap_years() {
        for (secs, expected) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (1_798_070_400, "2026-12-24T00:00:00Z"),
        ] {
            assert_eq!(format_utc_secs(secs), expected);
            let parsed = parse_utc_timestamp(expected).unwrap();
            assert_eq!(parsed.secs, secs);
            assert_eq!(parsed.micros, None);
        }
        let formatted = format_utc_micros(1_798_070_400, 42_007);
        assert_eq!(formatted, "2026-12-24T00:00:00.042007Z");
        let parsed = parse_utc_timestamp(&formatted).unwrap();
        assert!(parsed.matches(1_798_070_400, 42_007));
        assert!(!parsed.matches(1_798_070_400, 42_008));
        assert!(parse_utc_timestamp("2025-02-29T00:00:00Z").is_none());
        assert!(parse_utc_timestamp("2026-12-24T24:00:00Z").is_none());
    }
}
