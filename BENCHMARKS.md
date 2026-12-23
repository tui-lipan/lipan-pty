# Measuring terminal transport

Read the [Linux comparison](#sample-linux-run) for median startup, resize,
round-trip and throughput figures. The [Windows measurements](#windows-workloads)
use ConPTY and a different shell. For p95 figures with up to 256 sessions
see [concurrent session latency](#concurrent-session-latency). For
descriptor or handle growth across many sessions, see
[concurrent lifecycle stress](#concurrent-lifecycle-stress).

## Run the local benchmark

Run `cargo bench --bench pty` on an idle host. Each line is a
median of 11 batches after warmup. No interactive terminal is required.
The benchmark launches local programs and checks their output and status.

## Unix workloads

| Operation | Work in each batch |
|---|---|
| Pair creation | Open and drop 100 independent 80 × 24 terminal pairs |
| Resize | Alternate 81 and 82 columns 1,000 times on one open terminal |
| Shell launch | Open, spawn `/bin/sh -c 'exit 0'`, wait and release, 20 times |
| Round trip | Disable echo, wait for readiness, then send 256 `ping` lines and read each four-byte reply |
| Bulk read | Drain 2 MiB of zeros from `dd` in 16 KiB buffers and check the total |

## Reproduce the portable-pty comparison

The [independent comparison package](benchmarks/Cargo.toml) uses this
checkout of lipan-pty and portable-pty 0.9.0. It has a separate lockfile
and is excluded from the published library. On Unix with `/bin/sh`,
`stty` and `dd` available, run from the repository root

```sh
cargo build --locked --release --manifest-path benchmarks/Cargo.toml
cargo run --locked --release --manifest-path benchmarks/Cargo.toml
```

For the Linux sample below, the second command was replaced by
`taskset -c 0,1 benchmarks/target/release/pty-comparison`. Adjust the
CPU list if your process runs on a restricted set of CPUs.

Both adapters execute the [same five workloads](benchmarks/src/unix.rs).
The portable adapter constructs its PTY system once. Shell timing includes
command construction, terminal creation, spawn, wait and release. Both
adapters release the parent's slave immediately after spawning. The
request/reply loop starts after the same readiness marker. The bulk timer
starts after spawning and ends at output EOF. The binary checks window
sizes, every reply, total bytes drained and exit statuses.

Each row reports the median of seven runs per implementation. The harness
alternates which implementation runs first. Each run discards one warmup
batch and takes the median of eleven timed batches.

### Sample Linux run

Linux x86-64 on an Intel Core Ultra 5 338H, Rust 1.96.1, release profile,
CPU affinity 0–1. Lower timings are better. Higher throughput is better.

| Operation | portable-pty 0.9.0 | lipan-pty 0.2.0 |
|---|---:|---:|
| Pair creation and release | 12.08 µs | 10.22 µs |
| Resize | 131.56 ns | 133.69 ns |
| Shell launch and wait | 874.89 µs | 747.39 µs |
| Round trip | 9.31 µs | 8.73 µs |
| Bulk read | 518.74 MiB/s | 518.56 MiB/s |

Pair creation and shell startup showed the clearest difference. Scheduling,
the shell, environment size, terminal line discipline and kernel version
can affect the results. Treat the small differences in resize, interactive
latency and throughput as machine-specific.

## Windows workloads

On Windows the same command times pseudoconsole creation and release,
then a complete `cmd.exe /d /c echo hello` session including output drain
and status verification. Each batch contains five independent sessions.
On native Windows x86-64 with Rust 1.97.1 MSVC, creation and release
took 7.00 ms per pair and the complete session took 32.27 ms. Windows
shell startup and console teardown are distinct workloads from the
Unix shell benchmark. Compare results on the same host and OS.

## Concurrent session latency

Run on an idle Linux or macOS host. The arguments are session counts from
1 to 512. Without them the benchmark uses 1, 8 and 64.

```sh
cargo bench --bench latency -- 1 8 64 256
```

Each session has its own thread. A barrier starts every phase in all sessions
at once, so the figures describe bursts, such as restoring a workspace or
closing every terminal. The [session program](benches/latency.rs) is the
benchmark binary itself, which avoids differences between shells.

| Operation | Timed work |
|---|---|
| Open and spawn | `open` and `Slave::spawn` until both return |
| Open to first output | The same start until the program's first bytes arrive |
| Resize call | One `Master::resize` |
| Resize to child output | The same start until the program receives SIGWINCH, reads the new size and its reply arrives |
| Exit on request | Send a line, read to end of output, wait and close the master |
| Kill and reap | `kill_group`, wait and close the master |

Every level runs at least 4,096 sessions after two warmup rounds. Half exit
on request and half are killed. The output lists the sample count, median,
nearest-rank p95 and maximum. The benchmark checks each reported size and
exit status. After every round it fails if the process still has a child or
its descriptor count differs from the count after warmup.

### Sample concurrent Linux run

Linux 7.3.6 x86-64 on an AMD Ryzen 7 9700X with 16 logical CPUs, Rust 1.96.1,
lipan-pty 0.2.1, no CPU affinity. Each cell shows median / p95 in
microseconds, taking the middle value of three runs for each. Every run has
4,096 samples per cell, or 2,048 for the two shutdown rows.

| Operation | 1 session | 8 sessions | 64 sessions | 256 sessions |
|---|---:|---:|---:|---:|
| Open and spawn | 116 / 137 | 432 / 625 | 4,629 / 8,298 | 39,593 / 73,881 |
| Open to first output | 254 / 283 | 565 / 761 | 4,732 / 8,412 | 39,645 / 73,882 |
| Resize call | 0.67 / 1.15 | 1.24 / 2.12 | 1.61 / 14.3 | 1.80 / 42.7 |
| Resize to child output | 7.71 / 9.16 | 10.2 / 15.9 | 15.1 / 46.0 | 16.9 / 114 |
| Exit on request | 40.2 / 50.2 | 71.3 / 99.8 | 250 / 454 | 837 / 1,585 |
| Kill and reap | 34.0 / 41.9 | 58.9 / 86.3 | 191 / 358 | 683 / 1,626 |

All 49,152 measured children were reaped. The process had five open
descriptors before and after every level.

Startup dominates the tail. The timer starts when each worker calls `open`,
so it excludes time waiting to launch. A [follow-up Linux measurement](https://github.com/tui-lipan/lipan-pty/issues/2#issuecomment-8001676465)
timed the whole batch as well. With 16 shells launched in sequence and
read independently, p95 time to the last shell's first output was 10.2 ms.
At 256 simultaneous launches, most of the delay occurred before the child
began terminal setup. A Unix socket control showed a similar delay.

At 256 sessions, p95 varied between runs from 10.2 to 49.8 µs for the resize
call, 46.8 to 125 µs for resize to child output, and 1,268 to 2,079 µs for
kill and reap. Treat those cells as approximate. Samples within a round share
the same burst and are not independent.

These figures cover Linux only. The benchmark compiles for macOS but has no
measurements there. It does not support Windows, where ConPTY latency under
concurrent load remains unmeasured. The sessions are otherwise idle, so
the results do not cover resizing or closing terminals during heavy output.

## Concurrent lifecycle stress

`scripts/check` also runs a separate stress binary. It launches four batches
of eight simultaneous interactive shells, resizes each terminal, sends input,
checks final output and exit status, then compares local descriptor or handle
counts to the baseline after warmup. Windows permits a short grace period for
ConPTY's closing thread. Increase the count only on a host with sufficient
memory, process limits and open file limits.

```sh
LIPAN_PTY_CONCURRENCY=256 cargo test --release --test stress -- --ignored --nocapture
```

A Linux x86-64 run used 256 simultaneous sessions in each of four rounds
and returned to four open descriptors each time. A Windows x86-64 MSVC
run used eight simultaneous sessions in each round and returned to 84
handles each time. The baseline depends on the test process and host.
These tests detect resource growth between rounds. They do not measure
throughput or peak process memory.
