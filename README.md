# lipan-pty

Run an interactive program in a Unix pseudoterminal from Rust. A terminal
emulator, SSH client or test harness can use the same blocking API. The only
dependency is `libc`. There is no runtime, event loop or worker thread.

Linux and macOS are the CI targets. Rust 1.96 or later is required. This
crate exposes its API on Unix. It does not provide Windows ConPTY bindings.

```toml
[target.'cfg(unix)'.dependencies]
lipan-pty = "0.1"
```

## Run a command

```rust
use lipan_pty::{PtySize, open};
use std::io::{self, Read, Write};
use std::process::Command;

fn main() -> io::Result<()> {
    let (mut master, slave) = open(PtySize::new(80, 24))?;
    let mut command = Command::new("/bin/sh");
    command.env("TERM", "xterm-256color")
        .args(["-c", r#"read name; printf 'Hello, %s\n' "$name""#]);
    let mut child = slave.spawn(command)?;

    master.write_all(b"Rust\n")?;
    let mut output = String::new();
    master.read_to_string(&mut output)?;
    assert!(child.wait()?.success());
    assert!(output.contains("Hello, Rust"));
    Ok(())
}
```

Use `Command` to set the environment, directory and arguments. The command
inherits the parent's environment by default. The child starts a new session
with a controlling terminal and all three standard streams connected to the
slave. Specify the executable directly unless you need a shell.

## Interactive programs

- Clone the master with `try_clone()` to read on one thread and write on
  another. It implements `Read`, `Write`, `AsFd` and `AsRawFd`. Clones share
  terminal settings and file status flags. Keep one reader per terminal.
- Call `slave.set_flow_control(false)?` before spawning to let applications
  receive Ctrl-S and Ctrl-Q. Terminal echo and newline translation are
  enabled by the usual line discipline unless the child changes them.
- Use `master.resize(size)?` when the window changes. Supply columns and
  rows to `PtySize::new`, and optionally set the full window dimensions in
  pixels. `master.size()?` reads the current dimensions from the kernel.
- Drain output concurrently with the running child. A full buffer can
  block the child, and an inherited slave can remain open in a descendant
  after the direct child exits. Use the process status to observe exit
  independently of output EOF. Reads map Linux's PTY hangup to EOF.
- Obtain `child.killer()` before moving `child` to a waiting thread.
  `hangup()` requests SIGHUP, which a program can ignore. `kill()` sends
  SIGKILL. The handle can be cloned and becomes inert after reaping.
- `Child::wait` and `Child::try_wait` return standard process exit statuses.
  Dropping the owner kills and synchronously reaps a running direct child.
  Descendants are outside its ownership. Do not separately reap this
  process or configure the host to discard child exit statuses.

## Implementation and measurements

The Linux path opens both endpoints close-on-exec and requests the slave
directly from the master. Older kernels can fall back to opening its
device path. Other Unix systems use `openpty` and then set close-on-exec
on each endpoint. Set close-on-exec on sensitive host descriptors when
creating them, especially in applications that spawn from multiple threads.

`cargo bench --bench pty` measures live terminal creation, resize, shell
startup, request/reply latency and bulk reads. See
[the benchmark notes](BENCHMARKS.md) for methodology and sample results.

## License

Available under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE) at your
option. See [Contributing](CONTRIBUTING.md) for development checks.
