//! Parallel disk scan. Sizes are allocated blocks (what `du` reports), not logical length.

use rayon::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::os::macos::fs::MetadataExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// Files below this size are merged into one "small files" node to keep memory low.
const SMALL_FILE: u64 = 1 << 20;
const SF_DATALESS: u32 = 0x4000_0000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tag {
    None,
    /// Rebuilt automatically by the tool that made it.
    Safe(&'static str),
    /// Usually rebuildable, but look first.
    Check(&'static str),
    Worktree,
}

#[derive(Debug)]
pub struct Node {
    pub name: String,
    /// Real file name when `name` is not valid UTF-8.
    raw: Option<std::ffi::OsString>,
    pub size: u64,
    pub files: u64,
    pub is_dir: bool,
    /// Aggregate of small files: not a real path, so it cannot be opened or deleted.
    pub synthetic: bool,
    pub tag: Tag,
    pub children: Vec<Node>,
}

impl Node {
    /// A slice that stands for space, not for a file.
    pub fn synthetic(name: &str, size: u64) -> Node {
        Node {
            name: name.to_owned(),
            raw: None,
            size,
            files: 0,
            is_dir: false,
            synthetic: true,
            tag: Tag::None,
            children: Vec::new(),
        }
    }

    pub fn os_name(&self) -> &std::ffi::OsStr {
        self.raw.as_deref().unwrap_or(self.name.as_ref())
    }
}

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub errors: AtomicU64,
    /// The part of `errors` that macOS privacy protection refused (EPERM). The rest is
    /// mostly root-only folders, which no user permission opens.
    pub blocked: AtomicU64,
    pub cancel: AtomicBool,
}

struct Ctx<'a> {
    progress: &'a Progress,
    devices: Vec<u64>,
    skip: Vec<PathBuf>,
    home: PathBuf,
    hardlinks: Mutex<HashSet<(u64, u64)>>,
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into())
}

pub fn scan(root: &Path, progress: &Progress) -> std::io::Result<Node> {
    let meta = fs::metadata(root)?;
    if !meta.is_dir() {
        return Err(std::io::Error::other("bukan folder"));
    }
    fs::read_dir(root)?; // fail loudly if the root itself is unreadable
    let mut devices = vec![meta.dev()];
    let mut skip = Vec::new();
    if root == Path::new("/") {
        // "/" is the sealed system volume; user folders are firmlinks into the Data volume.
        if let Ok(data) = fs::metadata("/System/Volumes/Data") {
            devices.push(data.dev());
        }
        skip.push(PathBuf::from("/System/Volumes"));
    }
    let ctx = Ctx {
        progress,
        devices,
        skip,
        home: home(),
        hardlinks: Default::default(),
    };
    let pool = rayon::ThreadPoolBuilder::new()
        .stack_size(16 << 20)
        .build()
        .map_err(std::io::Error::other)?;
    let name = root.to_string_lossy().into_owned();
    Ok(pool.install(|| scan_dir(&ctx, root, name, None, Tag::None)))
}

fn scan_dir(
    ctx: &Ctx,
    path: &Path,
    name: String,
    raw: Option<std::ffi::OsString>,
    mut tag: Tag,
) -> Node {
    let mut node = Node {
        name,
        raw,
        size: 0,
        files: 0,
        is_dir: true,
        synthetic: false,
        tag,
        children: Vec::new(),
    };
    if ctx.progress.cancel.load(Relaxed) {
        return node;
    }
    let entries = match fs::read_dir(path) {
        Ok(e) => e,
        Err(e) => {
            ctx.progress.errors.fetch_add(1, Relaxed);
            if e.raw_os_error() == Some(libc::EPERM) {
                ctx.progress.blocked.fetch_add(1, Relaxed);
            }
            return node;
        }
    };

    let mut names = HashSet::new();
    let mut dirs = Vec::new();
    let (mut small_size, mut small_count) = (0u64, 0u64);
    for entry in entries {
        // DirEntry::metadata does not follow symlinks.
        let Ok((entry, meta)) = entry.and_then(|e| e.metadata().map(|m| (e, m))) else {
            ctx.progress.errors.fetch_add(1, Relaxed);
            continue;
        };
        let os = entry.file_name();
        if let Some(n) = os.to_str() {
            names.insert(n.to_owned());
        }
        if meta.is_dir() {
            let child = entry.path();
            // Do not cross into other volumes, or pull cloud-only folders down.
            if !ctx.devices.contains(&meta.dev())
                || meta.st_flags() & SF_DATALESS != 0
                || ctx.skip.contains(&child)
            {
                continue;
            }
            dirs.push((child, os));
            continue;
        }
        if os == ".git" && meta.is_file() && is_linked_worktree(&entry.path()) {
            tag = Tag::Worktree;
        }
        let mut size = meta.blocks() * 512;
        if meta.nlink() > 1
            && !ctx
                .hardlinks
                .lock()
                .unwrap()
                .insert((meta.dev(), meta.ino()))
        {
            size = 0;
        }
        ctx.progress.files.fetch_add(1, Relaxed);
        ctx.progress.bytes.fetch_add(size, Relaxed);
        node.size += size;
        node.files += 1;
        if size >= SMALL_FILE {
            let (name, raw) = split_name(os);
            node.children.push(Node {
                name,
                raw,
                size,
                files: 1,
                is_dir: false,
                synthetic: false,
                tag: Tag::None,
                children: Vec::new(),
            });
        } else {
            small_size += size;
            small_count += 1;
        }
    }
    node.tag = tag;

    let subdirs: Vec<Node> = dirs
        .into_par_iter()
        .map(|(child, os)| {
            let (name, raw) = split_name(os);
            let tag = classify(&ctx.home, &child, &name, &names);
            scan_dir(ctx, &child, name, raw, tag)
        })
        .collect();
    for d in subdirs {
        node.size += d.size;
        node.files += d.files;
        node.children.push(d);
    }
    if small_count > 0 {
        node.children.push(Node {
            name: format!("({small_count} file kecil)"),
            raw: None,
            size: small_size,
            files: small_count,
            is_dir: false,
            synthetic: true,
            tag: Tag::None,
            children: Vec::new(),
        });
    }
    node.children.sort_unstable_by(|a, b| b.size.cmp(&a.size));
    node.children.shrink_to_fit();
    node
}

fn split_name(os: std::ffi::OsString) -> (String, Option<std::ffi::OsString>) {
    match os.into_string() {
        Ok(s) => (s, None),
        Err(os) => (os.to_string_lossy().into_owned(), Some(os)),
    }
}

/// A linked worktree has a `.git` *file* pointing into `<repo>/.git/worktrees/`.
/// Submodules point into `.git/modules/` and are not matched.
fn is_linked_worktree(dot_git: &Path) -> bool {
    fs::read_to_string(dot_git).is_ok_and(|s| s.starts_with("gitdir:") && s.contains("/worktrees/"))
}

/// `siblings` are the names next to this folder; they confirm which tool made it.
fn classify(home: &Path, path: &Path, name: &str, siblings: &HashSet<String>) -> Tag {
    let has = |n: &str| siblings.contains(n);
    if let Some(parent) = path.parent() {
        if parent == home.join("Library/Caches") || parent == home.join(".cache") {
            return Tag::Check("cache aplikasi");
        }
        if parent == home.join("Library/pnpm") && name == "store" {
            return Tag::Check("store pnpm");
        }
        if parent == home.join("Library/Developer/Xcode") && name == "DerivedData" {
            return Tag::Safe("Xcode DerivedData");
        }
        if (parent == home.join(".npm") && name == "_cacache")
            || (parent == home.join(".cargo") && name == "registry")
        {
            return Tag::Safe("cache paket");
        }
    }
    // Apps and editor extensions ship their own node_modules, venvs and builds: nothing
    // rebuilds those, so the name rules apply only to the user's own projects.
    let installed = [
        "/Applications",
        "/Library",
        "/System",
        "/usr",
        "/opt",
        "/private",
    ]
    .iter()
    .any(|p| path.starts_with(p))
        || path.strip_prefix(home).is_ok_and(|rel| {
            rel.iter().next().is_some_and(|first| {
                first == "Library" || first.as_encoded_bytes().starts_with(b".")
            })
        });
    if installed {
        return Tag::None;
    }
    match name {
        "node_modules" if has("package.json") => Tag::Safe("node_modules"),
        "target" if has("Cargo.toml") => Tag::Safe("Rust target"),
        ".next" | ".nuxt" | ".turbo" | ".svelte-kit" if has("package.json") => {
            Tag::Safe("cache build web")
        }
        "Pods" if has("Podfile") => Tag::Safe("CocoaPods"),
        ".gradle" if has("build.gradle") || has("build.gradle.kts") || has("settings.gradle") => {
            Tag::Safe("cache Gradle")
        }
        "__pycache__" => Tag::Safe("cache Python"),
        ".venv" | "venv" if has("requirements.txt") || has("pyproject.toml") => {
            Tag::Check("virtualenv Python")
        }
        "build" | "dist" | "out" if has("package.json") || has("pubspec.yaml") => {
            Tag::Check("hasil build")
        }
        "vendor" if has("composer.json") => Tag::Check("Composer vendor"),
        _ => Tag::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_apps_are_not_artifacts() {
        let home = Path::new("/Users/a");
        let siblings = HashSet::from(["package.json".to_owned()]);
        let tag = |p: &str| classify(home, Path::new(p), "node_modules", &siblings);
        for p in [
            "/Users/a/.vscode/extensions/x/node_modules",
            "/Users/a/Library/Application Support/x/node_modules",
            "/Applications/X.app/Contents/node_modules",
        ] {
            assert_eq!(tag(p), Tag::None, "{p}");
        }
        assert_eq!(
            tag("/Users/a/code/x/.claude/worktrees/y/node_modules"),
            Tag::Safe("node_modules")
        );
    }

    #[test]
    fn sizes_tags_and_hardlinks() {
        let dir = std::env::temp_dir().join(format!("lapang-scan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("node_modules/x")).unwrap();
        fs::create_dir_all(dir.join("target")).unwrap(); // no Cargo.toml: not an artifact
        fs::write(dir.join("package.json"), "{}").unwrap();
        fs::write(dir.join("node_modules/x/big"), vec![1u8; 3 << 20]).unwrap();
        fs::hard_link(dir.join("node_modules/x/big"), dir.join("target/link")).unwrap();
        std::os::unix::fs::symlink("/usr", dir.join("outside")).unwrap();

        let tree = scan(&dir, &Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(tree.size >= 3 << 20 && tree.size < 4 << 20, "{}", tree.size);
        let tag = |n: &str| tree.children.iter().find(|c| c.name == n).unwrap().tag;
        assert_eq!(tag("node_modules"), Tag::Safe("node_modules"));
        assert_eq!(tag("target"), Tag::None);
        assert!(
            !tree
                .children
                .iter()
                .any(|c| c.name == "outside" && c.is_dir)
        );
    }
}
