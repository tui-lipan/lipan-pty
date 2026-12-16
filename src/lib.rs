#![cfg(unix)]
#![deny(missing_docs, unsafe_op_in_unsafe_fn)]
//! Blocking Unix pseudoterminals with a standard [Command] for child setup.
//!
//! ```
//! use lipan_pty::{PtySize, open};
//! use std::{io::Read, process::Command};
//!
//! let (mut master, slave) = open(PtySize::new(80, 24))?;
//! let mut command = Command::new("/bin/sh");
//! command.args(["-c", "printf %s \"$TERM\""]).env("TERM", "xterm");
//! let mut child = slave.spawn(command)?;
//! let mut text = String::new();
//! master.read_to_string(&mut text)?;
//! assert_eq!(text, "xterm");
//! assert!(child.wait()?.success());
//! # Ok::<(), std::io::Error>(())
//! ```
//!
//! Drain the master while a program is running. Waiting first can block
//! indefinitely on a child trying to write to a full terminal buffer.
//! Dropping the [Child] kills and reaps a still-running direct child.

mod child;
mod sys;

pub use child::{Child, ChildKiller};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd};
use std::process::Command;

/// Terminal dimensions. Pixel fields describe the whole window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PtySize {
    /// Number of character columns.
    pub cols: u16,
    /// Number of character rows.
    pub rows: u16,
    /// Window width in pixels, or zero when unknown.
    pub pixel_width: u16,
    /// Window height in pixels, or zero when unknown.
    pub pixel_height: u16,
}

impl PtySize {
    /// Character dimensions with unknown pixel size.
    pub const fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols,
            rows,
            pixel_width: 0,
            pixel_height: 0,
        }
    }
}

/// Open a terminal pair. Both endpoints close automatically on drop.
/// You can configure the [Slave] and clone the [Master] before spawning.
pub fn open(size: PtySize) -> io::Result<(Master, Slave)> {
    let (master, slave) = sys::open(size)?;
    Ok((Master(master), Slave(slave)))
}

/// Host endpoint. Writes send input to the terminal line discipline.
/// Reads receive the program's output and any terminal echo.
#[derive(Debug)]
pub struct Master(File);

impl Master {
    /// Duplicate the descriptor for independent reading and writing.
    /// Both handles refer to the same terminal and share file status flags.
    pub fn try_clone(&self) -> io::Result<Self> {
        self.0.try_clone().map(Self)
    }

    /// Set the terminal dimensions. The kernel notifies the foreground
    /// process group with SIGWINCH when the dimensions change.
    pub fn resize(&self, size: PtySize) -> io::Result<()> {
        sys::resize(self.as_fd(), size)
    }

    /// Read the dimensions currently reported by the kernel.
    pub fn size(&self) -> io::Result<PtySize> {
        sys::size(self.as_fd())
    }

    /// Return the foreground process group, if the terminal has one.
    pub fn foreground_process_group_id(&self) -> io::Result<Option<i32>> {
        sys::foreground(self.as_fd())
    }
}

impl AsFd for Master {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl AsRawFd for Master {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

impl Read for Master {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buf) {
            // Linux reports hangup as EIO after buffered output drains.
            #[cfg(any(target_os = "linux", target_os = "android"))]
            Err(e) if e.raw_os_error() == Some(libc::EIO) => Ok(0),
            result => result,
        }
    }
}

impl Write for Master {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// Child endpoint. Consumed on spawn so the parent never keeps the
/// terminal open accidentally after the program exits.
#[derive(Debug)]
pub struct Slave(File);

impl Slave {
    /// Enable or disable IXON. Disabling it passes Ctrl-S and Ctrl-Q
    /// through to applications instead of stopping and restarting output.
    pub fn set_flow_control(&self, enabled: bool) -> io::Result<()> {
        sys::flow_control(self.0.as_fd(), enabled)
    }

    /// Spawn a new session leader with the terminal as its controlling
    /// terminal and all three standard streams attached. Configure arguments,
    /// environment, and working directory on the command before spawning.
    /// Do not configure a process group or session on the command.
    pub fn spawn(self, command: Command) -> io::Result<Child> {
        sys::spawn(self.0, command).map(Child::new)
    }
}
