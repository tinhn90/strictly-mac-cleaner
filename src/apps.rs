//! Apps in /Applications and ~/Applications, sorted by size. Removing one moves it to the
//! Trash with the Finder, so it can be put back. Apple's own apps are not listed.

use crate::{platform, scan};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug)]
pub struct InstalledApp {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    /// Last time the app was opened, as reported by Spotlight ("2026-11-02 08:14:00 +0000").
    pub last_used: Option<String>,
}

/// Reads one value from a bundle's Info.plist (macOS only).
fn bundle_id(app: &Path) -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let output = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleIdentifier", "raw", "-o", "-"])
        .arg(app.join("Contents/Info.plist"))
        .output()
        .ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn last_used(app: &Path) -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let output = Command::new("/usr/bin/mdls").args(["-name", "kMDItemLastUsedDate", "-raw"]).arg(app).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (output.status.success() && !text.is_empty() && text != "(null)").then_some(text)
}

/// `.app` bundles directly in each folder, and one level down (for example /Applications/Utilities).
pub fn app_bundles(folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut apps = Vec::new();
    for folder in folders {
        let Ok(entries) = std::fs::read_dir(folder) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if scan::is_package(&path) {
                apps.push(path);
            } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                if let Ok(inner) = std::fs::read_dir(&path) {
                    apps.extend(inner.flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|ext| ext == "app")));
                }
            }
        }
    }
    apps.retain(|path| path.extension().is_some_and(|ext| ext == "app"));
    apps.sort();
    apps
}

pub fn installed_apps() -> Vec<InstalledApp> {
    let folders = [PathBuf::from("/Applications"), platform::home().join("Applications")];
    let mut apps: Vec<InstalledApp> = app_bundles(&folders)
        .into_iter()
        .filter(|path| !bundle_id(path).is_some_and(|id| id.starts_with("com.apple.")))
        .map(|path| InstalledApp {
            name: path.file_stem().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
            size: scan::dir_size(&path),
            last_used: last_used(&path),
            path,
        })
        .collect();
    apps.sort_by_key(|app| std::cmp::Reverse(app.size));
    apps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_bundles_one_level_deep() {
        let root = std::env::temp_dir().join(format!("smc-apps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for path in ["Big.app/Contents", "Utilities/Tool.app/Contents", "Utilities/readme", "Folder/Deeper/Hidden.app"] {
            std::fs::create_dir_all(root.join(path)).unwrap();
        }
        let found = app_bundles(std::slice::from_ref(&root));
        assert_eq!(found, vec![root.join("Big.app"), root.join("Utilities/Tool.app")]);
        std::fs::remove_dir_all(root).unwrap();
    }
}
