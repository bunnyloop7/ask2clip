use std::ffi::c_void;
use std::io;
use std::mem::size_of;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};

use crate::process::{GroupCleanup, ProcessRecord};
use crate::storage::{format_utc_micros, parse_utc_timestamp};

const PROC_PIDTBSDINFO: i32 = 3;
const PROC_PGRP_ONLY: u32 = 2;
const PROC_PIDPATHINFO_MAXSIZE: usize = 4096;
const MAXCOMLEN: usize = 16;

#[repr(C)]
#[derive(Clone, Copy)]
struct ProcBsdInfo {
    pbi_flags: u32,
    pbi_status: u32,
    pbi_xstatus: u32,
    pbi_pid: u32,
    pbi_ppid: u32,
    pbi_uid: u32,
    pbi_gid: u32,
    pbi_ruid: u32,
    pbi_rgid: u32,
    pbi_svuid: u32,
    pbi_svgid: u32,
    rfu_1: u32,
    pbi_comm: [u8; MAXCOMLEN],
    pbi_name: [u8; 2 * MAXCOMLEN],
    pbi_nfiles: u32,
    pbi_pgid: u32,
    pbi_pjobc: u32,
    e_tdev: u32,
    e_tpgid: u32,
    pbi_nice: i32,
    pbi_start_tvsec: u64,
    pbi_start_tvusec: u64,
}

unsafe extern "C" {
    fn proc_listpids(kind: u32, typeinfo: u32, buffer: *mut c_void, buffersize: i32) -> i32;
    fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buffer: *mut c_void, buffersize: i32) -> i32;
    fn proc_pidpath(pid: i32, buffer: *mut c_void, buffersize: u32) -> i32;
}

#[derive(Debug)]
pub struct Tree(Pid);

impl Tree {
    pub fn start(command: &mut Command) -> io::Result<(Child, Self)> {
        let child = command.process_group(0).spawn()?;
        let group = Pid::from_child(&child);
        Ok((child, Self(group)))
    }

    pub fn record(&self, child: &Child, program: &Path) -> Option<ProcessRecord> {
        let mut record = inspect_process(child.id())?;
        if record.exe.is_empty() {
            record.exe = canonical_or_raw(program);
        }
        Some(record)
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

fn read_bsd_info(pid: u32) -> Option<ProcBsdInfo> {
    let pid_i32 = i32::try_from(pid).ok()?;
    if pid_i32 <= 0 {
        return None;
    }
    let mut info = std::mem::MaybeUninit::<ProcBsdInfo>::zeroed();
    let expected = size_of::<ProcBsdInfo>() as i32;
    let written = unsafe {
        proc_pidinfo(
            pid_i32,
            PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            expected,
        )
    };
    if written != expected {
        return None;
    }
    Some(unsafe { info.assume_init() })
}

fn read_pid_path(pid: u32) -> Option<String> {
    let pid_i32 = i32::try_from(pid).ok()?;
    if pid_i32 <= 0 {
        return None;
    }
    let mut buf = vec![0u8; PROC_PIDPATHINFO_MAXSIZE];
    let len = unsafe { proc_pidpath(pid_i32, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if len <= 0 {
        return None;
    }
    let len = (len as usize).min(buf.len());
    let path = String::from_utf8_lossy(&buf[..len]).into_owned();
    if path.is_empty() { None } else { Some(path) }
}

pub fn inspect_process(pid: u32) -> Option<ProcessRecord> {
    let info = read_bsd_info(pid)?;
    let exe = read_pid_path(pid)?;
    let micros = u32::try_from(info.pbi_start_tvusec).ok()?;
    if micros >= 1_000_000 {
        return None;
    }
    Some(ProcessRecord {
        group_id: info.pbi_pgid,
        started_at: format_utc_micros(info.pbi_start_tvsec, micros),
        exe,
    })
}

fn list_pgrp_pids(pgid: u32) -> Vec<u32> {
    let needed = unsafe { proc_listpids(PROC_PGRP_ONLY, pgid, std::ptr::null_mut(), 0) };
    if needed <= 0 {
        return Vec::new();
    }
    let capacity = (needed as usize / size_of::<i32>()).saturating_add(16);
    let mut pids = vec![0i32; capacity];
    let bytes = unsafe {
        proc_listpids(
            PROC_PGRP_ONLY,
            pgid,
            pids.as_mut_ptr().cast(),
            (pids.len() * size_of::<i32>()) as i32,
        )
    };
    if bytes <= 0 {
        return Vec::new();
    }
    let count = (bytes as usize / size_of::<i32>()).min(pids.len());
    pids[..count]
        .iter()
        .copied()
        .filter(|&pid| pid > 0)
        .map(|pid| pid as u32)
        .collect()
}

pub fn terminate_verified_group(
    record: &ProcessRecord,
    grace: Duration,
    end_limit: Duration,
    poll: Duration,
) -> GroupCleanup {
    if record.group_id <= 1 || record.group_id == std::process::id() || record.exe.is_empty() {
        return GroupCleanup::SkippedMismatch;
    }
    let Some(expected_time) = parse_utc_timestamp(&record.started_at) else {
        return GroupCleanup::SkippedMismatch;
    };
    if let Some(info) = read_bsd_info(record.group_id) {
        if info.pbi_pid != record.group_id || info.pbi_pgid != record.group_id {
            return GroupCleanup::SkippedMismatch;
        }
        let Ok(actual_micros) = u32::try_from(info.pbi_start_tvusec) else {
            return GroupCleanup::SkippedMismatch;
        };
        if !expected_time.matches(info.pbi_start_tvsec, actual_micros) {
            return GroupCleanup::SkippedMismatch;
        }
        let Some(actual_exe) = read_pid_path(record.group_id) else {
            return GroupCleanup::SkippedMismatch;
        };
        if !same_exe(&record.exe, &actual_exe) {
            return GroupCleanup::SkippedMismatch;
        }
    } else {
        let members = list_pgrp_pids(record.group_id);
        if members.is_empty() {
            return GroupCleanup::NotRunning;
        }
        let self_pid = std::process::id();
        for member_pid in members {
            if member_pid == self_pid {
                return GroupCleanup::SkippedMismatch;
            }
            let Some(info) = read_bsd_info(member_pid) else {
                return GroupCleanup::SkippedMismatch;
            };
            if info.pbi_pgid != record.group_id || info.pbi_ppid != 1 {
                return GroupCleanup::SkippedMismatch;
            }
            let Ok(actual_micros) = u32::try_from(info.pbi_start_tvusec) else {
                return GroupCleanup::SkippedMismatch;
            };
            let started_after = (info.pbi_start_tvsec, actual_micros)
                >= (expected_time.secs, expected_time.micros.unwrap_or(0));
            if !started_after {
                return GroupCleanup::SkippedMismatch;
            }
            let Some(member_exe) = read_pid_path(member_pid) else {
                return GroupCleanup::SkippedMismatch;
            };
            if !same_exe(&record.exe, &member_exe) {
                return GroupCleanup::SkippedMismatch;
            }
        }
    }

    let Some(group) = i32::try_from(record.group_id).ok().and_then(Pid::from_raw) else {
        return GroupCleanup::SkippedMismatch;
    };
    let _ = kill_process_group(group, Signal::TERM);
    if wait_group_empty(group, grace, poll) {
        return GroupCleanup::Terminated;
    }
    let _ = kill_process_group(group, Signal::KILL);
    if wait_group_empty(group, end_limit, poll) {
        GroupCleanup::Terminated
    } else {
        GroupCleanup::KillFailed
    }
}

fn wait_group_empty(group: Pid, limit: Duration, poll: Duration) -> bool {
    let began = Instant::now();
    loop {
        if test_kill_process_group(group) == Err(Errno::SRCH) {
            return true;
        }
        if began.elapsed() >= limit {
            return false;
        }
        thread::sleep(poll);
    }
}

fn canonical_or_raw(path: &Path) -> String {
    path.canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn same_exe(recorded: &str, actual: &str) -> bool {
    if recorded == actual {
        return true;
    }
    let Ok(a) = PathBuf::from(recorded).canonicalize() else {
        return false;
    };
    let Ok(b) = PathBuf::from(actual).canonicalize() else {
        return false;
    };
    a == b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_bsdinfo_matches_kernel_size_and_reads_self() {
        assert_eq!(size_of::<ProcBsdInfo>(), 136);
        let pid = std::process::id();
        let record = inspect_process(pid).unwrap();
        assert!(record.group_id > 0);
        assert!(parse_utc_timestamp(&record.started_at).is_some());
        let current = std::env::current_exe().unwrap();
        assert!(same_exe(&current.to_string_lossy(), &record.exe));
    }
}
