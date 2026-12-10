//! Docker cleanup through the Docker CLI's own `prune` commands.
//!
//! Nothing here touches Docker's files directly: every removal is done by Docker,
//! which knows what is still in use. Runs as the normal user.

use std::process::{Command, Output};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockerTask {
    StoppedContainers,
    DanglingImages,
    UnusedImages,
    BuildCache,
    Volumes,
}

impl DockerTask {
    pub const ALL: [DockerTask; 5] =
        [DockerTask::StoppedContainers, DockerTask::DanglingImages, DockerTask::UnusedImages, DockerTask::BuildCache, DockerTask::Volumes];

    /// Selected by default. Unused images and volumes need a deliberate choice.
    pub fn default_selected(self) -> bool {
        matches!(self, DockerTask::StoppedContainers | DockerTask::DanglingImages | DockerTask::BuildCache)
    }

    /// Removing this can lose data that cannot be downloaded again.
    pub fn risky(self) -> bool {
        self == DockerTask::Volumes
    }

    pub fn title(self, english: bool) -> &'static str {
        let (vi, en) = match self {
            DockerTask::StoppedContainers => ("Container đã dừng", "Stopped containers"),
            DockerTask::DanglingImages => ("Image không tên (dangling)", "Dangling images"),
            DockerTask::UnusedImages => ("Mọi image không có container dùng", "All images not used by a container"),
            DockerTask::BuildCache => ("Build cache", "Build cache"),
            DockerTask::Volumes => ("Volume không có container dùng", "Volumes not used by a container"),
        };
        if english {
            en
        } else {
            vi
        }
    }

    pub fn description(self, english: bool) -> &'static str {
        let (vi, en) = match self {
            DockerTask::StoppedContainers => (
                "Container đã thoát. Dữ liệu ghi bên trong container (không nằm trong volume) sẽ mất.",
                "Containers that have exited. Data written inside them (not in a volume) is lost.",
            ),
            DockerTask::DanglingImages => (
                "Lớp image cũ không còn tên, thường sinh ra sau mỗi lần build lại. Không cần nữa.",
                "Old untagged image layers, usually left behind by rebuilds. No longer needed.",
            ),
            DockerTask::UnusedImages => (
                "Cả image có tên nhưng không container nào dùng. Lần chạy sau Docker sẽ tải lại.",
                "Also tagged images no container uses. Docker downloads them again the next time they are needed.",
            ),
            DockerTask::BuildCache => (
                "Cache của docker build. Lần build sau sẽ chậm hơn một chút.",
                "Cache from docker build. The next build is a little slower.",
            ),
            DockerTask::Volumes => (
                "CẢNH BÁO: volume thường chứa cơ sở dữ liệu và dữ liệu ứng dụng, xóa là mất vĩnh viễn. Nếu chọn cùng \"Container đã dừng\", volume của các container đó cũng bị xóa.",
                "WARNING: volumes often hold databases and app data, and removing them is permanent. Together with \"Stopped containers\", the volumes of those containers are removed too.",
            ),
        };
        if english {
            en
        } else {
            vi
        }
    }

    fn args(self) -> &'static [&'static str] {
        match self {
            DockerTask::StoppedContainers => &["container", "prune", "--force"],
            DockerTask::DanglingImages => &["image", "prune", "--force"],
            DockerTask::UnusedImages => &["image", "prune", "--all", "--force"],
            DockerTask::BuildCache => &["builder", "prune", "--all", "--force"],
            DockerTask::Volumes => &["volume", "prune", "--all", "--force"],
        }
    }
}

/// One row of `docker system df`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Usage {
    pub kind: String,
    pub count: String,
    pub size: String,
    pub reclaimable: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DockerError {
    /// The `docker` command was not found.
    NotInstalled,
    /// The command ran but failed, usually because Docker Desktop is not started.
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskResult {
    pub task: DockerTask,
    pub freed: u64,
    pub error: Option<String>,
}

fn docker(args: &[&str]) -> Result<Output, DockerError> {
    let mut command = Command::new(crate::platform::tool("docker"));
    command.args(args);
    match command.output() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(DockerError::NotInstalled),
        Err(error) => Err(DockerError::Failed(error.to_string())),
        Ok(output) if output.status.success() => Ok(output),
        Ok(output) => {
            let text = String::from_utf8_lossy(&output.stderr);
            let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("docker failed");
            Err(DockerError::Failed(line.chars().take(200).collect()))
        }
    }
}

/// Reads one string field from a flat JSON object such as `{"Type":"Images","Size":"1GB"}`.
fn json_field(line: &str, key: &str) -> Option<String> {
    let start = line.find(&format!("\"{key}\":\""))? + key.len() + 4;
    let rest = &line[start..];
    Some(rest[..rest.find('"')?].to_string())
}

fn parse_df(text: &str) -> Vec<Usage> {
    text.lines()
        .filter_map(|line| {
            Some(Usage {
                kind: json_field(line, "Type")?,
                count: json_field(line, "TotalCount").unwrap_or_default(),
                size: json_field(line, "Size").unwrap_or_default(),
                reclaimable: json_field(line, "Reclaimable").unwrap_or_default(),
            })
        })
        .collect()
}

/// What Docker is using, from `docker system df`. Fails when Docker is not running.
pub fn usage() -> Result<Vec<Usage>, DockerError> {
    let output = docker(&["system", "df", "--format", "{{json .}}"])?;
    Ok(parse_df(&String::from_utf8_lossy(&output.stdout)))
}

/// "1.5GB", "523.4MB", "12kB", "0B" as printed by Docker (decimal units).
fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim();
    let split = text.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (number, unit) = text.split_at(split);
    let number: f64 = number.parse().ok()?;
    let factor = match unit.trim().to_ascii_uppercase().as_str() {
        "B" => 1.0,
        "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        _ => return None,
    };
    Some((number * factor) as u64)
}

/// Finds "Total reclaimed space: 1.2GB" (prune) or "Total: 1.2GB" (builder prune).
fn parse_reclaimed(text: &str) -> u64 {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            line.strip_prefix("Total reclaimed space:").or_else(|| line.strip_prefix("Total:")).and_then(parse_size)
        })
        .next_back()
        .unwrap_or(0)
}

fn run_task(task: DockerTask) -> TaskResult {
    let mut result = docker(task.args());
    // Docker before 23.0 has no --all for volumes; there plain prune already removes
    // every unused volume.
    if task == DockerTask::Volumes && matches!(&result, Err(DockerError::Failed(text)) if text.contains("--all")) {
        result = docker(&["volume", "prune", "--force"]);
    }
    match result {
        Ok(output) => TaskResult { task, freed: parse_reclaimed(&String::from_utf8_lossy(&output.stdout)), error: None },
        Err(DockerError::NotInstalled) => TaskResult { task, freed: 0, error: Some("docker not found".into()) },
        Err(DockerError::Failed(error)) => TaskResult { task, freed: 0, error: Some(error) },
    }
}

/// Runs the chosen prune commands in a safe order: containers first, so the images
/// and volumes they held become unused.
pub fn clean(tasks: &[DockerTask]) -> Vec<TaskResult> {
    DockerTask::ALL.into_iter().filter(|task| tasks.contains(task)).map(run_task).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_system_df_json() {
        let text = r#"{"Active":"2","Reclaimable":"1.2GB (50%)","Size":"2.4GB","TotalCount":"5","Type":"Images"}
{"Active":"0","Reclaimable":"0B","Size":"0B","TotalCount":"0","Type":"Build Cache"}
not json"#;
        let rows = parse_df(text);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], Usage { kind: "Images".into(), count: "5".into(), size: "2.4GB".into(), reclaimable: "1.2GB (50%)".into() });
        assert_eq!(rows[1].kind, "Build Cache");
    }

    #[test]
    fn parses_reclaimed_space() {
        assert_eq!(parse_reclaimed("Deleted Images:\nuntagged: x\n\nTotal reclaimed space: 1.5GB\n"), 1_500_000_000);
        assert_eq!(parse_reclaimed("ID\tRECLAIMABLE\nabc\ttrue\nTotal:\t523.4MB\n"), 523_400_000);
        assert_eq!(parse_reclaimed("Total reclaimed space: 0B"), 0);
        assert_eq!(parse_reclaimed("Total reclaimed space: 12kB"), 12_000);
        assert_eq!(parse_reclaimed("nothing"), 0);
    }

    #[test]
    fn cleans_in_dependency_order() {
        let order: Vec<_> = DockerTask::ALL.to_vec();
        assert_eq!(order.first(), Some(&DockerTask::StoppedContainers));
        assert!(DockerTask::Volumes.risky() && !DockerTask::Volumes.default_selected());
    }
}
