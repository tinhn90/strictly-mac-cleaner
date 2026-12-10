# Strictly Mac Cleaner

A lightweight macOS cleanup utility built with Rust. Strictly Mac Cleaner helps you review caches, logs and developer leftovers and find large files, without touching macOS system files, your keychains, Mail, Messages, Photos or iCloud Drive.

It is the macOS sibling of [Strictly Window Cleaner](https://github.com/tinhn90/strictly-window-cleaner) and works the same way: a step-by-step cleanup wizard, plus tools for decisions you make item by item.

![Strictly Mac Cleaner cleanup wizard](assets/screenshots/overview.png)

> The app can permanently delete files and run macOS cleanup tasks with administrator rights. Review every scan result before confirming, keep a Time Machine backup of important data, and read the [Disclaimer](#disclaimer) before use.

## Features

### Cleanup wizard

The main screen is a step-by-step wizard. It scans, shows what it found one step at a time, cleans everything you chose in one go, and ends with a report.

1. **Disks.** The start-up disk (Macintosh HD) is always scanned; old project builds are only searched for in your home folder there. Tick other volumes under `/Volumes` to also look for build folders of old projects on them. Choose the sections to include: **Temporary files & caches** (always on), **For developers**, and **macOS cleanup (administrator)**. Advanced options set the minimum age of temporary files (1, 3, 7, or 30 days) and of old projects (30, 90, 180, or 365 days).
2. **Temporary files & caches.** App caches in `~/Library/Caches` (Apple's own `com.apple.*` folders are skipped), browser caches (Chrome, Edge, Brave, Firefox), Discord, Slack, Teams and VS Code caches, your temporary folder, logs in `~/Library/Logs` and crash reports older than 30 days, `.dmg`, `.pkg`, `.mpkg` and `.iso` files in Downloads unchanged for 30 days, and the Trash.
3. **For developers** (if chosen). Build folders of old projects, global tool caches, Xcode data, downloaded AI models, unavailable simulators and Docker (see below).
4. **macOS cleanup** (if chosen). macOS's own logs and caches, with administrator rights (see below).
5. **Confirm.** A summary of everything chosen and the space it should free.
6. **Report.** Files and folders deleted, space freed per section, free space on Macintosh HD before and after, anything that failed, and links to the other tools.

On every review step, items are grouped by kind (for example "Chrome cache" or "Xcode DerivedData"). Groups marked **Safe** (recognized caches that are rebuilt automatically) are ticked by default. Groups marked **Review** (temporary files, logs, crash reports, old installers, Xcode archives and device support files, AI models, Python environments, the Maven repository, NuGet packages, the Trash, Docker images and volumes, and macOS tasks that remove snapshots or installers) start unticked: tick them one by one, or tick **Clean this whole group**. Expand a group to see its largest items and show them in the Finder. Files chosen in the wizard are deleted permanently.

### For developers

- **Xcode:** DerivedData, Archives (Review: they hold the builds you shipped), iOS/watchOS/tvOS DeviceSupport (one row per OS version), simulator caches, and `xcrun simctl delete unavailable` for simulators whose runtime is no longer installed.
- **Global caches**, one row each: Homebrew, npm, Yarn, pnpm, pip, CocoaPods, Swift Package Manager, Gradle, Maven, Cargo downloads (installed tools in `~/.cargo/bin` are kept), the Go build cache and NuGet packages. Custom locations set through each tool's environment variable are honored.
- **Old projects:** build output and dependencies in projects not changed for the chosen time. A folder is only recognized next to its project file: `node_modules` and `.next` (package.json), `target` (Cargo.toml), `bin` and `obj` (.csproj), `build` and `.gradle` (Gradle), `Pods` (Podfile), Flutter `build` and `.dart_tool` (pubspec.yaml), Python virtual environments (pyvenv.cfg) and `__pycache__`. `~/Library`, `Applications`, game libraries, app bundles and hidden folders are skipped, and the scan never looks inside these folders or inside `.git`.
- **AI models:** Ollama, Hugging Face and LM Studio downloads, marked Review because a deleted model must be downloaded again.
- **Docker:** cleaned with Docker's own `prune` commands after a `docker system df` overview. Stopped containers, dangling images and build cache are chosen by default; all unused images and unused volumes must be chosen explicitly. Docker Desktop must be running. The app finds `docker` in Homebrew and Docker Desktop's folders even when started from the Finder.

### macOS cleanup (administrator)

macOS asks for your administrator password **once** for everything chosen. The app runs a fixed shell script built only from the commands below, through `osascript … with administrator privileges`; nothing from file names or scan results is placed in it.

| Task | Default | What it does |
| --- | --- | --- |
| Old system logs | Safe | Deletes compressed logs (`.gz`, `.bz2`) in `/private/var/log` older than 7 days. |
| Old system crash reports | Safe | Deletes files in `/Library/Logs/DiagnosticReports` older than 30 days. |
| Old system caches | Review | Deletes files in `/Library/Caches` unchanged for 30 days, skipping `com.apple.*`. |
| Local Time Machine snapshots | Review | `tmutil thinlocalsnapshots /` — removes local snapshots; backups on your Time Machine disk are untouched. |
| Old macOS installers | Review | Removes `Install macOS ….app` from `/Applications`. |

### Large and duplicate files

- Find large files (100 MB, 250 MB, 500 MB, 1 GB, or 5 GB and up) in a folder you choose.
- Find duplicate files (1 MB, 10 MB, 100 MB, or 1 GB and up). Files are grouped by size, then by a hash of their first 64 KB, and finally compared byte by byte. In each group the oldest copy is kept and only the extra copies are listed. `node_modules`, `Library`, hidden folders and packages such as `.app` and `.photoslibrary` are skipped.
- Nothing is selected for you. Large files and duplicate copies go to the Trash by default (through the Finder, so **Put Back** works); you can choose to delete permanently instead.

### Disk usage

- See free space on Macintosh HD and every mounted volume.
- Analyze a disk or folder and drill down through folders sorted by size. This page only reads and never deletes. Cloud-only iCloud Drive files count as zero, because they take no local space.

### Applications

- Apps in `/Applications` and `~/Applications`, sorted by size, with the date each was last opened. Apple's own apps are not listed.
- **Move to Trash…** moves an app to the Trash with the Finder (it can be put back). Settings and data in `~/Library` are kept.

### Cleanup history

Every deletion, move to the Trash, macOS cleanup, Docker cleanup and simulator cleanup is logged to `~/Library/Application Support/StrictlyMacCleaner/history.csv`, which opens in Numbers or Excel.

## Safety

The app never deletes from `/System`, `/Library` (outside the administrator tasks above), `/Applications`, `/usr`, `/bin`, `/sbin`, `/opt`, `/etc` or `/private` (except your own temporary folder), never enters an app bundle or the Photos/Music/TV libraries, and never touches these folders in `~/Library`: Mobile Documents (iCloud Drive), CloudStorage, Keychains, Mail, Messages, Group Containers, Containers, Accounts and Cookies. Cloud-only files are left alone, and symbolic links are deleted as links, never followed.

Some data can only be read after you give the app **Full Disk Access** (System Settings › Privacy & Security). Without it, the Trash size is unknown and a few folders are skipped; nothing else changes.

## Install

1. Download `Strictly-Mac-Cleaner.zip` from [Releases](https://github.com/tinhn90/strictly-mac-cleaner/releases) and unzip it. It is a universal app for Apple silicon and Intel Macs running macOS 11 or later.
2. Drag **Strictly Mac Cleaner.app** to Applications.
3. The app is **not signed with an Apple Developer ID or notarized**, so macOS blocks the first launch. Open it once, then go to **System Settings › Privacy & Security** and click **Open Anyway** (on macOS 14 and earlier you can also right-click the app and choose **Open**).

Compare the download with the `.sha256` file from the release: `shasum -a 256 Strictly-Mac-Cleaner.zip`.

The first time the app moves something to the Trash, macOS asks whether it may control the Finder. Allow it, or moving to the Trash and emptying the Trash will fail.

## Build from source

```bash
cargo run --release
```

To build the universal `.app` and `.zip` like the release does (on a Mac):

```bash
packaging/bundle.sh
```

The UI also builds on Linux for development; macOS-only features (Finder, administrator tasks, `tmutil`, `xcrun`) report that they are unavailable there.

## Disclaimer

This software is provided "as is", without warranty of any kind. You use it at your own risk. The authors are not liable for any data loss or damage. Always review what will be deleted and keep backups of important data.

**Tiếng Việt:** Phần mềm được cung cấp "nguyên trạng", không kèm bảo hành. Bạn tự chịu rủi ro khi sử dụng. Tác giả không chịu trách nhiệm cho mọi mất mát dữ liệu hay hư hỏng. Hãy luôn xem kỹ những gì sẽ bị xóa và sao lưu dữ liệu quan trọng (Time Machine).

## Credits

The bundled Noto Sans font is under the SIL Open Font License (`assets/OFL.txt`).
