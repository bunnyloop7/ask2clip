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
    /// Gets `start <call> <files in watched>`, `end <call>` and `overlap` lines.
    pub log: PathBuf,
    pub watched: PathBuf,
    #[serde(default)]
    pub delay_ms: BTreeMap<usize, u64>,
    #[serde(default)]
    pub errors: BTreeMap<usize, String>,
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
        return run_download(download, Path::new(folder));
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

fn run_download(spec: &FakeDownload, folder: &Path) -> ExitCode {
    // Held while the call runs, so a second call at the same time or a left-over process shows.
    let busy = File::create(spec.log.with_extension("lock"));
    let is_alone = busy.as_ref().is_ok_and(|file| file.try_lock().is_ok());
    let past = fs::read_to_string(&spec.log).unwrap_or_default();
    let call = 1 + past.lines().filter(|l| l.starts_with("start ")).count();
    let watched = fs::read_dir(&spec.watched).map_or(0, Iterator::count);
    let record = |line: String| {
        let file = File::options().create(true).append(true).open(&spec.log);
        if let Ok(mut file) = file {
            let _ = writeln!(file, "{line}");
        }
    };
    if !is_alone {
        record("overlap".into());
    }
    record(format!("start {call} {watched}"));
    thread::sleep(Duration::from_millis(
        spec.delay_ms.get(&call).copied().unwrap_or(0),
    ));
    let code = if let Some(error) = spec.errors.get(&call) {
        eprintln!("{error}");
        ExitCode::from(1)
    } else if fs::copy(&spec.source, folder.join("source.mp4")).is_ok() {
        println!("A2CF 18 mp4");
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    };
    record(format!("end {call}"));
    code
}
