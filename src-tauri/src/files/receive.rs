//! Saving a file that arrives from the other computer.
//!
//! Bytes go into `<name>.part` next to where the file will end up; only a complete
//! file gets its real name, never over an existing file (`name (2).ext` instead).
//! An unfinished one is deleted.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

/// Names tried before giving up: `name`, `name (2)` … `name (999)`.
const MAX_NAME_TRIES: u32 = 999;
/// File names are shortened to this many characters (the folder path adds to it).
const MAX_SAVED_NAME_CHARS: usize = 150;
/// Written to disk in pieces this big.
const WRITE_BUFFER: usize = 1024 * 1024;
const PART_SUFFIX: &str = ".part";

/// Device names Windows reserves in every folder, with any extension.
const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// A file name safe to create here: no folders, no characters Windows or macOS refuse,
/// no reserved device names, not too long.
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = last
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches(['.', ' ']);
    let mut name = if trimmed.is_empty() || trimmed.chars().all(|c| c == '.') {
        "file".to_string()
    } else {
        trimmed.to_string()
    };
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem)) {
        name.insert(0, '_');
    }
    shorten(&name, MAX_SAVED_NAME_CHARS)
}

/// Cuts the part before the extension so the whole name fits.
fn shorten(name: &str, max: usize) -> String {
    if name.chars().count() <= max {
        return name.to_string();
    }
    let (stem, ext) = split_ext(name);
    let ext_chars = ext.chars().count();
    if ext_chars + 1 >= max {
        return name.chars().take(max).collect();
    }
    let stem: String = stem.chars().take(max - ext_chars).collect();
    format!("{}{ext}", stem.trim_end())
}

/// `("report", ".pdf")`; a leading dot is part of the stem (`.bashrc`).
fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

/// `name`, then `name (2).ext`, `name (3).ext` …
fn numbered(name: &str, n: u32) -> String {
    if n == 1 {
        return name.to_string();
    }
    let (stem, ext) = split_ext(name);
    format!("{stem} ({n}){ext}")
}

/// One file being received.
#[derive(Debug)]
pub struct Receiving {
    file: Option<BufWriter<File>>,
    part: PathBuf,
    dir: PathBuf,
    name: String,
    size: u64,
    written: u64,
}

impl Receiving {
    /// Starts `<name>.part` in `dir` (created if needed).
    pub fn create(dir: &Path, name: &str, size: u64) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let name = safe_name(name);
        for n in 1..=MAX_NAME_TRIES {
            let part = dir.join(format!("{}{PART_SUFFIX}", numbered(&name, n)));
            match OpenOptions::new().write(true).create_new(true).open(&part) {
                Ok(file) => {
                    return Ok(Self {
                        file: Some(BufWriter::with_capacity(WRITE_BUFFER, file)),
                        part,
                        dir: dir.to_path_buf(),
                        name,
                        size,
                        written: 0,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "too many files with this name",
        ))
    }

    /// The name the file will be saved under (before numbering).
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn written(&self) -> u64 {
        self.written
    }

    /// Appends bytes; more than announced is an error.
    pub fn write(&mut self, data: &[u8]) -> io::Result<()> {
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("the file is closed"))?;
        if self.written + data.len() as u64 > self.size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "more data than announced",
            ));
        }
        file.write_all(data)?;
        self.written += data.len() as u64;
        Ok(())
    }

    /// Completes the file and gives it its name; returns where it was saved.
    pub fn finish(mut self) -> io::Result<PathBuf> {
        if self.written != self.size {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the file arrived incomplete",
            ));
        }
        let file = self
            .file
            .take()
            .ok_or_else(|| io::Error::other("the file is closed"))?;
        let file = file.into_inner().map_err(|e| e.into_error())?;
        file.sync_all()?;
        drop(file);
        let target = self.claim_name()?;
        super::mark::downloaded(&target);
        Ok(target)
    }

    /// Moves the `.part` file to the first free name. A hard link fails instead of
    /// replacing an existing file; file systems without links fall back to a rename
    /// of a name that does not exist.
    fn claim_name(&mut self) -> io::Result<PathBuf> {
        for n in 1..=MAX_NAME_TRIES {
            let target = self.dir.join(numbered(&self.name, n));
            match fs::hard_link(&self.part, &target) {
                Ok(()) => {
                    let _ = fs::remove_file(&self.part);
                    self.part = PathBuf::new();
                    return Ok(target);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(_) if !target.exists() => {
                    fs::rename(&self.part, &target)?;
                    self.part = PathBuf::new();
                    return Ok(target);
                }
                Err(_) => continue,
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "too many files with this name",
        ))
    }
}

impl Drop for Receiving {
    /// An unfinished file is not kept.
    fn drop(&mut self) {
        self.file = None;
        if !self.part.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe() {
        assert_eq!(safe_name("report.pdf"), "report.pdf");
        assert_eq!(safe_name("..\\..\\Windows\\evil.exe"), "evil.exe");
        assert_eq!(safe_name("/etc/passwd"), "passwd");
        assert_eq!(
            safe_name("a<b>c:d\"e|f?g*h\u{1}.txt"),
            "a_b_c_d_e_f_g_h_.txt"
        );
        assert_eq!(safe_name("name. . "), "name");
        assert_eq!(safe_name(".."), "file");
        assert_eq!(safe_name(""), "file");
        assert_eq!(safe_name("con.txt"), "_con.txt");
        assert_eq!(safe_name("LPT1"), "_LPT1");
        assert_eq!(safe_name("console.txt"), "console.txt");
        assert_eq!(safe_name(".bashrc"), ".bashrc");
        let long = format!("{}.docx", "я".repeat(300));
        let short = safe_name(&long);
        assert_eq!(short.chars().count(), MAX_SAVED_NAME_CHARS);
        assert!(short.ends_with(".docx"));
    }

    #[test]
    fn numbers_names() {
        assert_eq!(numbered("a.txt", 1), "a.txt");
        assert_eq!(numbered("a.txt", 2), "a (2).txt");
        assert_eq!(numbered("archive", 3), "archive (3)");
        assert_eq!(numbered(".env", 2), ".env (2)");
    }

    #[test]
    fn saves_without_replacing() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), b"old").unwrap();

        let mut r = Receiving::create(dir.path(), "a.txt", 5).unwrap();
        r.write(b"he").unwrap();
        r.write(b"llo").unwrap();
        assert!(r.write(b"!").is_err());
        let saved = r.finish().unwrap();
        assert_eq!(saved, dir.path().join("a (2).txt"));
        assert_eq!(fs::read(&saved).unwrap(), b"hello");
        assert_eq!(fs::read(dir.path().join("a.txt")).unwrap(), b"old");
        assert!(!dir.path().join("a (2).txt.part").exists());
        assert!(!dir.path().join("a.txt.part").exists());
    }

    #[test]
    fn drops_unfinished_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = Receiving::create(dir.path(), "b.bin", 4).unwrap();
        r.write(b"ab").unwrap();
        let part = dir.path().join("b.bin.part");
        assert!(part.exists());
        drop(r);
        assert!(!part.exists());

        let mut r = Receiving::create(dir.path(), "c.bin", 4).unwrap();
        r.write(b"ab").unwrap();
        assert!(r.finish().is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn two_at_once_get_two_names() {
        let dir = tempfile::tempdir().unwrap();
        let mut first = Receiving::create(dir.path(), "x.txt", 1).unwrap();
        let mut second = Receiving::create(dir.path(), "x.txt", 1).unwrap();
        first.write(b"1").unwrap();
        second.write(b"2").unwrap();
        let b = second.finish().unwrap();
        let a = first.finish().unwrap();
        assert_ne!(a, b);
        assert_eq!(fs::read(a).unwrap().len() + fs::read(b).unwrap().len(), 2);
    }
}
