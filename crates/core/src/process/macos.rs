use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};

#[derive(Debug)]
pub struct Tree(Pid);

impl Tree {
    pub fn start(command: &mut Command) -> io::Result<(Child, Self)> {
        let child = command.process_group(0).spawn()?;
        let group = Pid::from_child(&child);
        Ok((child, Self(group)))
    }

    pub fn ask_to_end(&self) -> bool {
        let _ = kill_process_group(self.0, Signal::TERM);
        true
    }

    pub fn kill(&self) {
        let _ = kill_process_group(self.0, Signal::KILL);
    }

    pub fn is_empty(&self) -> bool {
        test_kill_process_group(self.0) == Err(Errno::SRCH)
    }
}
