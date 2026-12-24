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
use std::path::Path;
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

use crate::dto::{AppError, ErrorCode};
use tree::Tree;

pub use output::{LOG_LIMIT, RESULT_LIMIT};

const POLL: Duration = Duration::from_millis(10);
const GRACE: Duration = Duration::from_secs(2);
const END_LIMIT: Duration = Duration::from_secs(5);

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
            was_ended: false,
        })
    }

    pub fn wait_for_output(
        self,
        cancel: &CancelToken,
        timeout: Option<Duration>,
    ) -> Result<Finished, AppError> {
        self.wait(cancel, timeout, output::read_whole)
    }

    pub fn wait_with_lines(
        self,
        cancel: &CancelToken,
        timeout: Option<Duration>,
        on_line: impl FnMut(&str) + Send + 'static,
    ) -> Result<Finished, AppError> {
        self.wait(cancel, timeout, move |stdout| {
            output::for_each_line(stdout, on_line)?;
            Ok(Vec::new())
        })
    }

    fn wait(
        mut self,
        cancel: &CancelToken,
        timeout: Option<Duration>,
        read: impl FnOnce(ChildStdout) -> io::Result<Vec<u8>> + Send + 'static,
    ) -> Result<Finished, AppError> {
        let began = Instant::now();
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
        retryable: matches!(code, ErrorCode::RequestTimedOut),
        detail_redacted: detail.into(),
    }
}
