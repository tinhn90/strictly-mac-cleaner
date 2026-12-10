//! Scanning and deletion logic. Nothing in this module touches the UI.

use crate::{history, platform};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex,
    },
    time::{Duration, SystemTime},
};
use walkdir::WalkDir;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// Logs and crash reports are only offered once they are this old.
pub const OLD_LOG_DAYS: u64 = 30;
/// Disk images and installer packages in Downloads are only offered once they are this old.
pub const OLD_INSTALLER_DAYS: u64 = 30;

/// How carefully an item should be reviewed before deletion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Risk {
    /// Recognized, regenerable cache.
    Normal,
    /// Temporary file or diagnostic data: usually safe, but worth a look.
    Warning,
    /// User file found by the large-file or duplicate search: may be personal data.
    Dangerous,
}

/// Where an item came from. Labels are localized when drawn, so switching
/// language after a scan updates every row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Temp,
    AppCache,
    Chrome,
    Edge,
    Brave,
    Firefox,
    Discord,
    Slack,
    Teams,
    VsCode,
    AppLog,
    CrashReport,
    OldInstaller,
    LargeFile,
    Duplicate,
    // Developer project build output and dependencies (whole folders).
    NodeModules,
    NextBuild,
    RustTarget,
    DotnetBuild,
    GradleBuild,
    PythonVenv,
    PyCache,
    Pods,
    FlutterBuild,
    // Xcode and developer tool caches (whole folders).
    DerivedData,
    XcodeArchives,
    DeviceSupport,
    SimulatorCaches,
    Homebrew,
    Npm,
    Yarn,
    Pnpm,
    Pip,
    CocoaPods,
    SwiftPm,
    GradleCache,
    MavenRepo,
    CargoCache,
    GoBuildCache,
    NuGetPackages,
    // Downloaded AI models (whole folders).
    OllamaModels,
    HuggingFace,
    LmStudio,
}

impl Category {
    pub fn risk(self) -> Risk {
        match self {
            // Archives hold the debug symbols of shipped builds; virtual environments, the Maven
            // repository and NuGet packages can hold things installed by hand; models are big downloads.
            Category::Temp
            | Category::AppLog
            | Category::CrashReport
            | Category::OldInstaller
            | Category::XcodeArchives
            | Category::DeviceSupport
            | Category::PythonVenv
            | Category::MavenRepo
            | Category::NuGetPackages
            | Category::OllamaModels
            | Category::HuggingFace
            | Category::LmStudio => Risk::Warning,
            Category::LargeFile | Category::Duplicate => Risk::Dangerous,
            _ => Risk::Normal,
        }
    }

    pub fn label(self, english: bool) -> &'static str {
        let (vi, en) = match self {
            Category::Temp => ("Tệp tạm", "Temporary files"),
            Category::AppCache => ("Cache ứng dụng", "App caches"),
            Category::Chrome => ("Cache Chrome", "Chrome cache"),
            Category::Edge => ("Cache Edge", "Edge cache"),
            Category::Brave => ("Cache Brave", "Brave cache"),
            Category::Firefox => ("Cache Firefox", "Firefox cache"),
            Category::Discord => ("Cache Discord", "Discord cache"),
            Category::Slack => ("Cache Slack", "Slack cache"),
            Category::Teams => ("Cache Teams", "Teams cache"),
            Category::VsCode => ("Cache VS Code", "VS Code cache"),
            Category::AppLog => ("Log ứng dụng cũ", "Old app logs"),
            Category::CrashReport => ("Báo cáo lỗi cũ", "Old crash reports"),
            Category::OldInstaller => ("Bộ cài cũ trong Downloads", "Old installers in Downloads"),
            Category::LargeFile => ("Tệp lớn", "Large file"),
            Category::Duplicate => ("Bản trùng lặp", "Duplicate copy"),
            Category::NodeModules => ("node_modules (Node.js)", "node_modules (Node.js)"),
            Category::NextBuild => (".next (Next.js)", ".next (Next.js)"),
            Category::RustTarget => ("target (Rust)", "target (Rust)"),
            Category::DotnetBuild => ("bin/obj (.NET)", "bin/obj (.NET)"),
            Category::GradleBuild => ("build (Gradle)", "build (Gradle)"),
            Category::PythonVenv => ("Môi trường ảo Python", "Python virtual env"),
            Category::PyCache => ("__pycache__ (Python)", "__pycache__ (Python)"),
            Category::Pods => ("Pods (CocoaPods)", "Pods (CocoaPods)"),
            Category::FlutterBuild => ("build, .dart_tool (Flutter)", "build, .dart_tool (Flutter)"),
            Category::DerivedData => ("Xcode DerivedData", "Xcode DerivedData"),
            Category::XcodeArchives => ("Xcode Archives", "Xcode Archives"),
            Category::DeviceSupport => ("Hỗ trợ thiết bị iOS cũ (Xcode)", "Old iOS device support (Xcode)"),
            Category::SimulatorCaches => ("Cache Simulator", "Simulator caches"),
            Category::Homebrew => ("Cache Homebrew", "Homebrew cache"),
            Category::Npm => ("Cache npm", "npm cache"),
            Category::Yarn => ("Cache Yarn", "Yarn cache"),
            Category::Pnpm => ("Kho pnpm", "pnpm store"),
            Category::Pip => ("Cache Python pip", "Python pip cache"),
            Category::CocoaPods => ("Cache CocoaPods", "CocoaPods cache"),
            Category::SwiftPm => ("Cache Swift Package Manager", "Swift Package Manager cache"),
            Category::GradleCache => ("Cache Gradle", "Gradle cache"),
            Category::MavenRepo => ("Kho Maven (.m2)", "Maven repository (.m2)"),
            Category::CargoCache => ("Cache Cargo (Rust)", "Cargo cache (Rust)"),
            Category::GoBuildCache => ("Cache build Go", "Go build cache"),
            Category::NuGetPackages => ("Gói NuGet toàn cục", "NuGet global packages"),
            Category::OllamaModels => ("Model AI Ollama", "Ollama AI models"),
            Category::HuggingFace => ("Model AI Hugging Face", "Hugging Face AI models"),
            Category::LmStudio => ("Model AI LM Studio", "LM Studio AI models"),
        };
        if english {
            en
        } else {
            vi
        }
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub path: PathBuf,
    /// Lower-cased path, kept for fast searching in the results table.
    pub path_lower: String,
    pub size: u64,
    pub category: Category,
    pub selected: bool,
    /// A whole folder (developer build output or cache) rather than one file.
    pub is_dir: bool,
    /// Last time the project was changed, for developer folders.
    pub modified: Option<SystemTime>,
    /// For a duplicate: the identical copy that is kept.
    pub keep: Option<PathBuf>,
}

impl Item {
    pub fn new(path: PathBuf, size: u64, category: Category) -> Self {
        let path_lower = path.to_string_lossy().to_lowercase();
        Self { path, path_lower, size, category, selected: false, is_dir: false, modified: None, keep: None }
    }

    pub fn folder(path: PathBuf, size: u64, category: Category, modified: Option<SystemTime>) -> Self {
        Self { is_dir: true, modified, ..Self::new(path, size, category) }
    }

    pub fn risk(&self) -> Risk {
        self.category.risk()
    }
}

/// What the user asked to scan.
#[derive(Clone, Debug)]
pub enum ScanRequest {
    /// Temporary files, caches, old logs and installers in the home folder.
    Cleanup {
        /// Only offer temporary files not modified for at least this many days.
        temp_min_age_days: u64,
    },
    LargeFiles {
        folder: PathBuf,
        min_size: u64,
    },
    /// Xcode and developer tool caches, one row per cache.
    DevCaches,
    /// Files with identical contents in a folder.
    Duplicates {
        folder: PathBuf,
        min_size: u64,
    },
}

/// Live counters shared with the UI while a scan runs.
#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub current: Mutex<String>,
    pub cancel: AtomicBool,
}

impl Progress {
    pub fn reset(&self) {
        self.files.store(0, Ordering::Relaxed);
        self.bytes.store(0, Ordering::Relaxed);
        self.cancel.store(false, Ordering::Relaxed);
        if let Ok(mut current) = self.current.lock() {
            current.clear();
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn set_current(&self, path: &Path) {
        if let Ok(mut current) = self.current.lock() {
            *current = path.display().to_string();
        }
    }
}

pub struct ScanResult {
    pub items: Vec<Item>,
    pub cancelled: bool,
    /// Cloud-only (iCloud Drive, File Provider) files that were left out.
    pub skipped_cloud: u64,
}

/// Filters applied to each file found under a root.
#[derive(Clone, Copy, Default)]
struct Filter {
    min_size: u64,
    min_age: Option<Duration>,
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

fn library() -> PathBuf {
    platform::home().join("Library")
}

/// The per-user temporary folder (`/var/folders/…/T` on macOS).
pub fn temp_dir() -> Option<PathBuf> {
    env_path("TMPDIR")
}

// ------------------------------------------------------------- Safety rules

/// System folders: never scanned, never deleted.
const PROTECTED_ROOTS: [&str; 14] = [
    "/System",
    "/Library",
    "/Applications",
    "/usr",
    "/bin",
    "/sbin",
    "/opt",
    "/etc",
    "/dev",
    "/cores",
    "/private/etc",
    "/private/var/db",
    "/private/var/vm",
    "/Network",
];

/// Folders inside a home folder that hold mail, messages, passwords or cloud files.
const PROTECTED_NAMES: [&str; 9] =
    ["Mobile Documents", "CloudStorage", "Keychains", "Mail", "Messages", "Group Containers", "Containers", "Accounts", "Cookies"];

/// Packages: the Finder shows them as one file and everything inside belongs to the app or library.
const PACKAGE_EXTENSIONS: [&str; 4] = ["app", "photoslibrary", "musiclibrary", "tvlibrary"];

pub fn is_package(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| PACKAGE_EXTENSIONS.iter().any(|known| ext.eq_ignore_ascii_case(known)))
}

pub fn is_protected_system_path(path: &Path) -> bool {
    if path == Path::new("/") || PROTECTED_ROOTS.iter().any(|root| path.starts_with(root)) {
        return true;
    }
    // /private and /var hold system data, except the per-user temporary folders.
    for root in ["/private", "/var"] {
        if path.starts_with(root) && !path.starts_with(Path::new(root).join("folders")) && !path.starts_with("/private/var/folders") {
            return true;
        }
    }
    let home_library = library();
    if path.starts_with(&home_library) {
        let relative = path.strip_prefix(&home_library).unwrap_or(path);
        if relative.components().next().is_some_and(|first| PROTECTED_NAMES.iter().any(|name| first.as_os_str() == *name)) {
            return true;
        }
    }
    path.ancestors().any(is_package)
}

fn old_enough(meta: &fs::Metadata, min_age: Option<Duration>, now: SystemTime) -> bool {
    let Some(min_age) = min_age else { return true };
    let Some(cutoff) = now.checked_sub(min_age) else { return false };
    meta.modified().is_ok_and(|modified| modified <= cutoff)
}

fn collect_files(root: &Path, category: Category, filter: Filter, progress: &Progress, out: &mut Vec<Item>, skipped: &mut u64) {
    if is_protected_system_path(root) || !root.is_dir() {
        return;
    }
    progress.set_current(root);
    let now = SystemTime::now();
    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| !is_protected_system_path(entry.path()))
        .filter_map(Result::ok);
    for entry in walker {
        if progress.cancelled() {
            break;
        }
        if !entry.file_type().is_file() || entry.file_name() == ".DS_Store" {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if platform::is_cloud_or_system_file(&meta) {
            *skipped += 1;
            continue;
        }
        if meta.len() < filter.min_size || !old_enough(&meta, filter.min_age, now) {
            continue;
        }
        progress.files.fetch_add(1, Ordering::Relaxed);
        progress.bytes.fetch_add(meta.len(), Ordering::Relaxed);
        out.push(Item::new(entry.into_path(), meta.len(), category));
    }
}

// ------------------------------------------------------------- Locations

/// Folders in ~/Library/Caches that are listed elsewhere (browsers, developer tools)
/// or that belong to macOS itself, so "App caches" never counts them twice or touches them.
const CACHE_SKIPPED: [&str; 14] = [
    "Google",
    "Microsoft Edge",
    "BraveSoftware",
    "Firefox",
    "Mozilla",
    "Homebrew",
    "Yarn",
    "pip",
    "CocoaPods",
    "go-build",
    "org.swift.swiftpm",
    "CloudKit",
    "FamilyCircle",
    "GeoServices",
];

/// Browser caches in ~/Library/Caches.
pub fn browser_cache_dirs() -> Vec<(PathBuf, Category)> {
    let caches = library().join("Caches");
    vec![
        (caches.join("Google/Chrome"), Category::Chrome),
        (caches.join("Microsoft Edge"), Category::Edge),
        (caches.join("BraveSoftware/Brave-Browser"), Category::Brave),
        (caches.join("Firefox/Profiles"), Category::Firefox),
    ]
}

/// Render caches of Electron apps, kept in Application Support instead of Caches.
pub fn electron_cache_dirs() -> Vec<(PathBuf, Category)> {
    let support = library().join("Application Support");
    let mut dirs = Vec::new();
    for (app, category) in
        [("discord", Category::Discord), ("Slack", Category::Slack), ("Microsoft Teams", Category::Teams), ("Code", Category::VsCode)]
    {
        for cache in ["Cache", "Code Cache", "GPUCache", "DawnCache", "CachedData"] {
            dirs.push((support.join(app).join(cache), category));
        }
    }
    dirs
}

/// Each app's folder in ~/Library/Caches, except those listed elsewhere and Apple's own.
pub fn app_cache_dirs() -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(library().join("Caches")) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            !name.starts_with("com.apple.") && !CACHE_SKIPPED.iter().any(|skipped| name.eq_ignore_ascii_case(skipped))
        })
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    dirs
}

/// The Downloads folder.
pub fn downloads_dir() -> PathBuf {
    platform::home().join("Downloads")
}

const INSTALLER_EXTENSIONS: [&str; 4] = ["dmg", "pkg", "mpkg", "iso"];

fn old_downloaded_installers(progress: &Progress, out: &mut Vec<Item>, skipped: &mut u64) {
    let root = downloads_dir();
    if !root.is_dir() {
        return;
    }
    progress.set_current(&root);
    let now = SystemTime::now();
    let min_age = Some(DAY * OLD_INSTALLER_DAYS as u32);
    let walker = WalkDir::new(&root).follow_links(false).max_depth(3).into_iter().filter_entry(|entry| !is_package(entry.path()));
    for entry in walker.filter_map(Result::ok) {
        if progress.cancelled() {
            break;
        }
        let path = entry.path();
        let installer = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| INSTALLER_EXTENSIONS.iter().any(|known| ext.eq_ignore_ascii_case(known)));
        if !installer {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if platform::is_cloud_or_system_file(&meta) {
            *skipped += 1;
            continue;
        }
        if !old_enough(&meta, min_age, now) {
            continue;
        }
        progress.files.fetch_add(1, Ordering::Relaxed);
        progress.bytes.fetch_add(meta.len(), Ordering::Relaxed);
        let size = if meta.is_dir() { dir_size(path) } else { meta.len() };
        let mut item = if meta.is_dir() {
            Item::folder(entry.into_path(), size, Category::OldInstaller, None)
        } else {
            Item::new(entry.into_path(), size, Category::OldInstaller)
        };
        item.modified = meta.modified().ok();
        out.push(item);
    }
}

/// Logs in ~/Library/Logs, and crash reports in its DiagnosticReports folder.
fn old_logs(progress: &Progress, out: &mut Vec<Item>, skipped: &mut u64) {
    let logs = library().join("Logs");
    let filter = Filter { min_size: 0, min_age: Some(DAY * OLD_LOG_DAYS as u32) };
    let mut found = Vec::new();
    collect_files(&logs, Category::AppLog, filter, progress, &mut found, skipped);
    let reports = logs.join("DiagnosticReports");
    for item in &mut found {
        if item.path.starts_with(&reports) {
            item.category = Category::CrashReport;
        }
    }
    out.extend(found);
}

/// Xcode and developer tool caches, honouring the locations users may have customized.
pub fn dev_global_caches() -> Vec<(PathBuf, Category)> {
    let home = platform::home();
    let library = library();
    let custom_or = |var: &str, default: PathBuf| env_path(var).unwrap_or(default);
    let xcode = library.join("Developer/Xcode");
    let mut caches = vec![
        (xcode.join("DerivedData"), Category::DerivedData),
        (xcode.join("Archives"), Category::XcodeArchives),
        (library.join("Developer/CoreSimulator/Caches"), Category::SimulatorCaches),
        (custom_or("HOMEBREW_CACHE", library.join("Caches/Homebrew")), Category::Homebrew),
        (custom_or("npm_config_cache", home.join(".npm")).join("_cacache"), Category::Npm),
        (custom_or("YARN_CACHE_FOLDER", library.join("Caches/Yarn")), Category::Yarn),
        (library.join("pnpm/store"), Category::Pnpm),
        (custom_or("PIP_CACHE_DIR", library.join("Caches/pip")), Category::Pip),
        (library.join("Caches/CocoaPods"), Category::CocoaPods),
        (library.join("Caches/org.swift.swiftpm"), Category::SwiftPm),
        (custom_or("GRADLE_USER_HOME", home.join(".gradle")).join("caches"), Category::GradleCache),
        (home.join(".m2/repository"), Category::MavenRepo),
        (custom_or("GOCACHE", library.join("Caches/go-build")), Category::GoBuildCache),
        (custom_or("NUGET_PACKAGES", home.join(".nuget/packages")), Category::NuGetPackages),
        (custom_or("OLLAMA_MODELS", home.join(".ollama/models")), Category::OllamaModels),
        (home.join(".lmstudio/models"), Category::LmStudio),
        (home.join(".cache/lm-studio/models"), Category::LmStudio),
    ];
    // Support files for each iOS, watchOS and tvOS version a device was connected with.
    for platform in ["iOS DeviceSupport", "watchOS DeviceSupport", "tvOS DeviceSupport"] {
        caches.push((xcode.join(platform), Category::DeviceSupport));
    }
    let cargo = custom_or("CARGO_HOME", home.join(".cargo"));
    // Downloaded crates and git checkouts only; installed tools in `bin` are kept.
    for relative in ["registry/cache", "registry/src", "git/checkouts"] {
        caches.push((cargo.join(relative), Category::CargoCache));
    }
    let hf_home = custom_or("HF_HOME", home.join(".cache/huggingface"));
    caches.push((custom_or("HF_HUB_CACHE", hf_home.join("hub")), Category::HuggingFace));
    caches
}

/// Runs a scan on the calling thread. Call it from a worker thread.
pub fn run_scan(request: &ScanRequest, progress: &Progress) -> ScanResult {
    let mut items = Vec::new();
    let mut skipped_cloud = 0;
    match request {
        ScanRequest::Cleanup { temp_min_age_days } => {
            if let Some(temp) = temp_dir() {
                let filter = Filter { min_size: 0, min_age: Some(DAY * *temp_min_age_days as u32) };
                collect_files(&temp, Category::Temp, filter, progress, &mut items, &mut skipped_cloud);
            }
            let mut roots = browser_cache_dirs();
            roots.extend(electron_cache_dirs());
            roots.extend(app_cache_dirs().into_iter().map(|dir| (dir, Category::AppCache)));
            for (root, category) in roots {
                if progress.cancelled() {
                    break;
                }
                collect_files(&root, category, Filter::default(), progress, &mut items, &mut skipped_cloud);
            }
            if !progress.cancelled() {
                old_logs(progress, &mut items, &mut skipped_cloud);
            }
            if !progress.cancelled() {
                old_downloaded_installers(progress, &mut items, &mut skipped_cloud);
            }
        }
        ScanRequest::Duplicates { folder, min_size } => {
            let (found, skipped) = crate::duplicates::find(folder, *min_size, progress);
            items = found;
            skipped_cloud += skipped;
        }
        ScanRequest::DevCaches => {
            for (path, category) in dev_global_caches() {
                if progress.cancelled() {
                    break;
                }
                if category == Category::DeviceSupport {
                    // One row per OS version, so the versions still in use can be kept.
                    if let Ok(entries) = fs::read_dir(&path) {
                        for entry in entries.flatten() {
                            let modified = entry.metadata().ok().and_then(|meta| meta.modified().ok());
                            items.extend(folder_item(&entry.path(), category, modified, progress));
                        }
                    }
                } else if let Some(item) = folder_item(&path, category, None, progress) {
                    items.push(item);
                }
            }
        }
        ScanRequest::LargeFiles { folder, min_size } => {
            let filter = Filter { min_size: *min_size, min_age: None };
            collect_files(folder, Category::LargeFile, filter, progress, &mut items, &mut skipped_cloud);
        }
    }
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(item.path_lower.clone()));
    // Duplicates stay next to each other: sorted by size, then by the copy they match.
    items.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.keep.cmp(&b.keep)));
    ScanResult { items, cancelled: progress.cancelled(), skipped_cloud }
}

// ------------------------------------------------------------- Deletion

#[derive(Default, Debug)]
pub struct DeleteReport {
    pub deleted: Vec<PathBuf>,
    pub freed: u64,
    /// In use, locked or access denied.
    pub failed: usize,
    /// Already gone, or no longer the same kind of item.
    pub missing: usize,
    /// Items went to the Trash instead of being deleted for good.
    pub trashed: bool,
    /// One history entry per item, for the cleanup log.
    pub history: Vec<history::Entry>,
}

/// What the user chose to delete.
#[derive(Clone, Debug)]
pub struct DeleteTarget {
    pub path: PathBuf,
    pub category: Category,
    pub is_dir: bool,
    pub size: u64,
    /// For a duplicate: the copy that must still exist before this one is removed.
    pub keep: Option<PathBuf>,
}

impl From<&Item> for DeleteTarget {
    fn from(item: &Item) -> Self {
        Self { path: item.path.clone(), category: item.category, is_dir: item.is_dir, size: item.size, keep: item.keep.clone() }
    }
}

/// Deletes (or moves to the Trash) the chosen items. Each path is re-checked right before
/// removal: links, protected locations and cloud-only files are never removed, and a folder
/// is only removed when it was scanned as one.
pub fn delete_items(targets: Vec<DeleteTarget>, to_trash: bool) -> DeleteReport {
    let mut report = DeleteReport { trashed: to_trash, ..DeleteReport::default() };
    let temp_root = temp_dir();
    for target in targets {
        let DeleteTarget { path, category, is_dir, size, keep } = target;
        let label = category.label(true);
        let Ok(meta) = fs::symlink_metadata(&path) else {
            report.missing += 1;
            continue;
        };
        let right_kind = if is_dir { meta.is_dir() } else { meta.is_file() };
        if !right_kind || meta.file_type().is_symlink() {
            report.missing += 1;
            continue;
        }
        // Never remove the last copy: the kept copy must still be there, and be another file.
        let keep_missing = keep.as_ref().is_some_and(|keep| {
            !fs::symlink_metadata(keep).is_ok_and(|kept| kept.is_file() && kept.len() == meta.len())
                || fs::canonicalize(keep).ok() == fs::canonicalize(&path).ok()
        });
        let packaged = is_package(&path) && category != Category::OldInstaller;
        if keep_missing || packaged || is_protected_system_path(&path) || (!is_dir && platform::is_cloud_or_system_file(&meta)) {
            report.failed += 1;
            report.history.push(history::Entry::now(history::Action::Failed, size, label, path.display().to_string()));
            continue;
        }
        let size = if is_dir { size } else { meta.len() };
        let outcome = if to_trash {
            platform::move_to_trash(&path).map_err(std::io::Error::other)
        } else if is_dir {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        match outcome {
            Ok(()) => {
                report.freed += size;
                if category == Category::Temp {
                    if let Some(root) = &temp_root {
                        prune_empty_parents(&path, root);
                    }
                }
                let action = if to_trash { history::Action::Trashed } else { history::Action::Deleted };
                report.history.push(history::Entry::now(action, size, label, path.display().to_string()));
                report.deleted.push(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => report.missing += 1,
            Err(_) => {
                // A folder may be partly deleted when some files were locked.
                if is_dir && !to_trash {
                    report.freed += size.saturating_sub(dir_size(&path));
                }
                report.failed += 1;
                report.history.push(history::Entry::now(history::Action::Failed, size, label, path.display().to_string()));
            }
        }
    }
    report
}

/// Size of all files under `path`, without following links. Cloud-only files take no space.
pub fn dir_size(path: &Path) -> u64 {
    WalkDir::new(path)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .filter_map(|entry| entry.metadata().ok())
        .filter(|meta| !platform::is_cloud_placeholder(meta))
        .map(|meta| meta.len())
        .sum()
}

/// Removes now-empty folders between a deleted file and `root` (exclusive).
/// `remove_dir` only succeeds on empty folders, so nothing else can be removed.
fn prune_empty_parents(file: &Path, root: &Path) {
    let mut current = file.parent();
    while let Some(dir) = current {
        if dir == root || !dir.starts_with(root) || fs::remove_dir(dir).is_err() {
            break;
        }
        current = dir.parent();
    }
}

// ------------------------------------------------------------- Developer projects

/// What kind of build/dependency folder `dir` is, judging by its name and the
/// project files next to it. `None` for ordinary folders.
fn dev_folder_kind(dir: &Path) -> Option<Category> {
    let name = dir.file_name()?.to_str()?;
    let parent = dir.parent()?;
    let has = |file: &str| parent.join(file).is_file();
    let has_ext = |extensions: &[&str]| {
        fs::read_dir(parent)
            .map(|entries| {
                entries.flatten().any(|entry| {
                    let path = entry.path();
                    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| extensions.iter().any(|e| ext.eq_ignore_ascii_case(e)))
                })
            })
            .unwrap_or(false)
    };
    match name {
        "node_modules" if has("package.json") => Some(Category::NodeModules),
        ".next" if has("package.json") => Some(Category::NextBuild),
        "target" if has("Cargo.toml") => Some(Category::RustTarget),
        "bin" | "obj" if has_ext(&["csproj", "fsproj", "vbproj"]) => Some(Category::DotnetBuild),
        "Pods" if has("Podfile") => Some(Category::Pods),
        "build" | ".dart_tool" if has("pubspec.yaml") => Some(Category::FlutterBuild),
        "build" | ".gradle" if has("build.gradle") || has("build.gradle.kts") || has("settings.gradle") || has("settings.gradle.kts") => {
            Some(Category::GradleBuild)
        }
        "__pycache__" => Some(Category::PyCache),
        _ if dir.join("pyvenv.cfg").is_file() => Some(Category::PythonVenv),
        _ => None,
    }
}

/// Most recent change among the project's own files (the folder holding `dir`),
/// ignoring build output, so an old project with a fresh `node_modules` still counts as old.
fn project_last_change(dir: &Path) -> Option<SystemTime> {
    let parent = dir.parent()?;
    fs::read_dir(parent)
        .ok()?
        .flatten()
        .filter(|entry| entry.path() != dir)
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            if meta.is_dir() && dev_folder_kind(&entry.path()).is_some() {
                return None;
            }
            meta.modified().ok()
        })
        .max()
}

fn folder_item(path: &Path, category: Category, modified: Option<SystemTime>, progress: &Progress) -> Option<Item> {
    if !path.is_dir() || is_protected_system_path(path) {
        return None;
    }
    progress.set_current(path);
    let size = dir_size(path);
    if size == 0 {
        return None;
    }
    progress.files.fetch_add(1, Ordering::Relaxed);
    progress.bytes.fetch_add(size, Ordering::Relaxed);
    Some(Item::folder(path.to_path_buf(), size, category, modified))
}

/// Folders where apps, games and macOS keep their own files. A `node_modules` in there
/// belongs to an app, not to a project of the user, so the cleanup wizard never looks inside.
const APP_FOLDER_NAMES: [&str; 6] = ["Library", "Applications", "Steam", "SteamLibrary", "Epic Games", "Parallels"];

/// Old project build folders under each root, for the cleanup wizard. App folders, app
/// bundles and hidden folders such as `.vscode` are skipped.
pub fn wizard_dev_projects(roots: &[PathBuf], min_age_days: u64, progress: &Progress) -> Vec<Item> {
    let mut items = Vec::new();
    for root in roots {
        if progress.cancelled() {
            break;
        }
        dev_projects(root, DAY * min_age_days as u32, progress, &mut items);
    }
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(item.path_lower.clone()));
    items.sort_by_key(|item| std::cmp::Reverse(item.size));
    items
}

fn dev_projects(root: &Path, min_age: Duration, progress: &Progress, out: &mut Vec<Item>) {
    if is_protected_system_path(root) || !root.is_dir() {
        return;
    }
    let cutoff = SystemTime::now().checked_sub(min_age);
    let mut walker = WalkDir::new(root).follow_links(false).into_iter();
    while let Some(entry) = walker.next() {
        if progress.cancelled() {
            break;
        }
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_dir() {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy();
        if is_protected_system_path(path) || name == ".git" {
            walker.skip_current_dir();
            continue;
        }
        progress.set_current(path);
        let Some(category) = dev_folder_kind(path) else {
            let app_folder = name.starts_with('.') || APP_FOLDER_NAMES.iter().any(|app| name.eq_ignore_ascii_case(app));
            if entry.depth() > 0 && app_folder {
                walker.skip_current_dir();
            }
            continue;
        };
        // Never look inside a build folder: it can be huge and holds nested projects.
        walker.skip_current_dir();
        // Fall back to the folder's own date when the project has no other files.
        let last_change = project_last_change(path).or_else(|| entry.metadata().ok().and_then(|meta| meta.modified().ok()));
        let old_enough = match (cutoff, last_change) {
            (Some(cutoff), Some(changed)) => changed <= cutoff,
            (None, _) | (_, None) => true,
        };
        if old_enough {
            out.extend(folder_item(path, category, last_change, progress));
        }
    }
}

pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100.0 || value.fract() < 0.05 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("smc-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn system_paths_are_protected() {
        for path in [
            "/System/Library/Caches/x",
            "/Library/Caches/com.app/x",
            "/Applications/Safari.app/Contents/x",
            "/usr/local/lib/node_modules",
            "/private/var/log/system.log",
            "/var/db/x",
            "/Users/me/Downloads/Tool.app/Contents/Resources/node_modules",
            "/Users/me/Pictures/Photos Library.photoslibrary/originals/a.jpg",
        ] {
            assert!(is_protected_system_path(Path::new(path)), "{path} should be protected");
        }
    }

    #[test]
    fn user_paths_are_not_protected() {
        for path in
            ["/var/folders/xy/abc/T/a.tmp", "/private/var/folders/xy/abc/T/a.tmp", "/Users/me/Downloads/macOS.dmg", "/Volumes/Data/code/x"]
        {
            assert!(!is_protected_system_path(Path::new(path)), "{path} should not be protected");
        }
    }

    #[test]
    fn home_library_secrets_are_protected() {
        let library = library();
        assert!(is_protected_system_path(&library.join("Mobile Documents/com~apple~CloudDocs/a.pdf")));
        assert!(is_protected_system_path(&library.join("Keychains/login.keychain-db")));
        assert!(!is_protected_system_path(&library.join("Caches/com.spotify.client/Data/x")));
    }

    #[test]
    fn risk_follows_category() {
        assert_eq!(Category::Chrome.risk(), Risk::Normal);
        assert_eq!(Category::DerivedData.risk(), Risk::Normal);
        assert_eq!(Category::XcodeArchives.risk(), Risk::Warning);
        assert_eq!(Category::Temp.risk(), Risk::Warning);
        assert_eq!(Category::LargeFile.risk(), Risk::Dangerous);
    }

    #[test]
    fn sizes_are_formatted() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(500 * 1024 * 1024), "500 MB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024), "3 GB");
    }

    #[test]
    fn large_file_scan_respects_threshold() {
        let dir = scratch_dir("large");
        fs::write(dir.join("small.bin"), vec![0u8; 10]).unwrap();
        fs::write(dir.join("big.bin"), vec![0u8; 4096]).unwrap();
        let progress = Progress::default();
        let result = run_scan(&ScanRequest::LargeFiles { folder: dir.clone(), min_size: 1024 }, &progress);
        assert_eq!(result.items.len(), 1);
        assert!(result.items[0].path.ends_with("big.bin"));
        assert_eq!(result.items[0].risk(), Risk::Dangerous);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn age_filter_skips_recent_files() {
        let dir = scratch_dir("age");
        fs::write(dir.join("fresh.tmp"), b"x").unwrap();
        let progress = Progress::default();
        let mut out = Vec::new();
        let mut skipped = 0;
        collect_files(&dir, Category::Temp, Filter { min_size: 0, min_age: Some(DAY) }, &progress, &mut out, &mut skipped);
        assert!(out.is_empty());
        collect_files(&dir, Category::Temp, Filter::default(), &progress, &mut out, &mut skipped);
        assert_eq!(out.len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn finds_build_folders_and_skips_app_folders() {
        let root = scratch_dir("dev");
        for project in ["code/site", "Library/tool", ".vscode/extensions/ext", "Downloads/Tool.app/Contents/Resources"] {
            let dir = root.join(project);
            fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
            fs::write(dir.join("package.json"), b"{}").unwrap();
            fs::write(dir.join("node_modules/pkg/index.js"), vec![0u8; 100]).unwrap();
        }
        let ios = root.join("code/ios");
        fs::create_dir_all(ios.join("Pods/Lib")).unwrap();
        fs::write(ios.join("Podfile"), b"").unwrap();
        fs::write(ios.join("Pods/Lib/a.m"), vec![0u8; 300]).unwrap();
        // A folder named Pods without a Podfile is not touched.
        fs::create_dir_all(root.join("music/Pods")).unwrap();
        fs::write(root.join("music/Pods/song.mp3"), vec![0u8; 50]).unwrap();

        let progress = Progress::default();
        let found = wizard_dev_projects(std::slice::from_ref(&root), 0, &progress);
        let paths: Vec<PathBuf> = found.iter().map(|item| item.path.clone()).collect();
        assert_eq!(paths, vec![ios.join("Pods"), root.join("code/site/node_modules")]);
        assert!(wizard_dev_projects(std::slice::from_ref(&root), 30, &progress).is_empty());

        let targets: Vec<DeleteTarget> = found.iter().map(DeleteTarget::from).collect();
        let report = delete_items(targets, false);
        assert_eq!((report.deleted.len(), report.freed), (2, 400));
        assert!(ios.join("Podfile").exists());
        assert!(root.join("music/Pods/song.mp3").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn symlinks_and_wrong_kinds_are_not_deleted() {
        let root = scratch_dir("links");
        fs::write(root.join("file"), b"x").unwrap();
        std::os::unix::fs::symlink(root.join("file"), root.join("link")).unwrap();
        let target = |path: PathBuf, is_dir| DeleteTarget { path, category: Category::NodeModules, is_dir, size: 1, keep: None };
        let report = delete_items(vec![target(root.join("link"), false), target(root.join("file"), true)], false);
        assert_eq!(report.missing, 2);
        assert!(root.join("file").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn duplicate_copy_needs_the_kept_copy() {
        let root = scratch_dir("keep");
        fs::write(root.join("copy"), b"same").unwrap();
        let target =
            DeleteTarget { path: root.join("copy"), category: Category::Duplicate, is_dir: false, size: 4, keep: Some(root.join("gone")) };
        let report = delete_items(vec![target], false);
        assert_eq!(report.failed, 1);
        assert!(root.join("copy").exists());
        fs::remove_dir_all(root).unwrap();
    }
}
