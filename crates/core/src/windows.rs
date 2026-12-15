use std::{
    fs::File,
    io,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, Command},
};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
    Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
    System::{
        JobObjects::{AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject},
        Threading::{CREATE_NO_WINDOW, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    },
};

pub fn process_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    // SAFETY: a successful OpenProcess returns one owned, non-inheritable handle.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid as u32) };
    if handle.is_null() {
        // Access denied or a transient error must not break someone else's lock.
        return io::Error::last_os_error().raw_os_error() != Some(ERROR_INVALID_PARAMETER as i32);
    }
    // SAFETY: the handle stays open for this zero-timeout wait.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) != WAIT_OBJECT_0 }
}

pub fn file_id(file: &File) -> io::Result<(u64, u64)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file outlives the call and info is an initialized output buffer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        info.dwVolumeSerialNumber.into(),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

pub fn background(cmd: &mut Command) {
    cmd.creation_flags(CREATE_NO_WINDOW);
}

// A Git transport can start helpers which keep stdout or stderr open.
// Keep the handle private to this invocation and terminate the entire job on timeout.
pub struct Job(OwnedHandle);
impl Job {
    pub fn attach(child: &Child) -> Option<Self> {
        // SAFETY: unnamed job with default attributes. Both handles stay live during assignment.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let job = OwnedHandle::from_raw_handle(job);
            (AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) != 0)
                .then_some(Self(job))
        }
    }
}

pub fn stop(child: &mut Child, job: Option<&Job>, force: bool) {
    if let Some(job) = job {
        // SAFETY: this job belongs only to the child created for this invocation.
        if unsafe { TerminateJobObject(job.0.as_raw_handle(), 1) } != 0 {
            return;
        }
    }
    // A restrictive parent job may prohibit nesting. Try the system tree
    // terminator while the Git child still owns its PID.
    if !force && let Some(root) = std::env::var_os("SystemRoot") {
        let _ = Command::new(std::path::PathBuf::from(root).join(r"System32\taskkill.exe"))
            .creation_flags(CREATE_NO_WINDOW)
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .output();
    }
    let _ = child.kill();
}
