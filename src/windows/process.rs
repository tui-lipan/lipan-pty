use super::{Console, command::Prepared};
use std::io;
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::process::ExitStatus;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Weak};

use windows_sys::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{JobObjects::*, Threading::*},
};

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn create_job() -> io::Result<OwnedHandle> {
    // SAFETY: Null attributes and name create an anonymous, non-inheritable job.
    let handle = unsafe { CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Newly created handle transfers to the owner exactly once.
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: Class, structure and byte count agree; job stays alive.
    check(unsafe {
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        )
    })?;
    Ok(job)
}

// Pointer-sized storage satisfies the alignment of the Win32 attribute list.
struct Attributes(Vec<usize>);
impl Attributes {
    fn new() -> io::Result<Self> {
        let mut bytes = 0;
        // SAFETY: The null first call reports the required storage size.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut bytes) };
        if bytes == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        // SAFETY: The backing allocation is aligned and at least bytes long.
        check(unsafe {
            InitializeProcThreadAttributeList(buf.as_mut_ptr().cast(), 2, 0, &mut bytes)
        })?;
        Ok(Self(buf))
    }
    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: The list was initialized in new and remains allocated.
        unsafe { DeleteProcThreadAttributeList(self.ptr()) };
    }
}

pub(super) fn spawn(console: Arc<Console>, mut cmd: Prepared) -> io::Result<Child> {
    let job = create_job()?;
    let job_handle = job.as_raw_handle();
    let mut attrs = Attributes::new()?;
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of_val(&startup) as u32;
    // Null explicit handles let ConPTY attach all three streams even if a
    // host service or SSH daemon redirected the parent's console handles.
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.lpAttributeList = attrs.ptr();
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: ConPTY takes the HPCON value, JOB_LIST takes an array pointer.
    // Both stay valid through CreateProcessW. Command buffers are terminated
    // UTF-16, with two terminators for the environment. No handles inherited.
    unsafe {
        check(UpdateProcThreadAttribute(
            attrs.ptr(),
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            console.handle as *const _,
            size_of_val(&console.handle),
            null_mut(),
            null(),
        ))?;
        check(UpdateProcThreadAttribute(
            attrs.ptr(),
            0,
            PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
            (&raw const job_handle).cast(),
            size_of::<HANDLE>(),
            null_mut(),
            null(),
        ))?;
        check(CreateProcessW(
            cmd.application.as_ptr(),
            cmd.line.as_mut_ptr(),
            null(),
            null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            cmd.block.as_ptr().cast(),
            cmd.directory.as_ref().map_or(null(), |d| d.as_ptr()),
            &startup.StartupInfo,
            &mut info,
        ))?;
    }
    drop(attrs);
    // SAFETY: Successful creation returned two fresh owned handles.
    let process = unsafe {
        drop(OwnedHandle::from_raw_handle(info.hThread));
        Arc::new(OwnedHandle::from_raw_handle(info.hProcess))
    };
    let watch = process.clone();
    let child = Child(Arc::new(Handles {
        process,
        job,
        id: info.dwProcessId,
    }));
    // Closing on the host's read thread could block while ConPTY is
    // draining output on Windows releases preceding Windows 11 24H2.
    std::thread::Builder::new()
        .name("conpty-close".into())
        .spawn(move || {
            // SAFETY: The process handle stays owned across this wait.
            unsafe { WaitForSingleObject(watch.as_raw_handle(), INFINITE) };
            drop(console);
        })?;
    Ok(child)
}

#[derive(Debug)]
struct Handles {
    process: Arc<OwnedHandle>,
    job: OwnedHandle,
    id: u32,
}

impl Handles {
    fn status(&self, timeout: u32) -> io::Result<Option<ExitStatus>> {
        let mut code = 0;
        let handle = self.process.as_raw_handle();
        // SAFETY: Both calls use a live process handle. Only inspect the
        // exit code after the process signals (259 is also a valid exit).
        unsafe {
            match WaitForSingleObject(handle, timeout) {
                WAIT_OBJECT_0 => {
                    check(GetExitCodeProcess(handle, &mut code))?;
                    Ok(Some(ExitStatus::from_raw(code)))
                }
                WAIT_TIMEOUT => Ok(None),
                _ => Err(io::Error::last_os_error()),
            }
        }
    }

    fn kill(&self) -> io::Result<()> {
        // SAFETY: We own the process handle, independent of PID reuse.
        if unsafe { TerminateProcess(self.process.as_raw_handle(), 1) } == 0 {
            let err = io::Error::last_os_error();
            if self.status(0)?.is_none() {
                return Err(err);
            }
        }
        Ok(())
    }

    fn kill_group(&self) -> io::Result<()> {
        // SAFETY: The job includes only the session's process tree.
        check(unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) })
    }
}

/// The owner of a ConPTY process. Dropping this owner terminates its job,
/// including descendants still attached to the job.
#[derive(Debug)]
pub struct Child(Arc<Handles>);
/// Signal the job or process without extending its lifetime.
#[derive(Debug, Clone)]
pub struct ChildKiller(Weak<Handles>);

impl Child {
    /// The process ID assigned at spawn.
    pub fn id(&self) -> u32 {
        self.0.id
    }
    /// Obtain a handle that can signal this process from another thread.
    pub fn killer(&self) -> ChildKiller {
        ChildKiller(Arc::downgrade(&self.0))
    }
    /// Terminate the direct process.
    pub fn kill(&mut self) -> io::Result<()> {
        self.0.kill()
    }
    /// Terminate all processes in the private job.
    pub fn kill_group(&mut self) -> io::Result<()> {
        self.0.kill_group()
    }
    /// Obtain the exit status if execution has finished.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.0.status(0)
    }
    /// Wait for the process to exit and obtain its status.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.0
            .status(INFINITE)?
            .ok_or_else(|| io::ErrorKind::TimedOut.into())
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if matches!(self.try_wait(), Ok(None)) && self.kill_group().is_ok() {
            let _ = self.wait();
        }
    }
}

impl ChildKiller {
    /// Terminate the direct process. Inert after the owner drops.
    pub fn kill(&self) -> io::Result<()> {
        self.0.upgrade().map_or(Ok(()), |handles| handles.kill())
    }
    /// Terminate the private job. Inert after the owner drops.
    pub fn kill_group(&self) -> io::Result<()> {
        self.0
            .upgrade()
            .map_or(Ok(()), |handles| handles.kill_group())
    }
}
