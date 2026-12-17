//! Saving received files.

use crate::endpoint::{cut, is_unsafe_char};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

/// Where received files go. The Android app has its own, for the shared Downloads folder.
pub trait Storage: Send + Sync {
    /// None if unknown.
    fn free_space(&self) -> Option<u64>;
    /// `name` is already clean.
    fn create(&self, name: &str, mime: &str) -> io::Result<Box<dyn Sink>>;
}

/// One file being received. Dropped without `finish`, it must leave nothing behind.
pub trait Sink: Write + Send {
    /// Puts the complete file in place and says where: a path, or a content address on Android.
    fn finish(self: Box<Self>) -> io::Result<String>;
}

/// A file name from another device, made safe: no folders, no tricks.
pub fn clean_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let s: String = last
        .chars()
        .filter(|c| !is_unsafe_char(*c))
        .map(|c| if matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .collect();
    // A leading dot hides a file; Windows drops trailing dots and spaces.
    let s = s.trim_start_matches(['.', ' ']).trim_end_matches(['.', ' ']);
    let (stem, ext) = split_ext(s);
    let ext = cut(ext, 32);
    let mut stem = cut(stem, 180).trim_end().to_string();
    if stem.is_empty() {
        stem = "file".into();
    }
    // Names that Windows keeps for devices, with or without an extension.
    let base = stem.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let numbered = |p: &str| base.strip_prefix(p).is_some_and(|r| r.len() == 1 && r.bytes().all(|b| b.is_ascii_digit()));
    if matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT") {
        stem.insert(0, '_');
    }
    stem + ext
}

/// "a.tar.gz" → ("a.tar", ".gz")
fn split_ext(s: &str) -> (&str, &str) {
    match s.rfind('.') {
        Some(i) if i > 0 => s.split_at(i),
        _ => (s, ""),
    }
}

/// Saves into an ordinary folder (Mac and Windows).
pub struct Folder {
    dir: PathBuf,
}

impl Folder {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }
}

impl Storage for Folder {
    fn free_space(&self) -> Option<u64> {
        fs4::available_space(&self.dir).ok()
    }

    fn create(&self, name: &str, _mime: &str) -> io::Result<Box<dyn Sink>> {
        // Written under a temporary name, so an unfinished file never looks finished.
        let (part, file) = numbered(&self.dir, &format!("{name}.part"))?;
        Ok(Box::new(FolderSink { dir: self.dir.clone(), name: name.into(), part: Some(part), file: Some(file) }))
    }
}

/// Creates `name`, or "name (1)" and so on if it is taken. Never opens an existing file.
fn numbered(dir: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    let (stem, ext) = split_ext(name);
    for n in 0..10_000 {
        let path = dir.join(if n == 0 { name.to_string() } else { format!("{stem} ({n}){ext}") });
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => return Ok((path, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

struct FolderSink {
    dir: PathBuf,
    name: String,
    part: Option<PathBuf>,
    file: Option<File>,
}

impl Write for FolderSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file.as_mut().ok_or(io::ErrorKind::NotConnected)?.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().ok_or(io::ErrorKind::NotConnected)?.flush()
    }
}

impl Sink for FolderSink {
    fn finish(mut self: Box<Self>) -> io::Result<String> {
        drop(self.file.take());
        let part = self.part.clone().ok_or(io::ErrorKind::NotConnected)?;
        // Claims the final name with an empty file, then replaces that file with the real one.
        let (path, claim) = numbered(&self.dir, &self.name)?;
        drop(claim);
        if let Err(e) = fs::rename(&part, &path) {
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        self.part = None;
        mark_downloaded(&path);
        Ok(path.to_string_lossy().into_owned())
    }
}

impl Drop for FolderSink {
    fn drop(&mut self) {
        drop(self.file.take());
        if let Some(p) = self.part.take() {
            let _ = fs::remove_file(p);
        }
    }
}

/// Makes Windows warn before running it, as for a browser download. macOS does this by itself for
/// sandboxed apps.
fn mark_downloaded(path: &Path) {
    #[cfg(windows)]
    {
        let mut p = path.as_os_str().to_owned();
        p.push(":Zone.Identifier");
        let _ = fs::write(p, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    #[cfg(not(windows))]
    let _ = path;
}
