//! macOS integration through the system's own command-line tools (`df`, `open`,
//! `osascript`, `defaults`). Every function also runs on Linux, where the app is
//! developed and tested, and returns a harmless value there.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

/// The Finder can show files in their folder.
pub const CAN_REVEAL: bool = cfg!(target_os = "macos");

pub fn home() -> PathBuf {
    std::env::var_os("HOME").filter(|home| !home.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// True unless the user's preferred language is Vietnamese.
pub fn prefers_english() -> bool {
    let from_env = std::env::var("LANG").unwrap_or_default();
    let preferred = if cfg!(target_os = "macos") {
        // The first entry of AppleLanguages is the language chosen in System Settings.
        Command::new("/usr/bin/defaults")
            .args(["read", "-g", "AppleLanguages"])
            .output()
            .ok()
            .map(|output| {
                String::from_utf8_lossy(&output.stdout)
                    .split(['"', ',', '(', '\n', ' '])
                    .find(|part| !part.is_empty())
                    .unwrap_or_default()
                    .to_string()
            })
            .unwrap_or(from_env)
    } else {
        from_env
    };
    !preferred.to_ascii_lowercase().starts_with("vi")
}

/// A program by name. Apps opened from the Finder only get `/usr/bin:/bin:/usr/sbin:/sbin`
/// on their PATH, so Homebrew's and Docker's usual folders are checked as well.
pub fn tool(name: &str) -> PathBuf {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default();
    dirs.extend(
        ["/opt/homebrew/bin", "/usr/local/bin", "/Applications/Docker.app/Contents/Resources/bin", "/usr/bin", "/bin"].map(PathBuf::from),
    );
    dirs.push(home().join(".docker/bin"));
    dirs.into_iter().map(|dir| dir.join(name)).find(|path| path.is_file()).unwrap_or_else(|| PathBuf::from(name))
}

#[derive(Clone, Debug)]
pub struct DriveInfo {
    pub root: PathBuf,
    pub total: u64,
    pub free: u64,
}

impl DriveInfo {
    /// "Macintosh HD" for the start-up volume, otherwise the volume's name.
    pub fn name(&self) -> String {
        if self.root == Path::new("/") {
            "Macintosh HD".to_string()
        } else {
            self.root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| self.root.display().to_string())
        }
    }
}

/// Parses `df -kP` output: (mount point, total bytes, free bytes).
fn parse_df(text: &str) -> Vec<(PathBuf, u64, u64)> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            // The device name ("map auto_home") and the mount point may contain spaces,
            // so columns are found from the capacity column ("52%").
            let capacity = fields.iter().skip(4).position(|field| field.ends_with('%'))? + 4;
            if capacity + 1 >= fields.len() {
                return None;
            }
            let total = fields[capacity - 3].parse::<u64>().ok()? * 1024;
            let free = fields[capacity - 1].parse::<u64>().ok()? * 1024;
            let mount = fields[capacity + 1..].join(" ");
            Some((PathBuf::from(mount), total, free))
        })
        .collect()
}

fn df(args: &[&str]) -> Vec<(PathBuf, u64, u64)> {
    Command::new("df").arg("-kP").args(args).output().map(|output| parse_df(&String::from_utf8_lossy(&output.stdout))).unwrap_or_default()
}

/// The start-up volume and every volume mounted under /Volumes.
pub fn drives() -> Vec<DriveInfo> {
    let mut drives: Vec<DriveInfo> = df(&[])
        .into_iter()
        .filter(|(mount, total, _)| *total > 0 && (mount == Path::new("/") || mount.parent() == Some(Path::new("/Volumes"))))
        .map(|(root, total, free)| DriveInfo { root, total, free })
        .collect();
    drives.sort_by_key(|drive| drive.root != Path::new("/"));
    drives
}

/// Free bytes on the volume holding `path`.
pub fn free_space(path: &Path) -> Option<u64> {
    df(&[&path.to_string_lossy()]).first().map(|(_, _, free)| *free)
}

/// An iCloud Drive or other File Provider file whose contents are only in the cloud.
/// Reading it would download it, and deleting it would delete it from the cloud.
#[cfg(target_os = "macos")]
pub fn is_cloud_placeholder(meta: &fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    const SF_DATALESS: u32 = 0x4000_0000;
    meta.st_flags() & SF_DATALESS != 0
}

#[cfg(not(target_os = "macos"))]
pub fn is_cloud_placeholder(_meta: &fs::Metadata) -> bool {
    false
}

/// Files the scans always leave out. macOS has no "system" attribute like Windows,
/// so this is only cloud-only files.
pub fn is_cloud_or_system_file(meta: &fs::Metadata) -> bool {
    is_cloud_placeholder(meta)
}

/// Shows the file selected in a Finder window.
pub fn reveal_in_finder(path: &Path) {
    let _ = Command::new("/usr/bin/open").arg("-R").arg(path).spawn();
}

/// Opens a file, folder, app or URL (such as a System Settings pane).
pub fn open(target: &str) {
    let _ = Command::new("/usr/bin/open").arg(target).spawn();
}

/// Runs an AppleScript with arguments passed safely through `argv` (never spliced into the script).
pub fn osascript(script: &str, args: &[&str]) -> std::io::Result<Output> {
    Command::new("/usr/bin/osascript").arg("-e").arg(script).args(args).output()
}

fn osascript_error(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if text.is_empty() {
        format!("osascript exit {}", output.status.code().unwrap_or(-1))
    } else {
        text
    }
}

/// Moves a file or folder to the Trash with the Finder, so it can be put back.
/// macOS asks once for permission to let this app control the Finder.
pub fn move_to_trash(path: &Path) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("only available on macOS".into());
    }
    const SCRIPT: &str = "on run argv\ntell application \"Finder\" to delete (POSIX file (item 1 of argv) as alias)\nend run";
    let output = osascript(SCRIPT, &[&path.to_string_lossy()]).map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(osascript_error(&output))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrashInfo {
    pub items: u64,
    pub bytes: u64,
}

/// Size of the Trash. `None` when macOS does not let the app look inside
/// (Full Disk Access is needed on recent versions).
pub fn query_trash() -> Option<TrashInfo> {
    let trash = home().join(".Trash");
    let entries = fs::read_dir(&trash).ok()?;
    let mut info = TrashInfo { items: 0, bytes: 0 };
    for entry in entries.flatten() {
        if entry.file_name() == ".DS_Store" {
            continue;
        }
        info.items += 1;
        info.bytes += crate::scan::dir_size(&entry.path()).max(entry.metadata().map(|meta| meta.len()).unwrap_or(0));
    }
    Some(info)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmptyOutcome {
    Emptied,
    Failed(String),
    Unsupported,
}

/// Empties the Trash with the Finder, which also handles items from other volumes.
pub fn empty_trash() -> EmptyOutcome {
    if !cfg!(target_os = "macos") {
        return EmptyOutcome::Unsupported;
    }
    match osascript("tell application \"Finder\" to empty trash", &[]) {
        Ok(output) if output.status.success() => EmptyOutcome::Emptied,
        Ok(output) => EmptyOutcome::Failed(osascript_error(&output)),
        Err(error) => EmptyOutcome::Failed(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_df_output() {
        let text = "Filesystem 1024-blocks Used Available Capacity Mounted on\n\
                    /dev/disk3s1s1 488245288 10000000 200000000 5% /\n\
                    /dev/disk4s1 976762584 500000000 476762584 52% /Volumes/My Passport\n\
                    map auto_home 0 0 0 100% /System/Volumes/Data/home\n";
        let parsed = parse_df(text);
        assert_eq!(parsed[0], (PathBuf::from("/"), 488_245_288 * 1024, 200_000_000 * 1024));
        assert_eq!(parsed[1].0, PathBuf::from("/Volumes/My Passport"));
        assert_eq!(parsed[2].1, 0);
    }

    #[test]
    fn names_volumes() {
        let drive = |root: &str| DriveInfo { root: PathBuf::from(root), total: 1, free: 1 };
        assert_eq!(drive("/").name(), "Macintosh HD");
        assert_eq!(drive("/Volumes/Backup Disk").name(), "Backup Disk");
    }
}
