//! Read-only disk usage analysis: how much space each folder takes.

use crate::{platform, scan::Progress};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

/// Files at least this big are listed by name; smaller ones are summed up.
const LISTED_FILE_MIN: u64 = 1024 * 1024;
/// Largest files kept per folder.
const LISTED_FILES_PER_DIR: usize = 30;

#[derive(Clone, Debug)]
pub struct DirNode {
    pub name: String,
    pub parent: Option<usize>,
    /// Total size, including every subfolder.
    pub size: u64,
    /// Number of files, including every subfolder.
    pub files: u64,
    /// Subfolders, largest first.
    pub children: Vec<usize>,
    /// Largest files directly in this folder, largest first.
    pub top_files: Vec<(String, u64)>,
    /// Size of the files directly in this folder that are not in `top_files`.
    pub other_files: u64,
    /// The folder could not be read (usually: needs administrator rights).
    pub denied: bool,
}

pub struct Tree {
    /// `nodes[0]` is the root. Children always come after their parent.
    pub nodes: Vec<DirNode>,
    pub root_path: PathBuf,
    pub denied: u64,
    pub cancelled: bool,
}

impl Tree {
    pub fn path_of(&self, index: usize) -> PathBuf {
        let mut names = Vec::new();
        let mut current = Some(index);
        while let Some(i) = current {
            if i == 0 {
                break;
            }
            names.push(self.nodes[i].name.as_str());
            current = self.nodes[i].parent;
        }
        let mut path = self.root_path.clone();
        for name in names.into_iter().rev() {
            path.push(name);
        }
        path
    }

    /// The chain of folders from the root to `index`, root first.
    pub fn ancestors(&self, index: usize) -> Vec<usize> {
        let mut chain = vec![index];
        let mut current = self.nodes[index].parent;
        while let Some(i) = current {
            chain.push(i);
            current = self.nodes[i].parent;
        }
        chain.reverse();
        chain
    }
}

fn node(name: String, parent: Option<usize>) -> DirNode {
    DirNode { name, parent, size: 0, files: 0, children: Vec::new(), top_files: Vec::new(), other_files: 0, denied: false }
}

/// Walks `root` without following links or junctions and adds up folder sizes.
/// Cloud-only (iCloud Drive and other File Provider) files count as zero, because they take no local space.
pub fn analyze(root: &Path, progress: &Progress) -> Tree {
    let mut nodes = vec![node(root.display().to_string(), None)];
    let mut denied = 0;
    let mut stack = vec![(0usize, root.to_path_buf())];
    while let Some((index, dir)) = stack.pop() {
        if progress.cancelled() {
            break;
        }
        if let Ok(mut current) = progress.current.lock() {
            *current = dir.display().to_string();
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => {
                nodes[index].denied = true;
                denied += 1;
                continue;
            }
        };
        let mut files: Vec<(String, u64)> = Vec::new();
        let mut file_count = 0;
        for entry in entries.flatten() {
            // DirEntry::metadata does not follow links, so junctions show up as links.
            let Ok(meta) = entry.metadata() else { continue };
            let kind = meta.file_type();
            if kind.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if kind.is_dir() {
                nodes.push(node(name, Some(index)));
                let child = nodes.len() - 1;
                nodes[index].children.push(child);
                stack.push((child, entry.path()));
            } else if kind.is_file() {
                let size = if platform::is_cloud_placeholder(&meta) { 0 } else { meta.len() };
                file_count += 1;
                progress.files.fetch_add(1, Ordering::Relaxed);
                progress.bytes.fetch_add(size, Ordering::Relaxed);
                files.push((name, size));
            }
        }
        files.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
        let own: u64 = files.iter().map(|(_, size)| size).sum();
        let listed: Vec<_> = files.into_iter().filter(|(_, size)| *size >= LISTED_FILE_MIN).take(LISTED_FILES_PER_DIR).collect();
        let listed_size: u64 = listed.iter().map(|(_, size)| size).sum();
        let node = &mut nodes[index];
        node.size = own;
        node.files = file_count;
        node.other_files = own - listed_size;
        node.top_files = listed;
    }
    // Children come after their parent, so one backwards pass adds every subtree up.
    for index in (1..nodes.len()).rev() {
        let (size, files) = (nodes[index].size, nodes[index].files);
        if let Some(parent) = nodes[index].parent {
            nodes[parent].size += size;
            nodes[parent].files += files;
        }
    }
    for index in 0..nodes.len() {
        let mut children = std::mem::take(&mut nodes[index].children);
        children.sort_by_key(|&child| std::cmp::Reverse(nodes[child].size));
        nodes[index].children = children;
    }
    Tree { nodes, root_path: root.to_path_buf(), denied, cancelled: progress.cancelled() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_nested_folders() {
        let root = std::env::temp_dir().join(format!("swc-analyze-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::create_dir_all(root.join("c")).unwrap();
        fs::write(root.join("top.bin"), vec![0u8; 10]).unwrap();
        fs::write(root.join("a/one.bin"), vec![0u8; 100]).unwrap();
        fs::write(root.join("a/b/big.bin"), vec![0u8; 2 * 1024 * 1024]).unwrap();
        fs::write(root.join("c/two.bin"), vec![0u8; 5]).unwrap();
        let tree = analyze(&root, &Progress::default());
        let total = 10 + 100 + 2 * 1024 * 1024 + 5;
        assert_eq!(tree.nodes[0].size, total);
        assert_eq!(tree.nodes[0].files, 4);
        // Largest child first.
        let first = tree.nodes[0].children[0];
        assert_eq!(tree.nodes[first].name, "a");
        assert_eq!(tree.nodes[first].size, 100 + 2 * 1024 * 1024);
        let b = tree.nodes[first].children[0];
        assert_eq!(tree.nodes[b].top_files, vec![("big.bin".to_string(), 2 * 1024 * 1024)]);
        assert_eq!(tree.path_of(b), root.join("a").join("b"));
        assert_eq!(tree.ancestors(b), vec![0, first, b]);
        // Small files are summed, not listed.
        assert!(tree.nodes[0].top_files.is_empty());
        assert_eq!(tree.nodes[0].other_files, 10);
        fs::remove_dir_all(root).unwrap();
    }
}
