//! Xcode simulators whose runtime is no longer installed.

use crate::platform;
use std::process::Command;

/// Only offered when the simulator folder exists: running `xcrun` on a Mac without the
/// developer tools would open a dialog offering to install them.
pub fn has_simulators() -> bool {
    cfg!(target_os = "macos") && platform::home().join("Library/Developer/CoreSimulator/Devices").is_dir()
}

/// `xcrun simctl delete unavailable`.
pub fn delete_unavailable() -> Result<(), String> {
    let output = Command::new("/usr/bin/xcrun").args(["simctl", "delete", "unavailable"]).output().map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}
