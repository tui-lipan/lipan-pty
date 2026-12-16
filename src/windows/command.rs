use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};

/// Windows child configuration. Uses the same program, argument, directory
/// and environment conventions as [std::process::Command]. Only native binaries
/// are resolved. To run a shell command, invoke a shell explicitly.
#[derive(Debug)]
pub struct Command {
    program: OsString,
    args: Vec<OsString>,
    dir: Option<PathBuf>,
    clear: bool,
    env: BTreeMap<Name, Option<OsString>>,
}

// Windows environment keys are sorted case-insensitively by UTF-16 code
// units. Preserve the original spelling, including unpaired surrogates.
#[derive(Debug, Eq)]
struct Name(OsString, Vec<u16>);
impl Name {
    fn new(name: &OsStr) -> Self {
        Self(name.into(), name.encode_wide().collect())
    }
}
impl PartialEq for Name {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl PartialOrd for Name {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Name {
    fn cmp(&self, other: &Self) -> Ordering {
        let (a, b) = (&self.1, &other.1);
        if a.is_empty() || b.is_empty() || a.len().max(b.len()) > i32::MAX as usize {
            return a.len().cmp(&b.len()).then_with(|| a.cmp(b));
        }
        // SAFETY: Each argument is a counted UTF-16 slice of the given length.
        let result = unsafe {
            CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1)
        };
        if result == 0 {
            a.cmp(b)
        } else {
            result.cmp(&CSTR_EQUAL)
        }
    }
}

impl Command {
    /// Start a command using a program name or path.
    pub fn new(program: impl AsRef<OsStr>) -> Self {
        Self {
            program: program.as_ref().to_owned(),
            args: vec![],
            dir: None,
            clear: false,
            env: BTreeMap::new(),
        }
    }

    /// Add a single literal argument, quoted using Windows C runtime rules.
    pub fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Self {
        self.args.push(arg.as_ref().to_owned());
        self
    }

    /// Add multiple arguments.
    pub fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        for arg in args {
            self.arg(arg);
        }
        self
    }

    /// Set a variable for the child.
    pub fn env(&mut self, name: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> &mut Self {
        self.env
            .insert(Name::new(name.as_ref()), Some(value.as_ref().to_owned()));
        self
    }

    /// Remove an inherited variable.
    pub fn env_remove(&mut self, name: impl AsRef<OsStr>) -> &mut Self {
        self.env.insert(Name::new(name.as_ref()), None);
        self
    }

    /// Clear all inherited and explicitly set environment variables.
    pub fn env_clear(&mut self) -> &mut Self {
        self.env.clear();
        self.clear = true;
        self
    }

    /// Iterate over explicitly set and removed variables.
    pub fn get_envs(&self) -> impl Iterator<Item = (&OsStr, Option<&OsStr>)> {
        self.env
            .iter()
            .map(|(k, v)| (k.0.as_os_str(), v.as_deref()))
    }

    /// Set the working directory for the child.
    pub fn current_dir(&mut self, path: impl AsRef<Path>) -> &mut Self {
        self.dir = Some(path.as_ref().to_owned());
        self
    }

    pub(super) fn prepare(self) -> io::Result<Prepared> {
        let mut env = BTreeMap::new();
        if !self.clear {
            for (key, value) in std::env::vars_os() {
                env.insert(Name::new(&key), value);
            }
        }
        for (k, v) in self.env {
            if k.1.is_empty() || k.1.contains(&61) || k.1.contains(&0) {
                return Err(invalid("invalid Windows environment variable name"));
            }
            if let Some(value) = v {
                env.insert(k, value);
            } else {
                env.remove(&k);
            }
        }
        let path = env.get(&Name::new(OsStr::new("PATH")));
        let executable = resolve(&self.program, path)?;
        let mut block = Vec::new();
        for (key, value) in env {
            block.extend(key.1);
            block.push(61);
            block.extend(value.encode_wide());
            if value.encode_wide().any(|c| c == 0) {
                return Err(invalid("NUL in environment value"));
            }
            block.push(0);
        }
        if block.is_empty() {
            block.push(0);
        }
        block.push(0);
        let mut line = Vec::new();
        quote(&mut line, &self.program)?;
        for arg in self.args {
            line.push(32);
            quote(&mut line, &arg)?;
        }
        line.push(0);
        let directory = self.dir.map(|p| wide(p.as_os_str())).transpose()?;
        Ok(Prepared {
            application: wide(executable.as_os_str())?,
            line,
            block,
            directory,
        })
    }
}

pub(super) struct Prepared {
    pub application: Vec<u16>,
    pub line: Vec<u16>,
    pub block: Vec<u16>,
    pub directory: Option<Vec<u16>>,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn wide(text: &OsStr) -> io::Result<Vec<u16>> {
    let mut value: Vec<_> = text.encode_wide().collect();
    if value.contains(&0) {
        return Err(invalid("NUL in Windows command"));
    }
    value.push(0);
    Ok(value)
}

fn resolve(program: &OsStr, path: Option<&OsString>) -> io::Result<PathBuf> {
    if program.is_empty() || program.encode_wide().any(|v| matches!(v, 0 | 34)) {
        return Err(invalid("expected a program name without quotes"));
    }
    let mut exe = PathBuf::from(program);
    if exe.extension().is_none() {
        exe.set_extension("exe");
    }
    if !exe
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("com"))
    {
        return Err(invalid(
            "launch a native executable, or run the shell explicitly",
        ));
    }
    if exe.components().count() > 1 {
        return std::path::absolute(exe);
    }
    // Avoid CreateProcessW's implicit current-directory search. Explicit
    // PATH entries and relative executable paths still work.
    if let Some(path) = path {
        for dir in std::env::split_paths(path).filter(|p| !p.as_os_str().is_empty()) {
            let full = dir.join(&exe);
            if full.is_file() {
                return std::path::absolute(full);
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "program not found on PATH",
    ))
}

fn quote(out: &mut Vec<u16>, value: &OsStr) -> io::Result<()> {
    // The CRT halves backslashes before a quote. Double them only there,
    // including the closing quote when the argument ends with a backslash.
    let quoted = value.is_empty() || value.encode_wide().any(|c| matches!(c, 9 | 32));
    if quoted {
        out.push(34);
    }
    let mut backslashes = 0;
    for c in value.encode_wide() {
        if c == 0 {
            return Err(invalid("NUL in argument"));
        }
        if c == 34 {
            out.extend(std::iter::repeat_n(92, backslashes + 1));
        }
        out.push(c);
        if c == 92 {
            backslashes += 1;
        } else {
            backslashes = 0;
        }
    }
    if quoted {
        out.extend(std::iter::repeat_n(92, backslashes));
        out.push(34);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quoting_protects_embedded_quotes_and_trailing_backslashes() {
        let mut buf = Vec::new();
        quote(&mut buf, OsStr::new("one \"two\" \\")).unwrap();
        assert_eq!(String::from_utf16(&buf).unwrap(), r#""one \"two\" \\""#);
    }
}
