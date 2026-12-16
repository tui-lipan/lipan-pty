#![cfg(windows)]
use lipan_pty::{Command, PtySize, open};
use std::io::{self, IsTerminal, Read, Write};
use std::time::Duration;

fn timed(test: impl FnOnce() -> io::Result<()> + Send + 'static) -> io::Result<()> {
    let (done, wait) = std::sync::mpsc::channel();
    let task = std::thread::spawn(move || {
        let result = test();
        let _ = done.send(());
        result
    });
    if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
        wait.recv_timeout(Duration::from_secs(30))
    {
        panic!("ConPTY did not complete within 30 seconds");
    }
    task.join().unwrap()
}

fn fixture(mode: &str) -> io::Result<Command> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.args(["--exact", "child_fixture", "--nocapture"])
        .env("LIPAN_PTY_CHILD", mode);
    Ok(cmd)
}

#[test]
fn child_fixture() {
    let Ok(mode) = std::env::var("LIPAN_PTY_CHILD") else {
        return;
    };
    assert!(io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal());
    if mode == "input" {
        assert_eq!(std::env::var("LIPAN_TEST").unwrap(), "my value");
        assert!(std::env::var_os("LIPAN_DELETE").is_none());
        assert_eq!(std::env::current_dir().unwrap(), std::env::temp_dir());
        let mut line = String::new();
        io::stdin().read_line(&mut line).unwrap();
        println!("received-{}", line.trim());
        eprintln!("stderr-ok");
    } else if mode == "wait" {
        std::thread::sleep(Duration::from_secs(60));
    } else if mode == "bulk" {
        for _ in 0..2048 {
            println!("data 0123456789 0123456789 0123456789 0123456789");
        }
        println!("last-marker");
    }
    std::process::exit(23);
}

#[test]
fn input_output_resize_environment_and_exit() -> io::Result<()> {
    timed(|| {
        let (mut master, slave) = open(PtySize::new(80, 24))?;
        let mut writer = master.try_clone()?;
        let mut cmd = fixture("input")?;
        cmd.env("lipan_test", "my value")
            .env("LIPAN_DELETE", "delete")
            .env_remove("lipan_delete")
            .current_dir(std::env::temp_dir());
        let mut child = slave.spawn(cmd)?;
        writer.resize(PtySize::new(100, 30))?;
        assert_eq!(master.size()?, PtySize::new(100, 30));
        writer.write_all(b"hello\r")?;
        let mut text = String::new();
        master.read_to_string(&mut text)?;
        assert_eq!(child.wait()?.code(), Some(23), "{text:?}");
        assert_eq!(child.try_wait()?.unwrap().code(), Some(23));
        assert!(text.contains("received-hello"), "{text:?}");
        assert!(text.contains("stderr-ok"), "{text:?}");
        Ok(())
    })
}

#[test]
fn output_drains_on_exit_even_when_child_owner_still_exists() -> io::Result<()> {
    timed(|| {
        let (mut master, slave) = open(PtySize::new(100, 30))?;
        let mut child = slave.spawn(fixture("bulk")?)?;
        let mut text = String::new();
        master.read_to_string(&mut text)?;
        assert_eq!(child.wait()?.code(), Some(23));
        assert!(text.contains("last-marker"), "{} bytes", text.len());
        Ok(())
    })
}

#[test]
fn bare_command_lookup_and_job_termination() -> io::Result<()> {
    timed(|| {
        let (mut master, slave) = open(PtySize::new(80, 24))?;
        let mut cmd = Command::new("cmd");
        cmd.args(["/d", "/c", "echo", "hello"]);
        let mut shell = slave.spawn(cmd)?;
        let mut text = String::new();
        master.read_to_string(&mut text)?;
        assert!(shell.wait()?.success());
        assert!(text.contains("hello"), "{text:?}");

        let (_master, slave) = open(PtySize::new(80, 24))?;
        let mut child = slave.spawn(fixture("wait")?)?;
        let killer = child.killer();
        let waiter = std::thread::spawn(move || child.wait());
        killer.kill_group()?;
        assert!(!waiter.join().unwrap()?.success());
        killer.kill()?;
        Ok(())
    })
}

#[test]
fn invalid_dimensions_and_failed_spawn() -> io::Result<()> {
    timed(|| {
        for size in [PtySize::new(0, 20), PtySize::new(1, 32768)] {
            assert_eq!(open(size).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
        let (mut master, slave) = open(PtySize::new(80, 24))?;
        assert_eq!(
            slave
                .spawn(Command::new("lipan-no-such-command.exe"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        let mut output = Vec::new();
        master.read_to_end(&mut output)?;
        Ok(())
    })
}
