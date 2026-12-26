//! Arguments for the external tools and the meaning of what they print (docs/03 §3). Starts nothing
//! itself.

use std::ffi::{OsStr, OsString};

pub mod failure;
pub mod ffmpeg;
pub mod ffprobe;
pub mod progress;
pub mod ytdlp;

/// The arguments of one program, without the program itself. They are never joined into one string,
/// so no value can turn into another argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args(Vec<OsString>);

impl Args {
    pub(crate) fn new<const N: usize>(values: [&str; N]) -> Self {
        Self(Vec::new()).with(values)
    }

    pub(crate) fn with<const N: usize>(mut self, values: [&str; N]) -> Self {
        self.0.extend(values.map(OsString::from));
        self
    }

    pub(crate) fn with_slice(mut self, values: &[&str]) -> Self {
        self.0.extend(values.iter().map(OsString::from));
        self
    }

    pub(crate) fn option(self, name: &str, value: impl AsRef<OsStr>) -> Self {
        self.with([name]).value(value)
    }

    pub(crate) fn value(mut self, value: impl AsRef<OsStr>) -> Self {
        self.0.push(value.as_ref().to_owned());
        self
    }
}

impl IntoIterator for Args {
    type Item = OsString;
    type IntoIter = std::vec::IntoIter<OsString>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// Seconds as the tools read them.
fn from_ms(ms: u64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

pub(crate) fn from_us(us: u64) -> String {
    format!("{}.{:06}", us / 1_000_000, us % 1_000_000)
}
