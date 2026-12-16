use crate::{
    PtySize, Slave,
    windows::{Control, attach},
};
use std::fs::{File, OpenOptions};
use std::io;
use std::pin::Pin;
use std::ptr::null_mut;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};

async fn pipe(host_reads: bool) -> io::Result<(NamedPipeServer, File)> {
    // ConPTY requires synchronous handles. The host side uses overlapped
    // named pipes registered with Tokio's completion port.
    let mut random = [0u8; 16];
    // SAFETY: A writable 16-byte buffer and the system-wide RNG selector.
    if unsafe {
        BCryptGenRandom(
            null_mut(),
            random.as_mut_ptr(),
            random.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } < 0
    {
        return Err(io::Error::other("could not generate a private pipe name"));
    }
    let name = format!(r"\\.\pipe\lipan-pty-{:032x}", u128::from_le_bytes(random));
    let server = ServerOptions::new()
        .first_pipe_instance(true)
        .max_instances(1)
        .reject_remote_clients(true)
        .access_inbound(host_reads)
        .access_outbound(!host_reads)
        .create(&name)?;
    let client = OpenOptions::new()
        .read(!host_reads)
        .write(host_reads)
        .open(&name)?;
    server.connect().await?;
    Ok((server, client))
}

/// Open a pair inside a Tokio runtime with I/O enabled. Each host pipe uses
/// overlapped I/O. Spawning and waiting remain synchronous operations.
pub async fn open_async(size: PtySize) -> io::Result<(AsyncMaster, Slave)> {
    let (reader, output) = pipe(true).await?;
    let (writer, input) = pipe(false).await?;
    let (control, slave) = attach(size, input, output)?;
    Ok((
        AsyncMaster {
            reader,
            writer,
            control,
        },
        slave,
    ))
}

/// Tokio host endpoint. Use `tokio::io::split` to read and write concurrently.
#[derive(Debug)]
pub struct AsyncMaster {
    reader: NamedPipeServer,
    writer: NamedPipeServer,
    control: Control,
}

impl AsyncMaster {
    /// Set the terminal dimensions in cells. Pixel dimensions remain metadata.
    pub fn resize(&self, size: PtySize) -> io::Result<()> {
        self.control.resize(size)
    }
    /// The most recently requested size of a live pseudoconsole.
    pub fn size(&self) -> io::Result<PtySize> {
        self.control.size()
    }
}

impl AsyncRead for AsyncMaster {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match Pin::new(&mut self.reader).poll_read(cx, buf) {
            Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::BrokenPipe => Poll::Ready(Ok(())),
            result => result,
        }
    }
}

impl AsyncWrite for AsyncMaster {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.writer).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.writer).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.writer).poll_shutdown(cx)
    }
}
