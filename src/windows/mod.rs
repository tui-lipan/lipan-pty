//! ConPTY endpoints. Conhost uses synchronous pipes. Handle closure belongs
//! to the waiter so an older Windows host can flush its last frame while a
//! reader drains the output pipe.
mod command;
mod process;
pub use command::Command;
pub use process::{Child, ChildKiller};

use crate::PtySize;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, Weak};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows_sys::Win32::System::Pipes::CreatePipe;

#[derive(Debug)]
struct Console {
    handle: HPCON,
    size: Mutex<PtySize>,
}

impl Drop for Console {
    fn drop(&mut self) {
        // SAFETY: Owned HPCON, released after the last operation completes.
        unsafe { ClosePseudoConsole(self.handle) };
    }
}

fn pipe() -> io::Result<(File, File)> {
    let (mut read, mut write) = (null_mut(), null_mut());
    // SAFETY: CreatePipe writes two fresh synchronous handles on success.
    // Null security attributes make both non-inheritable.
    unsafe {
        if CreatePipe(&mut read, &mut write, null(), 0) == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((File::from_raw_handle(read), File::from_raw_handle(write)))
    }
}

fn coord(size: PtySize) -> io::Result<COORD> {
    let dim = |n: u16| {
        i16::try_from(n).ok().filter(|v| *v > 0).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "ConPTY dimensions must be 1..=32767",
            )
        })
    };
    Ok(COORD {
        X: dim(size.cols)?,
        Y: dim(size.rows)?,
    })
}

fn check(hr: i32) -> io::Result<()> {
    if hr >= 0 {
        Ok(())
    } else if (hr as u32 >> 16) == 0x8007 {
        Err(io::Error::from_raw_os_error(hr & 0xffff))
    } else {
        Err(io::Error::other(format!("ConPTY HRESULT {hr:#x}")))
    }
}

/// Open a Windows pseudoconsole with a fresh cursor at the origin.
/// Column and row counts must be between 1 and 32767 inclusive.
pub fn open(size: PtySize) -> io::Result<(Master, Slave)> {
    let (input, writer) = pipe()?;
    let (reader, output) = pipe()?;
    let (control, slave) = attach(size, input, output)?;
    Ok((
        Master {
            reader: Arc::new(reader),
            writer: Arc::new(writer),
            control,
        },
        slave,
    ))
}

pub(crate) fn attach(size: PtySize, input: File, output: File) -> io::Result<(Control, Slave)> {
    let dims = coord(size)?;
    let mut handle = 0;
    // SAFETY: Conhost duplicates both synchronous handles during creation.
    // Flags zero avoids PSEUDOCONSOLE_INHERIT_CURSOR and its DSR handshake.
    check(unsafe {
        CreatePseudoConsole(
            dims,
            input.as_raw_handle(),
            output.as_raw_handle(),
            0,
            &mut handle,
        )
    })?;
    let console = Arc::new(Console {
        handle,
        size: Mutex::new(size),
    });
    Ok((Control(Arc::downgrade(&console)), Slave(console)))
}

/// Windows host endpoint. Read output and write input on separate threads.
#[derive(Debug)]
pub struct Master {
    reader: Arc<File>,
    writer: Arc<File>,
    control: Control,
}

impl Master {
    /// Share the same input and output pipes without duplicating handles.
    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            reader: self.reader.clone(),
            writer: self.writer.clone(),
            control: self.control.clone(),
        })
    }

    /// Set the terminal dimensions in cells. Pixel dimensions remain metadata.
    pub fn resize(&self, size: PtySize) -> io::Result<()> {
        self.control.resize(size)
    }

    /// The most recently requested size of a live pseudoconsole.
    pub fn size(&self) -> io::Result<PtySize> {
        self.control.size()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Control(Weak<Console>);

impl Control {
    fn console(&self) -> io::Result<Arc<Console>> {
        self.0
            .upgrade()
            .ok_or_else(|| io::ErrorKind::BrokenPipe.into())
    }

    /// Set the terminal dimensions in cells. Pixel dimensions remain metadata.
    pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
        let dims = coord(size)?;
        let console = self.console()?;
        let mut current = console.size.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: The strong reference prevents closure during this call.
        check(unsafe { ResizePseudoConsole(console.handle, dims) })?;
        *current = size;
        Ok(())
    }

    /// The most recently requested size of a live pseudoconsole.
    pub(crate) fn size(&self) -> io::Result<PtySize> {
        Ok(*self
            .console()?
            .size
            .lock()
            .unwrap_or_else(|e| e.into_inner()))
    }
}

impl Read for Master {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match (&*self.reader).read(buf) {
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(0),
            result => result,
        }
    }
}

impl Write for Master {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.writer).write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Child endpoint. Consumed on spawn.
#[derive(Debug)]
pub struct Slave(Arc<Console>);

impl Slave {
    /// Attach the process to ConPTY and a new private job at creation.
    pub fn spawn(self, command: Command) -> io::Result<Child> {
        process::spawn(self.0, command.prepare()?)
    }
}
