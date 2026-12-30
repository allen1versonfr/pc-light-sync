//! Writes what the app says, its errors and its crashes to a file. Keys and codes never go in.
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::Write,
    path::Path,
    sync::Mutex,
};
use windows::Win32::System::SystemInformation::GetLocalTime;

/// The file starts over with its newest half when it gets this big.
const LARGEST: u64 = 2 * 1024 * 1024;

struct Log {
    file: File,
    /// The user's own folder, which carries their name.
    home: Option<String>,
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);

/// Shows a line and writes it to the log.
#[macro_export]
macro_rules! note {
    ($($text:tt)*) => {{
        let line = format!($($text)*);
        println!("{line}");
        $crate::log::write(&line);
    }};
}

pub fn write(line: &str) {
    let mut log = LOG.lock().unwrap_or_else(|broken| broken.into_inner());
    let Some(log) = log.as_mut() else { return };
    let mut line = line.replace(['\r', '\n'], " ");
    if let Some(home) = &log.home {
        line = line.replace(home, "~");
    }
    let t = unsafe { GetLocalTime() };
    let _ = writeln!(
        log.file,
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {line}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
}

fn trim(path: &Path, largest: u64) -> std::io::Result<()> {
    if fs::metadata(path).is_ok_and(|m| m.len() > largest) {
        let bytes = fs::read(path)?;
        let half = &bytes[bytes.len() - (largest / 2) as usize..];
        let start = half.iter().position(|b| *b == b'\n').map_or(0, |i| i + 1);
        fs::write(path, &half[start..])?;
    }
    Ok(())
}

/// Warnings from the libraries.
struct Libraries;

impl ::log::Log for Libraries {
    fn enabled(&self, meta: &::log::Metadata) -> bool {
        meta.level() <= ::log::Level::Warn
    }
    fn log(&self, record: &::log::Record) {
        // It warns about every message from other devices that it doesn't know, many times a minute.
        if self.enabled(record.metadata()) && record.target() != "libmdns::fsm" {
            write(&format!("{} {}: {}", record.level(), record.target(), record.args()));
        }
    }
    fn flush(&self) {}
}

pub fn start(path: &Path) {
    // shortcut: only trimmed at start, trim while running if a log ever grows past a few MB in one go.
    let _ = trim(path, LARGEST);
    let Ok(file) = OpenOptions::new().create(true).append(true).open(path) else {
        eprintln!("The log can't be written: {}", path.display());
        return;
    };
    let home = std::env::var("USERPROFILE").ok().filter(|h| h.len() > 3);
    *LOG.lock().unwrap_or_else(|broken| broken.into_inner()) = Some(Log { file, home });
    if ::log::set_logger(&Libraries).is_ok() {
        ::log::set_max_level(::log::LevelFilter::Warn);
    }
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        write(&format!("CRASH: {info}"));
        before(info);
    }));
}

pub fn newest(path: &Path, count: usize) -> std::io::Result<String> {
    let text = String::from_utf8_lossy(&fs::read(path)?).into_owned();
    let mut lines = VecDeque::new();
    for line in text.lines() {
        if lines.len() == count {
            lines.pop_front();
        }
        lines.push_back(line);
    }
    Ok(Vec::from(lines).join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_big_log_keeps_its_newest_lines() {
        let path = std::env::temp_dir().join(format!("{}.txt", uuid::Uuid::new_v4()));
        fs::write(&path, (0..100).map(|i| format!("line {i}\n")).collect::<String>()).unwrap();
        trim(&path, 200).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.len() <= 100 && text.starts_with("line ") && text.ends_with("line 99\n"), "{text}");
        assert_eq!(newest(&path, 2).unwrap(), "line 98\nline 99");
        fs::remove_file(path).unwrap();
    }
}
