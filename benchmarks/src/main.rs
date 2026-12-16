//! A separate package keeps comparison dependencies out of the library.

#[cfg(unix)]
mod unix;

#[cfg(unix)]
fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    unix::run()
}

#[cfg(not(unix))]
fn main() {
    eprintln!("The comparison workloads require Unix, /bin/sh, stty and dd.");
    std::process::exit(2);
}
