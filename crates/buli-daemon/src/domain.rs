//! Projects → spaces → sections → sessions, the journal, and the snapshot the UI renders.

use crate::store::{exec_on, rows_on};
use crate::threads::provisional_branch;
use crate::util::{new_id, new_uuid, now_ms, slug, str_of, string_of};
use crate::{git, Buli};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// `provider_session_id` / `provider_started` are those of the *active* conversation: the phased one,
/// or the follow-up thread the user last wrote in.
pub const SESSION_COLS: &str = "s.id, s.section_id, s.title, s.status, s.phase, s.workspace, s.worktree_path, s.branch, s.base_ref AS base, \
     COALESCE((SELECT t.provider_session_id FROM threads t WHERE t.id = s.active_thread), s.provider_session_id) AS provider_session_id, \
     COALESCE((SELECT t.provider_started FROM threads t WHERE t.id = s.active_thread), s.provider_started) AS provider_started, \
     s.model, s.effort, s.fast, s.permission_mode, s.pr_number AS pr, s.pr_url, s.unread, s.last_seq, \
     s.error, s.automation_run_id, s.surface, s.active_thread, s.provisional, s.merged_at, s.worktree_removed_at, s.archived_at, s.parent_session_id, s.position, s.created_at, s.updated_at";

impl Buli {
    // ------------------------------------------------------------------ snapshot

    pub fn snapshot(&self) -> Result<Value> {
        let projects = self.store.rows("SELECT id, name, org, icon, worktree_copy FROM projects ORDER BY position, created_at", &[])?;
        let mut families = self.store.rows(
            "SELECT id, project_id, name, icon, kind, repo_path, context, sentry_project, tickets_sync_json, worktree_copy FROM spaces ORDER BY position, created_at",
            &[],
        )?;
        for f in families.iter_mut() {
            let repo = str_of(f, "repoPath").map(|p| Path::new(p).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default());
            f["repo"] = json!(repo);
            f["color"] = json!("");
        }
        let sections = self.store.rows(
            "SELECT id, space_id AS family_id, title, stage, target_date AS date FROM sections ORDER BY position, created_at",
            &[],
        )?;
        let sessions = self.store.rows(
            &format!("SELECT {SESSION_COLS}, s.cwd, sp.repo_path FROM sessions s JOIN sections c ON c.id = s.section_id JOIN spaces sp ON sp.id = c.space_id WHERE s.surface IS NULL ORDER BY s.updated_at DESC"),
            &[],
        )?;
        let review_chats = self.store.rows(
            &format!("SELECT {SESSION_COLS}, s.cwd, s.review_of, s.anchor_json FROM sessions s WHERE s.surface = 'review' ORDER BY s.created_at"),
            &[],
        )?;
        let ephemeral = self.store.rows(&format!("SELECT {SESSION_COLS}, s.cwd FROM sessions s WHERE s.surface = 'ephemeral' ORDER BY s.created_at"), &[])?;
        let automations = self.automations_list()?;
        let envs = self.store.rows(
            "SELECT e.id, e.session_id, e.space_id, e.kind, e.label, e.command, e.cwd, e.resource, e.branch, e.status, e.started_at, e.exit_code, \
             s.title AS session_title FROM environments e LEFT JOIN sessions s ON s.id = e.session_id WHERE e.status = 'running' ORDER BY e.started_at",
            &[],
        )?;
        let sims = self.sim_claims()?;
        let agents = self.store.rows("SELECT id, bin_path, version, status, account, plan, error, checked_at FROM agents", &[])?;
        Ok(json!({
            "projects": projects,
            "reviewChats": review_chats,
            "ephemeralChats": ephemeral,
            "families": families,
            "sections": sections,
            "sessions": sessions,
            "automations": automations,
            "integrations": self.integrations_list()?,
            "modules": self.modules_snapshot()?,
            "envs": envs,
            "sims": sims,
            "agents": agents,
            "defaultAgent": self.store.setting("default_agent"),
            "usage": self.usage_summary()?,
            "attentionCount": self.attention_counts()?,
            "settings": {
                "theme": self.store.setting("theme").unwrap_or(json!("light")),
                "ui": self.store.setting("ui").unwrap_or(json!({})),
                "notifications": self.store.setting("notifications").unwrap_or(json!(true)),
                "permissionMode": self.default_permission_mode(),
                "defaultModel": self.default_model(),
                "childDisallowedTools": self.child_disallowed_tools(),
                "allowBypass": self.allow_bypass(),
                "autoCompactWindow": self.auto_compact_window(),
                "modules": self.modules_state(),
            },
            "daemon": { "version": env!("CARGO_PKG_VERSION"), "startedAt": self.started_at, "dataDir": self.data_dir, "user": std::env::var("USER").unwrap_or_default(), "demo": self.cfg.claude_bin.is_some() },
        }))
    }

    // ------------------------------------------------------------------ projects

    pub fn project_create(&self, p: &Value) -> Result<Value> {
        let name = str_of(p, "name").ok_or_else(|| anyhow!("Project name is required"))?;
        let id = new_id("prj");
        let pos = self.store.scalar_i64("SELECT COALESCE(MAX(position), 0) + 1 FROM projects", &[])?;
        self.store.exec(
            "INSERT INTO projects (id, name, org, position, created_at) VALUES (?, ?, ?, ?, ?)",
            &[json!(id), json!(name), json!(str_of(p, "org")), json!(pos), json!(now_ms())],
        )?;
        let mut first_space = None;
        if let Some(spaces) = p.get("spaces").and_then(|s| s.as_array()) {
            for sp in spaces {
                let mut sp = sp.clone();
                sp["projectId"] = json!(id);
                if sp.get("repoPath").is_none() {
                    sp["repoPath"] = p.get("repoPath").cloned().unwrap_or(Value::Null);
                }
                // All or nothing: a project whose spaces could not be created is not kept.
                let created = match self.space_create(&sp) {
                    Ok(c) => c,
                    Err(e) => {
                        self.store.exec("DELETE FROM projects WHERE id = ?", &[json!(id)])?;
                        self.changed();
                        return Err(e);
                    }
                };
                first_space.get_or_insert(created["id"].clone());
            }
        }
        self.changed();
        Ok(json!({ "id": id, "firstSpaceId": first_space }))
    }

    pub fn project_update(&self, p: &Value) -> Result<()> {
        let id = str_of(p, "id").ok_or_else(|| anyhow!("id required"))?;
        if let Some(name) = str_of(p, "name") {
            self.store.exec("UPDATE projects SET name = ? WHERE id = ?", &[json!(name), json!(id)])?;
        }
        if p.get("org").is_some() {
            self.store.exec("UPDATE projects SET org = ? WHERE id = ?", &[json!(str_of(p, "org")), json!(id)])?;
        }
        if p.get("icon").is_some() {
            let icon = str_of(p, "icon").filter(|s| !s.is_empty());
            if let Some(icon) = icon {
                if !icon.starts_with("data:image/") {
                    bail!("The icon must be an image");
                }
                if icon.len() > 256 * 1024 {
                    bail!("The icon is too large");
                }
            }
            self.store.exec("UPDATE projects SET icon = ? WHERE id = ?", &[json!(icon), json!(id)])?;
        }
        if p.get("worktreeCopy").is_some() {
            // The default list is kept as NULL, so the project follows it if it changes.
            let list = str_of(p, "worktreeCopy").map(normalize_list).filter(|l| l != git::DEFAULT_WORKTREE_COPY);
            self.store.exec("UPDATE projects SET worktree_copy = ? WHERE id = ?", &[json!(list), json!(id)])?;
        }
        self.changed();
        Ok(())
    }

    /// Removes the project from Buli only. Repositories and worktrees on disk are not touched.
    pub fn project_delete(&self, id: &str) -> Result<()> {
        if self.store.scalar_i64("SELECT COUNT(*) FROM projects", &[])? <= 1 {
            bail!("You need at least one project");
        }
        for s in self.store.rows(
            "SELECT s.id FROM sessions s JOIN sections c ON c.id = s.section_id JOIN spaces sp ON sp.id = c.space_id WHERE sp.project_id = ?",
            &[json!(id)],
        )? {
            self.agents.stop(s["id"].as_str().unwrap_or_default());
        }
        self.store.exec("DELETE FROM projects WHERE id = ?", &[json!(id)])?;
        self.project_env_forget(id);
        self.changed();
        Ok(())
    }

    // ------------------------------------------------------------------ spaces

    pub fn space_create(&self, p: &Value) -> Result<Value> {
        let name = str_of(p, "name").ok_or_else(|| anyhow!("Space name is required"))?;
        let project_id = str_of(p, "projectId").ok_or_else(|| anyhow!("projectId required"))?;
        let kind = str_of(p, "kind").unwrap_or("general");
        // Optional for every kind: a project can start without code and a repository can be
        // added to a space later. A General space with one runs its sessions in it, with its context.
        let repo_path = str_of(p, "repoPath").map(|path| validate_repo(path, kind)).transpose()?;
        let id = new_id("spc");
        let pos = self.store.scalar_i64("SELECT COALESCE(MAX(position), 0) + 1 FROM spaces WHERE project_id = ?", &[json!(project_id)])?;
        self.store.exec(
            "INSERT INTO spaces (id, project_id, name, kind, icon, repo_path, context, worktree_copy, position, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                json!(id),
                json!(project_id),
                json!(name),
                json!(kind),
                json!(str_of(p, "icon").unwrap_or(if kind == "dev" { "code" } else { "book" })),
                json!(repo_path),
                json!(str_of(p, "context")),
                json!(str_of(p, "worktreeCopy").map(normalize_list)),
                json!(pos),
                json!(now_ms()),
            ],
        )?;
        // Every space starts with one section so a session can be created right away.
        if kind == "dev" {
            self.section_create(&json!({ "familyId": id, "title": "0.1.0", "stage": "current" }))?;
        } else {
            self.section_create(&json!({ "familyId": id, "title": "General" }))?;
        }
        self.changed();
        Ok(json!({ "id": id }))
    }

    pub fn space_update(&self, p: &Value) -> Result<()> {
        let id = str_of(p, "id").ok_or_else(|| anyhow!("id required"))?;
        let cur = self.store.row("SELECT kind FROM spaces WHERE id = ?", &[json!(id)])?.ok_or_else(|| anyhow!("Space not found"))?;
        let kind = str_of(p, "kind").unwrap_or(cur["kind"].as_str().unwrap_or("general")).to_string();
        if let Some(name) = str_of(p, "name") {
            self.store.exec("UPDATE spaces SET name = ? WHERE id = ?", &[json!(name), json!(id)])?;
        }
        if let Some(icon) = str_of(p, "icon") {
            self.store.exec("UPDATE spaces SET icon = ? WHERE id = ?", &[json!(icon), json!(id)])?;
        }
        if p.get("context").is_some() {
            self.store.exec("UPDATE spaces SET context = ? WHERE id = ?", &[json!(str_of(p, "context")), json!(id)])?;
        }
        if p.get("worktreeCopy").is_some() {
            // null: the project's list.
            let list = str_of(p, "worktreeCopy").map(normalize_list);
            self.store.exec("UPDATE spaces SET worktree_copy = ? WHERE id = ?", &[json!(list), json!(id)])?;
        }
        if p.get("sentryProject").is_some() {
            let before = self.store.row("SELECT sentry_project FROM spaces WHERE id = ?", &[json!(id)])?.map(|r| r["sentryProject"].clone());
            let chosen = json!(str_of(p, "sentryProject"));
            if before.as_ref() != Some(&chosen) {
                // Another Sentry project: the next visit to Issues & feedback fetches it.
                self.store.exec("UPDATE spaces SET sentry_project = ?, tickets_sync_json = NULL WHERE id = ?", &[chosen, json!(id)])?;
            }
        }
        if p.get("repoPath").is_some() || p.get("kind").is_some() {
            let repo = if p.get("repoPath").is_some() {
                str_of(p, "repoPath").map(String::from)
            } else {
                // Only the kind changed: keep the repository.
                self.store.row("SELECT repo_path FROM spaces WHERE id = ?", &[json!(id)])?.and_then(|r| string_of(&r, "repoPath"))
            };
            let repo = repo.as_deref().map(|path| validate_repo(path, &kind)).transpose()?;
            self.store.exec("UPDATE spaces SET kind = ?, repo_path = ? WHERE id = ?", &[json!(kind), json!(repo), json!(id)])?;
        }
        self.changed();
        Ok(())
    }

    pub fn space_delete(&self, id: &str) -> Result<()> {
        self.store.exec("DELETE FROM spaces WHERE id = ?", &[json!(id)])?;
        self.changed();
        Ok(())
    }

    pub fn space(&self, id: &str) -> Result<Value> {
        self.store
            .row("SELECT id, project_id, name, kind, icon, repo_path, context FROM spaces WHERE id = ?", &[json!(id)])?
            .ok_or_else(|| anyhow!("Space not found"))
    }

    // ------------------------------------------------------------------ sections

    pub fn section_create(&self, p: &Value) -> Result<Value> {
        let space_id = str_of(p, "familyId").ok_or_else(|| anyhow!("familyId required"))?;
        let space = self.space(space_id)?;
        let dev = space["kind"] == "dev";
        let raw = str_of(p, "title").ok_or_else(|| anyhow!("Title is required"))?;
        let title = if dev { raw.trim_start_matches(['v', 'V']).to_string() } else { raw.to_string() };
        let stage = if dev {
            let has_current = self.store.scalar_i64("SELECT COUNT(*) FROM sections WHERE space_id = ? AND stage = 'current'", &[json!(space_id)])? > 0;
            Some(str_of(p, "stage").unwrap_or(if has_current { "planned" } else { "current" }).to_string())
        } else {
            None
        };
        let id = new_id("sec");
        let pos = self.store.scalar_i64("SELECT COALESCE(MAX(position), 0) + 1 FROM sections WHERE space_id = ?", &[json!(space_id)])?;
        self.store.exec(
            "INSERT INTO sections (id, space_id, title, stage, target_date, position, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
            &[json!(id), json!(space_id), json!(title), json!(stage), json!(str_of(p, "date")), json!(pos), json!(now_ms())],
        )?;
        self.changed();
        Ok(json!({ "id": id }))
    }

    pub fn section_update(&self, p: &Value) -> Result<()> {
        let id = str_of(p, "id").ok_or_else(|| anyhow!("id required"))?;
        if let Some(t) = str_of(p, "title") {
            self.store.exec("UPDATE sections SET title = ? WHERE id = ?", &[json!(t), json!(id)])?;
        }
        if p.get("date").is_some() {
            self.store.exec("UPDATE sections SET target_date = ? WHERE id = ?", &[json!(str_of(p, "date")), json!(id)])?;
        }
        if let Some(stage) = str_of(p, "stage") {
            // Only one release is "current" (and one "next") per space.
            if stage == "current" || stage == "next" {
                self.store.exec(
                    "UPDATE sections SET stage = 'planned' WHERE stage = ? AND space_id = (SELECT space_id FROM sections WHERE id = ?)",
                    &[json!(stage), json!(id)],
                )?;
            }
            self.store.exec("UPDATE sections SET stage = ? WHERE id = ?", &[json!(stage), json!(id)])?;
        }
        self.changed();
        Ok(())
    }

    pub fn section_delete(&self, id: &str) -> Result<()> {
        // IDE chats only borrow a section of their space: move them to another one, or let them go.
        let other = self.store.row(
            "SELECT o.id FROM sections o JOIN sections c ON c.space_id = o.space_id WHERE c.id = ? AND o.id != ? ORDER BY o.position LIMIT 1",
            &[json!(id), json!(id)],
        )?;
        // An ephemeral chat borrows one too, and is not worth keeping a section for.
        self.store.exec("DELETE FROM sessions WHERE section_id = ? AND surface = 'ephemeral'", &[json!(id)])?;
        match other {
            Some(o) => self.store.exec("UPDATE sessions SET section_id = ? WHERE section_id = ? AND surface = 'ide'", &[o["id"].clone(), json!(id)])?,
            None => self.store.exec("DELETE FROM sessions WHERE section_id = ? AND surface = 'ide'", &[json!(id)])?,
        };
        let n = self.store.scalar_i64("SELECT COUNT(*) FROM sessions WHERE section_id = ?", &[json!(id)])?;
        if n > 0 {
            let archived = self.store.scalar_i64("SELECT COUNT(*) FROM sessions WHERE section_id = ? AND archived_at IS NOT NULL", &[json!(id)])?;
            if archived > 0 {
                bail!("This section still has {n} session(s), {archived} of them archived. Delete them first.");
            }
            bail!("This section still has {n} session(s). Move or delete them first.");
        }
        self.store.exec("DELETE FROM sections WHERE id = ?", &[json!(id)])?;
        self.changed();
        Ok(())
    }

    // ------------------------------------------------------------------ sessions

    pub fn session(&self, id: &str) -> Result<Value> {
        self.store
            .row(
                &format!(
                    "SELECT {SESSION_COLS}, s.cwd, sp.id AS space_id, sp.project_id, sp.kind AS space_kind, sp.repo_path, sp.context AS space_context, sp.name AS space_name, \
                     c.title AS section_title, c.stage AS section_stage \
                     FROM sessions s JOIN sections c ON c.id = s.section_id JOIN spaces sp ON sp.id = c.space_id WHERE s.id = ?"
                ),
                &[json!(id)],
            )?
            .ok_or_else(|| anyhow!("Session not found"))
    }

    /// Directory the agent works in.
    pub fn session_cwd(&self, s: &Value) -> PathBuf {
        if let Some(p) = str_of(s, "cwd") {
            return PathBuf::from(p);
        }
        if let Some(p) = str_of(s, "worktreePath") {
            return PathBuf::from(p);
        }
        // A General space's sessions pin their folder at creation (`cwd`); older ones ran in the space folder.
        if s["spaceKind"] == "dev" {
            if let Some(p) = str_of(s, "repoPath") {
                return PathBuf::from(p);
            }
        }
        self.space_dir(s["spaceId"].as_str().unwrap_or("default"))
    }

    /// Folder for the sessions of a General space with no repository.
    fn space_dir(&self, space_id: &str) -> PathBuf {
        let dir = self.data_dir.join("spaces").join(space_id);
        std::fs::create_dir_all(&dir).ok();
        dir
    }

    pub async fn session_create(&self, p: &Value) -> Result<Value> {
        let section_id = str_of(p, "sectionId").ok_or_else(|| anyhow!("sectionId required"))?;
        // No title: the session is named after the first message (Claude's `set_title`, or a fallback).
        let given = str_of(p, "title").map(str::trim).filter(|t| !t.is_empty());
        let provisional = given.is_none();
        let title = given.unwrap_or("New session").to_string();
        let sec = self
            .store
            .row(
                "SELECT c.id, sp.id AS space_id, sp.kind, sp.repo_path, COALESCE(sp.worktree_copy, pr.worktree_copy) AS worktree_copy \
                 FROM sections c JOIN spaces sp ON sp.id = c.space_id JOIN projects pr ON pr.id = sp.project_id WHERE c.id = ?",
                &[json!(section_id)],
            )?
            .ok_or_else(|| anyhow!("Section not found"))?;
        let dev = sec["kind"] == "dev";
        self.modules_before_session_create(sec["spaceId"].as_str().unwrap_or_default(), p)?;
        let id = new_id("ses");
        let id6 = &id[id.len().saturating_sub(6)..];
        let (mut workspace, mut worktree_path, mut branch, mut base) = (None, None, None, None);
        if dev {
            let repo = str_of(&sec, "repoPath").ok_or_else(|| anyhow!("This space has no repository"))?;
            let repo = Path::new(repo);
            if str_of(p, "workspace") == Some("local") {
                workspace = Some("local".to_string());
                branch = Some(git::current_branch(repo).await?);
            } else {
                let prefix = str_of(p, "branchPrefix").map(|s| slug(s, 16)).filter(|s| !s.is_empty()).unwrap_or_else(|| "buli".into());
                let b = match str_of(p, "branch").map(str::trim).filter(|b| !b.is_empty()) {
                    Some(b) => b.to_string(),
                    None if provisional => provisional_branch(&prefix, id6),
                    None => format!("{prefix}/{}", slug(&title, 40)),
                };
                let base_ref = match str_of(p, "base") {
                    Some(b) => b.to_string(),
                    None => git::default_branch(repo).await?,
                };
                let path = git::worktree_add(repo, &b, &base_ref).await?;
                // .env and the like: not in git, but the code needs them to run.
                let list = str_of(&sec, "worktreeCopy").unwrap_or(git::DEFAULT_WORKTREE_COPY);
                if let Err(e) = git::copy_into_worktree(repo, &path, list).await {
                    eprintln!("[buli-daemon] copying files into {}: {e}", path.display());
                }
                workspace = Some("worktree".to_string());
                worktree_path = Some(path.to_string_lossy().to_string());
                branch = Some(b);
                base = Some(base_ref);
            }
        }
        // A General space runs in its repository when it has one, so Claude gets the project's CLAUDE.md, skills
        // and code. Pinned here: changing the space's folder later doesn't move a conversation already started.
        let cwd = if dev {
            None
        } else {
            let sid = sec["spaceId"].as_str().unwrap_or("default");
            let space_folder = str_of(&sec, "repoPath").map(PathBuf::from).unwrap_or_else(|| self.space_dir(sid));
            let folder = match str_of(p, "cwd") {
                Some(wanted) => folder_inside(&space_folder, wanted)?,
                None => space_folder,
            };
            Some(folder.to_string_lossy().to_string())
        };
        let now = now_ms();
        self.store.exec(
            "INSERT INTO sessions (id, section_id, title, status, phase, workspace, worktree_path, branch, base_ref, provider_session_id, model, effort, \
             fast, permission_mode, automation_run_id, provisional, cwd, created_at, updated_at) VALUES (?, ?, ?, 'idle', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                json!(id),
                json!(section_id),
                json!(title),
                // A fast-track session has no phases: just a conversation, in the chosen checkout.
                json!(if dev && str_of(p, "flow") != Some("fast") { Some("plan") } else { None }),
                json!(workspace),
                json!(worktree_path),
                json!(branch),
                json!(base),
                json!(new_uuid()),
                json!(str_of(p, "model").map(String::from).unwrap_or_else(|| self.default_model())),
                json!(str_of(p, "effort").unwrap_or("medium")),
                json!(p["fast"].as_bool().unwrap_or(false)),
                json!(self.checked_mode(str_of(p, "permissionMode"))?.unwrap_or_else(|| self.default_permission_mode())),
                json!(str_of(p, "automationRunId")),
                json!(provisional as i64),
                json!(cwd),
                json!(now),
                json!(now),
            ],
        )?;
        self.put_on_top(&id)?;
        self.modules_session_created(&id, p)?;
        self.changed();
        Ok(json!({ "id": id }))
    }

    /// The permission mode new sessions start in. Auto unless the user chose otherwise in Settings:
    /// Claude works without asking and its own safety checks stop what looks risky.
    pub fn default_permission_mode(&self) -> String {
        match self.store.setting("permissionMode").as_ref().and_then(|v| v.as_str()) {
            Some(m @ ("ask" | "acceptEdits" | "auto")) => m.to_string(),
            _ => "auto".into(),
        }
    }

    pub fn default_model(&self) -> String {
        self.store.setting("defaultModel").and_then(|v| v.as_str().map(String::from)).unwrap_or_else(|| "opusplan".into())
    }

    pub fn child_disallowed_tools(&self) -> Vec<String> {
        self.store.setting("childDisallowedTools").and_then(|v| v.as_array().map(|tools| tools.iter().filter_map(|t| t.as_str().map(String::from)).collect())).unwrap_or_default()
    }

    /// Bypass skips every permission check, so it is offered only once turned on in Settings.
    pub fn allow_bypass(&self) -> bool {
        self.store.setting("allowBypass").and_then(|v| v.as_bool()).unwrap_or(false)
    }

    pub(crate) fn checked_mode(&self, mode: Option<&str>) -> Result<Option<String>> {
        match mode {
            Some("bypass") if !self.allow_bypass() => bail!("Bypass permissions is off. Turn it on in Settings first."),
            Some(m @ ("ask" | "acceptEdits" | "auto" | "plan" | "bypass")) => Ok(Some(m.to_string())),
            Some(m) => bail!("Unknown permission mode: {m}"),
            None => Ok(None),
        }
    }

    pub fn session_update(&self, p: &Value) -> Result<()> {
        let id = str_of(p, "id").ok_or_else(|| anyhow!("id required"))?;
        self.checked_mode(str_of(p, "permissionMode"))?;
        if let Some(fast) = p.get("fast").and_then(|v| v.as_bool()) {
            self.store.exec("UPDATE sessions SET fast = ? WHERE id = ?", &[json!(fast), json!(id)])?;
        }
        for (key, col) in [("title", "title"), ("model", "model"), ("effort", "effort"), ("permissionMode", "permission_mode"), ("sectionId", "section_id")] {
            if let Some(v) = str_of(p, key) {
                self.store.exec(&format!("UPDATE sessions SET {col} = ? WHERE id = ?"), &[json!(v), json!(id)])?;
            }
        }
        // Its place in the section's list: where it was dropped, or on top when moved in without one.
        match p.get("position").and_then(|v| v.as_f64()) {
            Some(pos) => {
                self.store.exec("UPDATE sessions SET position = ? WHERE id = ?", &[json!(pos), json!(id)])?;
            }
            None if str_of(p, "sectionId").is_some() => self.put_on_top(id)?,
            None => {}
        }
        if let Some(status) = str_of(p, "status") {
            self.store.exec("UPDATE sessions SET status = ?, error = NULL, updated_at = ? WHERE id = ?", &[json!(status), json!(now_ms()), json!(id)])?;
        }
        if let Some(unread) = p.get("unread").and_then(|v| v.as_bool()) {
            self.store.exec("UPDATE sessions SET unread = ? WHERE id = ?", &[json!(unread), json!(id)])?;
            if !unread {
                self.recompute_status(id)?;
            }
        }
        self.changed();
        Ok(())
    }

    /// Puts a session above the others of its section.
    fn put_on_top(&self, id: &str) -> Result<()> {
        self.store.exec(
            "UPDATE sessions SET position = (SELECT COALESCE(MIN(o.position), 0) - 1 FROM sessions o \
             WHERE o.section_id = sessions.section_id AND o.id != sessions.id) WHERE id = ?",
            &[json!(id)],
        )?;
        Ok(())
    }

    pub async fn session_delete(&self, id: &str, remove_worktree: bool) -> Result<()> {
        let s = self.session(id)?;
        self.agents.stop(id);
        let _ = self.mark_interrupted(id);
        self.runs.stop_for_session(self, id);
        self.sim_release(id);
        if remove_worktree && s["workspace"] == "worktree" {
            if let (Some(repo), Some(wt)) = (str_of(&s, "repoPath"), str_of(&s, "worktreePath")) {
                git::worktree_remove(Path::new(repo), Path::new(wt)).await?;
            }
        }
        // Its "Ask AI" blocks go with it.
        for c in self.store.rows("SELECT id FROM sessions WHERE review_of = ?", &[json!(id)])? {
            if let Some(cid) = str_of(&c, "id") {
                self.agents.stop(cid);
            }
        }
        self.store.exec("DELETE FROM sessions WHERE review_of = ?", &[json!(id)])?;
        self.store.exec("DELETE FROM sessions WHERE id = ?", &[json!(id)])?;
        self.ephemeral_forget(&s);
        self.changed();
        Ok(())
    }

    /// Hide a session from the lists. Its running turn and environments are stopped; the
    /// conversation, artifacts, worktree and branch are kept. `updated_at` is left alone so a
    /// restored session goes back to the same place.
    pub async fn session_archive(self: &std::sync::Arc<Self>, id: &str) -> Result<()> {
        let s = self.session(id)?;
        if !s["archivedAt"].is_null() {
            return Ok(());
        }
        self.interrupt(id).await?;
        self.runs.stop_for_session(self, id);
        self.sim_release(id);
        self.store.exec("UPDATE sessions SET archived_at = ? WHERE id = ?", &[json!(now_ms()), json!(id)])?;
        self.changed();
        Ok(())
    }

    pub fn session_restore(&self, id: &str) -> Result<()> {
        self.session(id)?;
        self.store.exec("UPDATE sessions SET archived_at = NULL WHERE id = ?", &[json!(id)])?;
        self.recompute_status(id)?;
        self.changed();
        Ok(())
    }

    /// The user closes a session without phases (fast track, General space): Claude stops and the
    /// session is done. Sending a message reopens it. Phased sessions close from their Summary.
    pub fn session_close(&self, id: &str) -> Result<()> {
        let s = self.session(id)?;
        if !s["phase"].is_null() {
            bail!("This session closes from its Summary phase.");
        }
        self.agents.stop(id);
        self.mark_interrupted(id)?;
        self.store.exec("UPDATE sessions SET status = 'done', unread = 0, updated_at = ? WHERE id = ?", &[json!(now_ms()), json!(id)])?;
        self.changed();
        Ok(())
    }

    /// Status shown in the sidebar: running → review (waiting on you) → error → idle. `done` is sticky,
    /// and so is `review` once Claude's last turn ended well: opening the session leaves it as it is.
    pub fn recompute_status(&self, id: &str) -> Result<()> {
        let Some(s) = self.store.row("SELECT status, unread, error FROM sessions WHERE id = ?", &[json!(id)])? else { return Ok(()) };
        let running = self.store.scalar_i64("SELECT COUNT(*) FROM turns WHERE session_id = ? AND status = 'running'", &[json!(id)])? > 0;
        let waiting = self.store.scalar_i64("SELECT COUNT(*) FROM permission_requests WHERE session_id = ? AND status = 'pending'", &[json!(id)])?
            + self.store.scalar_i64("SELECT COUNT(*) FROM questions WHERE session_id = ? AND answer IS NULL", &[json!(id)])?
            + self.store.scalar_i64("SELECT COUNT(*) FROM gates WHERE session_id = ? AND status = 'requested' AND phase != 'summary'", &[json!(id)])?
            > 0;
        let prev = s["status"].as_str().unwrap_or("idle");
        // A session the user closed stays closed until a new turn starts in it.
        let next = if prev == "done" && !running {
            "done"
        } else if waiting {
            "review"
        } else if running {
            "running"
        } else if str_of(&s, "error").is_some() {
            "error"
        } else if prev == "done" {
            "done"
        } else if s["unread"].as_i64().unwrap_or(0) > 0 {
            "review"
        } else if self.store.scalar_i64("SELECT COUNT(*) FROM gates WHERE session_id = ? AND phase = 'summary' AND status = 'approved'", &[json!(id)])? > 0 {
            // A follow-up turn reopened a closed session: it closes again once read.
            "done"
        } else if self.store.row("SELECT status FROM turns WHERE session_id = ? ORDER BY started_at DESC LIMIT 1", &[json!(id)])?.is_some_and(|t| t["status"] == "success") {
            // Claude finished and the ball is in the user's court: reading it does not change that,
            // only a new message does.
            "review"
        } else {
            "idle"
        };
        if next != prev {
            self.store.exec("UPDATE sessions SET status = ?, updated_at = ? WHERE id = ?", &[json!(next), json!(now_ms()), json!(id)])?;
            self.changed();
        }
        Ok(())
    }

    // ------------------------------------------------------------------ journal

    /// Append one journal row. Returns `None` when a row with the same provider key already exists.
    pub fn journal_append(&self, session_id: &str, kind: &str, payload: Value, provider_key: Option<&str>, turn_id: Option<&str>) -> Result<Option<Value>> {
        let row = self.store.tx(|c| {
            if let Some(k) = provider_key {
                let dup = rows_on(c, "SELECT seq FROM journal WHERE session_id = ? AND provider_key = ?", &[json!(session_id), json!(k)])?;
                if !dup.is_empty() {
                    return Ok(None);
                }
            }
            let s = rows_on(c, "SELECT phase, last_seq, active_thread FROM sessions WHERE id = ?", &[json!(session_id)])?;
            let Some(s) = s.into_iter().next() else { bail!("Session not found") };
            let seq = s["lastSeq"].as_i64().unwrap_or(0) + 1;
            let ts = now_ms();
            let phase = payload.get("phase").cloned().filter(|v| !v.is_null()).unwrap_or(s["phase"].clone());
            // Entries belong to the conversation the agent is talking in (NULL = the phased one).
            let thread = s["activeThread"].clone();
            exec_on(c, "UPDATE sessions SET last_seq = ?, updated_at = ? WHERE id = ?", &[json!(seq), json!(ts), json!(session_id)])?;
            exec_on(
                c,
                "INSERT INTO journal (session_id, seq, ts, turn_id, phase, thread, kind, provider_key, payload_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                &[json!(session_id), json!(seq), json!(ts), json!(turn_id), phase.clone(), thread.clone(), json!(kind), json!(provider_key), json!(payload.to_string())],
            )?;
            if let Some(text) = fts_text(kind, &payload) {
                exec_on(c, "INSERT INTO journal_fts (text, session_id, seq, kind) VALUES (?, ?, ?, ?)", &[json!(text), json!(session_id), json!(seq), json!(kind)])?;
            }
            Ok(Some(json!({ "sessionId": session_id, "seq": seq, "ts": ts, "turnId": turn_id, "phase": phase, "thread": thread, "kind": kind, "revision": 0, "payload": payload })))
        })?;
        if let Some(r) = &row {
            self.emit(json!({ "type": "journal", "sessionId": session_id, "item": r }));
        }
        Ok(row)
    }

    /// Replace the payload of an existing row (streaming text, answered questions, decided permissions).
    pub fn journal_update(&self, session_id: &str, seq: i64, payload: Value, reindex: bool) -> Result<()> {
        let row = self.store.tx(|c| {
            exec_on(
                c,
                "UPDATE journal SET payload_json = ?, revision = revision + 1 WHERE session_id = ? AND seq = ?",
                &[json!(payload.to_string()), json!(session_id), json!(seq)],
            )?;
            let r = rows_on(c, "SELECT session_id, seq, ts, turn_id, phase, thread, kind, revision, payload_json FROM journal WHERE session_id = ? AND seq = ?", &[json!(session_id), json!(seq)])?;
            if reindex {
                if let Some(row) = r.first() {
                    let kind = row["kind"].as_str().unwrap_or_default();
                    exec_on(c, "DELETE FROM journal_fts WHERE session_id = ? AND seq = ?", &[json!(session_id), json!(seq)])?;
                    if let Some(text) = fts_text(kind, &payload) {
                        exec_on(c, "INSERT INTO journal_fts (text, session_id, seq, kind) VALUES (?, ?, ?, ?)", &[json!(text), json!(session_id), json!(seq), json!(kind)])?;
                    }
                }
            }
            Ok(r.into_iter().next())
        })?;
        if let Some(r) = row {
            self.emit(json!({ "type": "journal", "sessionId": session_id, "item": r }));
        }
        Ok(())
    }

    pub fn journal_list(&self, session_id: &str, after_seq: i64) -> Result<Vec<Value>> {
        self.store.rows(
            "SELECT session_id, seq, ts, turn_id, phase, thread, kind, revision, payload_json FROM journal WHERE session_id = ? AND seq > ? ORDER BY seq",
            &[json!(session_id), json!(after_seq)],
        )
    }

    pub fn system_note(&self, session_id: &str, text: &str) -> Result<()> {
        self.journal_append(session_id, "system", json!({ "text": text }), None, None)?;
        Ok(())
    }

    // ------------------------------------------------------------------ drafts

    /// Save the unsent text and attachments; both empty removes the draft.
    pub fn draft_set(&self, session_id: &str, text: &str, attachments: &[Value]) -> Result<()> {
        if text.is_empty() && attachments.is_empty() {
            self.store.exec("DELETE FROM drafts WHERE session_id = ?", &[json!(session_id)])?;
        } else {
            let att = if attachments.is_empty() { Value::Null } else { json!(attachments) };
            self.store.exec(
                "INSERT INTO drafts (session_id, text, attachments_json, updated_at) VALUES (?, ?, ?, ?) ON CONFLICT(session_id) DO UPDATE SET text = excluded.text, attachments_json = excluded.attachments_json, updated_at = excluded.updated_at",
                &[json!(session_id), json!(text), att, json!(now_ms())],
            )?;
        }
        Ok(())
    }

    /// `(text, attachments)` of the unsent draft.
    pub fn draft_get(&self, session_id: &str) -> Result<(String, Value)> {
        let r = self.store.row("SELECT text, attachments_json FROM drafts WHERE session_id = ?", &[json!(session_id)])?;
        let text = r.as_ref().and_then(|r| string_of(r, "text")).unwrap_or_default();
        let att = r.and_then(|r| r.get("attachments").cloned()).filter(|v| v.is_array()).unwrap_or_else(|| json!([]));
        Ok((text, att))
    }
}

fn fts_text(kind: &str, payload: &Value) -> Option<String> {
    match kind {
        "user" | "text" => str_of(payload, "text").map(|s| s.to_string()),
        "artifact" => Some(format!("{} {}", str_of(payload, "title").unwrap_or(""), str_of(payload, "text").unwrap_or(""))),
        "question" => str_of(payload, "text").map(|s| s.to_string()),
        _ => None,
    }
}

/// One trimmed pattern per line, blank lines dropped.
fn normalize_list(list: &str) -> String {
    list.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

pub(crate) fn folder_inside(space_folder: &Path, wanted: &str) -> Result<PathBuf> {
    let wanted = space_folder.join(crate::util::expand_home(wanted.trim()));
    if !wanted.is_dir() {
        bail!("Folder not found: {}", wanted.display());
    }
    let wanted = wanted.canonicalize()?;
    if !wanted.starts_with(space_folder.canonicalize()?) {
        bail!("{} is outside the space folder", wanted.display());
    }
    Ok(wanted)
}

fn validate_repo(path: &str, kind: &str) -> Result<String> {
    let p = crate::util::expand_home(path.trim());
    if !p.is_dir() {
        bail!("Folder not found: {}", p.display());
    }
    if kind == "dev" && !p.join(".git").exists() {
        bail!("{} is not a git repository (no .git folder)", p.display());
    }
    Ok(p.canonicalize()?.to_string_lossy().to_string())
}
