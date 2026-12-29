use std::collections::BTreeMap;
use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FakeToolSpec {
    #[serde(default)]
    pub version_stdout: String,
    #[serde(default)]
    pub version_exit: i32,
    #[serde(default)]
    pub help_stdout: String,
    #[serde(default)]
    pub help_exit: i32,
    #[serde(default)]
    pub filters_stdout: String,
    #[serde(default)]
    pub filters_exit: i32,
    #[serde(default)]
    pub encoders_stdout: String,
    #[serde(default)]
    pub encoders_exit: i32,
    #[serde(default)]
    pub working_encoders: Vec<String>,
    #[serde(default)]
    pub sleep_ms: u64,
    #[serde(default)]
    pub download: Option<FakeDownload>,
}

/// A downloader that keeps a record of its calls, which are counted from 1.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FakeDownload {
    /// Every call delivers a copy of this file.
    pub source: PathBuf,
    /// Gets `start <call> <files in watched>`, `end <call>`, `overlap` and `third` lines, and
    /// for a section with a rule of its own `section <second> start` and `section <second> end`.
    pub log: PathBuf,
    pub watched: PathBuf,
    #[serde(default)]
    pub delay_ms: BTreeMap<usize, u64>,
    #[serde(default)]
    pub errors: BTreeMap<usize, String>,
    /// By a second of the video, for the calls that ask for a section with it: calls that run at
    /// the same time have no fixed order.
    #[serde(default)]
    pub sections: BTreeMap<u64, FakeSection>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FakeSection {
    #[serde(default)]
    pub delay_ms: u64,
    /// Fails the first call for the section only.
    #[serde(default)]
    pub error: Option<String>,
}

pub fn maybe_run() -> Option<ExitCode> {
    let exe = env::current_exe().ok()?;
    let stem = exe.file_stem()?.to_str()?;
    if stem.eq_ignore_ascii_case("ask2clip-harness") {
        return None;
    }
    let config_path = exe.parent()?.join(format!("{stem}.fake.json"));
    let text = fs::read_to_string(&config_path).ok()?;
    let spec: FakeToolSpec = serde_json::from_str(&text).ok()?;
    Some(run_spec(&spec))
}

fn run_spec(spec: &FakeToolSpec) -> ExitCode {
    if spec.sleep_ms > 0 {
        thread::sleep(Duration::from_millis(spec.sleep_ms));
    }
    let args: Vec<String> = env::args().skip(1).collect();
    if args
        .iter()
        .any(|arg| arg == "--version" || arg == "-version")
    {
        print!("{}", spec.version_stdout);
        return ExitCode::from(spec.version_exit as u8);
    }
    if args.iter().any(|arg| arg == "--help") {
        print!("{}", spec.help_stdout);
        return ExitCode::from(spec.help_exit as u8);
    }
    if args.iter().any(|arg| arg == "-filters") {
        print!("{}", spec.filters_stdout);
        return ExitCode::from(spec.filters_exit as u8);
    }
    if args.iter().any(|arg| arg == "-encoders") {
        print!("{}", spec.encoders_stdout);
        return ExitCode::from(spec.encoders_exit as u8);
    }
    if let Some(download) = &spec.download
        && let Some(pos) = args.iter().position(|arg| arg == "-P")
        && let Some(folder) = args.get(pos + 1)
    {
        return run_download(download, Path::new(folder), section_of(&args));
    }
    if let Some(pos) = args.iter().position(|arg| arg == "-c:v")
        && let Some(encoder) = args.get(pos + 1)
    {
        if spec.working_encoders.iter().any(|item| item == encoder) {
            if let Some(output) = args.last() {
                let _ = fs::write(Path::new(output), b"fake-mp4-data");
            }
            return ExitCode::SUCCESS;
        }
        eprintln!("encoder {encoder} failed");
        return ExitCode::from(1);
    }
    ExitCode::from(2)
}

/// The seconds of `--download-sections *from-to`.
fn section_of(args: &[String]) -> Option<(f64, f64)> {
    let pos = args.iter().position(|arg| arg == "--download-sections")?;
    let (from, to) = args.get(pos + 1)?.strip_prefix('*')?.split_once('-')?;
    Some((from.parse().ok()?, to.parse().ok()?))
}

fn run_download(spec: &FakeDownload, folder: &Path, section: Option<(f64, f64)>) -> ExitCode {
    // Held while the call runs, so calls at the same time or a left-over process show.
    let lock = |extension: &str| {
        let file = File::create(spec.log.with_extension(extension)).ok()?;
        file.try_lock().is_ok().then_some(file)
    };
    let first = lock("lock");
    let second = if first.is_none() { lock("lock2") } else { None };
    let record = |line: String| {
        let file = File::options().create(true).append(true).open(&spec.log);
        if let Ok(mut file) = file {
            // In one write: two of these processes can run at once.
            let _ = file.write_all(format!("{line}\n").as_bytes());
        }
    };
    let rule = section.and_then(|(from, to)| {
        let mut within = spec.sections.iter();
        within.find(|&(&second, _)| (from..=to).contains(&(second as f64)))
    });
    // Calls are counted one at a time.
    let counter = File::create(spec.log.with_extension("count"));
    if let Ok(counter) = &counter {
        let _ = counter.lock();
    }
    let past = fs::read_to_string(&spec.log).unwrap_or_default();
    let call = 1 + past.lines().filter(|l| l.starts_with("start ")).count();
    let is_first_for_section = rule.is_some_and(|(second, _)| {
        let line = format!("section {second} start");
        !past.lines().any(|l| l == line)
    });
    let watched = fs::read_dir(&spec.watched).map_or(0, Iterator::count);
    if first.is_none() {
        record("overlap".into());
        if second.is_none() {
            record("third".into());
        }
    }
    record(format!("start {call} {watched}"));
    if let Some((second, _)) = rule {
        record(format!("section {second} start"));
    }
    drop(counter);
    thread::sleep(Duration::from_millis(
        rule.map(|(_, rule)| rule.delay_ms)
            .or_else(|| spec.delay_ms.get(&call).copied())
            .unwrap_or(0),
    ));
    let error = spec.errors.get(&call).or_else(|| {
        rule.and_then(|(_, rule)| rule.error.as_ref())
            .filter(|_| is_first_for_section)
    });
    let code = if let Some(error) = error {
        eprintln!("{error}");
        ExitCode::from(1)
    } else if fs::copy(&spec.source, folder.join("source.mp4")).is_ok() {
        println!("A2CF 18 mp4");
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    };
    record(format!("end {call}"));
    if let Some((second, _)) = rule {
        record(format!("section {second} end"));
    }
    code
}
