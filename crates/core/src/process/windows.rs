use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::{ChildExt, CommandExt};
use std::process::{Child, Command};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
};
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED, ResumeThread};

#[derive(Debug)]
pub struct Tree(OwnedHandle);

impl Tree {
    pub fn start(command: &mut Command) -> io::Result<(Child, Self)> {
        let tree = Self::new()?;
        command.creation_flags((CREATE_NO_WINDOW | CREATE_SUSPENDED).0);
        let mut child = command.spawn()?;
        if let Err(error) = tree.adopt(&child) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok((child, tree))
    }

    fn new() -> io::Result<Self> {
        let job = unsafe { CreateJobObjectW(None, None) }?;
        let tree = Self(unsafe { OwnedHandle::from_raw_handle(job.0) });
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        unsafe {
            SetInformationJobObject(
                tree.job(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        }?;
        Ok(tree)
    }

    fn adopt(&self, child: &Child) -> io::Result<()> {
        unsafe { AssignProcessToJobObject(self.job(), HANDLE(child.as_raw_handle())) }?;
        let thread = HANDLE(child.main_thread_handle().as_raw_handle());
        if unsafe { ResumeThread(thread) } == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn job(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }

    pub fn ask_to_end(&self) -> bool {
        false
    }

    pub fn kill(&self) {
        let _ = unsafe { TerminateJobObject(self.job(), 1) };
    }

    pub fn is_empty(&self) -> bool {
        let mut counts = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let query = unsafe {
            QueryInformationJobObject(
                Some(self.job()),
                JobObjectBasicAccountingInformation,
                (&raw mut counts).cast(),
                size_of_val(&counts) as u32,
                None,
            )
        };
        query.is_ok() && counts.ActiveProcesses == 0
    }
}
