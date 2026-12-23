use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::ptr::null;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};

/// Owns a child process and everything it starts. Dropping the job ends them all.
pub(crate) struct ChildJob(OwnedHandle);

impl ChildJob {
    pub(crate) fn attach(process: RawHandle) -> Option<Self> {
        // The unnamed job has a single handle, so it closes on every exit.
        let job = unsafe {
            let job = CreateJobObjectW(null(), null());
            if job.is_null() {
                return None;
            }
            Self(OwnedHandle::from_raw_handle(job))
        };
        (job.limit(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)
            && unsafe { AssignProcessToJobObject(job.0.as_raw_handle(), process) } != 0)
            .then_some(job)
    }

    /// Lets anything a finished command left running, such as a shared service, continue.
    pub(crate) fn release(self) {
        self.limit(0);
    }

    fn limit(&self, flags: u32) -> bool {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = flags;
        unsafe {
            SetInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) != 0
        }
    }
}

#[cfg(test)]
impl AsRawHandle for ChildJob {
    fn as_raw_handle(&self) -> RawHandle {
        self.0.as_raw_handle()
    }
}
