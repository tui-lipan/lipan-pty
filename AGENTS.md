# lipan-pty

A standalone Unix PTY and Windows ConPTY library. Keep the shared API usable
through standard Rust I/O types. Isolate OS bindings to libc on Unix and
windows-sys on Windows. The default build must remain independent of async runtimes.
Keep Tokio opt-in and test both [async transports](tests/async.rs) with real child output.

## Working preferences

- Build the finished solution. Scope follows the contract, even for large changes.
- Breaking changes are welcome unless a compatibility promise applies. Remove obsolete paths and include migration steps.
- Improve related code you touch in a separate checkpoint.
- Fix shared defects upstream. Keep PTY-specific policy here.
- Commit each coherent, verified checkpoint with a conventional subject and DCO sign-off.
- Document user-facing changes briefly in the same commit.

These are defaults. If one conflicts with the task, flag it and ask before departing from it.

## Protect the project

- Use local fixtures and fresh terminal pairs. Never signal unrelated PIDs or change the developer's terminal settings. Use rozi for manual terminal work, never tmux.
- Only async-signal-safe operations belong in the child setup hook. Keep allocation, logging and locks out of it.
- Ensure [ConPTY tests](tests/conpty.rs) see real terminal handles even with redirected parent streams. Keep closing a live pseudoconsole independent of draining its output.
- Reaping and signalling a live PID must stay synchronized. Cover failed exec, concurrent exit and drop with real children.
- Preserve unrelated edits and stage explicit paths. Use `cargo package --locked` for local verification. Publishing requires explicit authorization.

## Verify the change

- Identify affected behavior first. Reproduce regressions where practical and extend [session tests](tests/session.rs) for meaningful gaps.
- Check descriptor ownership on Linux and macOS and ConPTY handle lifetime on Windows. CI runs all three systems on the minimum and stable Rust versions.
- Read [stress tests](tests/stress.rs) before changing resource ownership.
- Run `scripts/check` before committing. For one case run `cargo test --locked --test session failed_exec_does_not_leave_an_open_slave`.
- Read [Contributing](CONTRIBUTING.md) for setup and [benchmark notes](BENCHMARKS.md) for performance work.
- Before editing a file, read every `AGENTS.md` between the repository root and that file.
- Update affected instructions, skills and references in the same commit as the change.
- Report which checks ran, what they demonstrated and what remains unverified.
