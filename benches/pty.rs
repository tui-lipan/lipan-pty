//! Real PTY benchmarks. Run with `cargo bench --bench pty` on an idle host.

use std::io;
fn median(mut sample: impl FnMut() -> io::Result<f64>) -> io::Result<f64> {
    let _warmup = sample()?;
    let mut results = [0.0; 11];
    for result in &mut results {
        *result = sample()?;
    }
    results.sort_by(f64::total_cmp);
    Ok(results[results.len() / 2])
}

#[cfg(unix)]
fn main() -> std::io::Result<()> {
    use lipan_pty::{PtySize, open};
    use std::hint::black_box;
    use std::io::{Read, Write};
    use std::process::Command;
    use std::time::Instant;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    const SIZE: PtySize = PtySize::new(80, 24);
    let us = median(|| {
        let start = Instant::now();
        for _ in 0..100 {
            black_box(open(SIZE)?);
        }
        Ok(start.elapsed().as_secs_f64() * 10_000.0)
    })?;
    println!("Open and close pair     {us:9.2} us");

    let ns = median(|| {
        let (master, _slave) = open(SIZE)?;
        let start = Instant::now();
        for i in 0..1000 {
            master.resize(PtySize::new(81 + i % 2, 24))?;
        }
        Ok(start.elapsed().as_nanos() as f64 / 1000.0)
    })?;
    println!("Resize                  {ns:9.2} ns");

    let us = median(|| {
        let start = Instant::now();
        for _ in 0..20 {
            let (_master, slave) = open(SIZE)?;
            let mut child = slave.spawn(shell("exit 0"))?;
            assert!(child.wait()?.success());
        }
        Ok(start.elapsed().as_secs_f64() * 50_000.0)
    })?;
    println!("Open, spawn, wait       {us:9.2} us");

    let us = median(|| {
        let (mut master, slave) = open(SIZE)?;
        let mut child = slave.spawn(shell(
            r#"stty -echo || exit 1
            printf READY
            while IFS= read -r input; do
                [ "$input" = ping ] || exit 0
                printf PONG
            done"#,
        ))?;
        let mut ready = [0; 5];
        master.read_exact(&mut ready)?;
        assert_eq!(&ready, b"READY");
        let mut pong = [0; 4];
        let start = Instant::now();
        for _ in 0..256 {
            master.write_all(b"ping\n")?;
            master.read_exact(&mut pong)?;
            assert_eq!(&pong, b"PONG");
        }
        let us = start.elapsed().as_secs_f64() * 1e6 / 256.0;
        master.write_all(b"done\n")?;
        assert!(child.wait()?.success());
        Ok(us)
    })?;
    println!("Interactive round trip  {us:9.2} us");

    let rate = median(|| {
        let (mut master, slave) = open(SIZE)?;
        let mut child = slave.spawn(shell("exec dd if=/dev/zero bs=65536 count=32 2>/dev/null"))?;
        let mut total = 0;
        let mut buf = [0u8; 16384];
        let start = Instant::now();
        loop {
            let read = master.read(&mut buf)?;
            if read == 0 {
                break;
            }
            total += read;
        }
        let seconds = start.elapsed().as_secs_f64();
        assert!(child.wait()?.success());
        assert_eq!(total, 2 * 1024 * 1024);
        Ok(2.0 / seconds)
    })?;
    println!("Read 2 MiB              {rate:9.2} MiB/s");
    Ok(())
}

#[cfg(windows)]
fn main() -> io::Result<()> {
    use lipan_pty::{Command, PtySize, open};
    use std::{hint::black_box, io::Read, time::Instant};
    let size = PtySize::new(80, 24);
    let us = median(|| {
        let start = Instant::now();
        for _ in 0..5 {
            black_box(open(size)?);
        }
        Ok(start.elapsed().as_secs_f64() * 1e6 / 5.0)
    })?;
    println!("Create and release ConPTY {us:9.2} us");

    let us = median(|| {
        let start = Instant::now();
        for _ in 0..5 {
            let (mut master, slave) = open(size)?;
            let mut command = Command::new("cmd.exe");
            command.args(["/d", "/c", "echo", "hello"]);
            let mut child = slave.spawn(command)?;
            let mut output = String::new();
            master.read_to_string(&mut output)?;
            assert!(output.contains("hello"));
            assert!(child.wait()?.success());
        }
        Ok(start.elapsed().as_secs_f64() * 1e6 / 5.0)
    })?;
    println!("Open, spawn, drain, wait  {us:9.2} us");
    Ok(())
}
