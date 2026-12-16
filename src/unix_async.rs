use crate::{Master, PtySize, Slave, open};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf, unix::AsyncFd};

/// Open a pair inside a Tokio runtime with I/O enabled.
/// The master uses nonblocking descriptor readiness. Spawning and waiting
/// are synchronous. Use a blocking task for potentially long waits.
pub async fn open_async(size: PtySize) -> io::Result<(AsyncMaster, Slave)> {
    let (master, slave) = open(size)?;
    let fd = master.as_raw_fd();
    // SAFETY: We own this descriptor exclusively before registration.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    // SAFETY: Master owns one File. Its descriptor is stable until drop
    // and the AsyncMaster API cannot extract or replace it.
    let fd = unsafe { AsyncFd::register(master)? };
    Ok((AsyncMaster(fd), slave))
}

/// Tokio host endpoint. Use `tokio::io::split` for concurrent input and
/// output. A PTY has no half-close, so write shutdown only flushes.
#[derive(Debug)]
pub struct AsyncMaster(AsyncFd<Master>);
impl AsyncMaster {
    /// Set the terminal dimensions.
    pub fn resize(&self, size: PtySize) -> io::Result<()> {
        self.0.get_ref().resize(size)
    }
    /// Obtain the current window size.
    pub fn size(&self) -> io::Result<PtySize> {
        self.0.get_ref().size()
    }
}
impl AsyncRead for AsyncMaster {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        loop {
            let mut guard = ready!(self.0.poll_read_ready_mut(cx))?;
            if let Ok(result) = guard.try_io(|fd| fd.get_mut().read(buf.initialize_unfilled())) {
                buf.advance(result?);
                return Poll::Ready(Ok(()));
            }
        }
    }
}
impl AsyncWrite for AsyncMaster {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        loop {
            let mut guard = ready!(self.0.poll_write_ready_mut(cx))?;
            if let Ok(result) = guard.try_io(|fd| fd.get_mut().write(buf)) {
                return Poll::Ready(result);
            }
        }
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll_flush(cx)
    }
}
