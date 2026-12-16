#![cfg(unix)]
use std::io::{self, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::Command;

use lipan_pty::{PtySize, open};

fn shell(script: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]);
    command
}

#[test]
fn command_inherits_terminal_and_uses_requested_directory_and_environment() -> io::Result<()> {
    let (mut master, slave) = open(PtySize::new(91, 17))?;
    let mut cmd = shell(
        r#"
        test -t 0 && test -t 1 && test -t 2 || exit 1
        test "$(pwd)" = / || exit 2
        test -z "${HOME+x}" || exit 3
        printf '%s|' "$TERM"
        printf '%s|' "$1" >&2
        printf 'tty|' >/dev/tty
        stty size
        exit 23
    "#,
    );
    cmd.current_dir("/")
        .env_remove("HOME")
        .env("TERM", "vt100")
        .args(["sh", "two words"]);
    let mut child = slave.spawn(cmd)?;
    let mut output = String::new();
    master.read_to_string(&mut output)?;
    assert_eq!(child.wait()?.code(), Some(23));
    assert_eq!(output.trim_end(), "vt100|two words|tty|17 91");
    assert_eq!(child.try_wait()?.unwrap().code(), Some(23));
    Ok(())
}

#[test]
fn resizing_a_clone_reaches_the_child_and_flow_control_can_be_disabled() -> io::Result<()> {
    let (mut master, slave) = open(PtySize::new(80, 24))?;
    slave.set_flow_control(false)?;
    let mut writer = master.try_clone()?;
    let mut child = slave.spawn(shell(
        "printf READY; IFS= read -r line; printf 'got:%s|' \"$line\"; stty size; stty -a",
    ))?;
    let mut buf = [0; 5];
    master.read_exact(&mut buf)?;
    assert_eq!(&buf, b"READY");
    assert_eq!(
        master.foreground_process_group_id()?,
        Some(child.id() as i32)
    );
    let size = PtySize {
        cols: 76,
        rows: 30,
        pixel_width: 608,
        pixel_height: 480,
    };
    writer.resize(size)?;
    assert_eq!(master.size()?, size);
    writer.write_all(b"input\n")?;
    let mut output = String::new();
    master.read_to_string(&mut output)?;
    assert!(child.wait()?.success());
    assert!(output.contains("got:input|30 76"), "{output:?}");
    assert!(output.contains("-ixon"), "{output:?}");
    Ok(())
}

#[test]
fn failed_exec_does_not_leave_an_open_slave() -> io::Result<()> {
    let (mut master, slave) = open(PtySize::new(80, 24))?;
    let err = slave
        .spawn(Command::new("/dev/null/no-such-program"))
        .unwrap_err();
    assert!(
        matches!(
            err.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        ),
        "{err}"
    );
    assert_eq!(master.read(&mut [0])?, 0);
    Ok(())
}

#[test]
fn signals_work_while_another_thread_waits_and_stop_after_reaping() -> io::Result<()> {
    let (mut master, slave) = open(PtySize::new(80, 24))?;
    let mut child = slave.spawn(shell("trap '' HUP; printf R; read line"))?;
    let killer = child.killer();
    let waiter = std::thread::spawn(move || {
        let status = child.wait()?;
        assert_eq!(child.wait()?, status);
        Ok::<_, io::Error>(status)
    });
    master.read_exact(&mut [0])?;
    killer.hangup()?;
    killer.kill()?;
    assert_eq!(waiter.join().unwrap()?.signal(), Some(libc::SIGKILL));
    killer.kill()?;
    killer.hangup()
}

#[test]
fn natural_exit_racing_hangup_preserves_status() -> io::Result<()> {
    for _ in 0..16 {
        let (mut master, slave) = open(PtySize::new(80, 24))?;
        let mut child = slave.spawn(shell("trap '' HUP; printf R; exit 42"))?;
        let killer = child.killer();
        master.read_exact(&mut [0])?;
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| child.wait());
            killer.hangup()?;
            assert_eq!(waiter.join().unwrap()?.code(), Some(42));
            Ok::<_, io::Error>(())
        })?;
    }
    Ok(())
}

#[test]
fn dropping_the_owner_reaps_even_with_live_control_handles() -> io::Result<()> {
    let (_master, slave) = open(PtySize::new(80, 24))?;
    let child = slave.spawn(shell("read line"))?;
    let killer = child.killer();
    let pid = child.id() as libc::pid_t;
    drop(child);
    // SAFETY: Wait only for our former child and request no status storage.
    let rc = unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) };
    assert_eq!(rc, -1);
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
    killer.kill()
}

#[cfg(target_os = "linux")]
#[test]
fn inherited_non_cloexec_descriptors_are_closed_at_exec() -> io::Result<()> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let file = std::fs::File::open("/dev/null")?;
    // SAFETY: F_DUPFD creates a fresh descriptor from the live file.
    let raw = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD, 40) };
    assert!(raw >= 40);
    // SAFETY: raw is the new descriptor, transferred to its only owner.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let (_master, slave) = open(PtySize::new(80, 24))?;
    let mut child = slave.spawn(shell(&format!(
        "test ! -e /proc/self/fd/{}",
        fd.as_raw_fd()
    )))?;
    assert!(child.wait()?.success());
    Ok(())
}

#[test]
fn kill_group_stops_a_descendant_holding_the_terminal() -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let (mut master, slave) = open(PtySize::new(80, 24))?;
    let mut child = slave.spawn(shell("trap '' HUP; (printf R; exec sleep 10) & wait"))?;
    master.read_exact(&mut [0])?;
    let killer = child.killer();
    child.kill_group()?;
    assert_eq!(child.wait()?.signal(), Some(libc::SIGKILL));
    let mut fd = libc::pollfd {
        fd: master.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: One borrowed descriptor, a single output slot, no ownership transfer.
    assert_eq!(unsafe { libc::poll(&mut fd, 1, 2000) }, 1);
    assert_eq!(master.read(&mut [0])?, 0);
    killer.kill_group()
}
