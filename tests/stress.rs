//! Run with cargo test --release --test stress -- --ignored --nocapture.
//! This executable runs one test in isolation so handle counts are meaningful.
#![cfg(any(windows, target_os = "linux", target_os = "macos"))]
use lipan_pty::{Command, PtySize, open};
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

#[cfg(unix)]
fn resource_count() -> io::Result<usize> {
    let dir = if cfg!(target_os = "linux") {
        "/proc/self/fd"
    } else {
        "/dev/fd"
    };
    Ok(std::fs::read_dir(dir)?.count())
}
#[cfg(windows)]
fn resource_count() -> io::Result<usize> {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
    let mut count = 0;
    // SAFETY: Current process pseudo-handle with valid output pointer.
    if unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(count as usize)
}

fn shell() -> Command {
    #[cfg(unix)]
    let mut cmd = Command::new("/bin/sh");
    #[cfg(unix)]
    cmd.args([
        "-c",
        "read answer && test \"$answer\" = exit && echo finished",
    ]);
    #[cfg(windows)]
    let mut cmd = Command::new("cmd.exe");
    #[cfg(windows)]
    cmd.args([
        "/d", "/q", "/c", "set", "/p", "answer=", "&&", "echo", "finished",
    ]);
    cmd
}

fn batch(count: usize) -> io::Result<()> {
    let mut sessions = Vec::with_capacity(count);
    for _ in 0..count {
        let (master, slave) = open(PtySize::new(80, 24))?;
        let child = slave.spawn(shell())?;
        sessions.push((master, child));
    }
    for (master, child) in &mut sessions {
        assert!(child.try_wait()?.is_none());
        master.resize(PtySize::new(75, 30))?;
        master.try_clone()?.write_all(b"exit\r")?;
    }
    for (mut master, mut child) in sessions {
        let mut output = String::new();
        master.read_to_string(&mut output)?;
        assert!(child.wait()?.success(), "{output:?}");
        assert!(output.contains("finished"), "{output:?}");
    }
    Ok(())
}

#[test]
#[ignore = "spawns several independent interactive shells simultaneously"]
fn no_resource_growth_across_batches() -> io::Result<()> {
    let count = std::env::var("LIPAN_PTY_CONCURRENCY").map_or(8, |v| v.parse::<usize>().unwrap());
    assert!((1..=512).contains(&count));
    batch(2)?;
    // Give ConPTY waiters time to release their last handles.
    std::thread::sleep(Duration::from_millis(100));
    let before = resource_count()?;
    for _ in 0..4 {
        batch(count)?;
        let deadline = Instant::now() + Duration::from_secs(3);
        while resource_count()? > before && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        let after = resource_count()?;
        println!("{count} simultaneous sessions. Handles before {before}, after {after}");
        assert!(after <= before);
    }
    Ok(())
}
