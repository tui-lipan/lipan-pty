use std::io;
use std::process::{self, ExitStatus};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

/// The owner of a PTY child. Dropping it kills and reaps a running child.
/// This controls the direct child and does not enumerate its descendants.
#[derive(Debug)]
pub struct Child(Arc<Mutex<process::Child>>);

/// A way to signal a child while its owner is blocked in [Child::wait].
/// This handle neither extends the child's lifetime nor signals a reaped PID.
#[derive(Clone, Debug)]
pub struct ChildKiller(Weak<Mutex<process::Child>>);

fn lock(child: &Mutex<process::Child>) -> MutexGuard<'_, process::Child> {
    child.lock().unwrap_or_else(|e| e.into_inner())
}

impl Child {
    pub(crate) fn new(child: process::Child) -> Self {
        Self(Arc::new(Mutex::new(child)))
    }

    /// The process ID assigned at spawn.
    pub fn id(&self) -> u32 {
        lock(&self.0).id()
    }

    /// Obtain a handle that can signal this process from another thread.
    pub fn killer(&self) -> ChildKiller {
        ChildKiller(Arc::downgrade(&self.0))
    }

    /// Immediately stop the direct child. Call [Self::wait] to get its status.
    pub fn kill(&mut self) -> io::Result<()> {
        lock(&self.0).kill()
    }

    /// Reap an exited child, or return None if it is still running.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        lock(&self.0).try_wait()
    }

    /// Wait for exit and reap the child. Subsequent waits return the same
    /// status. This must be the sole owner of the process's wait status.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        if Arc::weak_count(&self.0) != 0 {
            if let Some(status) = self.try_wait()? {
                return Ok(status);
            }
            // Wait without holding the signal lock. WNOWAIT keeps the PID
            // reserved until we take the lock and reap via std::process.
            let pid = self.id();
            loop {
                let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::uninit();
                // SAFETY: The id came from our Child. The result is written
                // to suitably aligned storage and is never read.
                let rc = unsafe {
                    libc::waitid(
                        libc::P_PID,
                        pid as libc::id_t,
                        info.as_mut_ptr(),
                        libc::WEXITED | libc::WNOWAIT,
                    )
                };
                if rc == 0 {
                    break;
                }
                let err = io::Error::last_os_error();
                // hangup() checks for exit under the lock. It may have
                // already reaped the process and cached its status.
                if err.raw_os_error() == Some(libc::ECHILD) {
                    break;
                }
                if err.kind() != io::ErrorKind::Interrupted {
                    return Err(err);
                }
            }
        }
        lock(&self.0).wait()
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        let mut child = lock(&self.0);
        if matches!(child.try_wait(), Ok(None)) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl ChildKiller {
    /// Immediately stop the child with SIGKILL. A finished child is a no-op.
    pub fn kill(&self) -> io::Result<()> {
        if let Some(child) = self.0.upgrade() {
            lock(&child).kill()?;
        }
        Ok(())
    }

    /// Request a graceful exit with SIGHUP. Applications can ignore it.
    pub fn hangup(&self) -> io::Result<()> {
        if let Some(child) = self.0.upgrade() {
            let mut child = lock(&child);
            if child.try_wait()?.is_none() {
                // SAFETY: Holding the same lock as the reaper prevents PID
                // reuse between the status check and the signal.
                if unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGHUP) } < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        Ok(())
    }
}
