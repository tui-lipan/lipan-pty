//! Tail latency with concurrent sessions. Run on an idle host with
//! `cargo bench --bench latency` or choose the session counts with
//! `cargo bench --bench latency -- 1 8 64 256`.

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod sessions {
    use lipan_pty::{Command, PtySize, open};
    use std::io::{self, Read, Write};
    use std::mem::MaybeUninit;
    use std::sync::Barrier;
    use std::time::{Duration, Instant};

    /// Sessions measured at each concurrency level.
    const SESSIONS: usize = 4096;
    const SESSION_ARG: &str = "--session";
    const BEFORE: PtySize = PtySize::new(80, 24);
    const AFTER: PtySize = PtySize::new(75, 30);

    fn ensure(ok: bool, message: &str) -> io::Result<()> {
        ok.then_some(()).ok_or_else(|| io::Error::other(message))
    }

    /// The program in every terminal. SIGWINCH stays blocked until sigwait,
    /// so a resize that arrives early is still reported.
    fn session() -> io::Result<()> {
        let mut out = io::stdout();
        // SAFETY: The set is initialized by sigemptyset before use, and all
        // pointers refer to live local storage. This process has one thread.
        let mut set = unsafe {
            let mut set = MaybeUninit::<libc::sigset_t>::uninit();
            libc::sigemptyset(set.as_mut_ptr());
            set.assume_init()
        };
        // SAFETY: As above.
        let rc = unsafe {
            libc::sigaddset(&mut set, libc::SIGWINCH);
            libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut())
        };
        ensure(rc == 0, "sigprocmask failed")?;
        out.write_all(b"READY")?;
        out.flush()?;

        let mut signal = 0;
        let mut size = MaybeUninit::<libc::winsize>::zeroed();
        // SAFETY: Both calls write to live storage. Zeroed winsize is valid.
        let size = unsafe {
            ensure(libc::sigwait(&set, &mut signal) == 0, "sigwait failed")?;
            let rc = libc::ioctl(0, libc::TIOCGWINSZ, size.as_mut_ptr());
            ensure(rc == 0, "TIOCGWINSZ failed")?;
            size.assume_init()
        };
        write!(out, "{:03}x{:03}", size.ws_col, size.ws_row)?;
        out.flush()?;

        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        ensure(line == "exit\n", "unexpected input")
    }

    #[derive(Clone, Copy)]
    enum Shutdown {
        Exit,
        Kill,
    }

    struct Sample {
        spawn: Duration,
        ready: Duration,
        resize: Duration,
        redraw: Duration,
        shutdown: Duration,
    }

    /// Run one session. The barrier starts each phase in all sessions at once.
    fn measure(barrier: &Barrier, shutdown: Shutdown) -> io::Result<Sample> {
        let mut command = Command::new(std::env::current_exe()?);
        command.arg(SESSION_ARG);

        barrier.wait();
        let start = Instant::now();
        let (mut master, slave) = open(BEFORE)?;
        let mut child = slave.spawn(command)?;
        let spawn = start.elapsed();
        let mut output = [0; 5];
        master.read_exact(&mut output)?;
        let ready = start.elapsed();
        ensure(&output == b"READY", "session did not start")?;

        barrier.wait();
        let start = Instant::now();
        master.resize(AFTER)?;
        let resize = start.elapsed();
        let mut output = [0; 7];
        master.read_exact(&mut output)?;
        let redraw = start.elapsed();
        ensure(&output == b"075x030", "session saw the wrong size")?;

        barrier.wait();
        let start = Instant::now();
        let mut rest = Vec::new();
        let expected = match shutdown {
            Shutdown::Exit => {
                master.write_all(b"exit\n")?;
                master.read_to_end(&mut rest)?;
                child.wait()?.success()
            }
            Shutdown::Kill => {
                use std::os::unix::process::ExitStatusExt;
                child.kill_group()?;
                child.wait()?.signal() == Some(libc::SIGKILL)
            }
        };
        drop(child);
        drop(master);
        let shutdown = start.elapsed();
        ensure(expected, "unexpected exit status")?;
        Ok(Sample {
            spawn,
            ready,
            resize,
            redraw,
            shutdown,
        })
    }

    fn round(count: usize, shutdown: Shutdown) -> Vec<Sample> {
        let barrier = Barrier::new(count);
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..count)
                .map(|_| {
                    scope.spawn(|| {
                        measure(&barrier, shutdown).unwrap_or_else(|error| {
                            // The other workers would wait at the barrier forever.
                            eprintln!("Session failed with {count} concurrent: {error}");
                            std::process::exit(1);
                        })
                    })
                })
                .collect();
            workers.into_iter().map(|w| w.join().unwrap()).collect()
        })
    }

    fn descriptors() -> io::Result<usize> {
        let dir = if cfg!(target_os = "linux") {
            "/proc/self/fd"
        } else {
            "/dev/fd"
        };
        Ok(std::fs::read_dir(dir)?.count())
    }

    /// Fail unless every child is reaped and every descriptor is closed.
    fn check_released(baseline: usize) -> io::Result<()> {
        // SAFETY: A null status pointer is allowed. No sessions are active,
        // so this cannot take a status from a live Child.
        let rc = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
        let error = io::Error::last_os_error();
        ensure(
            rc == -1 && error.raw_os_error() == Some(libc::ECHILD),
            "a child was not reaped",
        )?;
        let open = descriptors()?;
        ensure(
            open == baseline,
            &format!("{open} descriptors open, expected {baseline}"),
        )
    }

    /// Nearest-rank percentile of sorted samples.
    fn percentile(sorted: &[Duration], percent: usize) -> f64 {
        let rank = (sorted.len() * percent).div_ceil(100);
        sorted[rank.max(1) - 1].as_secs_f64() * 1e6
    }

    fn report(name: &str, mut samples: Vec<Duration>) {
        samples.sort_unstable();
        println!(
            "  {name:24} {:7} {:11.2} {:11.2} {:11.2}",
            samples.len(),
            percentile(&samples, 50),
            percentile(&samples, 95),
            percentile(&samples, 100),
        );
    }

    fn level(count: usize) -> io::Result<()> {
        round(count, Shutdown::Exit);
        round(count, Shutdown::Kill);
        let baseline = descriptors()?;
        check_released(baseline)?;

        let (mut exits, mut kills) = (Vec::new(), Vec::new());
        let rounds = SESSIONS.div_ceil(2 * count);
        for _ in 0..rounds {
            exits.extend(round(count, Shutdown::Exit));
            check_released(baseline)?;
            kills.extend(round(count, Shutdown::Kill));
            check_released(baseline)?;
        }

        println!("{count} concurrent sessions, {} rounds", rounds * 2);
        println!(
            "  {:24} {:>7} {:>11} {:>11} {:>11}",
            "Operation", "samples", "median us", "p95 us", "max us"
        );
        let all = || exits.iter().chain(&kills);
        report("Open and spawn", all().map(|s| s.spawn).collect());
        report("Open to first output", all().map(|s| s.ready).collect());
        report("Resize call", all().map(|s| s.resize).collect());
        report("Resize to child output", all().map(|s| s.redraw).collect());
        report(
            "Exit on request",
            exits.iter().map(|s| s.shutdown).collect(),
        );
        report("Kill and reap", kills.iter().map(|s| s.shutdown).collect());
        println!(
            "  Released {} children. Descriptors {baseline} before, {} after\n",
            all().count(),
            descriptors()?
        );
        Ok(())
    }

    pub fn run() -> io::Result<()> {
        // cargo bench passes --bench to every benchmark binary.
        let args: Vec<_> = std::env::args()
            .skip(1)
            .filter(|a| a != "--bench")
            .collect();
        if args == [SESSION_ARG] {
            return session();
        }
        let mut counts = Vec::new();
        for arg in &args {
            let count = arg.parse().ok().filter(|n| (1..=512).contains(n));
            counts.push(count.ok_or_else(|| {
                io::Error::other(format!("expected a session count from 1 to 512, got {arg}"))
            })?);
        }
        if counts.is_empty() {
            counts = vec![1, 8, 64];
        }
        counts.into_iter().try_for_each(level)
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn main() -> std::io::Result<()> {
    sessions::run()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn main() {
    eprintln!("The latency benchmark supports Linux and macOS.");
    std::process::exit(2);
}
