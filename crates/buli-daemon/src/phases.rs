//! The five phases of a Development session, their gates, and the artifacts they commit.
//!
//! One Buli session is one Claude conversation, so context carries from Plan to Summary.
//! The agent can only *request* a gate; approving it is always a human action.

use crate::util::{now_ms, slug, str_of};
use crate::{git, Buli};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

pub const PHASES: &[&str] = &["plan", "design", "build", "review", "summary"];

pub fn index(phase: &str) -> usize {
    PHASES.iter().position(|p| *p == phase).unwrap_or(0)
}

pub fn artifact_file(kind: &str) -> Option<&'static str> {
    match kind {
        "intent" => Some("intent.md"),
        "spec" => Some("spec.md"),
        "plan" => Some("plan.md"),
        "summary" => Some("summary.md"),
        "review" => Some("review.md"),
        _ => None,
    }
}

/// Appended to Claude Code's system prompt when the conversation starts.
pub fn system_prompt(s: &Value) -> String {
    let mut out = String::from(
        "You are running inside Buli, a desktop app that organises your work into sessions. \
         Use the `buli` MCP tools to hand structured results back to the app: the user reads them there, not in your prose. \
         Call `ask_user` when you are blocked on a decision instead of guessing. \
         \n\nThese instructions and the Buli notes inside messages are in English, but that says nothing about the user. \
         Write to the user in the language of their own messages: your replies, the questions and options you pass to `ask_user`, \
         and the documents, summaries and reports you save with the `buli` tools. Code, identifiers and commit messages follow the project's conventions.",
    );
    if s["surface"] == "review" {
        out.push_str(
            "\n\nThis is an \"Ask AI\" block of a manual code review in Buli: the user selected lines of a session's changes \
             (shown as a diff against the base branch) and asks about them here. This conversation is isolated to those lines: \
             the first message carries them as an excerpt with path and line numbers. \
             That excerpt is a diff: each line starts with `+` (added), `-` (removed) or a space (unchanged), and its line numbers are those of \
             the new file — of the base version only when nothing but removed lines was selected. Answer about them, read the files around them when that helps, \
             and change code only when the user asks for it, keeping the change to what they asked. \
             The session that made these changes may be working in the same folder: do not commit, and do not touch unrelated files. \
             There are no phases and nothing to approve.",
        );
    } else if s["surface"] == "ide" {
        out.push_str(
            "\n\nThis chat is open beside the code in Buli's IDE, in the working folder shown there. \
             The user attaches excerpts as context, each with its path and line numbers: answer about them, read the files around them when that helps, \
             and change code only when the user asks for it. There are no phases and nothing to approve.",
        );
    } else if s["spaceKind"] == "dev" && s["phase"].is_null() {
        out.push_str(
            "\n\nThis is a fast-track session in a Development space: there are no phases and nothing to approve. \
             Do what the user asks directly — answer, read and change the code, run commands and tests — in the working folder of this session.",
        );
    } else if s["spaceKind"] == "dev" {
        out.push_str(
            "\n\nThis is a Development session. It moves through five phases: Plan → Design → Build → Review → Summary. \
             Buli tells you which phase you are in at the start of a message. Each phase ends when you save its artifact with the `buli` tools \
             and call `request_gate`; the user then approves it. Never start the next phase on your own. \
             Do not edit code before the Build phase.",
        );
    }
    if s["surface"].is_null() && s["spaceKind"] != "dev" {
        if let (Some(repo), Some(cwd)) = (str_of(s, "repoPath"), str_of(s, "cwd")) {
            if Path::new(cwd).starts_with(repo) {
                let repository_or_folder = if Path::new(cwd).join(".git").exists() { "repository" } else { "folder" };
                out.push_str(&format!(
                    "\n\nThis session runs in the project's {repository_or_folder}, so its code, docs, CLAUDE.md and skills are there for context: \
                     read them whenever they help with the task. It is not a Development space, so change files in the {repository_or_folder} only when the user asks for it.",
                ));
            }
        }
    }
    if s["simulator"] == true {
        out.push_str(
            "\n\nThis session can see and drive an iOS simulator with the `sim_*` tools of `buli`: connect one with `sim_connect`, \
             look with `sim_screenshot`, then tap, swipe and type. The user watches the same simulator live in Buli and can touch it too. \
             Use it to check a change in the running app instead of asking the user to test it. \
             Buli does not build the app: build and install it with the project's own scripts, then `sim_launch` it.",
        );
    }
    if s["provisional"] == 1 {
        out.push_str("\n\nThis session has no title yet. In your first turn, call `set_title` with a short title (3–6 words) describing the task.");
    }
    if let Some(ctx) = str_of(s, "spaceContext") {
        out.push_str("\n\nContext for this space, set by the user:\n");
        out.push_str(ctx);
    }
    out
}

/// Sent ahead of the first user message of a phase (and as the kickoff when a gate is approved).
pub fn instructions(phase: &str) -> &'static str {
    match phase {
        "plan" => "[Buli · phase: Plan] Goal: agree on the intent before any design or code. Ask the questions an analyst would ask if something is unclear. \
                   Then save `intent.md` with `save_artifact(kind=\"intent\")` — sections: Problem, Expected outcome, Affected users and systems, Constraints, Open questions — and call `request_gate(phase=\"plan\")`. Do not write code.",
        "design" => "[Buli · phase: Design] The intent is approved. Write the spec and design decisions and save them with `save_artifact(kind=\"spec\")` — sections: Approach, Decisions, Flagged concerns. \
                     For anything with a user interface, produce mockups with `save_design` (self-contained HTML, one per screen or state; use group \"Screens\" or \"States\"). \
                     Then call `request_gate(phase=\"design\")`. Do not write code yet.",
        "build" => "[Buli · phase: Build] The spec is approved. First save the implementation plan with `save_artifact(kind=\"plan\")` — files to change, order of work, tests that prove it. \
                    Then implement it, run the tests, and show their real output. When the work is complete and tests pass, call `request_gate(phase=\"build\")`.",
        "review" => "[Buli · phase: Review] Review every change on this branch against its base as a strict reviewer. Report with `report_review`: findings ranked by severity with file and line, \
                     possible regressions (say whether a test covers each), and performance impact. Then add every check that automation cannot cover with `add_manual_test` \
                     — precise setup, numbered steps and expected result. Finish with `request_gate(phase=\"review\")`. Fix findings only when asked.",
        "summary" => "[Buli · phase: Summary] The work is merged or ready. Write a short summary for a human reader with `save_summary`: one-sentence outcome, context, what changed grouped by area, \
                      decisions, how to check it, follow-ups. Keep it brief. There is nothing to approve: the user ships and closes the session from the summary.",
        _ => "",
    }
}

/// Sent when a turn ends in Review without a report (see `review_missing`).
pub const REVIEW_REMINDER: &str = "The code review has not been reported yet. Do it now.";

/// Before Build, the agent may read and run commands but not edit files.
pub fn write_block_reason(s: &Value, tool: &str) -> Option<String> {
    if s["spaceKind"] != "dev" {
        return None;
    }
    let phase = s["phase"].as_str().unwrap_or("build");
    let writes = matches!(tool, "Edit" | "Write" | "MultiEdit" | "NotebookEdit");
    if writes && (phase == "plan" || phase == "design") {
        Some(format!(
            "Buli: this session is in the {} phase, so files cannot be edited yet. Save your work with the buli tools (save_artifact, save_design) and call request_gate; code changes start in Build.",
            if phase == "plan" { "Plan" } else { "Design" }
        ))
    } else {
        None
    }
}

impl Buli {
    pub fn gate(&self, session_id: &str, phase: &str) -> Result<Value> {
        Ok(self
            .store
            .row("SELECT phase, status, requested_at, decided_at, note FROM gates WHERE session_id = ? AND phase = ?", &[json!(session_id), json!(phase)])?
            .unwrap_or(json!({ "phase": phase, "status": "open" })))
    }

    fn set_gate(&self, session_id: &str, phase: &str, status: &str, note: Option<&str>) -> Result<()> {
        let now = now_ms();
        self.store.exec(
            "INSERT INTO gates (session_id, phase, status, requested_at, decided_at, note) VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT(session_id, phase) DO UPDATE SET status = excluded.status, note = excluded.note, \
             requested_at = COALESCE(excluded.requested_at, gates.requested_at), decided_at = excluded.decided_at",
            &[
                json!(session_id),
                json!(phase),
                json!(status),
                json!(if status == "requested" { Some(now) } else { None }),
                json!(if status == "approved" || status == "changes" { Some(now) } else { None }),
                json!(note),
            ],
        )?;
        Ok(())
    }

    /// Close a phase without kicking anything off (cleaning up a session closes its Summary).
    pub(crate) fn approve_quietly(&self, session_id: &str, phase: &str) -> Result<()> {
        if self.gate(session_id, phase)?["status"] == "approved" {
            return Ok(());
        }
        self.set_gate(session_id, phase, "approved", None)?;
        self.store.exec("UPDATE artifacts SET status = 'approved' WHERE session_id = ? AND phase = ? AND kind != 'design'", &[json!(session_id), json!(phase)])?;
        self.journal_append(session_id, "gate", json!({ "phase": phase, "status": "approved", "committed": false }), None, None)?;
        Ok(())
    }

    /// Called by the agent through MCP.
    pub fn gate_request(&self, session_id: &str, phase: &str) -> Result<()> {
        let s = self.session(session_id)?;
        if s["phase"].as_str() != Some(phase) {
            bail!("The session is in the {} phase, not {phase}.", s["phase"].as_str().unwrap_or("?"));
        }
        // Summary is not reviewed: the user ships and closes from it. Nothing waits on them.
        if phase == "summary" {
            return Ok(());
        }
        self.set_gate(session_id, phase, "requested", None)?;
        self.journal_append(session_id, "gate", json!({ "phase": phase, "status": "requested" }), None, None)?;
        self.recompute_status(session_id)?;
        self.notify(session_id, &format!("{} is ready for your approval", cap(phase)));
        self.changed();
        Ok(())
    }

    /// The user asks for changes instead of approving.
    pub async fn gate_request_changes(self: &Arc<Self>, session_id: &str, note: &str) -> Result<()> {
        let s = self.session(session_id)?;
        let phase = s["phase"].as_str().ok_or_else(|| anyhow!("This session has no phases"))?.to_string();
        // The note is for the phased conversation, even if a follow-up was the last one used.
        self.activate_conversation(session_id, None)?;
        self.set_gate(session_id, &phase, "changes", Some(note))?;
        self.journal_append(session_id, "gate", json!({ "phase": phase, "status": "changes", "note": note }), None, None)?;
        self.recompute_status(session_id)?;
        let text = if note.trim().is_empty() { "Please revise this phase before I approve it.".to_string() } else { note.to_string() };
        self.send_message(session_id, &text, Some(&format!("[Buli] The user requested changes on the {} phase.", cap(&phase))), false).await
    }

    /// Entering Review asks Claude for a code review, but a request sent in the same turn (fix
    /// the e2e run…) can take the turn over, and the review is never reported. True when a turn
    /// just ended that way: Review phase, main conversation, no report, nothing else waiting, and
    /// not already reminded once.
    pub(crate) fn review_missing(&self, session_id: &str) -> Result<bool> {
        let s = self.session(session_id)?;
        if s["phase"] != "review" || s["spaceKind"] != "dev" || !s["activeThread"].is_null() || s["status"] == "done" {
            return Ok(false);
        }
        let q = |sql: &str| self.store.scalar_i64(sql, &[json!(session_id)]);
        Ok(q("SELECT COUNT(*) FROM review_reports WHERE session_id = ?")? == 0
            && q("SELECT COUNT(*) FROM outbox WHERE session_id = ? AND state IN ('queued', 'held')")? == 0
            && self.store.scalar_i64(
                "SELECT COUNT(*) FROM journal WHERE session_id = ? AND kind = 'user' AND json_extract(payload_json, '$.text') = ?",
                &[json!(session_id), json!(REVIEW_REMINDER)],
            )? == 0)
    }

    /// The user approves the current phase: artifacts are committed, the next phase starts.
    pub async fn gate_approve(self: &Arc<Self>, session_id: &str) -> Result<Value> {
        let s = self.session(session_id)?;
        let phase = s["phase"].as_str().ok_or_else(|| anyhow!("This session has no phases"))?.to_string();
        if phase == "review" {
            let left = self.store.scalar_i64("SELECT COUNT(*) FROM manual_tests WHERE session_id = ? AND done_at IS NULL", &[json!(session_id)])?;
            if left > 0 {
                bail!("{left} manual test(s) still to do before approving the review.");
            }
        }
        self.set_gate(session_id, &phase, "approved", None)?;
        self.store.exec("UPDATE artifacts SET status = 'approved' WHERE session_id = ? AND phase = ? AND kind != 'design'", &[json!(session_id), json!(phase)])?;
        let committed = self.commit_artifacts(&s, &phase).await.unwrap_or_else(|e| {
            let _ = self.system_note(session_id, &format!("Could not commit the {phase} artifacts: {e}"));
            false
        });
        self.journal_append(session_id, "gate", json!({ "phase": phase, "status": "approved", "committed": committed }), None, None)?;

        let i = index(&phase);
        if i + 1 >= PHASES.len() {
            self.store.exec("UPDATE sessions SET status = 'done', unread = 0, updated_at = ? WHERE id = ?", &[json!(now_ms()), json!(session_id)])?;
            self.agents.stop(session_id);
            self.changed();
            return Ok(json!({ "phase": phase, "done": true }));
        }
        let next = PHASES[i + 1];
        self.store.exec("UPDATE sessions SET phase = ?, unread = 0, updated_at = ? WHERE id = ?", &[json!(next), json!(now_ms()), json!(session_id)])?;
        self.changed();
        if next == "review" && self.e2e_auto(session_id)? {
            // Automatic end-to-end run, in parallel with the agent's review.
            let buli = self.clone();
            let sid = session_id.to_string();
            tokio::spawn(async move {
                let _ = buli.e2e_start(&sid, true).await;
            });
        }
        // Kick the next phase off: the agent starts working on it right away.
        self.send_message(session_id, &format!("{} approved. Start the {} phase.", cap(&phase), cap(next)), Some(instructions(next)), true).await?;
        Ok(json!({ "phase": next }))
    }

    /// Write the phase's markdown artifacts to `intent/<session>/` in the working tree and commit them.
    /// "Every stage commits an artifact the next stage can read."
    async fn commit_artifacts(&self, s: &Value, phase: &str) -> Result<bool> {
        if s["spaceKind"] != "dev" {
            return Ok(false);
        }
        let cwd = self.session_cwd(s);
        let sid = s["id"].as_str().unwrap_or_default();
        let dir_rel = format!("intent/{}", session_folder(s));
        let arts = self.store.rows(
            "SELECT a.kind, a.title, v.content FROM artifacts a JOIN artifact_versions v ON v.artifact_id = a.id \
             WHERE a.session_id = ? AND a.phase = ? AND v.format = 'md' AND v.v = (SELECT MAX(v2.v) FROM artifact_versions v2 WHERE v2.artifact_id = a.id)",
            &[json!(sid), json!(phase)],
        )?;
        let mut paths = Vec::new();
        for a in &arts {
            let Some(file) = artifact_file(a["kind"].as_str().unwrap_or("")) else { continue };
            let rel = format!("{dir_rel}/{file}");
            let abs = cwd.join(&rel);
            std::fs::create_dir_all(abs.parent().unwrap_or(Path::new(".")))?;
            std::fs::write(&abs, a["content"].as_str().unwrap_or(""))?;
            paths.push(rel);
        }
        if paths.is_empty() {
            return Ok(false);
        }
        let msg = format!("docs(intent): {} for {}", paths.iter().map(|p| p.rsplit('/').next().unwrap_or(p)).collect::<Vec<_>>().join(", "), s["title"].as_str().unwrap_or("session"));
        git::commit_paths(&cwd, &paths, &msg).await
    }
}

pub fn session_folder(s: &Value) -> String {
    let t = slug(s["title"].as_str().unwrap_or("session"), 40);
    let id = s["id"].as_str().unwrap_or("");
    let short = &id[id.len().saturating_sub(6)..];
    if t.is_empty() { short.to_string() } else { format!("{t}-{short}") }
}

pub fn cap(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_edits_before_build_only_in_dev_spaces() {
        let plan = json!({ "spaceKind": "dev", "phase": "plan" });
        let build = json!({ "spaceKind": "dev", "phase": "build" });
        let general = json!({ "spaceKind": "general", "phase": null });
        assert!(write_block_reason(&plan, "Edit").is_some());
        assert!(write_block_reason(&plan, "Read").is_none());
        assert!(write_block_reason(&plan, "Bash").is_none());
        assert!(write_block_reason(&build, "Write").is_none());
        assert!(write_block_reason(&general, "Write").is_none());
    }

    #[test]
    fn system_prompt_carries_space_context() {
        let s = json!({ "spaceKind": "dev", "phase": "plan", "spaceContext": "Focus on apps/desktop/src" });
        let p = system_prompt(&s);
        assert!(p.contains("Plan → Design → Build → Review → Summary"));
        // A fast-track session in the same space: no phases.
        let fast = system_prompt(&json!({ "spaceKind": "dev", "phase": null }));
        assert!(fast.contains("fast-track") && !fast.contains("five phases"));
        assert!(p.contains("Focus on apps/desktop/src"));
        assert!(!system_prompt(&json!({ "spaceKind": "general" })).contains("five phases"));
        // Whatever the space, Claude is told to answer in the user's language, not in ours.
        assert!(system_prompt(&json!({ "spaceKind": "general" })).contains("in the language of their own messages"));
        assert!(p.contains("in the language of their own messages"));
        // A General space linked to the project's repository says so; one without a repository doesn't.
        let git_folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(git_folder.path().join(".git")).unwrap();
        let git_path = git_folder.path().to_str().unwrap();
        let linked = json!({ "spaceKind": "general", "repoPath": git_path, "cwd": git_path });
        assert!(system_prompt(&linked).contains("project's repository"));
        let plain_folder = tempfile::tempdir().unwrap();
        let plain_path = plain_folder.path().to_str().unwrap();
        let in_plain_folder = system_prompt(&json!({ "spaceKind": "general", "repoPath": plain_path, "cwd": plain_path }));
        assert!(in_plain_folder.contains("project's folder") && !in_plain_folder.contains("repository"));
        let plain = json!({ "spaceKind": "general", "cwd": "/data/spaces/x" });
        assert!(!system_prompt(&plain).contains("project's repository"));
    }

    #[test]
    fn phase_order() {
        assert_eq!(index("plan"), 0);
        assert_eq!(index("summary"), 4);
        assert_eq!(cap("review"), "Review");
    }
}
