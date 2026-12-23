//! Starts one program the way docs/02 §2.4 and docs/03 §3.1 describe, for the spikes only.
//! `launch <cwd> [NAME=value ...] -- <program> [args ...]`
//! The environment holds only the given variables, and on Windows the launcher puts itself in a
//! kill-on-close Job Object, so ending the launcher ends every program below it.
use std::{env, process::Command};

#[cfg(windows)]
mod job {
    use std::{ffi::c_void, ptr::null};

    #[repr(C)]
    #[derive(Default)]
    struct ExtendedLimits {
        process_time: [i64; 2],
        limit_flags: u32,
        working_set: [usize; 2],
        active_processes: u32,
        affinity: usize,
        classes: [u32; 2],
        io_counters: [u64; 6],
        memory: [usize; 4],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(
            job: *mut c_void,
            class: i32,
            info: *const c_void,
            size: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
    }

    const EXTENDED_LIMIT_INFORMATION: i32 = 9;
    const KILL_ON_JOB_CLOSE: u32 = 0x2000;

    /// The handle is never closed on purpose: the system closes it when the launcher ends.
    pub fn enter() {
        let limits = ExtendedLimits {
            limit_flags: KILL_ON_JOB_CLOSE,
            ..Default::default()
        };
        // SAFETY: plain Win32 calls with a struct that matches JOBOBJECT_EXTENDED_LIMIT_INFORMATION.
        let ok = unsafe {
            let job = CreateJobObjectW(null(), null());
            !job.is_null()
                && SetInformationJobObject(
                    job,
                    EXTENDED_LIMIT_INFORMATION,
                    (&raw const limits).cast(),
                    size_of::<ExtendedLimits>() as u32,
                ) != 0
                && AssignProcessToJobObject(job, GetCurrentProcess()) != 0
        };
        assert!(ok, "could not enter a job object");
    }
}

fn main() {
    let mut args = env::args_os().skip(1);
    let cwd = args.next().expect("working folder");
    let mut variables = Vec::new();
    for arg in args.by_ref() {
        if arg == "--" {
            break;
        }
        let text = arg.into_string().expect("variables are UTF-8");
        let (name, value) = text.split_once('=').expect("NAME=value");
        variables.push((name.to_owned(), value.to_owned()));
    }
    let program = args.next().expect("program");
    #[cfg(windows)]
    job::enter();
    let status = Command::new(program)
        .args(args)
        .env_clear()
        .envs(variables)
        .current_dir(cwd)
        .status()
        .expect("program starts");
    std::process::exit(status.code().unwrap_or(1));
}
