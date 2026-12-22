# Contributing to lipan-pty

Install Rust 1.96 or later, rustfmt, Clippy and Git. The tests use real
terminal pairs. Run them on Linux, macOS or Windows 10 1809 or later
with access to pseudoterminals. No interactive terminal is required.
Use Git Bash on Windows.

```sh
git config core.hooksPath .githooks
cargo install cargo-deny --locked
scripts/check
```

The check runs formatting, build, Clippy, debug and release tests,
documentation, benchmark compilation, whitespace and dependency checks.
When cargo-deny is unavailable it reports the skipped audit. CI always
runs that audit in a separate job. Run `cargo bench --bench pty` and
`cargo bench --bench latency` for [performance work](BENCHMARKS.md). Use
`cargo package --locked` in a clean checkout to verify a release archive.

Contributions use MIT OR Apache-2.0. Sign off commits with `git commit -s` to
certify the [Developer Certificate of Origin](https://developercertificate.org/).
The local hooks add a missing sign-off using the configured Git identity,
warn about feature or fix commits without user docs, and catch accidental
path overrides in the lockfile.
