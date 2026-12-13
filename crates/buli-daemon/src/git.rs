//! Git and GitHub, by shelling out to `git` and `gh` (same approach as Orca).

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tokio::process::Command;

pub async fn run_in(dir: &Path, program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program)
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("PATH", crate::agents_detect::augmented_path())
        .output()
        .await
        .map_err(|e| anyhow!("{program} is not available: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!("{}", if err.is_empty() { format!("{program} {} failed", args.first().unwrap_or(&"")) } else { err });
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

pub async fn git(dir: &Path, args: &[&str]) -> Result<String> {
    run_in(dir, "git", args).await
}

pub async fn current_branch(repo: &Path) -> Result<String> {
    let b = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    Ok(b.trim().to_string())
}

/// origin's default branch if known, else main/master if they exist, else the current branch.
pub async fn default_branch(repo: &Path) -> Result<String> {
    if let Ok(r) = git(repo, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]).await {
        if let Some(b) = r.trim().strip_prefix("origin/") {
            return Ok(b.to_string());
        }
    }
    for b in ["main", "master"] {
        if git(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{b}")]).await.is_ok() {
            return Ok(b.to_string());
        }
    }
    current_branch(repo).await
}

pub async fn branches(repo: &Path) -> Result<Vec<String>> {
    let out = git(repo, &["for-each-ref", "--format=%(refname:short)", "--sort=-committerdate", "refs/heads"]).await?;
    Ok(out.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
}

/// `<repo>/.worktrees/<name>` on a new branch from `base`. The folder is kept out of git via `.git/info/exclude`.
pub async fn worktree_add(repo: &Path, branch: &str, base: &str) -> Result<PathBuf> {
    let name = crate::util::slug(branch.rsplit('/').next().unwrap_or(branch), 48);
    if name.is_empty() {
        bail!("Invalid branch name");
    }
    let dir = repo.join(".worktrees");
    std::fs::create_dir_all(&dir)?;
    exclude_worktrees(repo).await;
    let mut path = dir.join(&name);
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{name}-{n}"));
        n += 1;
    }
    let p = path.to_string_lossy().to_string();
    if git(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).await.is_ok() {
        // Branch already exists: check it out instead of creating it.
        git(repo, &["worktree", "add", &p, branch]).await?;
    } else {
        git(repo, &["worktree", "add", "--no-track", "-b", branch, &p, base]).await?;
    }
    Ok(path)
}

/// Copied into a new worktree when neither the space nor its project sets its own list.
pub const DEFAULT_WORKTREE_COPY: &str = ".env*";

/// Pattern lines (gitignore-like) as git pathspecs: a pattern without a slash matches at any depth,
/// a leading `/` anchors it at the repository root, a trailing `/` takes the whole folder.
/// Blank lines, `#` comments and anything reaching outside the repository are dropped.
pub fn worktree_copy_pathspecs(list: &str) -> Vec<String> {
    list.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with(':') && !l.starts_with('~'))
        .filter(|l| !l.split('/').any(|part| part == ".."))
        .map(|l| {
            let anchored = l.starts_with('/');
            let mut pat = l.trim_start_matches('/').to_string();
            if pat.ends_with('/') {
                pat.push_str("**");
            }
            if !anchored && !l.trim_end_matches('/').contains('/') {
                pat = format!("**/{pat}");
            }
            format!(":(glob){pat}")
        })
        .filter(|p| p != ":(glob)" && p != ":(glob)**/")
        .collect()
}

/// Copies the untracked and ignored files of `repo` matching `list` into the new worktree `dest`
/// (tracked files are already there). Files inside ignored folders such as node_modules/ are not
/// looked into, and a file already in `dest` is left alone. Returns the paths copied.
pub async fn copy_into_worktree(repo: &Path, dest: &Path, list: &str) -> Result<Vec<String>> {
    let specs = worktree_copy_pathspecs(list);
    if specs.is_empty() {
        return Ok(vec![]);
    }
    let mut args = vec!["ls-files", "-z", "--others", "--exclude-standard"];
    let tail: Vec<&str> = std::iter::once("--").chain(specs.iter().map(String::as_str)).chain(std::iter::once(":(exclude).worktrees")).collect();
    // Untracked files, then ignored ones (`--directory` keeps git out of ignored folders).
    let untracked = git(repo, &[args.as_slice(), tail.as_slice()].concat()).await?;
    args.extend(["--ignored", "--directory"]);
    let ignored = git(repo, &[args.as_slice(), tail.as_slice()].concat()).await?;
    let mut copied = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for rel in untracked.split('\0').chain(ignored.split('\0')) {
        if rel.is_empty() || rel.ends_with('/') || !seen.insert(rel) {
            continue;
        }
        let (src, dst) = (repo.join(rel), dest.join(rel));
        if !src.is_file() || dst.exists() {
            continue;
        }
        if let Some(dir) = dst.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::copy(&src, &dst)?;
        copied.push(rel.to_string());
    }
    Ok(copied)
}

async fn exclude_worktrees(repo: &Path) {
    let Ok(common) = git(repo, &["rev-parse", "--git-common-dir"]).await else { return };
    let common = repo.join(common.trim());
    let file = common.join("info").join("exclude");
    let cur = std::fs::read_to_string(&file).unwrap_or_default();
    if !cur.lines().any(|l| l.trim() == ".worktrees/" || l.trim() == ".worktrees") {
        std::fs::create_dir_all(common.join("info")).ok();
        std::fs::write(&file, format!("{}{}.worktrees/\n", cur, if cur.ends_with('\n') || cur.is_empty() { "" } else { "\n" })).ok();
    }
}

pub async fn worktree_remove(repo: &Path, path: &Path) -> Result<()> {
    if !path.exists() {
        git(repo, &["worktree", "prune"]).await.ok();
        return Ok(());
    }
    git(repo, &["worktree", "remove", "--force", &path.to_string_lossy()]).await?;
    Ok(())
}

pub async fn worktree_list(repo: &Path) -> Result<Vec<Value>> {
    let out = git(repo, &["worktree", "list", "--porcelain"]).await?;
    let mut list = Vec::new();
    let mut cur = json!({});
    for line in out.lines().chain(std::iter::once("")) {
        if line.is_empty() {
            if cur.get("path").is_some() {
                list.push(cur);
            }
            cur = json!({});
        } else if let Some(p) = line.strip_prefix("worktree ") {
            cur["path"] = json!(p);
        } else if let Some(b) = line.strip_prefix("branch ") {
            cur["branch"] = json!(b.trim_start_matches("refs/heads/"));
        } else if line == "detached" {
            cur["branch"] = json!("(detached)");
        }
    }
    Ok(list)
}

/// The commit changes are measured against: merge-base with `base` when there is one, else HEAD.
async fn compare_ref(cwd: &Path, base: Option<&str>) -> String {
    if let Some(b) = base {
        if let Ok(mb) = git(cwd, &["merge-base", "HEAD", b]).await {
            return mb.trim().to_string();
        }
    }
    "HEAD".to_string()
}

/// Files changed in the working tree compared with the base: `[{path, add, del, kind}]`.
/// `uncommitted`: compared with HEAD instead, so only what is not committed yet.
pub async fn changes(cwd: &Path, base: Option<&str>, uncommitted: bool) -> Result<Vec<Value>> {
    let against = if uncommitted { "HEAD".to_string() } else { compare_ref(cwd, base).await };
    let numstat = git(cwd, &["diff", "--numstat", "-z", &against]).await.unwrap_or_default();
    let status = git(cwd, &["diff", "--name-status", "-z", &against]).await.unwrap_or_default();
    let (kinds, numstat_entries) = {
        let mut kinds = std::collections::HashMap::new();
        let codes: Vec<&str> = status.split('\0').collect();
        let mut i = 0;
        while i < codes.len() {
            let code = codes[i];
            i += 1;
            if code.is_empty() {
                continue;
            }
            let c = code.chars().next().unwrap_or('M');
            if c == 'R' || c == 'C' {
                i += 1; // old path
            }
            if let Some(path) = codes.get(i) {
                kinds.insert(path.to_string(), match c { 'A' => "added", 'D' => "deleted", _ => "modified" });
            }
            i += 1;
        }
        let entries: Vec<String> = numstat.split('\0').map(|s| s.to_string()).collect();
        (kinds, entries)
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < numstat_entries.len() {
        let entry = &numstat_entries[i];
        i += 1;
        if entry.is_empty() {
            continue;
        }
        let mut f = entry.splitn(3, '\t');
        let (a, d, path) = (f.next().unwrap_or("0"), f.next().unwrap_or("0"), f.next().unwrap_or(""));
        let path = if path.is_empty() {
            // rename: next two entries are old path, new path
            let new = numstat_entries.get(i + 1).cloned().unwrap_or_default();
            i += 2;
            new
        } else {
            path.to_string()
        };
        if path.is_empty() || path.starts_with(".worktrees/") {
            continue;
        }
        let kind = kinds.get(&path).copied().unwrap_or("modified");
        out.push(json!({ "path": path, "add": a.parse::<i64>().unwrap_or(0), "del": d.parse::<i64>().unwrap_or(0), "kind": kind }));
    }
    let untracked = git(cwd, &["ls-files", "--others", "--exclude-standard", "-z"]).await.unwrap_or_default();
    for path in untracked.split('\0') {
        if path.is_empty() || path.starts_with(".worktrees/") {
            continue;
        }
        let lines = std::fs::read(cwd.join(path)).map(|b| count_lines(&b)).unwrap_or(0);
        out.push(json!({ "path": path, "add": lines, "del": 0, "kind": "added" }));
    }
    out.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    Ok(out)
}

/// Commits made on the branch since it left its base, newest first: `[{sha, short, subject, at}]`.
/// Empty without a base (a session on the current branch).
pub async fn branch_commits(cwd: &Path, base: Option<&str>) -> Result<Vec<Value>> {
    let Some(b) = base else { return Ok(vec![]) };
    let Ok(mb) = git(cwd, &["merge-base", "HEAD", b]).await else { return Ok(vec![]) };
    let range = format!("{}..HEAD", mb.trim());
    let raw = git(cwd, &["log", "--max-count=200", "--format=%H%x1f%h%x1f%at%x1f%s", &range]).await.unwrap_or_default();
    Ok(raw
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(4, '\x1f').collect();
            (f.len() == 4).then(|| json!({ "sha": f[0], "short": f[1], "at": f[2].parse::<i64>().unwrap_or(0), "subject": f[3] }))
        })
        .collect())
}

/// Unified diff of one file as display lines: `[{k: "h"|"a"|"d"|"", n, s}]`.
pub async fn file_diff(cwd: &Path, base: Option<&str>, path: &str, uncommitted: bool) -> Result<Vec<Value>> {
    let against = if uncommitted { "HEAD".to_string() } else { compare_ref(cwd, base).await };
    let tracked = git(cwd, &["ls-files", "--error-unmatch", "--", path]).await.is_ok();
    let raw = if tracked || !cwd.join(path).exists() {
        git(cwd, &["diff", "--no-color", "-U3", &against, "--", path]).await.unwrap_or_default()
    } else {
        let text = std::fs::read_to_string(cwd.join(path)).unwrap_or_default();
        let n = text.lines().count();
        format!("@@ -0,0 +1,{n} @@\n{}", text.lines().map(|l| format!("+{l}")).collect::<Vec<_>>().join("\n"))
    };
    Ok(parse_diff(&raw))
}

pub fn parse_diff(raw: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut new_line = 0i64;
    let mut in_hunk = false;
    for line in raw.lines() {
        if line.starts_with("@@") {
            in_hunk = true;
            // @@ -a,b +c,d @@
            new_line = line.split('+').nth(1).and_then(|s| s.split([',', ' ']).next()).and_then(|s| s.parse().ok()).unwrap_or(1);
            out.push(json!({ "k": "h", "s": line }));
        } else if !in_hunk {
            continue;
        } else if let Some(rest) = line.strip_prefix('+') {
            out.push(json!({ "k": "a", "n": new_line, "s": rest }));
            new_line += 1;
        } else if let Some(rest) = line.strip_prefix('-') {
            out.push(json!({ "k": "d", "s": rest }));
        } else if line.starts_with('\\') {
            continue;
        } else {
            out.push(json!({ "k": "", "n": new_line, "s": line.strip_prefix(' ').unwrap_or(line) }));
            new_line += 1;
        }
    }
    out
}

/// Line numbers added in the working copy of `path` (for IDE gutter marks).
pub async fn added_lines(cwd: &Path, base: Option<&str>, path: &str) -> Vec<i64> {
    file_diff(cwd, base, path, false).await.unwrap_or_default().iter().filter(|l| l["k"] == "a").filter_map(|l| l["n"].as_i64()).collect()
}

pub async fn commit_paths(cwd: &Path, paths: &[String], message: &str) -> Result<bool> {
    let mut add = vec!["add", "--"];
    add.extend(paths.iter().map(|s| s.as_str()));
    git(cwd, &add).await?;
    let mut diff = vec!["diff", "--cached", "--quiet", "--"];
    diff.extend(paths.iter().map(|s| s.as_str()));
    if git(cwd, &diff).await.is_ok() {
        return Ok(false); // nothing staged
    }
    let mut commit = vec!["commit", "-m", message, "--"];
    commit.extend(paths.iter().map(|s| s.as_str()));
    git(cwd, &commit).await?;
    Ok(true)
}

// ---------------------------------------------------------------------- branches & shipping

/// `origin/<branch>` (or whatever the upstream is), if the current branch tracks one.
pub async fn upstream(cwd: &Path) -> Option<String> {
    git(cwd, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).await.ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub async fn branch_exists(cwd: &Path, branch: &str) -> bool {
    git(cwd, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).await.is_ok()
}

/// Known locally as a remote-tracking ref (no network).
pub async fn remote_branch_exists(cwd: &Path, branch: &str) -> bool {
    git(cwd, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/origin/{branch}")]).await.is_ok()
}

pub async fn rename_branch(cwd: &Path, from: &str, to: &str) -> Result<()> {
    git(cwd, &["branch", "-m", from, to]).await?;
    Ok(())
}

/// Uncommitted paths (staged, unstaged, untracked), as `git status` lists them.
pub async fn dirty_count(cwd: &Path) -> Result<i64> {
    let out = git(cwd, &["status", "--porcelain", "--untracked-files=all"]).await?;
    Ok(out.lines().filter(|l| !l.trim().is_empty() && !l[3.min(l.len())..].starts_with(".worktrees/")).count() as i64)
}

pub async fn count_commits(cwd: &Path, range: &str) -> i64 {
    git(cwd, &["rev-list", "--count", range]).await.ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

/// Stage everything in the working tree and commit it. `false` when there was nothing to commit.
pub async fn commit_all(cwd: &Path, message: &str) -> Result<bool> {
    git(cwd, &["add", "-A"]).await?;
    if git(cwd, &["diff", "--cached", "--quiet"]).await.is_ok() {
        return Ok(false);
    }
    git(cwd, &["commit", "-q", "-m", message]).await?;
    Ok(true)
}

pub async fn push(cwd: &Path) -> Result<()> {
    if !has_remote(cwd).await {
        bail!("This repository has no `origin` remote.");
    }
    let branch = current_branch(cwd).await?;
    git(cwd, &["push", "-u", "origin", &branch]).await?;
    Ok(())
}

/// Squash `branch` into `base` in the main checkout `repo`, which must be on `base` and clean.
/// On conflict the merge is undone and the conflicting paths are reported.
pub async fn merge_squash_local(repo: &Path, branch: &str, base: &str, message: &str) -> Result<()> {
    let on = current_branch(repo).await?;
    if on != base {
        bail!("Your main checkout is on `{on}`. Switch it to `{base}` to merge here.");
    }
    if dirty_count(repo).await? > 0 {
        bail!("Your main checkout has uncommitted changes. Commit or stash them, then merge.");
    }
    if let Err(e) = git(repo, &["merge", "--squash", branch]).await {
        let conflicts = git(repo, &["diff", "--name-only", "--diff-filter=U"]).await.unwrap_or_default();
        let n = conflicts.lines().filter(|l| !l.trim().is_empty()).count();
        git(repo, &["reset", "--merge"]).await.ok();
        if n > 0 {
            bail!("Conflicts with `{base}` in {n} file{}. Ask Claude to rebase in a follow-up.", if n == 1 { "" } else { "s" });
        }
        return Err(e);
    }
    if git(repo, &["diff", "--cached", "--quiet"]).await.is_ok() {
        bail!("`{branch}` has nothing to merge into `{base}`.");
    }
    git(repo, &["commit", "-q", "-m", message]).await?;
    Ok(())
}

/// Delete a local branch. `force` for squash-merged branches (git cannot see them as merged).
pub async fn delete_branch(repo: &Path, branch: &str, force: bool) -> Result<()> {
    git(repo, &["branch", if force { "-D" } else { "-d" }, branch]).await?;
    Ok(())
}

// ---------------------------------------------------------------------- GitHub (gh)

pub async fn has_remote(cwd: &Path) -> bool {
    git(cwd, &["remote", "get-url", "origin"]).await.is_ok()
}

fn check_list(pr: &Value) -> Vec<Value> {
    pr["statusCheckRollup"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|c| {
            let name = c["name"].as_str().or(c["context"].as_str()).unwrap_or("check");
            let conclusion = c["conclusion"].as_str().or(c["state"].as_str()).unwrap_or("");
            let status = match (c["status"].as_str().unwrap_or(""), conclusion) {
                (_, "SUCCESS" | "NEUTRAL" | "SKIPPED") => "pass",
                (_, "FAILURE" | "ERROR" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED") => "fail",
                _ => "running",
            };
            json!({ "name": name, "status": status, "url": c["detailsUrl"].as_str().or(c["targetUrl"].as_str()) })
        })
        .collect()
}

/// PR for the current branch, with its checks. `None` when there is no PR (or no remote / gh).
pub async fn pr_status(cwd: &Path) -> Option<Value> {
    let out = run_in(cwd, "gh", &["pr", "view", "--json", "number,state,url,title,isDraft,mergeable,statusCheckRollup"]).await.ok()?;
    let v: Value = serde_json::from_str(&out).ok()?;
    Some(json!({ "number": v["number"], "state": v["state"], "url": v["url"], "title": v["title"], "draft": v["isDraft"], "mergeable": v["mergeable"], "checks": check_list(&v) }))
}

pub async fn head_sha(cwd: &Path) -> Option<String> {
    git(cwd, &["rev-parse", "HEAD"]).await.ok().map(|s| s.trim().to_string())
}

pub async fn pr_details(cwd: &Path, owner_and_repo: &str, number: u64) -> Result<Value> {
    let number = number.to_string();
    let fields = "title,state,isDraft,mergeable,reviewDecision,statusCheckRollup,reviewRequests,latestReviews,headRefOid,baseRefName,url";
    let out = run_in(cwd, "gh", &["pr", "view", &number, "--repo", owner_and_repo, "--json", fields]).await?;
    let v: Value = serde_json::from_str(&out).map_err(|e| anyhow!("gh returned something that is not JSON: {e}"))?;
    let reviewed: Vec<Value> = v["latestReviews"].as_array().into_iter().flatten().filter_map(|r| Some(json!({ "login": r["author"]["login"].as_str()?, "state": r["state"].as_str()?.to_lowercase() }))).collect();
    let requested = v["reviewRequests"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["login"].as_str().or(r["slug"].as_str()))
        .filter(|login| !reviewed.iter().any(|r| r["login"] == *login))
        .map(|login| json!({ "login": login, "state": "requested" }));
    Ok(json!({
        "title": v["title"],
        "state": v["state"],
        "draft": v["isDraft"],
        "mergeable": v["mergeable"],
        "review_decision": v["reviewDecision"],
        "checks": check_list(&v),
        "reviewers": requested.chain(reviewed.iter().cloned()).collect::<Vec<_>>(),
        "head_sha": v["headRefOid"],
        "base": v["baseRefName"],
        "url": v["url"],
    }))
}

/// The GitHub CLI is installed and signed in.
pub async fn gh_ready(cwd: &Path) -> bool {
    run_in(cwd, "gh", &["auth", "status"]).await.is_ok()
}

pub async fn pr_create(cwd: &Path, title: &str, body: &str, base: Option<&str>) -> Result<Value> {
    if !has_remote(cwd).await {
        bail!("This repository has no `origin` remote, so there is nowhere to open a pull request.");
    }
    let branch = current_branch(cwd).await?;
    git(cwd, &["push", "-u", "origin", &branch]).await?;
    let mut args = vec!["pr", "create", "--title", title, "--body", body, "--head", &branch];
    if let Some(b) = base {
        args.extend(["--base", b]);
    }
    let url = run_in(cwd, "gh", &args).await?;
    let url = url.lines().last().unwrap_or("").trim().to_string();
    let number = url.rsplit('/').next().and_then(|n| n.parse::<i64>().ok());
    Ok(json!({ "url": url, "number": number }))
}

pub async fn pr_merge(cwd: &Path) -> Result<()> {
    run_in(cwd, "gh", &["pr", "merge", "--squash"]).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unified_diff() {
        let raw = "diff --git a/x b/x\nindex 1..2\n--- a/x\n+++ b/x\n@@ -1,3 +1,4 @@\n one\n-two\n+2\n+2b\n three\n";
        let l = parse_diff(raw);
        assert_eq!(l.len(), 6);
        assert_eq!(l[0]["k"], "h");
        assert_eq!(l[1]["n"], 1);
        assert_eq!(l[2]["k"], "d");
        assert_eq!(l[3]["k"], "a");
        assert_eq!(l[3]["n"], 2);
        assert_eq!(l[4]["n"], 3);
        assert_eq!(l[5]["n"], 4);
    }
}

/// Lines in a file the way `git diff --numstat` counts them: a trailing newline does not add one.
pub fn count_lines(bytes: &[u8]) -> i64 {
    if bytes.is_empty() {
        return 0;
    }
    let n = bytes.iter().filter(|c| **c == b'\n').count() as i64;
    if bytes.last() == Some(&b'\n') { n } else { n + 1 }
}

#[cfg(test)]
mod line_tests {
    use super::count_lines;

    #[test]
    fn counts_like_git() {
        assert_eq!(count_lines(b""), 0);
        assert_eq!(count_lines(b"a\n"), 1);
        assert_eq!(count_lines(b"a"), 1);
        assert_eq!(count_lines(b"a\nb"), 2);
        assert_eq!(count_lines(b"a\nb\n"), 2);
    }
}

#[cfg(test)]
mod copy_tests {
    use super::*;

    #[test]
    fn patterns_read_like_gitignore() {
        assert_eq!(worktree_copy_pathspecs(".env*\n\n# note\n/config/local.json\nsecrets/\n../x\napps/web/.env"), vec![
            ":(glob)**/.env*",
            ":(glob)config/local.json",
            ":(glob)**/secrets/**",
            ":(glob)apps/web/.env",
        ]);
    }

    #[tokio::test]
    async fn copies_env_files_but_not_from_ignored_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        let sh = |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(repo).status().unwrap().success());
        sh(&["init", "-q"]);
        std::fs::write(repo.join(".gitignore"), "node_modules/\n.env*\n").unwrap();
        for f in ["apps/web/index.ts", ".env", "apps/web/.env.local", "node_modules/pkg/.env"] {
            std::fs::create_dir_all(repo.join(f).parent().unwrap()).unwrap();
            std::fs::write(repo.join(f), f).unwrap();
        }
        sh(&["add", ".gitignore", "apps/web/index.ts"]);
        sh(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
        let wt = worktree_add(repo, "buli/x", "HEAD").await.unwrap();
        let mut copied = copy_into_worktree(repo, &wt, DEFAULT_WORKTREE_COPY).await.unwrap();
        copied.sort();
        assert_eq!(copied, vec![".env", "apps/web/.env.local"]);
        assert_eq!(std::fs::read_to_string(wt.join(".env")).unwrap(), ".env");
        assert!(copy_into_worktree(repo, &wt, "").await.unwrap().is_empty());
    }
}
