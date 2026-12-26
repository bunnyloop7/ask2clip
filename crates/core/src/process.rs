mod environment;
mod output;
#[cfg(target_os = "macos")]
#[path = "process/macos.rs"]
mod tree;
#[cfg(windows)]
#[path = "process/windows.rs"]
mod tree;

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::dto::{AppError, ErrorCode};
use tree::Tree;

pub use output::{LOG_LIMIT, RESULT_LIMIT};

const POLL: Duration = Duration::from_millis(10);
const GRACE: Duration = Duration::from_secs(2);
const END_LIMIT: Duration = Duration::from_secs(5);
pub(crate) const STALL_SAMPLE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessRecord {
    pub group_id: u32,
    pub started_at: String,
    pub exe: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupCleanup {
    Terminated,
    NotRunning,
    SkippedMismatch,
    NotApplicable,
    KillFailed,
}

pub struct StallMonitor {
    pub timeout: Duration,
    pub probe_interval: Duration,
    pub activity_probe: Option<Box<dyn FnMut() -> u64 + Send>>,
    /// Off for programs that keep printing while they hang.
    pub lines_are_activity: bool,
}

impl StallMonitor {
    pub fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            probe_interval: STALL_SAMPLE,
            activity_probe: None,
            lines_are_activity: true,
        }
    }

    pub fn with_probe(
        timeout: Duration,
        probe_interval: Duration,
        probe: impl FnMut() -> u64 + Send + 'static,
    ) -> Self {
        Self {
            timeout,
            probe_interval,
            activity_probe: Some(Box::new(probe)),
            lines_are_activity: true,
        }
    }

    pub fn probe_only(timeout: Duration, probe: impl FnMut() -> u64 + Send + 'static) -> Self {
        Self {
            lines_are_activity: false,
            ..Self::with_probe(timeout, STALL_SAMPLE, probe)
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Debug)]
pub struct Finished {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub log: String,
}

#[derive(Debug)]
pub struct Running {
    child: Child,
    tree: Tree,
    program: PathBuf,
    was_ended: bool,
}

impl Running {
    pub fn start(
        program: &Path,
        args: impl IntoIterator<Item = OsString>,
        job_folder: &Path,
    ) -> Result<Self, AppError> {
        check_program(program)?;
        let temp = job_folder.join("temp");
        fs::create_dir_all(&temp)
            .map_err(|error| failure(ErrorCode::InternalStateError, error.to_string()))?;
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(job_folder)
            .env_clear()
            .envs(environment::for_tools(std::env::vars_os(), &temp))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (child, tree) = Tree::start(&mut command).map_err(|error| {
            let code = match error.kind() {
                io::ErrorKind::NotFound => ErrorCode::ToolNotFound,
                _ => ErrorCode::InternalStateError,
            };
            failure(code, error.to_string())
        })?;
        Ok(Self {
            child,
            tree,
            program: program.to_path_buf(),
            was_ended: false,
        })
    }

    pub fn record(&self) -> Option<ProcessRecord> {
        self.tree.record(&self.child, &self.program)
    }

    pub fn wait_for_output(
        self,
        cancel: &CancelToken,
        timeout: Option<Duration>,
    ) -> Result<Finished, AppError> {
        self.wait(cancel, timeout, None, output::read_whole)
    }

    pub fn wait_with_lines(
        self,
        cancel: &CancelToken,
        timeout: Option<Duration>,
        on_line: impl FnMut(&str) + Send + 'static,
    ) -> Result<Finished, AppError> {
        self.wait(cancel, timeout, None, move |stdout| {
            output::for_each_line(stdout, on_line)?;
            Ok(Vec::new())
        })
    }

    pub fn wait_with_monitor(
        self,
        cancel: &CancelToken,
        timeout: Option<Duration>,
        stall: Option<StallMonitor>,
        mut on_line: impl FnMut(&str) + Send + 'static,
    ) -> Result<Finished, AppError> {
        let activity = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&activity);
        self.wait_inner(cancel, timeout, stall, Some(activity), move |stdout| {
            output::for_each_line(stdout, move |line| {
                counter.fetch_add(1, Ordering::Relaxed);
                on_line(line);
            })?;
            Ok(Vec::new())
        })
    }

    fn wait(
        self,
        cancel: &CancelToken,
        timeout: Option<Duration>,
        stall: Option<StallMonitor>,
        read: impl FnOnce(ChildStdout) -> io::Result<Vec<u8>> + Send + 'static,
    ) -> Result<Finished, AppError> {
        self.wait_inner(cancel, timeout, stall, None, read)
    }

    fn wait_inner(
        mut self,
        cancel: &CancelToken,
        timeout: Option<Duration>,
        mut stall: Option<StallMonitor>,
        line_activity: Option<Arc<AtomicU64>>,
        read: impl FnOnce(ChildStdout) -> io::Result<Vec<u8>> + Send + 'static,
    ) -> Result<Finished, AppError> {
        let began = Instant::now();
        let mut last_progress = began;
        let mut last_lines = 0u64;
        let mut last_probe_at = began;
        let mut last_probe_value = stall
            .as_mut()
            .and_then(|monitor| monitor.activity_probe.as_mut().map(|probe| probe()));
        let outputs = self
            .child
            .stdout
            .take()
            .map(|pipe| in_background(pipe, read));
        let logs = self.child.stderr.take();
        let logs = logs.map(|pipe| in_background(pipe, output::read_log));
        let (Some(outputs), Some(logs)) = (outputs, logs) else {
            return Err(failure(ErrorCode::InternalStateError, "no output pipes"));
        };

        let mut output = None;
        let status = loop {
            if let Ok(Some(status)) = self.child.try_wait() {
                break Ok(status);
            }
            if cancel.is_cancelled() {
                break Err(failure(ErrorCode::RequestCancelled, "cancelled"));
            }
            if timeout.is_some_and(|timeout| began.elapsed() >= timeout) {
                break Err(failure(ErrorCode::RequestTimedOut, "out of time"));
            }
            if let Some(monitor) = stall.as_mut() {
                if monitor.lines_are_activity
                    && let Some(counter) = &line_activity
                {
                    let seen = counter.load(Ordering::Relaxed);
                    if seen != last_lines {
                        last_lines = seen;
                        last_progress = Instant::now();
                    }
                }
                if let Some(probe) = monitor.activity_probe.as_mut()
                    && last_probe_at.elapsed() >= monitor.probe_interval
                {
                    last_probe_at = Instant::now();
                    let value = probe();
                    if last_probe_value != Some(value) {
                        last_probe_value = Some(value);
                        last_progress = Instant::now();
                    }
                }
                if last_progress.elapsed() >= monitor.timeout {
                    break Err(failure(ErrorCode::JobStalled, "no progress"));
                }
            }
            output = output.or_else(|| outputs.try_recv().ok());
            if let Some(Err(error)) = &output {
                break Err(invalid_output(error));
            }
            thread::sleep(POLL);
        };

        self.end()?;
        let output = match output {
            Some(output) => output,
            None => receive(&outputs)?,
        };
        let log = receive(&logs)?;
        Ok(Finished {
            status: status?,
            stdout: output.map_err(|error| invalid_output(&error))?,
            log: log.map_err(|error| invalid_output(&error))?,
        })
    }

    fn end(&mut self) -> Result<(), AppError> {
        self.was_ended = true;
        if self.is_gone_within(Duration::ZERO)
            || self.tree.ask_to_end() && self.is_gone_within(GRACE)
        {
            return Ok(());
        }
        self.tree.kill();
        if self.is_gone_within(END_LIMIT) {
            return Ok(());
        }
        Err(failure(ErrorCode::ProcessKillFailed, "still running"))
    }

    fn is_gone_within(&mut self, limit: Duration) -> bool {
        let began = Instant::now();
        loop {
            if matches!(self.child.try_wait(), Ok(Some(_))) && self.tree.is_empty() {
                return true;
            }
            if began.elapsed() >= limit {
                return false;
            }
            thread::sleep(POLL);
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if !self.was_ended {
            let _ = self.end();
        }
    }
}

pub fn terminate_verified_group(record: &ProcessRecord) -> GroupCleanup {
    tree::terminate_verified_group(record, GRACE, END_LIMIT, POLL)
}

pub fn inspect_process(pid: u32) -> Option<ProcessRecord> {
    tree::inspect_process(pid)
}

fn check_program(program: &Path) -> Result<(), AppError> {
    if !program.is_absolute() {
        return Err(failure(ErrorCode::ToolNotFound, "not an absolute path"));
    }
    let extension = program.extension();
    if cfg!(windows) && !extension.is_some_and(|extension| extension.eq_ignore_ascii_case("exe")) {
        return Err(failure(ErrorCode::ToolRejectedShim, "not an .exe file"));
    }
    Ok(())
}

fn in_background<P: Send + 'static, T: Send + 'static>(
    pipe: P,
    read: impl FnOnce(P) -> T + Send + 'static,
) -> Receiver<T> {
    let (sender, receiver) = channel();
    thread::spawn(move || {
        let _ = sender.send(read(pipe));
    });
    receiver
}

fn receive<T>(results: &Receiver<T>) -> Result<T, AppError> {
    results
        .recv_timeout(END_LIMIT)
        .map_err(|error| match error {
            RecvTimeoutError::Timeout => failure(
                ErrorCode::ProcessKillFailed,
                "a process outside the group still holds the output",
            ),
            RecvTimeoutError::Disconnected => {
                failure(ErrorCode::InternalStateError, "reading the output stopped")
            }
        })
}

fn invalid_output(error: &io::Error) -> AppError {
    failure(ErrorCode::ToolOutputInvalid, error.to_string())
}

fn failure(code: ErrorCode, detail: impl Into<String>) -> AppError {
    AppError {
        code,
        retryable: matches!(code, ErrorCode::RequestTimedOut | ErrorCode::JobStalled),
        detail_redacted: detail.into(),
    }
}
