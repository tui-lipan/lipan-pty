//! Operations on owned or borrowed descriptors. No raw fd escapes this module.

use crate::PtySize;
use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

fn winsize(size: PtySize) -> libc::winsize {
    libc::winsize {
        ws_col: size.cols,
        ws_row: size.rows,
        ws_xpixel: size.pixel_width,
        ws_ypixel: size.pixel_height,
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn open(size: PtySize) -> io::Result<(File, File)> {
    use std::os::fd::AsFd;
    // Open both descriptors atomically close-on-exec. This also avoids
    // constructing a /dev/pts path on systems with multiple devpts mounts.
    const FLAGS: libc::c_int = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC;
    // SAFETY: Each successful open returns a fresh descriptor. The File
    // owners close them on all error paths. No caller-supplied pointers.
    let (master, slave) = unsafe {
        let master = File::from_raw_fd(check(libc::posix_openpt(FLAGS))?);
        let fd = master.as_raw_fd();
        check(libc::grantpt(fd))?;
        check(libc::unlockpt(fd))?;
        let peer = libc::ioctl(fd, libc::TIOCGPTPEER, FLAGS);
        let slave = if peer >= 0 {
            File::from_raw_fd(peer)
        } else {
            // Kernels predating TIOCGPTPEER expose the slave by name.
            let error = io::Error::last_os_error();
            if !matches!(error.raw_os_error(), Some(libc::ENOTTY | libc::EINVAL)) {
                return Err(error);
            }
            let mut path = [0; 128];
            let rc = libc::ptsname_r(fd, path.as_mut_ptr(), path.len());
            if rc != 0 {
                return Err(io::Error::from_raw_os_error(rc));
            }
            File::from_raw_fd(check(libc::open(path.as_ptr(), FLAGS))?)
        };
        (master, slave)
    };
    resize(master.as_fd(), size)?;
    Ok((master, slave))
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn open(size: PtySize) -> io::Result<(File, File)> {
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: openpty receives writable descriptors and window size storage.
    // The returned fds transfer into File as soon as the operation succeeds.
    unsafe {
        check(libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut winsize(size),
        ))?;
        let master = File::from_raw_fd(master);
        let slave = File::from_raw_fd(slave);
        for file in [&master, &slave] {
            check(libc::fcntl(
                file.as_raw_fd(),
                libc::F_SETFD,
                libc::FD_CLOEXEC,
            ))?;
        }
        Ok((master, slave))
    }
}

pub(crate) fn resize(fd: BorrowedFd<'_>, size: PtySize) -> io::Result<()> {
    // SAFETY: TIOCSWINSZ reads a single winsize from the live reference.
    check(unsafe { libc::ioctl(fd.as_raw_fd(), libc::TIOCSWINSZ, &winsize(size)) })?;
    Ok(())
}

pub(crate) fn size(fd: BorrowedFd<'_>) -> io::Result<PtySize> {
    let mut size = MaybeUninit::<libc::winsize>::uninit();
    // SAFETY: The kernel fills the winsize before we read it on success.
    let size = unsafe {
        check(libc::ioctl(
            fd.as_raw_fd(),
            libc::TIOCGWINSZ,
            size.as_mut_ptr(),
        ))?;
        size.assume_init()
    };
    Ok(PtySize {
        cols: size.ws_col,
        rows: size.ws_row,
        pixel_width: size.ws_xpixel,
        pixel_height: size.ws_ypixel,
    })
}

pub(crate) fn foreground(fd: BorrowedFd<'_>) -> io::Result<Option<i32>> {
    // SAFETY: fd is borrowed for the duration of tcgetpgrp.
    let pid = check(unsafe { libc::tcgetpgrp(fd.as_raw_fd()) })?;
    Ok((pid > 0).then_some(pid))
}

pub(crate) fn flow_control(fd: BorrowedFd<'_>, enabled: bool) -> io::Result<()> {
    // SAFETY: Zeroed storage is valid for termios. tcgetattr fills the
    // platform-specific fields before the modified flags are applied.
    unsafe {
        let mut term = std::mem::zeroed::<libc::termios>();
        check(libc::tcgetattr(fd.as_raw_fd(), &mut term))?;
        if enabled {
            term.c_iflag |= libc::IXON;
        } else {
            term.c_iflag &= !libc::IXON;
        }
        check(libc::tcsetattr(fd.as_raw_fd(), libc::TCSANOW, &term))?;
    }
    Ok(())
}

pub(crate) fn spawn(slave: File, mut command: Command) -> io::Result<Child> {
    command
        .stdin(slave)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    // SAFETY: sysconf takes a constant selector, and runs before fork.
    let max_fd = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
    // SAFETY: Only async-signal-safe descriptor, session and signal operations
    // between fork and exec. Errors are OS codes, with no locks or allocations.
    unsafe {
        command.pre_exec(move || {
            check(libc::setsid())?;
            check(libc::ioctl(0, libc::TIOCSCTTY as _, 0))?;
            check(libc::dup2(0, 1))?;
            check(libc::dup2(0, 2))?;

            // A terminal host may itself ignore or block job-control signals.
            for signal in [
                libc::SIGINT,
                libc::SIGQUIT,
                libc::SIGHUP,
                libc::SIGTERM,
                libc::SIGTSTP,
                libc::SIGTTIN,
                libc::SIGTTOU,
                libc::SIGCHLD,
                libc::SIGPIPE,
                libc::SIGWINCH,
            ] {
                if libc::signal(signal, libc::SIG_DFL) == libc::SIG_ERR {
                    return Err(io::Error::last_os_error());
                }
            }
            let mut empty = MaybeUninit::<libc::sigset_t>::uninit();
            check(libc::sigemptyset(empty.as_mut_ptr()))?;
            check(libc::sigprocmask(
                libc::SIG_SETMASK,
                empty.as_ptr(),
                std::ptr::null_mut(),
            ))?;

            // Preserve Command's exec-error pipe until exec succeeds. Closing
            // all fds immediately would turn a failed exec into a fake success.
            #[cfg(target_os = "linux")]
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) == 0
            {
                return Ok(());
            }
            if max_fd < 0 {
                return Err(io::Error::from_raw_os_error(libc::EINVAL));
            }
            for fd in 3..max_fd as libc::c_int {
                if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) < 0 {
                    let err = io::Error::last_os_error();
                    if err.raw_os_error() != Some(libc::EBADF) {
                        return Err(err);
                    }
                }
            }
            Ok(())
        });
    }
    command.spawn()
}
