# lipan-pty

Run interactive programs on Unix and Windows with Rust 1.96 or later.
The blocking API uses only standard Rust types and OS bindings. The Unix
backend depends on libc. Windows uses windows-sys for ConPTY, available
on Windows 10 version 1809 and later.

```toml
[dependencies]
lipan-pty = "0.2"
```

## Portable API

```rust
use lipan_pty::{Command, PtySize, open};
use std::io::{self, Read};

fn main() -> io::Result<()> {
    let (mut master, slave) = open(PtySize::new(80, 24))?;
    #[cfg(unix)]
    let mut command = Command::new("/bin/sh");
    #[cfg(unix)]
    command.args(["-c", "echo hello"]);
    #[cfg(windows)]
    let mut command = Command::new("cmd.exe");
    #[cfg(windows)]
    command.args(["/d", "/c", "echo", "hello"]);

    let mut child = slave.spawn(command)?;
    let mut output = String::new();
    master.read_to_string(&mut output)?;
    assert!(child.wait()?.success());
    assert!(output.contains("hello"));
    Ok(())
}
```

`lipan_pty::Command` reexports `std::process::Command` on Unix.
Windows provides a builder with the shared program, argument, directory
and environment methods. It resolves bare names using the child PATH
and accepts explicit paths to native executables. Use an absolute path
when clearing PATH. Arguments follow Windows C runtime quoting rules.
Shell interpreters parse their own syntax. Pass trusted scripts only.

### Lifecycle and shutdown

Use `child.killer()` to signal the direct child while another thread
waits for its exit. `kill_group()` also targets descendants in the original
process group on Unix or the private job on Windows. On Unix, request
group shutdown before reaping the leader. Jobs that create a new group
or session are outside that group. Dropping a Unix child kills and reaps
the direct child only. On Windows, dropping the owner terminates its job.

ConPTY starts at the origin with no cursor inheritance handshake. The
child enters its job during process creation and receives terminal streams
even when the parent runs under SSH or a redirected service. A dedicated
waiter closes ConPTY on process exit while the caller drains final output.
Drain output concurrently with bulk input to avoid blocking either pipe.
`size()` returns the last requested size while the session is live.
Windows applies cell dimensions and retains pixel dimensions as metadata.

## Optional Tokio I/O

Enable the `tokio` feature and use `open_async` inside a Tokio runtime with
I/O enabled. The Unix master uses descriptor readiness. The Windows host
uses overlapped local named pipes and leaves ConPTY's endpoints synchronous.
No polling timer or blocking read worker is required.

```rust
use lipan_pty::{Command, PtySize, open_async};
use tokio::io::AsyncReadExt;

async fn capture(command: Command) -> std::io::Result<Vec<u8>> {
    let (mut master, slave) = open_async(PtySize::new(80, 24)).await?;
    let mut child = tokio::task::spawn_blocking(move || slave.spawn(command)).await??;
    let mut output = Vec::new();
    master.read_to_end(&mut output).await?;
    let status = tokio::task::spawn_blocking(move || child.wait()).await??;
    assert!(status.success());
    Ok(output)
}
```

For interactive programs, `tokio::io::split(master)` yields independent
reader and writer halves. Dropping both halves releases the host endpoint.
Process setup, waiting, resizing and dropping a running child remain synchronous.
Use a blocking task for operations that may wait for an unresponsive process.

## Unix command with input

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

## Unix terminal controls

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

`cargo bench --bench pty` measures live terminal creation and shell startup.
On Unix it also measures resize, request/reply latency and bulk reads. See
[the benchmark notes](BENCHMARKS.md) for methodology and sample results.

## License

Available under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE) at your
option. See [Contributing](CONTRIBUTING.md) for development checks.
