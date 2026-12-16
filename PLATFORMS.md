# Running a terminal session

[First command](README.md#run-your-first-command) · [Tokio](README.md#optional-tokio-io) · [Stress tests](BENCHMARKS.md#concurrent-lifecycle-stress)

## Start a command

`lipan_pty::Command` reexports `std::process::Command` on Unix. On Windows,
use the shared builder methods for arguments, the working directory and
the environment. The command inherits the parent environment by default.
Windows resolves bare names using the child PATH. Use an absolute path
to a native executable when clearing PATH. Argument quoting follows the
Windows C runtime rules. A shell such as `cmd.exe` also parses its script.

On Unix, the child starts a new session with a controlling terminal
and all three standard streams connected to the slave. Linux opens both
endpoints close-on-exec and requests the slave directly from the master.
Older kernels can fall back to opening its device path. Other Unix systems
use `openpty` and then set close-on-exec on each endpoint. Set close-on-exec
on sensitive host descriptors when creating them, especially in applications
that spawn from multiple threads.

On Windows, the child enters its private job during process creation and
receives console streams even when the parent runs under SSH or a redirected
service. ConPTY starts at the origin without a cursor inheritance handshake.

## Transfer bytes and resize

Keep one reader per terminal. Clone a blocking master with `try_clone()`
to write input on another thread. Unix clones share terminal settings and
file status flags. The master implements `Read`, `Write`, `AsFd` and
`AsRawFd` on Unix. A Windows clone shares the two host pipes.

The asynchronous Unix master uses descriptor readiness. The Windows host
uses overlapped local named pipes and keeps ConPTY's endpoints synchronous.
Both transports work without a polling timer or blocking read worker.

Pass columns first and rows second to `PtySize::new`. Pixel dimensions
describe the entire window. Set them to zero when unknown. Windows applies
the cell dimensions and retains the pixel dimensions as metadata.

## Observe output and exit separately

A successful `wait()` tells you the direct child exited. Continue reading
for buffered output. A zero-byte read on a nonempty buffer indicates EOF.
Drain concurrently when writing bulk input or waiting for the child.

- On Linux, a PTY hangup becomes EOF. Descendants that inherited the slave
  can keep the terminal open after the direct child exits.
- On Windows, a dedicated waiter closes ConPTY on process exit while the
  caller drains the final output.

## Request shutdown

Obtain `child.killer()` before moving the child to a waiting thread. On
Unix, `hangup()` requests SIGHUP, which a program may ignore. `kill()` sends
SIGKILL to the direct child. The handle can be cloned and becomes inert
after reaping. Use `kill_group()` before reaping the leader to include
members of its original process group. Programs that create another
group or session can escape that scope.

`Child::try_wait` and `Child::wait` return standard process exit statuses.
Leave reaping to the child owner. Reaping separately or configuring
the host to discard child exit statuses interferes with ownership.
Dropping a Unix owner kills and synchronously reaps a running direct child.
On Windows, dropping the owner terminates its job.
