#![allow(unsafe_code)]

use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;
use std::process::Child;
use std::ptr;

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};

const CHILD_JOB_LIMIT_FLAGS: u32 =
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;

/// Safe RAII wrapper around a Windows Job Object configured with
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK`.
/// Dropping the final handle terminates directly assigned child processes (e.g.
/// `PlatformHost`) automatically while allowing descendants they launch (such as
/// updater installers or user-opened applications) to silently break away.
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
        info.BasicLimitInformation.LimitFlags = CHILD_JOB_LIMIT_FLAGS;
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

    pub const fn limit_flags(&self) -> u32 {
        CHILD_JOB_LIMIT_FLAGS
    }

    pub const fn silent_breakaway_enabled(&self) -> bool {
        (CHILD_JOB_LIMIT_FLAGS & JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK) != 0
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

    #[test]
    fn child_job_allows_grandchild_processes_to_survive_job_close() {
        use std::io::{BufRead, BufReader};
        use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
            WaitForSingleObject,
        };

        struct ProcessGuard(*mut c_void);
        impl Drop for ProcessGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe {
                        TerminateProcess(self.0, 0);
                        CloseHandle(self.0);
                    }
                }
            }
        }

        let job = ChildJob::new_kill_on_close().expect("create kill-on-close Windows job object");
        let mut child = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$p = Start-Process -FilePath 'cmd.exe' -ArgumentList '/c ping -n 30 127.0.0.1 >nul' -WindowStyle Hidden -PassThru; Write-Output $p.Id; [Console]::Out.Flush(); [Console]::In.ReadLine() | Out-Null",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn parent child process");

        if let Err(error) = job.assign_child(&child) {
            assert!(error.raw_os_error().is_some());
            let _ = child.kill();
            let _ = child.wait();
            return;
        }

        let stdout = child.stdout.take().expect("child stdout");
        let mut line = String::new();
        BufReader::new(stdout)
            .read_line(&mut line)
            .expect("read grandchild pid");
        let grandchild_pid: u32 = line
            .trim()
            .parse()
            .expect("valid numeric grandchild pid");

        let grandchild_handle = unsafe {
            OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, grandchild_pid)
        };
        assert!(
            !grandchild_handle.is_null(),
            "grandchild process must be running before job close"
        );
        let _grandchild_guard = ProcessGuard(grandchild_handle);
        assert_eq!(
            unsafe { WaitForSingleObject(grandchild_handle, 0) },
            WAIT_TIMEOUT,
            "grandchild must be alive before dropping ChildJob"
        );

        drop(job);

        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if child.try_wait().expect("poll direct child").is_some() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "dropping ChildJob must still terminate directly assigned child"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        let grandchild_wait = unsafe { WaitForSingleObject(grandchild_handle, 300) };
        assert_eq!(
            grandchild_wait, WAIT_TIMEOUT,
            "grandchild spawned by assigned child (e.g. updater installer launched by PlatformHost) must survive ChildJob close"
        );
    }
}
