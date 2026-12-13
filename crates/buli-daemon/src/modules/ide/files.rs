//! What the IDE adds to reading files: the checkouts it can show, find in files, saving, and
//! switching the branch of the main checkout.

use crate::files::rev_of;
use crate::util::str_of;
use crate::{git, Buli};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::path::Path;

const SEARCH_LIMIT: usize = 1_000;

impl Buli {
    pub(super) async fn checkouts(&self, space_id: &str) -> Result<Vec<Value>> {
        let space = self.space(space_id)?;
        let repo = str_of(&space, "repoPath").ok_or_else(|| anyhow!("This space has no repository"))?;
        let repo = Path::new(repo);
        let main_branch = git::current_branch(repo).await.unwrap_or_else(|_| "main".into());
        let repo_name = repo.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let mut out = vec![json!({ "id": "main", "kind": "main", "branch": main_branch, "path": repo_name, "abs": repo })];
        let sessions = self.store.rows(
            "SELECT s.id, s.title, s.branch, s.worktree_path, s.base_ref FROM sessions s JOIN sections c ON c.id = s.section_id \
             WHERE c.space_id = ? AND s.workspace = 'worktree' AND s.worktree_path IS NOT NULL ORDER BY s.updated_at DESC",
            &[json!(space_id)],
        )?;
        let mut used = vec![main_branch.clone()];
        for s in sessions {
            let Some(wt) = str_of(&s, "worktreePath") else { continue };
            if !Path::new(wt).is_dir() {
                continue;
            }
            let rel = Path::new(wt).strip_prefix(repo).map(|p| p.to_string_lossy().to_string()).unwrap_or(wt.to_string());
            used.push(s["branch"].as_str().unwrap_or_default().to_string());
            out.push(json!({ "id": s["id"], "kind": "worktree", "branch": s["branch"], "path": rel, "abs": wt, "session": s["title"], "hasChanges": true }));
        }
        for b in git::branches(repo).await.unwrap_or_default() {
            if !used.contains(&b) {
                out.push(json!({ "id": format!("br:{b}"), "kind": "branch", "branch": b, "path": format!("git:{b}") }));
            }
        }
        Ok(out)
    }

    /// Find in files over the checkout the IDE shows: tracked and untracked files (`.gitignore`
    /// respected), or the branch itself when it has no folder. `{ matches: [{path, line, col,
    /// len, text}], truncated }`, at most `SEARCH_LIMIT` matches.
    pub(super) async fn file_search(&self, space_id: &str, checkout_id: &str, query: &str, case: bool, word: bool, regex: bool) -> Result<Value> {
        if query.is_empty() {
            return Ok(json!({ "matches": [], "truncated": false }));
        }
        let co = self.resolve_checkout(space_id, checkout_id).await?;
        let mut args: Vec<String> = vec!["grep".into(), "-z".into(), "-n".into(), "-I".into(), "--no-color".into(), "--full-name".into()];
        args.push(if regex { "-E" } else { "-F" }.into());
        if !case {
            args.push("-i".into());
        }
        if word {
            args.push("-w".into());
        }
        let dir = match &co.dir {
            Some(d) => {
                if d.join(".git").exists() {
                    args.push("--untracked".into());
                } else {
                    args.push("--no-index".into());
                    args.push("--exclude-standard".into());
                }
                d.clone()
            }
            None => co.repo.clone(),
        };
        args.push("-e".into());
        args.push(query.into());
        if co.dir.is_none() {
            args.push(co.branch.clone());
        }
        args.push("--".into());
        let out = tokio::process::Command::new("git")
            .args(&args)
            .current_dir(&dir)
            .env("PATH", crate::agents_detect::augmented_path())
            .kill_on_drop(true)
            .output()
            .await?;
        // 1 = no match; anything above is a real error (a bad pattern, say).
        if out.status.code().unwrap_or(2) > 1 {
            bail!("{}", String::from_utf8_lossy(&out.stderr).trim().trim_start_matches("fatal: "));
        }
        let pattern = if regex {
            regex::RegexBuilder::new(query).case_insensitive(!case).build().ok()
        } else {
            regex::RegexBuilder::new(&regex::escape(query)).case_insensitive(!case).build().ok()
        };
        let branch_prefix = format!("{}:", co.branch);
        let mut matches = Vec::new();
        let mut truncated = false;
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            // -z: `path\0line\0text` (a branch search prefixes the path with `branch:`).
            let mut parts = line.splitn(3, '\0');
            let (Some(path), Some(n), Some(text)) = (parts.next(), parts.next(), parts.next()) else { continue };
            let path = if co.dir.is_none() { path.strip_prefix(&branch_prefix).unwrap_or(path) } else { path };
            let Ok(n) = n.parse::<u64>() else { continue };
            let (col, len) = pattern.as_ref().and_then(|p| p.find(text)).map(|m| (text[..m.start()].chars().count(), m.as_str().chars().count())).unwrap_or((0, 0));
            if matches.len() >= SEARCH_LIMIT {
                truncated = true;
                break;
            }
            matches.push(json!({ "path": path, "line": n, "col": col, "len": len, "text": text.chars().take(400).collect::<String>() }));
        }
        Ok(json!({ "matches": matches, "truncated": truncated }))
    }

    /// Save a file from the IDE. `rev` is what the editor loaded: when the file changed on disk
    /// since (Claude edited it, say), nothing is written and `{ conflict: true, rev }` comes back,
    /// unless `force`. `{ rev }` of the new content otherwise.
    pub(super) async fn file_write(&self, space_id: &str, checkout_id: &str, path: &str, text: &str, rev: Option<&str>, force: bool) -> Result<Value> {
        if path.is_empty() || path.contains("..") || path.starts_with('/') {
            bail!("Invalid path");
        }
        let co = self.resolve_checkout(space_id, checkout_id).await?;
        let Some(dir) = &co.dir else { bail!("{} has no folder on disk — it is read-only here.", co.branch) };
        let abs = dir.join(path);
        if let (Some(rev), false) = (rev, force) {
            let now = std::fs::read(&abs).ok().map(|b| rev_of(&b));
            if now.as_deref() != Some(rev) {
                return Ok(json!({ "conflict": true, "rev": now }));
            }
        }
        if let Some(parent) = abs.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&abs, text.as_bytes())?;
        self.changed();
        Ok(json!({ "rev": rev_of(text.as_bytes()) }))
    }

    /// What switching the main checkout to `branch` would disturb: uncommitted files there, and
    /// open sessions that work in it (on the current branch, no worktree).
    pub(super) async fn switch_check(&self, space_id: &str, branch: &str) -> Result<Value> {
        let co = self.resolve_checkout(space_id, "main").await?;
        let dirty = git::dirty_count(&co.repo).await.unwrap_or(0);
        let sessions: Vec<Value> = self
            .store
            .rows(
                "SELECT s.title FROM sessions s JOIN sections c ON c.id = s.section_id \
                 WHERE c.space_id = ? AND s.workspace = 'local' AND s.archived_at IS NULL AND s.status != 'done' ORDER BY s.updated_at DESC",
                &[json!(space_id)],
            )?
            .into_iter()
            .map(|r| r["title"].clone())
            .collect();
        let exists = git::branch_exists(&co.repo, branch).await;
        Ok(json!({ "current": co.branch, "dirty": dirty, "sessions": sessions, "exists": exists }))
    }

    /// `git switch` in the main checkout. Uncommitted changes travel with it when git can carry
    /// them; when it cannot, git refuses and its message is shown.
    pub(super) async fn switch_branch(&self, space_id: &str, branch: &str) -> Result<Value> {
        if branch.is_empty() || branch.starts_with('-') {
            bail!("Invalid branch name");
        }
        let co = self.resolve_checkout(space_id, "main").await?;
        git::git(&co.repo, &["switch", "--no-guess", branch]).await?;
        self.changed();
        Ok(json!({ "branch": git::current_branch(&co.repo).await.unwrap_or_else(|_| branch.to_string()) }))
    }
}
