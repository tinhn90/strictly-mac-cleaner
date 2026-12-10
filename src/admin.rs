//! macOS cleanup tasks that need administrator rights.
//!
//! The app always runs as the logged-in user. For these tasks it builds one shell script from
//! the fixed snippets below (nothing typed by the user or read from disk goes into it) and
//! asks macOS to run it with administrator rights, which shows the standard password prompt.

use crate::{platform, scan};
use std::{path::PathBuf, process::Command};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MacTask {
    SystemLogs,
    SystemCrashReports,
    SystemCaches,
    LocalSnapshots,
    MacInstallers,
}

impl MacTask {
    pub const ALL: [MacTask; 5] =
        [MacTask::SystemLogs, MacTask::SystemCrashReports, MacTask::SystemCaches, MacTask::LocalSnapshots, MacTask::MacInstallers];

    /// Chosen by default: the safe tasks.
    pub fn default_selected(self) -> bool {
        matches!(self, MacTask::SystemLogs | MacTask::SystemCrashReports)
    }

    pub fn id(self) -> &'static str {
        match self {
            MacTask::SystemLogs => "logs",
            MacTask::SystemCrashReports => "crash",
            MacTask::SystemCaches => "caches",
            MacTask::LocalSnapshots => "snapshots",
            MacTask::MacInstallers => "installers",
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        MacTask::ALL.into_iter().find(|task| task.id() == id)
    }

    pub fn title(self, english: bool) -> &'static str {
        let (vi, en) = match self {
            MacTask::SystemLogs => ("Log hệ thống cũ", "Old system logs"),
            MacTask::SystemCrashReports => ("Báo cáo lỗi hệ thống cũ", "Old system crash reports"),
            MacTask::SystemCaches => ("Cache hệ thống cũ (/Library/Caches)", "Old system caches (/Library/Caches)"),
            MacTask::LocalSnapshots => ("Snapshot Time Machine trên máy", "Local Time Machine snapshots"),
            MacTask::MacInstallers => ("Bộ cài macOS cũ", "Old macOS installers"),
        };
        if english {
            en
        } else {
            vi
        }
    }

    pub fn description(self, english: bool) -> &'static str {
        let (vi, en) = match self {
            MacTask::SystemLogs => (
                "Log đã nén (.gz, .bz2) trong /private/var/log cũ hơn 7 ngày. Log đang dùng được giữ nguyên.",
                "Compressed logs (.gz, .bz2) in /private/var/log older than 7 days. Current logs are kept.",
            ),
            MacTask::SystemCrashReports => (
                "Báo cáo lỗi trong /Library/Logs/DiagnosticReports cũ hơn 30 ngày.",
                "Crash reports in /Library/Logs/DiagnosticReports older than 30 days.",
            ),
            MacTask::SystemCaches => (
                "Tệp trong /Library/Caches không đổi trong 30 ngày. Ứng dụng tự tạo lại, nhưng lần mở đầu có thể chậm hơn. Thư mục của Apple được giữ nguyên.",
                "Files in /Library/Caches unchanged for 30 days. Apps rebuild them, but may start slower once. Apple's folders are kept.",
            ),
            MacTask::LocalSnapshots => (
                "Bản sao lưu cục bộ mà Time Machine giữ trên ổ máy (tmutil thinlocalsnapshots). macOS tự xóa khi thiếu chỗ, nhưng ứng dụng vẫn báo là đã dùng. Bản sao lưu trên ổ Time Machine không bị ảnh hưởng.",
                "Local backups Time Machine keeps on this disk (tmutil thinlocalsnapshots). macOS removes them when space runs low, but apps still see the space as used. Backups on your Time Machine disk are not affected.",
            ),
            MacTask::MacInstallers => (
                "Ứng dụng \"Install macOS …\" trong /Applications. Chỉ cần khi bạn muốn tạo USB cài đặt; có thể tải lại từ App Store.",
                "\"Install macOS …\" apps in /Applications. Only needed to make a bootable installer; they can be downloaded again from the App Store.",
            ),
        };
        if english {
            en
        } else {
            vi
        }
    }

    /// The shell snippet run as administrator. Each prints `id<TAB>freed bytes<TAB>error`.
    fn script(self) -> &'static str {
        match self {
            MacTask::SystemLogs => {
                "b=$(kb /private/var/log)\n\
                 find /private/var/log -type f \\( -name '*.gz' -o -name '*.bz2' \\) -mtime +7 -delete 2>/dev/null\n\
                 report logs \"$b\" \"$(kb /private/var/log)\" ''\n"
            }
            MacTask::SystemCrashReports => {
                "b=$(kb /Library/Logs/DiagnosticReports)\n\
                 find /Library/Logs/DiagnosticReports -type f -mtime +30 -delete 2>/dev/null\n\
                 report crash \"$b\" \"$(kb /Library/Logs/DiagnosticReports)\" ''\n"
            }
            MacTask::SystemCaches => {
                "b=$(kb /Library/Caches)\n\
                 find /Library/Caches -mindepth 1 -maxdepth 1 -type d ! -name 'com.apple.*' -print0 2>/dev/null | \
                 xargs -0 -I{} find {} -type f -mtime +30 -delete 2>/dev/null\n\
                 report caches \"$b\" \"$(kb /Library/Caches)\" ''\n"
            }
            MacTask::LocalSnapshots => {
                "b=$(freekb)\n\
                 out=$(/usr/bin/tmutil thinlocalsnapshots / 999999999999999 4 2>&1); s=$?\n\
                 sleep 2\n\
                 a=$(freekb); [ $s -eq 0 ] && out=''\n\
                 report snapshots \"$a\" \"$b\" \"$out\"\n"
            }
            MacTask::MacInstallers => {
                "b=0; for app in /Applications/Install\\ macOS*.app; do [ -d \"$app\" ] || continue; \
                 b=$((b + $(kb \"$app\"))); rm -rf \"$app\"; done\n\
                 report installers \"$b\" 0 ''\n"
            }
        }
    }
}

/// Helpers shared by every snippet: sizes in KB, and one result line per task.
const PRELUDE: &str = "kb() { /usr/bin/du -sk \"$@\" 2>/dev/null | /usr/bin/awk '{s+=$1} END {print s+0}'; }\n\
freekb() { /bin/df -k / | /usr/bin/awk 'NR==2 {print $4}'; }\n\
report() { d=$(( $2 - $3 )); [ $d -lt 0 ] && d=0; printf '%s\\t%s\\t%s\\n' \"$1\" \"$((d * 1024))\" \"$(echo \"$4\" | tr '\\t\\n' '  ')\"; }\n";

pub fn build_script(tasks: &[MacTask]) -> String {
    let mut script = PRELUDE.to_string();
    for task in MacTask::ALL.into_iter().filter(|task| tasks.contains(task)) {
        script.push_str(task.script());
    }
    script
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskResult {
    pub task: MacTask,
    pub freed: u64,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    /// The user closed the password prompt.
    Cancelled,
    Failed(String),
}

fn decode(text: &str) -> Vec<TaskResult> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let task = MacTask::from_id(fields.next()?)?;
            let freed = fields.next()?.trim().parse().ok()?;
            let error = fields.next().map(str::trim).filter(|error| !error.is_empty()).map(str::to_string);
            Some(TaskResult { task, freed, error })
        })
        .collect()
}

/// Runs the chosen tasks with administrator rights. macOS shows its password prompt once.
pub fn run_elevated(tasks: &[MacTask]) -> Result<Vec<TaskResult>, RunError> {
    if !cfg!(target_os = "macos") {
        return Err(RunError::Failed("only available on macOS".into()));
    }
    const RUNNER: &str = "on run argv\nreturn do shell script (item 1 of argv) with administrator privileges\nend run";
    let output = platform::osascript(RUNNER, &[&build_script(tasks)]).map_err(|error| RunError::Failed(error.to_string()))?;
    if output.status.success() {
        // AppleScript returns shell output with carriage returns.
        Ok(decode(&String::from_utf8_lossy(&output.stdout).replace('\r', "\n")))
    } else {
        let error = String::from_utf8_lossy(&output.stderr);
        if error.contains("-128") {
            Err(RunError::Cancelled)
        } else {
            Err(RunError::Failed(error.trim().to_string()))
        }
    }
}

fn readable_size(path: &str) -> u64 {
    scan::dir_size(std::path::Path::new(path))
}

/// What a task would free, measured without administrator rights where possible.
/// `None` when it cannot be known in advance.
pub fn estimate(task: MacTask) -> Option<u64> {
    match task {
        MacTask::SystemLogs | MacTask::SystemCrashReports | MacTask::SystemCaches => {
            let path = match task {
                MacTask::SystemLogs => "/private/var/log",
                MacTask::SystemCrashReports => "/Library/Logs/DiagnosticReports",
                _ => "/Library/Caches",
            };
            let size = readable_size(path);
            (size > 0).then_some(size)
        }
        MacTask::MacInstallers => Some(mac_installers().iter().map(|app| scan::dir_size(app)).sum()),
        MacTask::LocalSnapshots => None,
    }
}

/// "Install macOS …" apps in /Applications.
pub fn mac_installers() -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir("/Applications") else { return Vec::new() };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("Install macOS")))
        .collect()
}

/// Number of local Time Machine snapshots on the start-up disk.
pub fn local_snapshot_count() -> Option<usize> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let output = Command::new("/usr/bin/tmutil").args(["listlocalsnapshots", "/"]).output().ok()?;
    Some(String::from_utf8_lossy(&output.stdout).lines().filter(|line| line.contains("com.apple.TimeMachine")).count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_results() {
        let text = "logs\t1048576\t\nsnapshots\t0\tFailed to thin\ngarbage\nunknown\t5\t\n";
        assert_eq!(
            decode(text),
            vec![
                TaskResult { task: MacTask::SystemLogs, freed: 1_048_576, error: None },
                TaskResult { task: MacTask::LocalSnapshots, freed: 0, error: Some("Failed to thin".into()) },
            ]
        );
    }

    #[test]
    fn script_holds_only_chosen_tasks_in_order() {
        let script = build_script(&[MacTask::MacInstallers, MacTask::SystemLogs]);
        let logs = script.find("report logs").unwrap();
        let installers = script.find("report installers").unwrap();
        assert!(logs < installers);
        assert!(!script.contains("tmutil"));
    }

    /// The generated script runs in a POSIX shell. On a machine without these folders
    /// it still reports one line per task.
    #[test]
    fn script_runs_in_sh() {
        let script = build_script(&[MacTask::SystemCrashReports, MacTask::MacInstallers]);
        let script = script.replace("/Library/Logs/DiagnosticReports", "/nonexistent-smc").replace("/Applications/", "/nonexistent-smc/");
        let output = Command::new("/bin/sh").arg("-c").arg(script).output().unwrap();
        let results = decode(&String::from_utf8_lossy(&output.stdout));
        assert_eq!(results.iter().map(|r| r.task).collect::<Vec<_>>(), vec![MacTask::SystemCrashReports, MacTask::MacInstallers]);
        assert!(results.iter().all(|r| r.freed == 0 && r.error.is_none()));
    }
}
