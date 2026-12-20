//! Operations on the scanned tree that the UI and the text report share.

use crate::scan::{Node, Tag};
use std::path::{Path, PathBuf};

/// Position in the tree: child indices from the root.
pub type Id = Vec<usize>;

pub fn get<'a>(root: &'a Node, id: &[usize]) -> &'a Node {
    id.iter().fold(root, |n, &i| &n.children[i])
}

pub fn path_of(root: &Node, root_path: &Path, id: &[usize]) -> PathBuf {
    let mut path = root_path.to_path_buf();
    let mut node = root;
    for &i in id {
        node = &node.children[i];
        path.push(node.os_name());
    }
    path
}

pub fn find(root: &Node, root_path: &Path, path: &Path) -> Option<Id> {
    let mut node = root;
    let mut id = Id::new();
    for part in path.strip_prefix(root_path).ok()?.iter() {
        let i = node
            .children
            .iter()
            .position(|c| !c.synthetic && c.os_name() == part)?;
        node = &node.children[i];
        id.push(i);
    }
    Some(id)
}

/// Adds the part of `used` that the scan did not account for as its own slice.
pub fn add_hidden(tree: &mut Node, used: u64) {
    let hidden = used.saturating_sub(tree.size);
    if hidden < 1_000_000_000 {
        return;
    }
    let at = tree.children.partition_point(|c| c.size >= hidden);
    tree.children.insert(
        at,
        Node::synthetic("(tersembunyi: swap, sistem, tak terbaca)", hidden),
    );
    tree.size += hidden;
}

/// Space available the way Finder counts it, purgeable space included.
pub fn available(path: &Path) -> Option<u64> {
    use objc2_foundation::{
        NSNumber, NSString, NSURL, NSURLVolumeAvailableCapacityForImportantUsageKey,
    };
    let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
    let mut value = None;
    // SAFETY: the key is a Foundation constant and `value` is a valid out-pointer.
    unsafe {
        url.getResourceValue_forKey_error(
            &mut value,
            NSURLVolumeAvailableCapacityForImportantUsageKey,
        )
    }
    .ok()?;
    let bytes = value?.downcast::<NSNumber>().ok()?.unsignedLongLongValue();
    // Volumes without the notion report zero.
    (bytes > 0).then_some(bytes)
}

pub fn remove(root: &mut Node, id: &[usize]) {
    let target = get(root, id);
    let (size, files) = (target.size, target.files);
    let Some((&last, parents)) = id.split_last() else {
        return;
    };
    let mut node = root;
    for &i in parents {
        node.size -= size;
        node.files -= files;
        node = &mut node.children[i];
    }
    node.size -= size;
    node.files -= files;
    node.children.remove(last);
}

/// Smaller build folders are not worth a row. Worktrees are always listed.
const MIN_CANDIDATE: u64 = 50_000_000;

/// Outermost tagged folders, largest first. A worktree is listed, and so are the
/// build folders inside it; nothing inside a build folder is listed again.
pub fn candidates(root: &Node) -> Vec<Id> {
    fn walk(node: &Node, id: &mut Id, out: &mut Vec<(u64, Id)>) {
        for (i, child) in node.children.iter().enumerate() {
            id.push(i);
            if child.tag == Tag::Worktree || (child.tag != Tag::None && child.size >= MIN_CANDIDATE)
            {
                out.push((child.size, id.clone()));
            }
            if matches!(child.tag, Tag::None | Tag::Worktree) {
                walk(child, id, out);
            }
            id.pop();
        }
    }
    let mut out = Vec::new();
    walk(root, &mut Vec::new(), &mut out);
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter().map(|(_, id)| id).collect()
}

/// Refuses anything that is not clearly the user's own data or an app.
pub fn can_trash(path: &Path, scan_root: &Path, home: &Path) -> Result<(), &'static str> {
    if path == scan_root {
        return Err("folder yang sedang di-scan");
    }
    if let Ok(rel) = path.strip_prefix(home) {
        let parts: Vec<_> = rel.components().map(|c| c.as_os_str()).collect();
        return match parts.as_slice() {
            [] => Err("folder home"),
            [a] if [
                "Library",
                "Desktop",
                "Documents",
                "Downloads",
                "Pictures",
                "Music",
                "Movies",
                "Applications",
                "Public",
                ".ssh",
                ".Trash",
            ]
            .iter()
            .any(|p| *a == *p) =>
            {
                Err("folder bawaan macOS")
            }
            [a, _] if *a == "Library" => Err("folder sistem di Library"),
            [a, ..] if *a == ".Trash" || *a == ".ssh" => Err("dilindungi"),
            _ => Ok(()),
        };
    }
    let depth = path.components().count();
    if (path.starts_with("/Volumes") && depth > 3)
        || (path.starts_with("/Applications") && depth > 2)
    {
        return Ok(());
    }
    Err("di luar folder home: hapus lewat Finder kalau memang perlu")
}

pub fn human(bytes: u64) -> String {
    // Decimal units, the same as Finder and DaisyDisk.
    let mut v = bytes as f64;
    for unit in ["B", "kB", "MB", "GB"] {
        if v < 999.5 {
            return if v < 10.0 && unit != "B" {
                format!("{v:.1} {unit}")
            } else {
                format!("{v:.0} {unit}")
            };
        }
        v /= 1000.0;
    }
    format!("{v:.1} TB")
}

/// (free, total) bytes of the volume holding `path`.
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is NUL-terminated and `s` is a valid out-pointer.
    (unsafe { libc::statfs(c.as_ptr(), &mut s) } == 0)
        .then(|| (s.f_bavail * s.f_bsize as u64, s.f_blocks * s.f_bsize as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_and_hidden() {
        let mut root = Node::synthetic("/", 5_000_000_000);
        root.synthetic = false;
        let mut users = Node::synthetic("Users", 5_000_000_000);
        users.synthetic = false;
        root.children.push(users);
        let path = Path::new("/");
        assert_eq!(find(&root, path, Path::new("/Users")), Some(vec![0]));
        assert_eq!(find(&root, path, Path::new("/nope")), None);
        add_hidden(&mut root, 12_000_000_000);
        assert_eq!(root.size, 12_000_000_000);
        assert!(root.children[0].synthetic);
        assert_eq!(find(&root, path, Path::new("/Users")), Some(vec![1]));
    }

    #[test]
    fn protected_paths() {
        let home = Path::new("/Users/a");
        let ok = |p: &str| can_trash(Path::new(p), Path::new("/"), home).is_ok();
        for p in [
            "/",
            "/Users",
            "/Users/a",
            "/Users/a/Library",
            "/Users/a/Library/Caches",
            "/Users/a/Documents",
            "/Users/a/.ssh/id",
            "/System/x",
            "/usr/local",
            "/Volumes/D",
        ] {
            assert!(!ok(p), "{p}");
        }
        for p in [
            "/Users/a/Library/Caches/x",
            "/Users/a/code/app",
            "/Users/a/Downloads/x.dmg",
            "/Applications/X.app",
            "/Volumes/D/x",
        ] {
            assert!(ok(p), "{p}");
        }
    }
}
