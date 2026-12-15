//! An embedding host can use nonblocking stdio. Wait below the JSON line
//! reader so an incomplete frame survives, without changing the host's flags.
use std::{
    io::{self, Read, Write},
    os::fd::AsRawFd,
};

pub(super) struct Ready<T>(pub(super) T);

impl<T: AsRawFd> Ready<T> {
    fn retry<R>(
        &mut self,
        events: libc::c_short,
        mut perform: impl FnMut(&mut T) -> io::Result<R>,
    ) -> io::Result<R> {
        loop {
            match perform(&mut self.0) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => return result,
            }
            let mut fd = libc::pollfd {
                fd: self.0.as_raw_fd(),
                events,
                revents: 0,
            };
            // SAFETY: fd is a single writable pollfd and self keeps its descriptor alive.
            if unsafe { libc::poll(&mut fd, 1, -1) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
    }
}

impl<T: AsRawFd + Read> Read for Ready<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.retry(libc::POLLIN, |input| input.read(buf))
    }
}

impl<T: AsRawFd + Write> Write for Ready<T> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.retry(libc::POLLOUT, |output| output.write(buf))
    }
    fn flush(&mut self) -> io::Result<()> {
        self.retry(libc::POLLOUT, Write::flush)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::BufRead, os::unix::net::UnixStream, thread, time::Duration};

    #[test]
    fn fragmented_request_and_backpressured_reply() -> io::Result<()> {
        let (socket, mut host) = UnixStream::pair()?;
        socket.set_nonblocking(true)?;
        host.set_read_timeout(Some(Duration::from_secs(5)))?;
        let frame = "🧪\n".as_bytes();
        host.write_all(&frame[..1])?;
        let server = thread::spawn(move || -> io::Result<()> {
            let mut reader = io::BufReader::new(Ready(socket));
            let mut line = String::new();
            reader.read_line(&mut line)?;
            assert_eq!(line.as_bytes(), frame);
            let mut writer = reader.into_inner();
            writer.write_all(&vec![b'x'; 2 * 1024 * 1024])?;
            writer.flush()
        });
        thread::sleep(Duration::from_millis(20));
        host.write_all(&frame[1..])?;
        thread::sleep(Duration::from_millis(20));
        let mut reply = Vec::new();
        host.read_to_end(&mut reply)?;
        server.join().unwrap()?;
        assert_eq!(reply.len(), 2 * 1024 * 1024);
        assert!(reply.iter().all(|&b| b == b'x'));
        Ok(())
    }
}
