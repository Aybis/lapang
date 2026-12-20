//! Is a linked worktree safe to remove: clean, merged and pushed?

use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, Default)]
pub struct Status {
    /// Reasons it is not safe. Empty means clean, merged and pushed.
    pub problems: Vec<String>,
    /// Ignored files that are not build output (e.g. `.env`): they exist only here.
    pub ignored: Vec<String>,
}

impl Status {
    pub fn safe(&self) -> bool {
        self.problems.is_empty()
    }
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        // fsmonitor is a command taken from the scanned repo's config: never run it.
        .args(["--no-optional-locks", "-c", "core.fsmonitor=false", "-C"])
        .arg(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
}

pub fn check(dir: &Path) -> Status {
    let mut st = Status::default();
    let Some(porcelain) = git(dir, &["status", "--porcelain", "--ignored"]) else {
        st.problems
            .push("git status gagal (repo utama hilang?)".into());
        return st;
    };
    let mut changed = 0;
    for line in porcelain.lines() {
        match line.strip_prefix("!! ") {
            Some(path) if !is_build_output(path) => st.ignored.push(path.to_owned()),
            Some(_) => {}
            None => changed += 1,
        }
    }
    if changed > 0 {
        st.problems
            .push(format!("{changed} perubahan belum di-commit"));
    }

    let default = git(
        dir,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    );
    let bases: Vec<&str> = default
        .as_deref()
        .into_iter()
        .chain(["origin/main", "origin/master", "main", "master"])
        .filter(|b| git(dir, &["rev-parse", "--verify", "--quiet", b]).is_some())
        .collect();
    if !bases
        .iter()
        .any(|b| git(dir, &["merge-base", "--is-ancestor", "HEAD", b]).is_some())
    {
        // A squash or rebase merge also lands here: git cannot prove it.
        st.problems.push("belum merged ke branch utama".into());
    }
    if git(dir, &["branch", "-r", "--contains", "HEAD"]).is_none_or(|s| s.is_empty()) {
        st.problems.push("belum di-push".into());
    }
    if let Some(gitdir) = git(dir, &["rev-parse", "--absolute-git-dir"])
        && Path::new(&gitdir).join("locked").exists()
    {
        st.problems.push("worktree di-lock".into());
    }
    st
}

fn is_build_output(path: &str) -> bool {
    let name = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path);
    matches!(
        name,
        "node_modules"
            | "target"
            | ".next"
            | ".turbo"
            | "dist"
            | "build"
            | "Pods"
            | "__pycache__"
            | ".DS_Store"
            | ".gradle"
            | "coverage"
    )
}

/// The repository's shared git dir, needed to unregister a worktree after it is trashed.
pub fn common_dir(dir: &Path) -> Option<PathBuf> {
    git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .map(PathBuf::from)
}

/// Removes the registration of one worktree whose folder is already gone.
/// Unlike `git worktree prune` this touches no other entry.
pub fn unregister(common: &Path, worktree: &Path) -> Result<(), String> {
    if worktree.exists() {
        return Err("folder masih ada".into());
    }
    let out = Command::new("git")
        .arg("--git-dir")
        .arg(common)
        .args(["worktree", "remove"])
        .arg(worktree)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn run(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            ok.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&ok.stderr)
        );
    }

    #[test]
    fn worktree_states_and_unregister() {
        let tmp = std::env::temp_dir().join(format!("lapang-git-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let (remote, repo, wt) = (tmp.join("remote.git"), tmp.join("repo"), tmp.join("wt"));
        fs::create_dir_all(&remote).unwrap();
        fs::create_dir_all(&repo).unwrap();
        run(&remote, &["init", "--bare", "-b", "main"]);
        run(&repo, &["init", "-b", "main"]);
        fs::write(repo.join(".gitignore"), ".env\nnode_modules\n").unwrap();
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-m", "a"]);
        run(
            &repo,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        run(&repo, &["push", "origin", "main"]);
        run(
            &repo,
            &["worktree", "add", "-b", "feat", wt.to_str().unwrap()],
        );

        assert!(check(&wt).safe(), "{:?}", check(&wt).problems);

        fs::write(wt.join(".env"), "A=1").unwrap();
        fs::create_dir(wt.join("node_modules")).unwrap();
        fs::write(wt.join("node_modules/x"), "").unwrap();
        assert_eq!(check(&wt).ignored, [".env"]);

        fs::write(wt.join("new"), "x").unwrap();
        assert_eq!(check(&wt).problems, ["1 perubahan belum di-commit"]);

        run(&wt, &["add", "new"]);
        run(&wt, &["commit", "-m", "b"]);
        assert_eq!(
            check(&wt).problems,
            ["belum merged ke branch utama", "belum di-push"]
        );

        let common = common_dir(&wt).unwrap();
        assert!(unregister(&common, &wt).is_err());
        fs::remove_dir_all(&wt).unwrap();
        unregister(&common, &wt).unwrap();
        let list = git(&repo, &["worktree", "list"]).unwrap();
        assert_eq!(list.lines().count(), 1, "{list}");
        fs::remove_dir_all(&tmp).unwrap();
    }
}
