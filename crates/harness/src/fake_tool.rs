use std::env;
use std::fs;
use std::path::Path;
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
