#![cfg(feature = "tokio")]
use lipan_pty::{Command, PtySize, open_async};
use std::io;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn echo_fixture() {
    if std::env::var_os("LIPAN_PTY_ECHO_FIXTURE").is_none() {
        return;
    }
    let mut line = String::new();
    io::stdin().read_line(&mut line).unwrap();
    println!("ack:{}", line.trim_end());
}

#[test]
fn asynchronous_roundtrip_and_eof() -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(30), async {
            let (master, slave) = open_async(PtySize::new(80, 24)).await?;
            let mut command = Command::new(std::env::current_exe()?);
            command
                .args(["--exact", "echo_fixture", "--nocapture"])
                .env("LIPAN_PTY_ECHO_FIXTURE", "1");
            let mut child = slave.spawn(command)?;
            master.resize(PtySize::new(94, 35))?;
            assert_eq!(master.size()?, PtySize::new(94, 35));
            let (mut reader, mut writer) = tokio::io::split(master);
            let output = tokio::spawn(async move {
                let mut output = String::new();
                reader.read_to_string(&mut output).await?;
                Ok::<_, io::Error>(output)
            });
            writer.write_all(b"async-input\r").await?;
            writer.flush().await?;
            let text = output.await??;
            assert!(text.contains("ack:async-input"), "{text:?}");
            let status = tokio::task::spawn_blocking(move || child.wait()).await??;
            assert!(status.success(), "{status:?}");
            Ok(())
        })
        .await?
    })
}
