use std::hint::black_box;
use std::io::{Read, Write};
use std::time::Instant;

use lipan_pty as lipan;
use portable_pty as portable;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

// Static dispatch keeps the shared workloads identical without adding an
// extra layer of virtual calls to the timing loop.
trait Backend {
    type Master;
    type Slave;
    type Child;
    type Reader: Read;
    type Writer: Write;

    fn open(&self) -> Result<(Self::Master, Self::Slave)>;
    fn resize(master: &Self::Master, cols: u16) -> Result<()>;
    fn columns(master: &Self::Master) -> Result<u16>;
    fn spawn(slave: Self::Slave, script: &str) -> Result<Self::Child>;
    fn reader(master: &Self::Master) -> Result<Self::Reader>;
    fn writer(master: &Self::Master) -> Result<Self::Writer>;
    fn wait(child: Self::Child) -> Result<()>;
}

struct Lipan;

impl Backend for Lipan {
    type Master = lipan::Master;
    type Slave = lipan::Slave;
    type Child = lipan::Child;
    type Reader = lipan::Master;
    type Writer = lipan::Master;

    fn open(&self) -> Result<(Self::Master, Self::Slave)> {
        Ok(lipan::open(lipan::PtySize::new(80, 24))?)
    }
    fn resize(master: &Self::Master, cols: u16) -> Result<()> {
        Ok(master.resize(lipan::PtySize::new(cols, 24))?)
    }
    fn columns(master: &Self::Master) -> Result<u16> {
        Ok(master.size()?.cols)
    }
    fn spawn(slave: Self::Slave, script: &str) -> Result<Self::Child> {
        let mut cmd = lipan::Command::new("/bin/sh");
        cmd.args(["-c", script]);
        Ok(slave.spawn(cmd)?)
    }
    fn reader(master: &Self::Master) -> Result<Self::Reader> {
        Ok(master.try_clone()?)
    }
    fn writer(master: &Self::Master) -> Result<Self::Writer> {
        Ok(master.try_clone()?)
    }
    fn wait(mut child: Self::Child) -> Result<()> {
        assert!(child.wait()?.success());
        Ok(())
    }
}

struct Portable(Box<dyn portable::PtySystem + Send>);

impl Backend for Portable {
    type Master = Box<dyn portable::MasterPty + Send>;
    type Slave = Box<dyn portable::SlavePty + Send>;
    type Child = Box<dyn portable::Child + Send + Sync>;
    type Reader = Box<dyn Read + Send>;
    type Writer = Box<dyn Write + Send>;

    fn open(&self) -> Result<(Self::Master, Self::Slave)> {
        let pair = self.0.openpty(portable::PtySize::default())?;
        Ok((pair.master, pair.slave))
    }
    fn resize(master: &Self::Master, cols: u16) -> Result<()> {
        Ok(master.resize(portable::PtySize {
            cols,
            ..Default::default()
        })?)
    }
    fn columns(master: &Self::Master) -> Result<u16> {
        Ok(master.get_size()?.cols)
    }
    fn spawn(slave: Self::Slave, script: &str) -> Result<Self::Child> {
        let mut cmd = portable::CommandBuilder::new("/bin/sh");
        cmd.args(["-c", script]);
        let child = slave.spawn_command(cmd)?;
        drop(slave);
        Ok(child)
    }
    fn reader(master: &Self::Master) -> Result<Self::Reader> {
        Ok(master.try_clone_reader()?)
    }
    fn writer(master: &Self::Master) -> Result<Self::Writer> {
        Ok(master.take_writer()?)
    }
    fn wait(mut child: Self::Child) -> Result<()> {
        assert!(child.wait()?.success());
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Work {
    Open,
    Resize,
    Spawn,
    Ping,
    Drain,
}

fn measure<B: Backend>(backend: &B, work: Work) -> Result<f64> {
    match work {
        Work::Open => {
            let start = Instant::now();
            for _ in 0..100 {
                black_box(backend.open()?);
            }
            Ok(start.elapsed().as_secs_f64() * 1e6 / 100.0)
        }
        Work::Resize => {
            let (master, _slave) = backend.open()?;
            assert_eq!(B::columns(&master)?, 80);
            let start = Instant::now();
            for i in 0..1000 {
                B::resize(&master, 81 + i % 2)?;
            }
            let ns = start.elapsed().as_nanos() as f64 / 1000.0;
            assert_eq!(B::columns(&master)?, 82);
            Ok(ns)
        }
        Work::Spawn => {
            let start = Instant::now();
            for _ in 0..20 {
                let (_master, slave) = backend.open()?;
                B::wait(B::spawn(slave, "exit 0")?)?;
            }
            Ok(start.elapsed().as_secs_f64() * 1e6 / 20.0)
        }
        Work::Ping => {
            let (master, slave) = backend.open()?;
            let mut reader = B::reader(&master)?;
            let mut writer = B::writer(&master)?;
            let child = B::spawn(
                slave,
                r#"stty -echo || exit 1
                printf READY
                while IFS= read -r input; do
                    [ "$input" = ping ] || exit 0
                    printf PONG
                done"#,
            )?;
            let mut ready = [0; 5];
            reader.read_exact(&mut ready)?;
            assert_eq!(&ready, b"READY");
            let mut pong = [0; 4];
            let start = Instant::now();
            for _ in 0..256 {
                writer.write_all(b"ping\n")?;
                reader.read_exact(&mut pong)?;
                assert_eq!(&pong, b"PONG");
            }
            let us = start.elapsed().as_secs_f64() * 1e6 / 256.0;
            writer.write_all(b"done\n")?;
            B::wait(child)?;
            Ok(us)
        }
        Work::Drain => {
            let (master, slave) = backend.open()?;
            let mut reader = B::reader(&master)?;
            let child = B::spawn(slave, "exec dd if=/dev/zero bs=65536 count=32 2>/dev/null")?;
            let mut total = 0;
            let mut buf = [0; 16384];
            let start = Instant::now();
            loop {
                let n = reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                total += n;
            }
            let seconds = start.elapsed().as_secs_f64();
            B::wait(child)?;
            assert_eq!(total, 2 * 1024 * 1024);
            Ok(2.0 / seconds)
        }
    }
}

fn median(mut values: [f64; 7]) -> f64 {
    values.sort_by(f64::total_cmp);
    values[3]
}

fn sample(backend: &impl Backend, work: Work) -> Result<f64> {
    measure(backend, work)?;
    let mut batch = [0.0; 11];
    for result in &mut batch {
        *result = measure(backend, work)?;
    }
    batch.sort_by(f64::total_cmp);
    Ok(batch[5])
}

pub fn run() -> Result<()> {
    let portable = Portable(portable::native_pty_system());
    println!("Workload                   portable-pty  lipan-pty");
    for (name, work) in [
        ("Pair creation (us)", Work::Open),
        ("Resize (ns)", Work::Resize),
        ("Shell launch (us)", Work::Spawn),
        ("Round trip (us)", Work::Ping),
        ("Bulk read (MiB/s)", Work::Drain),
    ] {
        let mut a = [0.0; 7];
        let mut b = [0.0; 7];
        for i in 0..7 {
            if i % 2 == 0 {
                a[i] = sample(&portable, work)?;
                b[i] = sample(&Lipan, work)?;
            } else {
                b[i] = sample(&Lipan, work)?;
                a[i] = sample(&portable, work)?;
            }
        }
        println!("{name:28} {:10.2} {:10.2}", median(a), median(b));
    }
    Ok(())
}
