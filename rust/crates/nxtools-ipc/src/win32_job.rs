#![allow(unsafe_code)]

use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;
use std::process::Child;
use std::ptr;

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};

/// Safe RAII wrapper around a Windows Job Object configured with
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. Dropping the final handle terminates
/// all assigned child processes automatically.
pub struct ChildJob {
    handle: *mut c_void,
}

// A Windows kernel Job Object handle is shareable across threads; the owner closes it once.
unsafe impl Send for ChildJob {}
unsafe impl Sync for ChildJob {}

impl ChildJob {
    pub fn new_kill_on_close() -> std::io::Result<Self> {
        let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let job = Self { handle };
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let updated = unsafe {
            SetInformationJobObject(
                job.handle,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if updated == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(job)
    }

    pub fn assign_child(&self, child: &Child) -> std::io::Result<()> {
        let assigned = unsafe { AssignProcessToJobObject(self.handle, child.as_raw_handle()) };
        if assigned == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for ChildJob {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    #[test]
    fn child_job_kills_assigned_process_when_dropped() {
        let job = ChildJob::new_kill_on_close().expect("create kill-on-close Windows job object");
        let mut child = Command::new("findstr")
            .args(["^"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn blocked findstr child");

        match job.assign_child(&child) {
            Ok(()) => {
                drop(job);
                let deadline = Instant::now() + Duration::from_secs(3);
                loop {
                    if let Some(_status) = child.try_wait().expect("poll assigned child") {
                        break;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "dropping ChildJob must terminate the assigned child process"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            Err(error) => {
                // Restricted nested-job environments (e.g. ERROR_ACCESS_DENIED) must surface a
                // native error code cleanly rather than panicking.
                assert!(error.raw_os_error().is_some());
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    #[test]
    fn child_job_rejects_terminated_child_gracefully_with_native_error() {
        let job = ChildJob::new_kill_on_close().expect("create kill-on-close Windows job object");
        let mut child = Command::new("cmd")
            .args(["/C", "exit 0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn short-lived cmd child");
        let _ = child.wait().expect("wait for short-lived child");

        // Assigning an exited process handle either fails with an OS error or succeeds harmlessly;
        // either way it must return cleanly without UB or panic.
        if let Err(error) = job.assign_child(&child) {
            assert!(error.raw_os_error().is_some());
        }
    }
}
