<h1 align="center">lipan-pty</h1>

<p align="center">
  Run a shell or an interactive program from Rust on Unix and Windows.
</p>

<p align="center">
  <a href="https://crates.io/crates/lipan-pty">crates.io</a>
  ·
  <a href="https://docs.rs/lipan-pty/latest/lipan_pty/">API reference</a>
  ·
  <a href="https://github.com/tui-lipan/lipan-pty/blob/main/README.md#performance">Performance</a>
  ·
  <a href="https://github.com/tui-lipan/lipan-pty/actions/workflows/ci.yml">CI</a>
  ·
  <a href="https://github.com/tui-lipan/lipan-pty/blob/main/README.md#license">MIT or Apache-2.0</a>
</p>

A shell, editor or coding agent can behave differently when its output goes
to a pipe. Give it a pseudoterminal (PTY) and it can show prompts, use color
and respond to resizes just as it would in a terminal window.

Your application reads and writes bytes. lipan-pty creates the terminal,
starts the child and manages its lifetime. If you need a screen of cells,
pass the output to a terminal emulator.

![After the application writes Rust and a newline to the master, the shell replies with Hello, Rust. The terminal may echo the input too.](https://raw.githubusercontent.com/tui-lipan/lipan-pty/a81699f14b9950c4a993166b487fd6f26b0ad672/docs/figures/example.svg)

## Run your first command

Run `cargo add lipan-pty` with Rust 1.96 or later. This example opens an
80-column, 24-row terminal and runs a short command on Unix or Windows.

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
    print!("{output}");
    Ok(())
}
```

The **master** stays in your application. The **slave** connects the child's
input and output to the terminal. **Drain output before waiting for exit.**
A child writing into a full terminal buffer can block until you read from it.

## Performance

Opening a terminal and running a shell were the clearest differences in this
Linux x86-64 comparison. Resize and bulk transfer were close. Each adapter ran
the same five workloads and checked the results.

| Operation | lipan-pty 0.2.0 | portable-pty 0.9.0 |
|---|---:|---:|
| Open and release a terminal | **10.22 µs** | 12.08 µs |
| Start a shell, wait and release | **747.39 µs** | 874.89 µs |
| Send a line and read the reply | 8.73 µs | 9.31 µs |
| Resize a terminal | 133.69 ns | 131.56 ns |
| Read 2 MiB of output | 518.56 MiB/s | 518.74 MiB/s |

![A shell session took 747.39 microseconds with lipan-pty and 874.89 with portable-pty.](https://raw.githubusercontent.com/tui-lipan/lipan-pty/a81699f14b9950c4a993166b487fd6f26b0ad672/docs/figures/performance.svg)

Lower times and higher throughput are better. The
[benchmark guide](https://github.com/tui-lipan/lipan-pty/blob/main/BENCHMARKS.md) includes the alternating run order,
output checks and a separate Windows ConPTY measurement.

## Keep a session interactive

| When you want to… | Use |
|---|---|
| Send input | `master.write_all(bytes)` with `std::io::Write` |
| Read available output | `master.read(&mut buffer)` with `std::io::Read` |
| Read and write on separate threads | `master.try_clone()` and one dedicated reader |
| Resize after a window change | `master.resize(PtySize::new(cols, rows))` |
| Check whether the program exited | `child.try_wait()` |
| Stop the child from another thread | `child.killer()` before moving the child to the waiting thread |

For a long-running program, keep reading while sending input. The output
can contain escape sequences, incomplete UTF-8 characters and arbitrary
bytes. Decode across reads, or forward the bytes unchanged. The first
example uses `read_to_string` because its command prints text and exits.

### Send a line on Unix

Send `Rust` followed by Enter. The shell reads the line and replies with
`Hello, Rust`. The output can also include the terminal's echo of your input.

```rust,ignore-windows
use lipan_pty::{Command, PtySize, open};
use std::io::{self, Read, Write};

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

Unix terminals normally translate newlines. Before spawning, call `slave.set_flow_control(false)?` if the program should receive Ctrl-S
and Ctrl-Q.

## Optional Tokio I/O

The default API is blocking and needs no async runtime. For Tokio, enable
the feature and add the I/O utilities to your application.

```sh
cargo add lipan-pty --features tokio
cargo add tokio --features rt,net,io-util
```

Run `open_async` inside a Tokio runtime with I/O enabled. This helper reads
all bytes from a command that exits on its own. If you used the commands
above, omit the first line of the snippet. Keep it only if your application
defines its own `tokio` feature.

```rust
#[cfg(feature = "tokio")]
async fn capture(command: lipan_pty::Command) -> std::io::Result<Vec<u8>> {
    use lipan_pty::{PtySize, open_async};
    use tokio::io::AsyncReadExt;

    let (mut master, slave) = open_async(PtySize::new(80, 24)).await?;
    let mut child = tokio::task::spawn_blocking(move || slave.spawn(command)).await??;
    let mut output = Vec::new();
    master.read_to_end(&mut output).await?;
    let status = tokio::task::spawn_blocking(move || child.wait()).await??;
    assert!(status.success());
    Ok(output)
}
```

For interactive programs, `tokio::io::split(master)` gives you a reader and
a writer. Dropping both halves releases the host endpoint. Spawning, waiting,
resizing and dropping a running child are synchronous. Move potentially
blocking operations off the runtime's I/O thread.

## Platforms and shutdown

Unix uses `libc`. Windows uses `windows-sys` and requires **Windows 10 version
1809 or later** for ConPTY. Use `Command` to set the program, arguments,
directory and environment. Invoke an executable directly when possible.
A shell interprets its own command syntax, so pass only trusted scripts.

| Action | Unix | Windows |
|---|---|---|
| `child.kill()` | Stop the direct child | Stop the direct child |
| `child.kill_group()` | Signal the original process group while the leader is still owned | Terminate the private job |
| Drop the child owner | Kill and reap the direct child | Terminate its job |
| `master.size()` | Read the current kernel size | Return the last requested size while the session is live |

Dropping a running child can block. On Unix, request group shutdown
before reaping the leader. A program that creates a new group or session
can leave the original group. A descendant
can also hold the slave open after the direct child exits. Observe the
exit status and end of output independently.

## Documentation

- [Unix API](https://docs.rs/lipan-pty/latest/lipan_pty/) and [Windows API](https://docs.rs/lipan-pty/latest/x86_64-pc-windows-msvc/lipan_pty/) show the methods available on each platform.
- [Platform guide](https://github.com/tui-lipan/lipan-pty/blob/main/PLATFORMS.md) covers command lookup, handle ownership, I/O and shutdown.
- [Benchmark guide](https://github.com/tui-lipan/lipan-pty/blob/main/BENCHMARKS.md) includes the comparison with portable-pty, concurrent session latency and lifecycle stress tests.
- [Contributing](https://github.com/tui-lipan/lipan-pty/blob/main/CONTRIBUTING.md) explains how to run real terminal tests.

## License

Use lipan-pty under either the [MIT license](https://github.com/tui-lipan/lipan-pty/blob/main/LICENSE-MIT)
or the [Apache License 2.0](https://github.com/tui-lipan/lipan-pty/blob/main/LICENSE-APACHE).
