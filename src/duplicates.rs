//! Finds files with exactly the same contents.
//!
//! Files are first grouped by size, then by a hash of their first 64 KB, and finally
//! compared byte by byte, so two files are only reported when every byte matches.
//! In each group one copy is kept (the oldest, the one most likely to be the
//! original) and the other copies are listed for the user to review.

use crate::{
    platform,
    scan::{self, Category, Item, Progress},
};
use std::{
    collections::{hash_map::DefaultHasher, HashMap},
    fs::File,
    hash::Hasher,
    io::{BufReader, Read},
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    time::SystemTime,
};
use walkdir::WalkDir;

const HEAD: usize = 64 * 1024;
/// Folders full of files that are identical on purpose or managed by apps (package
/// stores, version control, app data). Folders whose name starts with a dot are
/// skipped too: they belong to tools (.git, .cache, .ollama, …).
const SKIPPED_FOLDERS: [&str; 2] = ["node_modules", "library"];

struct Candidate {
    path: PathBuf,
    modified: Option<SystemTime>,
}

fn head_hash(path: &Path) -> Option<u64> {
    let mut buffer = vec![0u8; HEAD];
    let mut file = File::open(path).ok()?;
    let mut filled = 0;
    while filled < HEAD {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(_) => return None,
        }
    }
    let mut hasher = DefaultHasher::new();
    hasher.write(&buffer[..filled]);
    Some(hasher.finish())
}

/// True when both files have exactly the same bytes.
pub fn same_contents(a: &Path, b: &Path, progress: &Progress) -> bool {
    let (Ok(a), Ok(b)) = (File::open(a), File::open(b)) else { return false };
    let (mut a, mut b) = (BufReader::with_capacity(HEAD, a), BufReader::with_capacity(HEAD, b));
    let (mut left, mut right) = (vec![0u8; HEAD], vec![0u8; HEAD]);
    loop {
        if progress.cancelled() {
            return false;
        }
        let Ok(read) = read_full(&mut a, &mut left) else { return false };
        let Ok(other) = read_full(&mut b, &mut right) else { return false };
        if read != other || left[..read] != right[..other] {
            return false;
        }
        if read == 0 {
            return true;
        }
    }
}

fn read_full(reader: &mut impl Read, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    Ok(filled)
}

/// Scans `root` for duplicate files of at least `min_size` bytes. Returns the extra
/// copies (each with the path of the copy that is kept) and the number of cloud-only
/// or system files that were left out.
pub fn find(root: &Path, min_size: u64, progress: &Progress) -> (Vec<Item>, u64) {
    let mut skipped = 0;
    let mut by_size: HashMap<u64, Vec<Candidate>> = HashMap::new();
    if scan::is_protected_system_path(root) || !root.is_dir() {
        return (Vec::new(), 0);
    }
    #[cfg(unix)]
    let mut seen_inodes = std::collections::HashSet::new();
    let walker = WalkDir::new(root).follow_links(false).into_iter().filter_entry(|entry| {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        // App bundles and photo libraries are packages: their files belong to the app.
        let package = name.ends_with(".app") || name.ends_with(".photoslibrary") || name.ends_with(".musiclibrary");
        let skipped_folder = entry.depth() > 0 && (name.starts_with('.') || package || SKIPPED_FOLDERS.contains(&name.as_str()));
        !(entry.file_type().is_dir() && skipped_folder) && !scan::is_protected_system_path(entry.path())
    });
    for entry in walker.filter_map(Result::ok) {
        if progress.cancelled() {
            break;
        }
        if !entry.file_type().is_file() || entry.file_name() == ".DS_Store" {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if platform::is_cloud_or_system_file(&meta) {
            skipped += 1;
            continue;
        }
        if meta.len() < min_size.max(1) {
            continue;
        }
        // Hard links share their data: deleting one frees nothing.
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if !seen_inodes.insert((meta.dev(), meta.ino())) {
                continue;
            }
        }
        progress.files.fetch_add(1, Ordering::Relaxed);
        by_size.entry(meta.len()).or_default().push(Candidate { path: entry.into_path(), modified: meta.modified().ok() });
    }
    progress.bytes.store(0, Ordering::Relaxed);
    let mut items = Vec::new();
    let mut groups: Vec<(u64, Vec<Candidate>)> = by_size.into_iter().filter(|(_, files)| files.len() > 1).collect();
    // Biggest first, so stopping early still shows the most useful results.
    groups.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
    for (size, files) in groups {
        if progress.cancelled() {
            break;
        }
        let mut by_head: HashMap<u64, Vec<Candidate>> = HashMap::new();
        for file in files {
            if let Some(hash) = head_hash(&file.path) {
                by_head.entry(hash).or_default().push(file);
            }
        }
        for (_, files) in by_head.into_iter().filter(|(_, files)| files.len() > 1) {
            // Split into classes of identical files, comparing with each class's first file.
            let mut classes: Vec<Vec<Candidate>> = Vec::new();
            for file in files {
                if let Some(path) = file.path.parent() {
                    progress_set(progress, path);
                }
                match classes.iter_mut().find(|class| same_contents(&class[0].path, &file.path, progress)) {
                    Some(class) => class.push(file),
                    None => classes.push(vec![file]),
                }
            }
            for mut class in classes.into_iter().filter(|class| class.len() > 1) {
                // Keep the oldest copy; on a tie, the one with the shortest path.
                class.sort_by(|a, b| {
                    a.modified
                        .cmp(&b.modified)
                        .then_with(|| a.path.as_os_str().len().cmp(&b.path.as_os_str().len()))
                        .then_with(|| a.path.cmp(&b.path))
                });
                let keep = class[0].path.clone();
                for copy in class.into_iter().skip(1) {
                    progress.bytes.fetch_add(size, Ordering::Relaxed);
                    let mut item = Item::new(copy.path, size, Category::Duplicate);
                    item.modified = copy.modified;
                    item.keep = Some(keep.clone());
                    items.push(item);
                }
            }
        }
    }
    (items, skipped)
}

fn progress_set(progress: &Progress, path: &Path) {
    if let Ok(mut current) = progress.current.lock() {
        *current = path.display().to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finds_only_byte_identical_files() {
        let dir = std::env::temp_dir().join(format!("swc-dupes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("a/b")).unwrap();
        fs::create_dir_all(dir.join("node_modules")).unwrap();
        fs::create_dir_all(dir.join(".cache")).unwrap();
        let mut data = vec![7u8; 200_000];
        fs::write(dir.join("photo.jpg"), &data).unwrap();
        fs::write(dir.join("a/b/photo (copy).jpg"), &data).unwrap();
        fs::write(dir.join("node_modules/photo.jpg"), &data).unwrap();
        fs::write(dir.join(".cache/photo.jpg"), &data).unwrap();
        // Same size and same first 64 KB, different last byte: not a duplicate.
        data[199_999] = 8;
        fs::write(dir.join("a/almost.jpg"), &data).unwrap();
        fs::write(dir.join("tiny1.txt"), b"same").unwrap();
        fs::write(dir.join("tiny2.txt"), b"same").unwrap();

        let progress = Progress::default();
        let (items, _) = find(&dir, 1024, &progress);
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.category, Category::Duplicate);
        assert_eq!(item.size, 200_000);
        let pair = [item.path.clone(), item.keep.clone().unwrap()];
        assert!(pair.contains(&dir.join("photo.jpg")));
        assert!(pair.contains(&dir.join("a/b/photo (copy).jpg")));

        let (small, _) = find(&dir, 0, &progress);
        assert_eq!(small.len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }
}
