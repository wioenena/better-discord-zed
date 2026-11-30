//! Minimal, process-free git metadata reader (branch + remote URL).

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitInfo {
    pub branch: Option<String>,
    pub repository_url: Option<String>,
}

/// Finds the repo containing `workspace` (dir itself or a parent) and reads branch + normalised remote URL.
/// Returns None if no repository is found. Never panics, never spawns processes.
pub fn read_git(workspace: &Path) -> Option<GitInfo> {
    let (git_dir, common_dir) = find_git_dir(workspace)?;
    let branch = std::fs::read_to_string(git_dir.join("HEAD"))
        .ok()
        .and_then(|h| parse_head(&h));
    let repository_url = std::fs::read_to_string(common_dir.join("config"))
        .ok()
        .and_then(|c| remote_url(&c))
        .and_then(|u| normalize_remote(&u));
    Some(GitInfo {
        branch,
        repository_url,
    })
}

fn find_git_dir(start: &Path) -> Option<(PathBuf, PathBuf)> {
    for dir in start.ancestors() {
        let dot = dir.join(".git");
        if dot.is_dir() {
            return Some((dot.clone(), dot));
        }
        if dot.is_file() {
            let text = std::fs::read_to_string(&dot).ok()?;
            let target = text
                .lines()
                .find_map(|l| l.trim().strip_prefix("gitdir:"))?;
            let target = Path::new(target.trim());
            let git_dir = if target.is_absolute() {
                target.to_path_buf()
            } else {
                dir.join(target)
            };
            let common = std::fs::read_to_string(git_dir.join("commondir"))
                .ok()
                .map(|c| git_dir.join(c.trim()))
                .unwrap_or_else(|| git_dir.clone());
            return Some((git_dir, common));
        }
    }
    None
}

fn parse_head(head: &str) -> Option<String> {
    let head = head.trim();
    if let Some(r) = head.strip_prefix("ref:") {
        let r = r.trim();
        let b = r.strip_prefix("refs/heads/").unwrap_or(r);
        return (!b.is_empty()).then(|| b.to_string());
    }
    if head.len() >= 7 && head.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(head[..7].to_string());
    }
    None
}

fn remote_url(config: &str) -> Option<String> {
    let mut current: Option<String> = None;
    let mut remotes: Vec<(String, String)> = Vec::new();
    for line in config.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(h) = line.strip_prefix('[') {
            let h = h.split(']').next().unwrap_or("").trim();
            current = h
                .strip_prefix("remote")
                .map(str::trim)
                .filter(|r| r.starts_with('"'))
                .map(|r| r.trim_matches('"').to_string());
            continue;
        }
        if let (Some(name), Some((k, v))) = (&current, line.split_once('=')) {
            if k.trim().eq_ignore_ascii_case("url") {
                remotes.push((name.clone(), v.trim().to_string()));
            }
        }
    }
    remotes
        .iter()
        .find(|(n, _)| n == "origin")
        .or_else(|| remotes.first())
        .map(|(_, u)| u.clone())
}

/// Normalises a git remote to `https://host/owner/repo`; None if not convertible.
pub fn normalize_remote(url: &str) -> Option<String> {
    let url = url.trim();
    let (host_part, path) = if let Some((scheme, rest)) = url.split_once("://") {
        if !matches!(scheme, "http" | "https" | "ssh" | "git") {
            return None;
        }
        rest.split_once('/')?
    } else {
        if url.starts_with('/') || url.starts_with('.') {
            return None;
        }
        let (h, p) = url.split_once(':')?;
        if h.contains('/') || h.contains('\\') || p.starts_with('\\') || p.starts_with('/') {
            return None;
        }
        (h, p)
    };
    let host = host_part.rsplit('@').next()?;
    let host = host.split(':').next()?;
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    if host.len() < 2 || !path.contains('/') || path.ends_with('/') {
        return None;
    }
    // Never risk leaking credentials or tokens: reject anything unusual left in the path.
    if path.contains(['@', '?', '#']) {
        return None;
    }
    Some(format!("https://{host}/{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    static N: AtomicU32 = AtomicU32::new(0);

    struct Tmp(PathBuf);
    impl Tmp {
        fn new() -> Tmp {
            let p = std::env::temp_dir().join(format!(
                "bd-git-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn mk_repo(root: &Path, head: &str, config: &str) {
        let g = root.join(".git");
        fs::create_dir_all(&g).unwrap();
        fs::write(g.join("HEAD"), head).unwrap();
        fs::write(g.join("config"), config).unwrap();
    }

    #[test]
    fn branch_from_head() {
        let t = Tmp::new();
        mk_repo(&t.0, "ref: refs/heads/feature/x\n", "");
        let i = read_git(&t.0).unwrap();
        assert_eq!(i.branch.as_deref(), Some("feature/x"));
        assert_eq!(i.repository_url, None);
    }

    #[test]
    fn detached_head_short_sha() {
        let t = Tmp::new();
        mk_repo(&t.0, "0123456789abcdef0123456789abcdef01234567\n", "");
        assert_eq!(read_git(&t.0).unwrap().branch.as_deref(), Some("0123456"));
    }

    #[test]
    fn searches_parents() {
        let t = Tmp::new();
        mk_repo(&t.0, "ref: refs/heads/main\n", "");
        let sub = t.0.join("a/b");
        fs::create_dir_all(&sub).unwrap();
        assert_eq!(read_git(&sub).unwrap().branch.as_deref(), Some("main"));
    }

    #[test]
    fn gitdir_file_worktree() {
        let t = Tmp::new();
        mk_repo(
            &t.0,
            "ref: refs/heads/main\n",
            "[remote \"origin\"]\n\turl = git@github.com:o/r.git\n",
        );
        let wtg = t.0.join(".git/worktrees/wt");
        fs::create_dir_all(&wtg).unwrap();
        fs::write(wtg.join("HEAD"), "ref: refs/heads/wt-branch\n").unwrap();
        fs::write(wtg.join("commondir"), "../..\n").unwrap();
        let wt = t.0.join("wtdir");
        fs::create_dir_all(&wt).unwrap();
        fs::write(wt.join(".git"), format!("gitdir: {}\n", wtg.display())).unwrap();
        let i = read_git(&wt).unwrap();
        assert_eq!(i.branch.as_deref(), Some("wt-branch"));
        assert_eq!(i.repository_url.as_deref(), Some("https://github.com/o/r"));
    }

    #[test]
    fn origin_preferred_over_other_remote() {
        let t = Tmp::new();
        mk_repo(
            &t.0,
            "ref: refs/heads/main\n",
            "[remote \"up\"]\n\turl = https://h.com/a/b\n# c\n[remote \"origin\"]\n\t; c\n\turl = https://h.com/o/r.git\n",
        );
        assert_eq!(
            read_git(&t.0).unwrap().repository_url.as_deref(),
            Some("https://h.com/o/r")
        );
    }

    #[test]
    fn first_remote_when_no_origin() {
        let t = Tmp::new();
        mk_repo(
            &t.0,
            "ref: refs/heads/main\n",
            "[core]\n\turl = https://nope.com/x/y\n[remote \"up\"]\n\turl = https://h.com/a/b\n[remote \"z\"]\n\turl = https://h.com/c/d\n",
        );
        assert_eq!(
            read_git(&t.0).unwrap().repository_url.as_deref(),
            Some("https://h.com/a/b")
        );
    }

    #[test]
    fn no_repo_returns_none() {
        let t = Tmp::new();
        // temp dir ancestors might hold a repo on odd machines; nested dir is still expected clean
        assert_eq!(read_git(&t.0), None);
    }

    #[test]
    fn normalize_cases() {
        assert_eq!(normalize_remote("https://u:pa/ss@github.com/o/r.git"), None);
        assert_eq!(normalize_remote("https://github.com/o/r?token=x"), None);
        let n = normalize_remote;
        assert_eq!(
            n("git@github.com:o/r.git").as_deref(),
            Some("https://github.com/o/r")
        );
        assert_eq!(
            n("ssh://git@gitlab.com:2222/o/r.git").as_deref(),
            Some("https://gitlab.com/o/r")
        );
        assert_eq!(
            n("https://user:tok@github.com/o/r.git").as_deref(),
            Some("https://github.com/o/r")
        );
        assert_eq!(
            n("https://github.com/o/r").as_deref(),
            Some("https://github.com/o/r")
        );
        assert_eq!(n("file:///x"), None);
        assert_eq!(n("/local/path"), None);
    }
}
