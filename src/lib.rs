#![cfg(any(unix, windows))]
#![deny(missing_docs, unsafe_op_in_unsafe_fn)]
#![doc = include_str!("../README.md")]

#[cfg(unix)]
mod child;
#[cfg(unix)]
mod sys;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use std::process::Command;
#[cfg(unix)]
pub use unix::{Master, Slave, open};
#[cfg(windows)]
pub use windows::{Child, ChildKiller, Command, Master, Slave, open};

#[cfg(unix)]
pub use child::{Child, ChildKiller};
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

#[cfg(feature = "tokio")]
#[cfg_attr(unix, path = "unix_async.rs")]
#[cfg_attr(windows, path = "windows/async_io.rs")]
mod async_io;
#[cfg(feature = "tokio")]
pub use async_io::{AsyncMaster, open_async};
