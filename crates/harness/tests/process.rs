use std::ffi::OsString;
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use ask2clip_core::dto::ErrorCode;
use ask2clip_core::process::{CancelToken, LOG_LIMIT, RESULT_LIMIT, Running};

const HARNESS: &str = env!("CARGO_BIN_EXE_ask2clip-harness");
const LIMIT: Duration = Duration::from_secs(20);

fn job(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

fn stub(role: &[&str]) -> Vec<OsString> {
    let args = ["stub"].iter().chain(role);
    args.map(OsString::from).collect()
}

fn start(role: &[&str], job: &Path) -> Running {
    Running::start(Path::new(HARNESS), stub(role), job).unwrap()
}

fn is_held(lock: &Path) -> bool {
    let file = File::open(lock);
    file.is_ok_and(|file| matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

fn wait_until(what: &str, mut is_true: impl FnMut() -> bool) {
    let began = Instant::now();
    while !is_true() {
        assert!(began.elapsed() < LIMIT, "{what}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for_tree(job: &Path) {
    for name in ["tree.lock", "leaf.lock"] {
        wait_until(name, || is_held(&job.join(name)));
    }
}

fn assert_ended(job: &Path, names: &[&str]) {
    let began = Instant::now();
    for name in names {
        let lock = job.join(name);
        assert!(lock.exists(), "{name}");
        while is_held(&lock) {
            assert!(began.elapsed() < Duration::from_secs(1), "{name}");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

const TREE: [&str; 2] = ["tree.lock", "leaf.lock"];

#[test]
fn cancelling_ends_the_grandchild() {
    let job = job("cancel");
    let running = start(&["tree"], &job);
    wait_for_tree(&job);
    let cancel = CancelToken::default();
    let waiting = {
        let cancel = cancel.clone();
        thread::spawn(move || running.wait_for_output(&cancel, Some(LIMIT)))
    };
    thread::sleep(Duration::from_millis(100));
    assert!(!waiting.is_finished());
    let began = Instant::now();
    cancel.cancel();
    let error = waiting.join().unwrap().unwrap_err();
    assert_eq!(error.code, ErrorCode::RequestCancelled);
    assert!(
        began.elapsed() < Duration::from_secs(1),
        "{:?}",
        began.elapsed()
    );
    assert_ended(&job, &TREE);
}

#[test]
fn running_out_of_time_ends_the_grandchild() {
    let job = job("timeout");
    let running = start(&["tree"], &job);
    wait_for_tree(&job);
    let timeout = Some(Duration::from_millis(200));
    let error = running.wait_for_output(&CancelToken::default(), timeout);
    assert_eq!(error.unwrap_err().code, ErrorCode::RequestTimedOut);
    assert_ended(&job, &TREE);
}

#[test]
fn letting_go_ends_the_grandchild() {
    let job = job("drop");
    let running = start(&["tree"], &job);
    wait_for_tree(&job);
    drop(running);
    assert_ended(&job, &TREE);
}

#[test]
fn a_grandchild_does_not_outlive_its_parent() {
    let job = job("leaver");
    let running = start(&["leaver"], &job);
    let finished = running.wait_for_output(&CancelToken::default(), Some(LIMIT));
    let finished = finished.unwrap();
    assert!(finished.status.success());
    assert_eq!(finished.stdout, b"done\n");
    assert_ended(&job, &["leaf.lock"]);
}

#[cfg(windows)]
#[test]
fn a_crash_of_the_app_ends_the_grandchild() {
    use std::process::Command;

    let job = job("crash");
    let mut owner = Command::new(HARNESS)
        .args(stub(&["owner"]))
        .arg(&job)
        .current_dir(&job)
        .spawn()
        .unwrap();
    wait_for_tree(&job);
    owner.kill().unwrap();
    owner.wait().unwrap();
    assert_ended(&job, &TREE);
}

#[cfg(windows)]
#[test]
fn a_child_cannot_leave_the_job() {
    let job = job("escape");
    let running = start(&["escaper"], &job);
    let finished = running.wait_for_output(&CancelToken::default(), Some(LIMIT));
    assert_eq!(finished.unwrap().stdout, b"Err(PermissionDenied)\n");
    assert!(!job.join("leaf.lock").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn a_tree_that_ignores_the_request_is_killed() {
    let job = job("deaf");
    let running = start(&["deaf"], &job);
    wait_for_tree(&job);
    let began = Instant::now();
    drop(running);
    assert!(began.elapsed() >= Duration::from_secs(2));
    assert_ended(&job, &TREE);
}

#[cfg(target_os = "macos")]
#[test]
fn a_child_that_left_the_group_is_reported() {
    let job = job("escape");
    let running = start(&["escaper"], &job);
    wait_for_tree(&job);
    let error = running.wait_for_output(&CancelToken::default(), Some(Duration::ZERO));
    let is_still_running = is_held(&job.join("leaf.lock"));
    fs::write(job.join("end"), "").unwrap();
    assert_eq!(error.unwrap_err().code, ErrorCode::ProcessKillFailed);
    assert!(is_still_running);
    assert_ended(&job, &TREE);
}

#[test]
fn a_tool_sees_only_the_listed_variables() {
    let job = job("report");
    let running = start(&["report"], &job);
    let finished = running.wait_for_output(&CancelToken::default(), Some(LIMIT));
    let report = String::from_utf8(finished.unwrap().stdout).unwrap();
    let mut lines = report.lines();
    let folder = Path::new(lines.next().unwrap());
    assert_eq!(folder.canonicalize().unwrap(), job.canonicalize().unwrap());
    assert_eq!(lines.next(), Some("0"));

    let temp = job.join("temp");
    for line in lines {
        let (name, value) = line.split_once('=').unwrap();
        match name.to_ascii_uppercase().as_str() {
            "TEMP" | "TMP" | "TMPDIR" => assert_eq!(Path::new(value), temp),
            "DENO_DIR" => assert_eq!(Path::new(value), temp.join("deno")),
            "NO_COLOR" => assert_eq!(value, "1"),
            "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY" | "NO_PROXY" => {}
            "SYSTEMROOT" | "PYTHONUTF8" | "PYTHONIOENCODING" if cfg!(windows) => {}
            "HOME" | "LANG" | "__CF_USER_TEXT_ENCODING" if cfg!(unix) => {}
            name if cfg!(unix) && name.starts_with("LC_") => {}
            _ => panic!("{line}"),
        }
    }
}

#[test]
fn a_result_is_whole_and_the_log_keeps_its_end() {
    let job = job("flood");
    let running = start(&["flood", "3000000", "1000000"], &job);
    let finished = running.wait_for_output(&CancelToken::default(), Some(LIMIT));
    let finished = finished.unwrap();
    let numbers = |text: &str| -> Vec<u32> { text.lines().map(|n| n.parse().unwrap()).collect() };
    let output = numbers(&String::from_utf8(finished.stdout).unwrap());
    assert!(output.into_iter().eq(0..444_444));
    let log = numbers(&finished.log);
    assert!(finished.log.len() <= LOG_LIMIT && finished.log.len() > LOG_LIMIT - 10);
    assert!(
        log.is_sorted() && log.last() == Some(&158_729),
        "{:?}",
        log.last()
    );
}

#[test]
fn an_endless_result_is_refused() {
    let job = job("endless");
    let size = (RESULT_LIMIT * 100).to_string();
    let running = start(&["flood", &size, "0"], &job);
    let error = running.wait_for_output(&CancelToken::default(), Some(LIMIT));
    assert_eq!(error.unwrap_err().code, ErrorCode::ToolOutputInvalid);
}

#[test]
fn lines_arrive_in_order_while_the_tool_runs() {
    let job = job("lines");
    let running = start(&["flood", "100000", "0"], &job);
    let (sender, lines) = channel();
    let on_line = move |line: &str| sender.send(line.parse().unwrap()).unwrap();
    let finished = running.wait_with_lines(&CancelToken::default(), Some(LIMIT), on_line);
    assert!(finished.unwrap().stdout.is_empty());
    let lines: Vec<u32> = lines.into_iter().collect();
    assert!(lines.len() > 10_000 && lines.iter().copied().eq(0..lines.len() as u32));
}

#[test]
fn only_a_real_program_is_started() {
    let job = job("refused");
    let start = |program: &Path| Running::start(program, stub(&["leaf"]), &job).unwrap_err();
    let name = Path::new(HARNESS).file_name().unwrap();
    assert_eq!(start(Path::new(name)).code, ErrorCode::ToolNotFound);
    let missing = job.join("missing.exe");
    assert_eq!(start(&missing).code, ErrorCode::ToolNotFound);
    #[cfg(windows)]
    for script in ["tool.cmd", "tool.BAT", "tool.ps1", "tool"] {
        let script = job.join(script);
        fs::copy(HARNESS, &script).unwrap();
        assert_eq!(start(&script).code, ErrorCode::ToolRejectedShim);
    }
    assert!(!job.join("leaf.lock").exists());
}
