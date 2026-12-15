//! Local byte streams for the existing framed protocol. The home contains
//! only a rendezvous record. A new daemon always claims a fresh name first.
use std::{
    fs,
    io::{self, Write},
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    ptr::{from_mut, null_mut},
    sync::OnceLock,
    time::{Duration, Instant},
};
use tokio::{
    net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions},
    runtime::{Builder, Runtime},
};
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_BUSY, LocalFree},
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::SECURITY_IDENTIFICATION,
    System::Pipes::{GetNamedPipeServerProcessId, PeekNamedPipe},
};

fn address(record: &str) -> io::Result<(String, u32)> {
    let (pid, nonce) = record.split_once('-').ok_or(io::ErrorKind::InvalidData)?;
    let pid = pid.parse::<u32>().map_err(|_| io::ErrorKind::InvalidData)?;
    if nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((format!(r"\\.\pipe\komnet-{pid}-{nonce}"), pid))
}

fn instance(name: &str, first: bool) -> io::Result<NamedPipeServer> {
    // Disallow remote clients and grant only the object's owner full access.
    let sddl: Vec<u16> = "D:P(A;;GA;;;OW)\0".encode_utf16().collect();
    let mut attrs = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 0,
    };
    // SAFETY: NUL-terminated SDDL, valid output pointer. CreateNamedPipe copies
    // the descriptor synchronously. Release the conversion allocation on either result.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut attrs.lpSecurityDescriptor,
            null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let result = ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(name, from_mut(&mut attrs).cast());
        LocalFree(attrs.lpSecurityDescriptor);
        result
    }
}

pub(crate) struct Listener {
    path: PathBuf,
    record: String,
    name: String,
    pending: NamedPipeServer,
}
impl Listener {
    pub fn bind(path: &Path) -> io::Result<Self> {
        if let Ok(meta) = fs::symlink_metadata(path)
            && (!meta.is_file() || address(&fs::read_to_string(path)?).is_err())
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "refusing to replace non-Komnet endpoint",
            ));
        }
        let record = format!("{}-{:032x}", std::process::id(), rand::random::<u128>());
        let (name, _) = address(&record)?;
        let pending = instance(&name, true)?;
        let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        file.write_all(record.as_bytes())?;
        file.persist(path)?;
        Ok(Self {
            path: path.to_owned(),
            record,
            name,
            pending,
        })
    }
    pub async fn accept(&mut self) -> io::Result<(NamedPipeServer, ())> {
        self.pending.connect().await?;
        // Never leave an interval in which the pipe name is unclaimed.
        let next = instance(&self.name, false)?;
        Ok((std::mem::replace(&mut self.pending, next), ()))
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        if fs::read_to_string(&self.path).is_ok_and(|s| s == self.record) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(crate) async fn peer_closed(handle: usize) {
    loop {
        // SAFETY: the split reader in the calling task keeps the handle alive.
        if unsafe {
            PeekNamedPipe(
                handle as _,
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                null_mut(),
            )
        } == 0
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub async fn connect(path: &Path) -> io::Result<NamedPipeClient> {
    let (name, pid) = address(&fs::read_to_string(path)?)?;
    loop {
        match ClientOptions::new()
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(&name)
        {
            Ok(pipe) => {
                let mut actual = 0;
                // SAFETY: live pipe and correctly sized output buffer.
                if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut actual) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                if actual != pid {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                return Ok(pipe);
            }
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                tokio::time::sleep(Duration::from_millis(10)).await
            }
            Err(e) => return Err(e),
        }
    }
}

// Synchronous clients can run inside an embedding host's Tokio runtime. Keep
// I/O on an independent driver and never nest a Runtime::block_on.
pub struct ClientStream {
    pub pipe: NamedPipeClient,
    runtime: &'static Runtime,
    deadline: Option<Instant>,
}
fn wait<T>(limit: Duration, work: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    futures_executor::block_on(tokio::time::timeout(limit, work))
        .map_err(|_| io::ErrorKind::TimedOut)?
}
impl ClientStream {
    pub fn connect(path: &Path) -> io::Result<Self> {
        static RUNTIME: OnceLock<io::Result<Runtime>> = OnceLock::new();
        let runtime = RUNTIME
            .get_or_init(|| {
                Builder::new_multi_thread()
                    .worker_threads(1)
                    .enable_all()
                    .build()
            })
            .as_ref()
            .map_err(|e| io::Error::other(e.to_string()))?;
        let _scope = runtime.enter();
        let pipe = wait(Duration::from_secs(5), connect(path))?;
        Ok(Self {
            pipe,
            runtime,
            deadline: None,
        })
    }
    pub fn set_write_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.deadline = timeout.map(|t| Instant::now() + t);
        Ok(())
    }
}
impl Write for ClientStream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let _scope = self.runtime.enter();
        let limit = self.deadline.map_or(Duration::from_secs(120), |d| {
            d.saturating_duration_since(Instant::now())
        });
        wait(limit, async {
            loop {
                self.pipe.writable().await?;
                match self.pipe.try_write(data) {
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                    result => return result,
                }
            }
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
pub(crate) fn read_chunk(
    socket: &ClientStream,
    buf: &mut [u8],
    left: Duration,
) -> io::Result<usize> {
    let _scope = socket.runtime.enter();
    wait(left, async {
        socket.pipe.readable().await?;
        socket.pipe.try_read(buf)
    })
}

/// A caller may itself have inheritable stdout/stderr (PowerShell pipelines,
/// npm or a supervisor). Redirecting stdio alone would leave the original
/// pipe handles open until the daemon exited and block the caller on EOF.
pub fn spawn_daemon(program: &Path, home: &Path) -> io::Result<u32> {
    use std::{os::windows::ffi::OsStrExt, ptr::null};
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{CREATE_NO_WINDOW, CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW},
    };
    let path: Vec<u16> = program.as_os_str().encode_wide().chain([0]).collect();
    let home = home.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    if !program.is_absolute() || home.contains(['\0', '"']) || path[..path.len() - 1].contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // Backslashes immediately before the closing quote must be doubled.
    let trailing = &home[home.trim_end_matches('\\').len()..];
    let mut args: Vec<u16> = format!("komnet.exe daemon run \"--home={home}{trailing}\"\0")
        .encode_utf16()
        .collect();
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut child = PROCESS_INFORMATION::default();
    // SAFETY: explicit executable, terminated buffers and writable command
    // line. Do not inherit ANY handles. Both returned handles are ours.
    unsafe {
        if CreateProcessW(
            path.as_ptr(),
            args.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_NO_WINDOW,
            null(),
            null(),
            &startup,
            &mut child,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        CloseHandle(child.hThread);
        CloseHandle(child.hProcess);
    }
    Ok(child.dwProcessId)
}
