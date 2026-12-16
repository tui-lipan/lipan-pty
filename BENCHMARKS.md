# Measuring terminal transport

Run `cargo bench --bench pty` on an idle Unix machine. Each line is a
median of 11 batches after warmup. No interactive terminal is required.
The benchmark launches local programs and checks their output and status.

| Operation | Work in each batch |
|---|---|
| Pair creation | Open and drop 100 independent 80 × 24 terminal pairs |
| Resize | Alternate 81 and 82 columns 1,000 times on one open terminal |
| Shell launch | Open, spawn `/bin/sh -c 'exit 0'`, wait and release, 20 times |
| Round trip | Disable echo, wait for readiness, then send 256 `ping` lines and read each four-byte reply |
| Bulk read | Drain 2 MiB of zeros from `dd` in 16 KiB buffers and check the total |

## Sample Linux run

The following measurements used Rust 1.96.1, the release profile, Linux
x86-64 on an Intel Core Ultra 5 338H and CPU affinity 0–1. They report the
median of seven runs of each implementation, alternating which ran first.
The comparison used a separate executable with portable-pty 0.9.0. It ran
the same workloads using `native_pty_system().openpty`, `CommandBuilder`,
`spawn_command`, `try_clone_reader` and `take_writer`. Both versions close
the parent's slave after spawning. The comparison crate is external to
the package and is not required by the benchmark.

| Operation | portable-pty 0.9.0 | lipan-pty 0.1.0 |
|---|---:|---:|
| Pair creation and release | 12.20 µs | 10.50 µs |
| Resize | 131.97 ns | 132.72 ns |
| Shell launch and wait | 865.17 µs | 711.40 µs |
| Round trip | 8.19 µs | 7.84 µs |
| Bulk read | 520.27 MiB/s | 532.79 MiB/s |

Pair creation and shell startup showed the clearest difference. Scheduling,
the shell, environment size, terminal line discipline and kernel version
can affect the results. Treat the small differences in resize, interactive
latency and throughput as machine-specific.
