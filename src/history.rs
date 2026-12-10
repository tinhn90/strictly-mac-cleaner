//! Cleanup history, kept as a CSV file in ~/Library/Application Support so it can be
//! opened in Numbers or Excel. Every deletion, move to Trash and macOS cleanup is logged.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

const HEADER: &str = "time_utc,action,size_bytes,group,path";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Deleted,
    Trashed,
    Failed,
    MacCleanup,
    Docker,
    Simulators,
}

impl Action {
    fn key(self) -> &'static str {
        match self {
            Action::Deleted => "deleted",
            Action::Trashed => "trashed",
            Action::Failed => "failed",
            Action::MacCleanup => "macos-cleanup",
            Action::Docker => "docker",
            Action::Simulators => "simulators",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Some(match key {
            "deleted" => Action::Deleted,
            "trashed" => Action::Trashed,
            "failed" => Action::Failed,
            "macos-cleanup" => Action::MacCleanup,
            "docker" => Action::Docker,
            "simulators" => Action::Simulators,
            _ => return None,
        })
    }

    pub fn label(self, english: bool) -> &'static str {
        let (vi, en) = match self {
            Action::Deleted => ("Đã xóa", "Deleted"),
            Action::Trashed => ("Vào Thùng rác", "Moved to Trash"),
            Action::Failed => ("Không xóa được", "Failed"),
            Action::MacCleanup => ("Dọn macOS", "macOS cleanup"),
            Action::Docker => ("Dọn Docker", "Docker cleanup"),
            Action::Simulators => ("Simulator Xcode", "Xcode simulators"),
        };
        if english {
            en
        } else {
            vi
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub time: String,
    pub action: Action,
    pub size: u64,
    pub group: String,
    pub path: String,
}

impl Entry {
    pub fn now(action: Action, size: u64, group: impl Into<String>, path: impl Into<String>) -> Self {
        Self { time: format_utc(SystemTime::now()), action, size, group: group.into(), path: path.into() }
    }
}

pub fn file_path() -> PathBuf {
    let base = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"));
    base.unwrap_or_else(std::env::temp_dir).join("StrictlyMacCleaner").join("history.csv")
}

/// "2026-12-07 08:15:02" in UTC, computed without a date library.
pub fn format_utc(time: SystemTime) -> String {
    let secs = time.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Civil-from-days algorithm (Howard Hinnant), valid for dates after 1970.
    let z = days as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

fn split_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => fields.push(std::mem::take(&mut field)),
            _ => field.push(c),
        }
    }
    fields.push(field);
    fields
}

fn to_line(entry: &Entry) -> String {
    format!("{},{},{},{},{}\n", entry.time, entry.action.key(), entry.size, escape(&entry.group), escape(&entry.path))
}

fn parse_line(line: &str) -> Option<Entry> {
    let fields = split_line(line);
    if fields.len() != 5 {
        return None;
    }
    Some(Entry {
        time: fields[0].clone(),
        action: Action::from_key(&fields[1])?,
        size: fields[2].parse().ok()?,
        group: fields[3].clone(),
        path: fields[4].clone(),
    })
}

pub fn append_to(path: &PathBuf, entries: &[Entry]) -> io::Result<()> {
    if entries.is_empty() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let new_file = !path.exists();
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    let mut text = String::new();
    if new_file {
        // A byte-order mark lets Excel open the file as UTF-8 (Vietnamese text, paths).
        text.push('\u{feff}');
        text.push_str(HEADER);
        text.push('\n');
    }
    for entry in entries {
        text.push_str(&to_line(entry));
    }
    file.write_all(text.as_bytes())
}

pub fn append(entries: &[Entry]) -> io::Result<()> {
    append_to(&file_path(), entries)
}

/// The most recent entries, newest first.
pub fn read_recent_from(path: &PathBuf, limit: usize) -> Vec<Entry> {
    let Ok(text) = fs::read_to_string(path) else { return Vec::new() };
    let mut entries: Vec<Entry> = text.lines().filter_map(parse_line).collect();
    entries.reverse();
    entries.truncate(limit);
    entries
}

pub fn read_recent(limit: usize) -> Vec<Entry> {
    read_recent_from(&file_path(), limit)
}

pub fn clear() -> io::Result<()> {
    match fs::remove_file(file_path()) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn formats_utc_dates() {
        assert_eq!(format_utc(UNIX_EPOCH), "1970-01-01 00:00:00");
        assert_eq!(format_utc(UNIX_EPOCH + Duration::from_secs(951_782_400)), "2000-02-29 00:00:00");
        assert_eq!(format_utc(UNIX_EPOCH + Duration::from_secs(1_796_637_845)), "2026-12-07 10:04:05");
    }

    #[test]
    fn round_trips_awkward_fields() {
        let dir = std::env::temp_dir().join(format!("smc-history-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("history.csv");
        let first = Entry::now(Action::Deleted, 42, "Cache Chrome", "/Users/me/a, b.tmp");
        let second = Entry::now(Action::Trashed, 7, "Tệp lớn", r#"/Users/me/"quoted".dmg"#);
        append_to(&path, std::slice::from_ref(&first)).unwrap();
        append_to(&path, std::slice::from_ref(&second)).unwrap();
        let read = read_recent_from(&path, 10);
        assert_eq!(read, vec![second, first]);
        fs::remove_dir_all(dir).unwrap();
    }
}
