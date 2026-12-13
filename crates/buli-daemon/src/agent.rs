//! Claude Code adapter: one long-lived `claude -p` process per active session,
//! spoken to in stream-json on stdin/stdout. Everything it says is normalised
//! into the journal before it is shown, so nothing is lost on reload or quit.
//!
//! Protocol facts used here were verified against Claude Code 2.1.330:
//! `--input-format/--output-format stream-json`, `--include-partial-messages`,
//! `--replay-user-messages` (acks with `isReplay`), `--session-id` / `--resume`,
//! `--permission-prompt-tool stdio` (emits `control_request` / `can_use_tool`),
//! `rate_limit_event`, and `result` carrying cost and usage.

use crate::util::{new_id, now_ms, truncate};
use crate::Buli;
use anyhow::{anyhow, bail, Result};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

enum Cmd {
    Line(String),
    Stop,
}

struct Handle {
    tx: mpsc::UnboundedSender<Cmd>,
    last_activity: Arc<AtomicI64>,
    interrupting: Arc<AtomicBool>,
    /// Set when we stop the process on purpose: its exit must not be treated as a crash,
    /// and must not touch turns that a newer process may already own.
    quiet: Arc<AtomicBool>,
    background_tasks: Arc<AtomicUsize>,
}

#[derive(Default)]
pub struct Supervisor {
    procs: Mutex<HashMap<String, Handle>>,
    /// Per-session facts from the CLI's `init` event (slash commands, tools, model).
    meta: Mutex<HashMap<String, Value>>,
    /// Set when this CLI version rejects `--permission-mode manual`.
    legacy_default_mode: AtomicBool,
    /// The last context-window breakdown each session's CLI reported (`get_context_usage`).
    /// Kept after the process idles out, so the Context panel still has something to show.
    context: Mutex<HashMap<String, Value>>,
}

impl Supervisor {
    pub fn is_alive(&self, session_id: &str) -> bool {
        self.procs.lock().contains_key(session_id)
    }

    /// Stop a session's process on purpose. Callers close any running turn themselves
    /// (see `Buli::mark_interrupted`); the process exit is then silent.
    pub fn stop(&self, session_id: &str) {
        if let Some(h) = self.procs.lock().remove(session_id) {
            h.quiet.store(true, Ordering::Relaxed);
            let _ = h.tx.send(Cmd::Stop);
        }
    }

    pub fn stop_all(&self) {
        for (_, h) in self.procs.lock().drain() {
            h.quiet.store(true, Ordering::Relaxed);
            let _ = h.tx.send(Cmd::Stop);
        }
    }

    pub fn alive_sessions(&self) -> Vec<String> {
        self.procs.lock().keys().cloned().collect()
    }

    pub fn meta(&self, session_id: &str) -> Option<Value> {
        self.meta.lock().get(session_id).cloned()
    }

    pub fn context(&self, session_id: &str) -> Option<Value> {
        self.context.lock().get(session_id).cloned()
    }

    pub fn active_count(&self) -> usize {
        self.procs.lock().len()
    }

    fn send_line(&self, session_id: &str, line: String) -> bool {
        match self.procs.lock().get(session_id) {
            Some(h) => {
                h.last_activity.store(now_ms(), Ordering::Relaxed);
                h.tx.send(Cmd::Line(line)).is_ok()
            }
            None => false,
        }
    }
}

/// Compact near 400k tokens on 1M-context models; smaller models are capped to their own limit.
pub const DEFAULT_AUTO_COMPACT_WINDOW: i64 = 400_000;

fn with_live(c: Option<Value>, live: bool) -> Value {
    match c {
        Some(mut c) => {
            c["live"] = json!(live);
            c
        }
        None => Value::Null,
    }
}

/// What the Context panel shows from a `get_context_usage` answer: the drawing grid and the
/// per-skill list are left out, MCP tools are grouped by server.
fn context_summary(r: &Value) -> Value {
    let mut servers: Vec<Value> = vec![];
    for t in r["mcpTools"].as_array().into_iter().flatten() {
        let name = t["serverName"].as_str().unwrap_or("?");
        let tokens = t["tokens"].as_i64().unwrap_or(0);
        let loaded = t["isLoaded"] != false;
        match servers.iter_mut().find(|s| s["server"] == name) {
            Some(s) => {
                s["tools"] = json!(s["tools"].as_i64().unwrap_or(0) + 1);
                s["tokens"] = json!(s["tokens"].as_i64().unwrap_or(0) + tokens);
                if loaded {
                    s["loaded"] = json!(s["loaded"].as_i64().unwrap_or(0) + 1);
                }
            }
            None => servers.push(json!({ "server": name, "tools": 1, "tokens": tokens, "loaded": if loaded { 1 } else { 0 } })),
        }
    }
    servers.sort_by_key(|s| -s["tokens"].as_i64().unwrap_or(0));
    json!({
        "at": now_ms(),
        "model": r["model"],
        "totalTokens": r["totalTokens"],
        "maxTokens": r["maxTokens"],
        "rawMaxTokens": r["rawMaxTokens"],
        "percentage": r["percentage"],
        "autoCompactThreshold": r["autoCompactThreshold"],
        "autoCompactEnabled": r["isAutoCompactEnabled"],
        "autocompactSource": r["autocompactSource"],
        "categories": r["categories"],
        "memoryFiles": r["memoryFiles"],
        "agents": r["agents"],
        "mcpServers": servers,
        "skills": { "count": r["skills"]["includedSkills"], "tokens": r["skills"]["tokens"] },
    })
}

const MODES: &[(&str, &str)] = &[("ask", "manual"), ("acceptEdits", "acceptEdits"), ("auto", "auto"), ("plan", "plan"), ("bypass", "bypassPermissions")];

fn mode_key_of(cli_mode: &str) -> Option<&'static str> {
    MODES.iter().find(|(_, v)| *v == cli_mode).map(|(k, _)| *k).or((cli_mode == "default").then_some("ask"))
}

/// What an "allow" can remember, from the suggestions Claude Code attaches to a permission
/// request: allow-rules as `Tool(content)` strings, and whether it offers to accept edits.
pub fn remember_options(suggestions: &Value) -> Value {
    let mut rules: Vec<String> = vec![];
    let mut edits = false;
    for s in suggestions.as_array().into_iter().flatten() {
        if s["type"] == "addRules" && s["behavior"] == "allow" {
            for r in s["rules"].as_array().into_iter().flatten() {
                let Some(tool) = r["toolName"].as_str().filter(|t| !t.is_empty()) else { continue };
                let rule = match r["ruleContent"].as_str().filter(|c| !c.is_empty()) {
                    Some(c) => format!("{tool}({c})"),
                    None => tool.to_string(),
                };
                if !rules.contains(&rule) {
                    rules.push(rule);
                }
            }
        } else if s["type"] == "setMode" && s["mode"] == "acceptEdits" {
            edits = true;
        }
    }
    json!({ "rules": rules, "edits": edits })
}

impl Buli {
    // ------------------------------------------------------------------ sending

    /// Record a user message durably, then deliver it (starting or resuming the agent if needed).
    /// `preamble` is sent to the agent ahead of the text but not shown in the transcript.
    pub async fn send_message(self: &Arc<Self>, session_id: &str, text: &str, preamble: Option<&str>, hidden: bool) -> Result<()> {
        self.send_message_with(session_id, text, &[], &[], preamble, hidden, None).await
    }

    /// Like `send_message`, with files the user attached. They are listed for Claude after the text.
    /// `when_busy` says what to do if Claude is in the middle of a turn: `"interrupt"` stops that
    /// turn and handles the message now, `"queue"` keeps it until the turn is over.
    /// `excerpts` is code selected in the IDE (see `attachments::normalize_excerpts`).
    pub async fn send_message_with(self: &Arc<Self>, session_id: &str, text: &str, attachments: &[Value], excerpts: &[Value], preamble: Option<&str>, hidden: bool, when_busy: Option<&str>) -> Result<()> {
        let s = self.session(session_id)?;
        if !s["archivedAt"].is_null() {
            bail!("This session is archived. Restore it first.");
        }
        if !hidden {
            self.store.exec("UPDATE outbox SET state = 'held' WHERE session_id = ? AND state = 'waiting_for_user'", &[json!(session_id)])?;
        }
        let working = self.is_working(session_id)?;
        let when_busy = if working { when_busy } else { None };
        let body = [Some(text.to_string()).filter(|t| !t.is_empty()), crate::attachments::excerpt_block(excerpts), crate::attachments::wire_block(attachments)]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n\n");
        let wire = match preamble {
            Some(p) => format!("{p}\n\n{body}"),
            None => body,
        };
        let mut payload = json!({ "text": text, "hidden": hidden });
        if !attachments.is_empty() {
            payload["attachments"] = json!(attachments);
        }
        if !excerpts.is_empty() {
            payload["excerpts"] = json!(excerpts);
        }
        if when_busy == Some("queue") {
            // Kept beside the message box until the turn is over: it joins the conversation then.
            self.store.exec(
                "INSERT INTO outbox (id, session_id, created_at, text, state, payload_json) VALUES (?, ?, ?, ?, 'held', ?)",
                &[json!(new_id("out")), json!(session_id), json!(now_ms()), json!(wire), json!(payload.to_string())],
            )?;
        } else {
            let row = self
                .journal_append(session_id, "user", payload, None, None)?
                .ok_or_else(|| anyhow!("could not journal message"))?;
            self.store.exec(
                "INSERT INTO outbox (id, session_id, created_at, text, state, journal_seq) VALUES (?, ?, ?, ?, 'queued', ?)",
                &[json!(new_id("out")), json!(session_id), json!(now_ms()), json!(wire), row["seq"].clone()],
            )?;
        }
        self.store.exec("UPDATE sessions SET error = NULL, unread = 0, updated_at = ? WHERE id = ?", &[json!(now_ms()), json!(session_id)])?;
        if s["status"] == "done" {
            self.store.exec("UPDATE sessions SET status = 'idle' WHERE id = ?", &[json!(session_id)])?;
        }
        if !hidden {
            self.draft_set(session_id, "", &[])?;
        }
        match when_busy {
            // Delivered by `release_outbox` once the turn in progress is over.
            Some("queue") => {
                self.changed();
                return Ok(());
            }
            // Left in the queue: the end of the interrupted turn delivers it.
            Some("interrupt") => {
                self.changed();
                return self.interrupt_now(session_id);
            }
            _ => {}
        }
        self.ensure_turn(session_id)?;
        self.recompute_status(session_id)?;
        if let Err(e) = self.ensure_process(session_id).await {
            self.fail_session(session_id, &e.to_string())?;
            return Err(e);
        }
        self.flush_outbox(session_id)?;
        Ok(())
    }

    pub fn is_working(&self, session_id: &str) -> Result<bool> {
        Ok(self.store.scalar_i64("SELECT COUNT(*) FROM turns WHERE session_id = ? AND status = 'running'", &[json!(session_id)])? > 0
            && self.agents.procs.lock().contains_key(session_id))
    }

    /// Queued messages (of a session, or all; or just one) are about to be delivered: they join
    /// the conversation now, at its end, and move to the delivery queue. Returns whether any did.
    pub(crate) fn promote_held(&self, session_id: Option<&str>, id: Option<&str>) -> Result<bool> {
        let rows = self.store.rows(
            "SELECT id, session_id, payload_json, journal_seq FROM outbox WHERE state = 'held' AND (? IS NULL OR session_id = ?) AND (? IS NULL OR id = ?) ORDER BY created_at, id",
            &[json!(session_id), json!(session_id), json!(id), json!(id)],
        )?;
        for r in &rows {
            let sid = r["sessionId"].as_str().unwrap_or_default();
            // Messages queued before the payload was kept are in the journal already.
            let seq = if r["journalSeq"].is_null() && !r["payload"].is_null() {
                self.journal_append(sid, "user", r["payload"].clone(), None, None)?.map(|j| j["seq"].clone()).unwrap_or(Value::Null)
            } else {
                r["journalSeq"].clone()
            };
            self.store.exec("UPDATE outbox SET state = 'queued', journal_seq = ? WHERE id = ?", &[seq, r["id"].clone()])?;
        }
        Ok(!rows.is_empty())
    }

    /// The messages waiting for the turn to end, oldest first, as the message box shows them.
    pub fn queue_list(&self, session_id: &str) -> Result<Vec<Value>> {
        Ok(self
            .store
            .rows("SELECT id, payload_json FROM outbox WHERE session_id = ? AND state = 'held' ORDER BY created_at, id", &[json!(session_id)])?
            .into_iter()
            .map(|r| json!({ "id": r["id"], "text": r["payload"]["text"], "attachments": r["payload"]["attachments"], "excerpts": r["payload"]["excerpts"] }))
            .collect())
    }

    /// Take a queued message back (to edit it, or drop it). Returns what it held.
    pub fn queue_remove(&self, id: &str) -> Result<Value> {
        let r = self.store.row("SELECT session_id, payload_json, journal_seq FROM outbox WHERE id = ? AND state = 'held'", &[json!(id)])?.ok_or_else(|| anyhow!("This message was already sent."))?;
        self.store.exec("DELETE FROM outbox WHERE id = ?", &[json!(id)])?;
        self.changed();
        Ok(r["payload"].clone())
    }

    /// Send a queued message now: Claude stops what it is doing and handles it.
    pub fn queue_send_now(self: &Arc<Self>, id: &str) -> Result<()> {
        let r = self.store.row("SELECT session_id FROM outbox WHERE id = ? AND state = 'held'", &[json!(id)])?.ok_or_else(|| anyhow!("This message was already sent."))?;
        let sid = r["sessionId"].as_str().unwrap_or_default().to_string();
        self.promote_held(Some(&sid), Some(id))?;
        self.changed();
        self.interrupt_now(&sid)
    }

    fn flush_outbox(&self, session_id: &str) -> Result<()> {
        let queued = self.store.rows("SELECT id, text FROM outbox WHERE session_id = ? AND state = 'queued' ORDER BY created_at, id", &[json!(session_id)])?;
        for o in queued {
            let line = json!({ "type": "user", "message": { "role": "user", "content": o["text"] } }).to_string();
            if self.agents.send_line(session_id, line) {
                self.store.exec("UPDATE outbox SET state = 'sent' WHERE id = ?", &[o["id"].clone()])?;
            }
        }
        Ok(())
    }

    /// A turn just ended. Messages kept for later join the queue; they are delivered at once,
    /// unless the user stopped the turn without sending anything (then they wait for Resume).
    /// Returns whether a new turn started.
    fn release_outbox(&self, session_id: &str, stopped: bool) -> Result<bool> {
        let urgent = self.store.scalar_i64("SELECT COUNT(*) FROM outbox WHERE session_id = ? AND state = 'queued'", &[json!(session_id)])? > 0;
        let held = self.promote_held(Some(session_id), None)?;
        if !(urgent || (held && !stopped)) || !self.agents.procs.lock().contains_key(session_id) {
            return Ok(false);
        }
        self.ensure_turn(session_id)?;
        self.recompute_status(session_id)?;
        self.flush_outbox(session_id)?;
        Ok(true)
    }

    fn ensure_turn(&self, session_id: &str) -> Result<String> {
        if let Some(t) = self.store.row("SELECT id FROM turns WHERE session_id = ? AND status = 'running' ORDER BY started_at DESC LIMIT 1", &[json!(session_id)])? {
            return Ok(t["id"].as_str().unwrap_or_default().to_string());
        }
        let id = new_id("trn");
        let s = self.store.row("SELECT phase, model, active_thread FROM sessions WHERE id = ?", &[json!(session_id)])?.unwrap_or(json!({}));
        self.store.exec(
            "INSERT INTO turns (id, session_id, phase, thread, started_at, status, model) VALUES (?, ?, ?, ?, ?, 'running', ?)",
            &[json!(id), json!(session_id), s["phase"].clone(), s["activeThread"].clone(), json!(now_ms()), s["model"].clone()],
        )?;
        Ok(id)
    }

    fn fail_session(&self, session_id: &str, error: &str) -> Result<()> {
        self.store.exec("UPDATE turns SET status = 'error', ended_at = ? WHERE session_id = ? AND status = 'running'", &[json!(now_ms()), json!(session_id)])?;
        self.store.exec("UPDATE sessions SET error = ?, updated_at = ? WHERE id = ?", &[json!(truncate(error, 500)), json!(now_ms()), json!(session_id)])?;
        self.journal_append(session_id, "error", json!({ "text": truncate(error, 500) }), None, None)?;
        self.expire_permissions(session_id)?;
        self.recompute_status(session_id)?;
        self.automation_finish(session_id, "failed", error);
        Ok(())
    }

    fn expire_permissions(&self, session_id: &str) -> Result<()> {
        let pending = self.store.rows("SELECT id, journal_seq FROM permission_requests WHERE session_id = ? AND status = 'pending'", &[json!(session_id)])?;
        for p in pending {
            self.store.exec("UPDATE permission_requests SET status = 'expired', decided_at = ? WHERE id = ?", &[json!(now_ms()), p["id"].clone()])?;
            self.patch_journal(session_id, p["journalSeq"].as_i64(), json!({ "status": "expired" }))?;
        }
        Ok(())
    }

    pub(crate) fn patch_journal(&self, session_id: &str, seq: Option<i64>, patch: Value) -> Result<()> {
        let Some(seq) = seq else { return Ok(()) };
        if let Some(row) = self.store.row("SELECT payload_json FROM journal WHERE session_id = ? AND seq = ?", &[json!(session_id), json!(seq)])? {
            let mut p = row["payload"].clone();
            if let (Some(obj), Some(add)) = (p.as_object_mut(), patch.as_object()) {
                for (k, v) in add {
                    obj.insert(k.clone(), v.clone());
                }
            }
            self.journal_update(session_id, seq, p, false)?;
        }
        Ok(())
    }

    // ------------------------------------------------------------------ process

    /// The MCP servers Claude gets for a session, and the tools it may call without asking: Buli's own,
    /// plus Sentry's read-only ones when the session's space is set up for Sentry.
    pub fn mcp_config(&self, s: &Value) -> (Value, Vec<String>) {
        let session_id = s["id"].as_str().unwrap_or_default();
        let auth = self.bearer_headers();
        let base = self.base_url.read().clone();
        let mut servers = json!({ "buli": { "type": "http", "url": format!("{base}/mcp/{session_id}"), "headers": auth } });
        let mut allowed = vec!["mcp__buli".to_string()];
        if let Ok(Some(sentry)) = self.sentry_for_space(s["spaceId"].as_str().unwrap_or_default()) {
            // Through the daemon's relay: the Sentry token never reaches a command line.
            servers["sentry"] = json!({ "type": "http", "url": format!("{base}/mcp-proxy/sentry/{session_id}"), "headers": auth });
            allowed.extend(sentry.read_only_tools.iter().map(|t| format!("mcp__sentry__{t}")));
        }
        (json!({ "mcpServers": servers }), allowed)
    }

    fn bearer_headers(&self) -> Value {
        json!({ "Authorization": format!("Bearer {}", self.cfg.token) })
    }

    async fn ensure_process(self: &Arc<Self>, session_id: &str) -> Result<()> {
        if self.agents.is_alive(session_id) {
            return Ok(());
        }
        let s = self.session(session_id)?;
        let bin = self.claude_bin()?;
        let cwd = self.session_cwd(&s);
        if !cwd.is_dir() {
            return Err(anyhow!("Working folder is missing: {}", cwd.display()));
        }
        let provider_id = s["providerSessionId"].as_str().unwrap_or_default().to_string();
        let resumed = s["providerStarted"].as_i64().unwrap_or(0) == 1;
        // An ephemeral chat gets nothing of Buli, of the project or of the user's Claude Code setup.
        let ephemeral = s["surface"] == "ephemeral";
        let (mcp, allowed) = if ephemeral { (json!({ "mcpServers": {} }), vec!["WebSearch".to_string()]) } else { self.mcp_config(&s) };
        let mode_key = s["permissionMode"].as_str().unwrap_or("ask");
        let mut mode = MODES.iter().find(|(k, _)| *k == mode_key).map(|(_, v)| *v).unwrap_or("manual");
        if mode == "manual" && self.agents.legacy_default_mode.load(Ordering::Relaxed) {
            mode = "default";
        }

        let mut cmd = Command::new(&bin);
        cmd.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"])
            .args(["--include-partial-messages", "--replay-user-messages"])
            .args(["--permission-prompt-tool", "stdio"])
            .args(["--permission-mode", mode])
            .args(["--mcp-config", &mcp.to_string()])
            .args(["--allowedTools", &allowed.join(",")])
            .args(["--model", s["model"].as_str().unwrap_or("opus")])
            .args(["--effort", s["effort"].as_str().unwrap_or("high")])
            .args(["--append-system-prompt", &if ephemeral {
                crate::ephemeral::SYSTEM_PROMPT.to_string()
            } else {
                crate::phases::system_prompt(&{
                    let mut with_sim = s.clone();
                    with_sim["simulator"] = json!(self.sim_tools_enabled(&s));
                    with_sim
                }) + &self.sentry_prompt(s["spaceId"].as_str().unwrap_or_default()).unwrap_or_default()
            }]);
        let child_disallowed_tools = self.child_disallowed_tools();
        if !s["parentSessionId"].is_null() && !child_disallowed_tools.is_empty() {
            cmd.args(["--disallowedTools", &child_disallowed_tools.join(",")]);
        }
        if ephemeral {
            // Claude Code's own ephemeral mode: no transcript on disk, so nothing to resume or to
            // find later. Safe mode leaves out CLAUDE.md, skills, plugins, hooks and the user's
            // MCP servers; the tools are down to reading an attachment and the web.
            cmd.args(["--no-session-persistence", "--safe-mode", "--strict-mcp-config"])
                .args(["--tools", "Read,WebSearch,WebFetch"])
                .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1");
        }
        // What the user chose to always allow in this project. Claude Code does the matching.
        let rules = if ephemeral { Vec::new() } else { self.permission_rules(s["projectId"].as_str().unwrap_or_default())? };
        let mut settings = json!({});
        if !rules.is_empty() {
            settings["permissions"] = json!({ "allow": rules });
        }
        if !ephemeral {
            let url = format!("{}/hook/{}", self.base_url.read(), s["id"].as_str().unwrap_or_default());
            settings["hooks"] = json!({ "PreToolUse": [{ "matcher": "Bash", "hooks": [{ "type": "http", "url": url, "headers": self.bearer_headers() }] }] });
        }
        if s["fast"].as_i64().unwrap_or(0) == 1 {
            settings["fastMode"] = json!(true);
        }
        // Always explicit, so a window set in the user's own Claude Code settings does not apply here.
        if let Some(w) = self.auto_compact_window() {
            settings["autoCompactWindow"] = json!(w);
        }
        if settings.as_object().is_some_and(|o| !o.is_empty()) {
            cmd.arg("--settings").arg(settings.to_string());
        }
        // Lets the session be switched to Bypass later without a restart.
        if self.allow_bypass() {
            cmd.arg("--allow-dangerously-skip-permissions");
        }
        // Pasted screenshots live outside the repository; let Claude read them without a prompt.
        let attachments_dir = self.attachments_dir();
        if std::fs::create_dir_all(&attachments_dir).is_ok() {
            cmd.arg("--add-dir").arg(&attachments_dir);
        }
        if resumed && !ephemeral {
            cmd.args(["--resume", &provider_id]);
        } else {
            cmd.args(["--session-id", &provider_id]);
        }
        // The project's own variables first: what Buli sets below always wins.
        cmd.envs(self.project_env(s["projectId"].as_str().unwrap_or_default()));
        cmd.current_dir(&cwd)
            .env("PATH", crate::agents_detect::augmented_path())
            .env("BULI_SESSION_ID", session_id)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let total_cost_before_process = if resumed && !ephemeral { self.store.row("SELECT COALESCE(SUM(cost_usd), 0) AS total FROM turns WHERE session_id = ? AND thread IS ?", &[json!(session_id), s["activeThread"].clone()])?.map_or(0.0, |r| r["total"].as_f64().unwrap_or(0.0)) } else { 0.0 };
        let mut child = cmd.spawn().map_err(|e| anyhow!("Could not start Claude Code ({bin}): {e}"))?;
        let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
        let stderr = child.stderr.take().ok_or_else(|| anyhow!("no stderr"))?;

        let (tx, mut rx) = mpsc::unbounded_channel::<Cmd>();
        let last_activity = Arc::new(AtomicI64::new(now_ms()));
        let interrupting = Arc::new(AtomicBool::new(false));
        let quiet = Arc::new(AtomicBool::new(false));
        let background_tasks = Arc::new(AtomicUsize::new(0));
        self.agents.procs.lock().insert(session_id.to_string(), Handle { tx: tx.clone(), last_activity: last_activity.clone(), interrupting: interrupting.clone(), quiet: quiet.clone(), background_tasks: background_tasks.clone() });

        // stderr: keep the tail for error reporting.
        let err_tail = Arc::new(Mutex::new(String::new()));
        {
            let err_tail = err_tail.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    let mut t = err_tail.lock();
                    t.push_str(&l);
                    t.push('\n');
                    if t.len() > 4000 {
                        let cut = t.len() - 4000;
                        *t = t[cut..].to_string();
                    }
                }
            });
        }

        let (stop_tx, mut stop_rx) = mpsc::unbounded_channel::<()>();
        // writer
        tokio::spawn(async move {
            while let Some(c) = rx.recv().await {
                match c {
                    Cmd::Line(l) => {
                        if stdin.write_all(l.as_bytes()).await.is_err() || stdin.write_all(b"\n").await.is_err() || stdin.flush().await.is_err() {
                            break;
                        }
                    }
                    Cmd::Stop => {
                        let _ = stop_tx.send(());
                        break;
                    }
                }
            }
        });

        // reader + lifecycle
        let buli = self.clone();
        let sid = session_id.to_string();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            let mut st = StreamState { background_tasks, previous_total_cost: total_cost_before_process, ..StreamState::default() };
            let mut stopped = false;
            loop {
                tokio::select! {
                    line = lines.next_line() => match line {
                        Ok(Some(l)) => {
                            last_activity.store(now_ms(), Ordering::Relaxed);
                            if let Ok(v) = serde_json::from_str::<Value>(&l) {
                                if let Err(e) = buli.handle_event(&sid, &v, &mut st, &interrupting) {
                                    eprintln!("[buli-daemon] event error in {sid}: {e}");
                                }
                            }
                        }
                        _ => break,
                    },
                    _ = stop_rx.recv() => { stopped = true; break; }
                    // Trailing flush: text that arrived just before a pause must not wait for the next fragment.
                    _ = tokio::time::sleep(Duration::from_millis(200)), if st.has_dirty() => {
                        let _ = buli.flush_stream(&sid, &mut st, false);
                    }
                }
            }
            let _ = child.start_kill();
            let status = child.wait().await.ok();
            // Only clear our own entry (a newer process may already have replaced it).
            {
                let mut procs = buli.agents.procs.lock();
                if procs.get(&sid).is_some_and(|h| h.tx.same_channel(&tx)) {
                    procs.remove(&sid);
                }
            }
            let _ = buli.flush_stream(&sid, &mut st, true);
            let code = status.and_then(|s| s.code());
            let _ = stopped;
            if !quiet.load(Ordering::Relaxed) {
                let _ = buli.on_process_exit(&sid, code, &err_tail.lock().clone(), interrupting.load(Ordering::Relaxed));
            }
        });
        Ok(())
    }

    /// Close a turn we cut short on purpose (Stop button, shutdown).
    pub fn mark_interrupted(&self, session_id: &str) -> Result<()> {
        let n = self.store.exec("UPDATE turns SET status = 'interrupted', ended_at = ? WHERE session_id = ? AND status = 'running'", &[json!(now_ms()), json!(session_id)])?;
        if n > 0 {
            self.system_note(session_id, "Interrupted.")?;
            self.automation_finish(session_id, "failed", "Interrupted");
        }
        self.promote_held(Some(session_id), None)?;
        self.expire_permissions(session_id)?;
        self.recompute_status(session_id)
    }

    /// Stop every agent, closing the turns they were in. Used on shutdown.
    pub fn stop_all_agents(&self) {
        for sid in self.agents.alive_sessions() {
            self.agents.stop(&sid);
            let _ = self.mark_interrupted(&sid);
        }
    }

    /// The process ended without us asking: a crash, or the CLI exiting on its own.
    fn on_process_exit(self: &Arc<Self>, session_id: &str, code: Option<i32>, stderr: &str, interrupted: bool) -> Result<()> {
        let running = self.store.scalar_i64("SELECT COUNT(*) FROM turns WHERE session_id = ? AND status = 'running'", &[json!(session_id)])? > 0;
        if stderr.contains("permission-mode") && stderr.contains("manual") {
            self.agents.legacy_default_mode.store(true, Ordering::Relaxed);
        }
        if !running {
            self.expire_permissions(session_id)?;
            return Ok(());
        }
        if interrupted {
            return self.mark_interrupted(session_id);
        }
        // A conversation that never started cannot be resumed: start fresh next time.
        if stderr.contains("No conversation found") {
            self.set_provider_started(session_id, false)?;
        }
        let detail = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        let msg = if detail.is_empty() { format!("Claude Code stopped unexpectedly (exit code {}).", code.map(|c| c.to_string()).unwrap_or("?".into())) } else { format!("Claude Code stopped: {detail}") };
        // Unacknowledged messages go back to the queue so the next start re-delivers them.
        self.store.exec("UPDATE outbox SET state = 'queued' WHERE session_id = ? AND state = 'sent'", &[json!(session_id)])?;
        self.fail_session(session_id, &msg)?;
        self.send_turn_end_note_to_parent(session_id, true, &msg);
        Ok(())
    }

    /// Ask the agent to stop the current turn; kill the process if it does not comply.
    pub async fn interrupt(self: &Arc<Self>, session_id: &str) -> Result<()> {
        self.interrupt_now(session_id)
    }

    fn interrupt_now(self: &Arc<Self>, session_id: &str) -> Result<()> {
        let flag = self.agents.procs.lock().get(session_id).map(|h| h.interrupting.clone());
        let Some(flag) = flag else {
            // No process: just close a stale running turn.
            return self.mark_interrupted(session_id);
        };
        flag.store(true, Ordering::Relaxed);
        self.agents.send_line(session_id, json!({ "type": "control_request", "request_id": new_id("int"), "request": { "subtype": "interrupt" } }).to_string());
        let buli = self.clone();
        let sid = session_id.to_string();
        // The fallback only ever concerns the turn being interrupted now — never a later one.
        let turn = self.store.row("SELECT id FROM turns WHERE session_id = ? AND status = 'running' ORDER BY started_at DESC LIMIT 1", &[json!(sid)])?.and_then(|t| t["id"].as_str().map(String::from));
        let Some(turn) = turn else { return Ok(()) };
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let still = buli.store.scalar_i64("SELECT COUNT(*) FROM turns WHERE id = ? AND status = 'running'", &[json!(turn)]).unwrap_or(0) > 0;
            if still {
                // A message sent to interrupt the turn must still be handled.
                let urgent = buli.store.scalar_i64("SELECT COUNT(*) FROM outbox WHERE session_id = ? AND state = 'queued'", &[json!(sid)]).unwrap_or(0) > 0;
                buli.agents.stop(&sid);
                let _ = buli.mark_interrupted(&sid);
                if urgent {
                    let _ = buli.resume(&sid).await;
                }
            }
        });
        Ok(())
    }

    /// Applies new model / effort / permission mode. They are launch flags, so an idle process is
    /// closed and the next message starts one with the new settings (the conversation is resumed).
    /// Switches the permission mode of a live process, so a change made while Claude is working
    /// (or waiting on a permission) applies at once. A process started later reads it at launch.
    pub fn apply_permission_mode(&self, session_id: &str, mode_key: &str) {
        let mut mode = MODES.iter().find(|(k, _)| *k == mode_key).map(|(_, v)| *v).unwrap_or("manual");
        if mode == "manual" && self.agents.legacy_default_mode.load(Ordering::Relaxed) {
            mode = "default";
        }
        self.agents.send_line(session_id, json!({ "type": "control_request", "request_id": new_id("mode"), "request": { "subtype": "set_permission_mode", "mode": mode } }).to_string());
    }

    /// Asks the session's CLI for its context breakdown; the answer lands in the cache (see
    /// `control_response`). `summary` answers locally, without token-count API calls.
    fn request_context(&self, session_id: &str) -> bool {
        self.agents.send_line(session_id, json!({ "type": "control_request", "request_id": new_id("ctx"), "request": { "subtype": "get_context_usage", "detail": "summary" } }).to_string())
    }

    /// The context breakdown for the Context panel: fresh from a live process, otherwise the last
    /// one reported. `null` before the session's first process has answered.
    /// A cached answer is returned at once; when it is older than a few seconds a fresh one is
    /// asked for too, and its arrival is announced with a `context` event (which the UI reloads
    /// on, getting the fresh cache without asking again).
    pub async fn context_usage(&self, session_id: &str) -> Value {
        let cached = self.agents.context(session_id);
        let alive = self.agents.is_alive(session_id);
        if let Some(c) = &cached {
            if !alive || now_ms() - c["at"].as_i64().unwrap_or(0) < 5_000 || self.request_context(session_id) {
                return with_live(cached, alive);
            }
        }
        let before = cached.map(|c| c["at"].clone());
        if self.request_context(session_id) {
            for _ in 0..40 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let now = self.agents.context(session_id);
                if now.as_ref().map(|c| c["at"].clone()) != before {
                    return with_live(now, true);
                }
            }
        }
        with_live(self.agents.context(session_id), self.agents.is_alive(session_id))
    }

    /// `"auto"`, a token count, or `None` to leave Claude Code's own setting alone.
    pub fn auto_compact_window(&self) -> Option<Value> {
        match self.store.setting("autoCompactWindow") {
            None => Some(json!(DEFAULT_AUTO_COMPACT_WINDOW)),
            Some(Value::String(s)) if s == "auto" => Some(json!("auto")),
            Some(Value::Number(n)) if n.as_i64().is_some_and(|n| n >= 100_000) => Some(json!(n)),
            _ => None,
        }
    }

    pub fn restart_if_idle(&self, session_id: &str) -> Result<()> {
        let running = self.store.scalar_i64("SELECT COUNT(*) FROM turns WHERE session_id = ? AND status = 'running'", &[json!(session_id)])? > 0;
        if !running {
            self.agents.stop(session_id);
        }
        Ok(())
    }

    /// `remember` makes an allow stick: `"rules"` keeps the rules Claude offered for the whole
    /// project, `"edits"` lets this session edit files without asking again.
    pub fn answer_permission(&self, request_id: &str, allow: bool, message: Option<&str>, remember: Option<&str>, answers: Option<&Value>) -> Result<()> {
        if answers.is_some_and(|a| !a.as_object().is_some_and(|m| m.values().all(Value::is_string))) {
            return Err(anyhow!("Answers must be an object of question to answer, as text."));
        }
        let r = self
            .store
            .row("SELECT id, session_id, input_json, suggestions_json, status, journal_seq FROM permission_requests WHERE id = ?", &[json!(request_id)])?
            .ok_or_else(|| anyhow!("Permission request not found"))?;
        if r["status"] != "pending" {
            return Err(anyhow!("This request is no longer pending"));
        }
        let sid = r["sessionId"].as_str().unwrap_or_default();
        let offered = remember_options(&r["suggestions"]);
        let mut updates: Vec<Value> = vec![];
        let mut kept: Vec<String> = vec![];
        if allow {
            match remember {
                Some("rules") => {
                    kept = offered["rules"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
                    if kept.is_empty() {
                        return Err(anyhow!("Claude offered no rule to remember for this request"));
                    }
                    // Applied to the live process now; stored so later processes start with it.
                    for s in r["suggestions"].as_array().into_iter().flatten().filter(|s| s["type"] == "addRules" && s["behavior"] == "allow") {
                        let mut s = s.clone();
                        s["destination"] = json!("session");
                        updates.push(s);
                    }
                }
                Some("edits") => {
                    if offered["edits"] != true {
                        return Err(anyhow!("Claude did not offer to accept edits for this request"));
                    }
                    updates.push(json!({ "type": "setMode", "mode": "acceptEdits", "destination": "session" }));
                }
                // "Don't ask again": nothing to add to the answer, the session switches to auto below.
                Some("auto") => {}
                Some(other) => return Err(anyhow!("Unknown choice: {other}")),
                None => {}
            }
        }
        let response = if allow {
            let mut input = r["input"].clone();
            if let Some(a) = answers {
                input["answers"] = a.clone();
            }
            let mut v = json!({ "behavior": "allow", "updatedInput": input });
            if !updates.is_empty() {
                v["updatedPermissions"] = json!(updates);
            }
            v
        } else {
            json!({ "behavior": "deny", "message": message.unwrap_or("The user declined this action.") })
        };
        let line = json!({ "type": "control_response", "response": { "subtype": "success", "request_id": request_id, "response": response } }).to_string();
        if !self.agents.send_line(sid, line) {
            self.store.exec("UPDATE permission_requests SET status = 'expired', decided_at = ? WHERE id = ?", &[json!(now_ms()), json!(request_id)])?;
            self.patch_journal(sid, r["journalSeq"].as_i64(), json!({ "status": "expired" }))?;
            self.recompute_status(sid)?;
            return Err(anyhow!("The agent is no longer waiting for this answer."));
        }
        let status = if allow { "allowed" } else { "denied" };
        self.store.exec("UPDATE permission_requests SET status = ?, decided_at = ? WHERE id = ?", &[json!(status), json!(now_ms()), json!(request_id)])?;
        let mut patch = json!({ "status": status });
        if let Some(a) = answers {
            patch["answers"] = a.clone();
        }
        if let Some(note) = message.filter(|_| !allow) {
            patch["note"] = json!(note);
        }
        if !kept.is_empty() {
            let project = self.session(sid)?["projectId"].as_str().unwrap_or_default().to_string();
            for rule in &kept {
                self.store.exec("INSERT OR IGNORE INTO permission_rules (project_id, rule, created_at) VALUES (?, ?, ?)", &[json!(project), json!(rule), json!(now_ms())])?;
            }
            patch["remembered"] = json!("rules");
        } else if allow && remember == Some("edits") {
            // The live process switched mode itself; keep it for the next one. Plan mode is left alone.
            self.store.exec("UPDATE sessions SET permission_mode = 'acceptEdits' WHERE id = ? AND permission_mode = 'ask'", &[json!(sid)])?;
            patch["remembered"] = json!("edits");
        } else if allow && remember == Some("auto") {
            self.store.exec("UPDATE sessions SET permission_mode = 'auto' WHERE id = ?", &[json!(sid)])?;
            self.apply_permission_mode(sid, "auto");
            patch["remembered"] = json!("auto");
        }
        self.patch_journal(sid, r["journalSeq"].as_i64(), patch)?;
        self.recompute_status(sid)?;
        Ok(())
    }

    /// Rules the user chose to always allow in a project, e.g. `Bash(pnpm test:*)`.
    pub fn permission_rules(&self, project_id: &str) -> Result<Vec<String>> {
        Ok(self
            .store
            .rows("SELECT rule FROM permission_rules WHERE project_id = ? ORDER BY created_at, rule", &[json!(project_id)])?
            .iter()
            .filter_map(|r| r["rule"].as_str().map(String::from))
            .collect())
    }

    /// Forget a rule. Processes already running keep it until they stop, so idle ones are closed.
    pub fn permission_rule_remove(&self, project_id: &str, rule: &str) -> Result<()> {
        self.store.exec("DELETE FROM permission_rules WHERE project_id = ? AND rule = ?", &[json!(project_id), json!(rule)])?;
        for s in self.store.rows(
            "SELECT s.id FROM sessions s JOIN sections c ON c.id = s.section_id JOIN spaces sp ON sp.id = c.space_id WHERE sp.project_id = ?",
            &[json!(project_id)],
        )? {
            self.restart_if_idle(s["id"].as_str().unwrap_or_default())?;
        }
        self.changed();
        Ok(())
    }

    /// Close processes that have been idle for a while. Called periodically.
    pub fn reap_idle(&self) {
        let cutoff = now_ms() - (self.cfg.idle_secs as i64) * 1000;
        let idle: Vec<String> = self.agents.procs.lock().iter().filter(|(_, h)| h.last_activity.load(Ordering::Relaxed) < cutoff && h.background_tasks.load(Ordering::Relaxed) == 0).map(|(k, _)| k.clone()).collect();
        for sid in idle {
            let running = self.store.scalar_i64("SELECT COUNT(*) FROM turns WHERE session_id = ? AND status = 'running'", &[json!(sid)]).unwrap_or(0) > 0;
            let waiting = self.store.scalar_i64("SELECT COUNT(*) FROM permission_requests WHERE session_id = ? AND status = 'pending'", &[json!(sid)]).unwrap_or(0) > 0;
            // An ephemeral chat lives in its process alone: closing it would forget the conversation.
            let ephemeral = self.store.scalar_i64("SELECT COUNT(*) FROM sessions WHERE id = ? AND surface = 'ephemeral'", &[json!(sid)]).unwrap_or(0) > 0;
            if !running && !waiting && !ephemeral {
                self.agents.stop(&sid);
            }
        }
    }

    // ------------------------------------------------------------------ events

    fn handle_event(self: &Arc<Self>, sid: &str, v: &Value, st: &mut StreamState, interrupting: &AtomicBool) -> Result<()> {
        match v["type"].as_str().unwrap_or("") {
            "system" if v["subtype"] == "init" => {
                self.set_provider_started(sid, true)?;
                self.agents.meta.lock().insert(
                    sid.to_string(),
                    json!({
                        "slashCommands": v["slash_commands"], "terminalSlashCommands": v["terminal_slash_commands"],
                        "model": v["model"], "permissionMode": v["permissionMode"], "version": v["claude_code_version"],
                    }),
                );
                self.emit(json!({ "type": "meta", "sessionId": sid }));
            }
            "system" if v["subtype"] == "background_tasks_changed" => {
                st.background_tasks.store(v["tasks"].as_array().map_or(0, Vec::len), Ordering::Relaxed);
            }
            "system" if v["subtype"] == "status" => {
                if let Some(mode_key) = v["permissionMode"].as_str().and_then(mode_key_of) {
                    self.store.exec("UPDATE sessions SET permission_mode = ? WHERE id = ?", &[json!(mode_key), json!(sid)])?;
                    self.changed();
                }
            }
            "user" => {
                if v["isReplay"] == true {
                    // The CLI echoed a message we sent: it is safely received.
                    if let Some(o) = self.store.row("SELECT id FROM outbox WHERE session_id = ? AND state = 'sent' ORDER BY created_at, id LIMIT 1", &[json!(sid)])? {
                        self.store.exec("UPDATE outbox SET state = 'acked' WHERE id = ?", &[o["id"].clone()])?;
                    }
                } else if let Some(blocks) = v["message"]["content"].as_array() {
                    for b in blocks {
                        if b["type"] == "tool_result" {
                            let id = b["tool_use_id"].as_str().unwrap_or_default();
                            let turn = self.ensure_turn(sid)?;
                            self.journal_append(sid, "tool_result", json!({ "toolUseId": id, "isError": b["is_error"] == true, "text": truncate(&content_text(&b["content"]), 4000) }), Some(&format!("tr:{id}")), Some(&turn))?;
                        }
                    }
                }
            }
            "stream_event" => self.handle_stream(sid, &v["event"], st)?,
            "assistant" => {
                let msg = &v["message"];
                let mid = msg["id"].as_str().unwrap_or_default().to_string();
                if !st.streamed.contains(&mid) {
                    // No partial stream for this message: take the blocks as they are.
                    let turn = self.ensure_turn(sid)?;
                    let n = st.fallback_idx.entry(mid.clone()).or_insert(0);
                    for b in msg["content"].as_array().cloned().unwrap_or_default() {
                        let idx = *n;
                        *n += 1;
                        match b["type"].as_str().unwrap_or("") {
                            "text" => {
                                self.journal_append(sid, "text", json!({ "text": b["text"] }), Some(&format!("tx:{mid}:{idx}")), Some(&turn))?;
                            }
                            "tool_use" => {
                                let id = b["id"].as_str().unwrap_or_default();
                                self.journal_append(sid, "tool_use", json!({ "id": id, "name": b["name"], "input": b["input"] }), Some(&format!("tu:{id}")), Some(&turn))?;
                            }
                            _ => {}
                        }
                    }
                }
            }
            "control_request" => self.handle_control_request(sid, v)?,
            "control_response" => {
                let r = &v["response"];
                if r["subtype"] == "success" && r["request_id"].as_str().is_some_and(|id| id.starts_with("ctx")) {
                    self.agents.context.lock().insert(sid.to_string(), context_summary(&r["response"]));
                    self.emit(json!({ "type": "context", "sessionId": sid }));
                }
            }
            "rate_limit_event" => self.record_rate_limit(&v["rate_limit_info"])?,
            "result" => {
                self.flush_stream(sid, st, true)?;
                let was_interrupt = interrupting.swap(false, Ordering::Relaxed);
                let is_error = v["is_error"] == true && !was_interrupt;
                let usage = &v["usage"];
                let input = usage["input_tokens"].as_i64().unwrap_or(0) + usage["cache_creation_input_tokens"].as_i64().unwrap_or(0) + usage["cache_read_input_tokens"].as_i64().unwrap_or(0);
                let output = usage["output_tokens"].as_i64().unwrap_or(0);
                let model = v["modelUsage"].as_object().and_then(|m| m.keys().next().cloned());
                let status = if was_interrupt { "interrupted" } else if is_error { "error" } else { "success" };
                let turn = self.ensure_turn(sid)?;
                let reported_total_cost = v["total_cost_usd"].as_f64().unwrap_or(0.0);
                let turn_cost = if reported_total_cost >= st.previous_total_cost { reported_total_cost - st.previous_total_cost } else { reported_total_cost };
                st.previous_total_cost = reported_total_cost;
                self.store.exec(
                    "UPDATE turns SET status = ?, ended_at = ?, cost_usd = ?, input_tokens = ?, output_tokens = ?, model = COALESCE(?, model) WHERE id = ?",
                    &[json!(status), json!(now_ms()), json!(turn_cost), json!(input), json!(output), json!(model), json!(turn)],
                )?;
                self.journal_append(
                    sid,
                    "result",
                    json!({ "status": status, "durationMs": v["duration_ms"], "cost": turn_cost, "turns": v["num_turns"] }),
                    None,
                    Some(&turn),
                )?;
                if was_interrupt {
                    self.system_note(sid, "Interrupted.")?;
                }
                let text = v["result"].as_str().unwrap_or("").to_string();
                if is_error {
                    let msg = if text.is_empty() { format!("The turn ended with an error ({}).", v["subtype"].as_str().unwrap_or("error")) } else { text.clone() };
                    self.store.exec("UPDATE sessions SET error = ? WHERE id = ?", &[json!(truncate(&msg, 500)), json!(sid)])?;
                    self.journal_append(sid, "error", json!({ "text": truncate(&msg, 500) }), None, Some(&turn))?;
                }
                self.store.exec("UPDATE sessions SET unread = 1, updated_at = ? WHERE id = ?", &[json!(now_ms()), json!(sid)])?;
                self.expire_permissions(sid)?;
                self.recompute_status(sid)?;
                self.automation_finish(sid, if is_error { "failed" } else { "success" }, &text);
                self.name_session_fallback(sid);
                if !was_interrupt && (is_error || st.background_tasks.load(Ordering::Relaxed) == 0) {
                    self.send_turn_end_note_to_parent(sid, is_error, &text);
                }
                if self.release_outbox(sid, was_interrupt)? {
                } else if !was_interrupt && !is_error && self.review_missing(sid)? {
                    let (buli, sid) = (self.clone(), sid.to_string());
                    tokio::spawn(async move {
                        let _ = buli.send_message(&sid, crate::phases::REVIEW_REMINDER, Some(crate::phases::instructions("review")), true).await;
                    });
                } else {
                    self.notify(sid, if is_error { "Session failed" } else { "Claude finished" });
                }
                self.request_context(sid);
                self.changed();
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_stream(&self, sid: &str, e: &Value, st: &mut StreamState) -> Result<()> {
        match e["type"].as_str().unwrap_or("") {
            "message_start" => {
                st.msg_id = e["message"]["id"].as_str().unwrap_or_default().to_string();
                st.streamed.insert(st.msg_id.clone());
            }
            "content_block_start" => {
                let idx = e["index"].as_i64().unwrap_or(0);
                let b = &e["content_block"];
                let turn = self.ensure_turn(sid)?;
                match b["type"].as_str().unwrap_or("") {
                    "text" => {
                        let key = format!("tx:{}:{idx}", st.msg_id);
                        let initial = b["text"].as_str().unwrap_or("").to_string();
                        if let Some(row) = self.journal_append(sid, "text", json!({ "text": initial, "streaming": true }), Some(&key), Some(&turn))? {
                            st.blocks.insert(idx, Block { seq: row["seq"].as_i64().unwrap_or(0), kind: BlockKind::Text, buf: initial, tool: Value::Null, dirty: false });
                        }
                    }
                    "tool_use" => {
                        let id = b["id"].as_str().unwrap_or_default();
                        let tool = json!({ "id": id, "name": b["name"] });
                        if let Some(row) = self.journal_append(sid, "tool_use", json!({ "id": id, "name": b["name"], "input": {}, "streaming": true }), Some(&format!("tu:{id}")), Some(&turn))? {
                            st.blocks.insert(idx, Block { seq: row["seq"].as_i64().unwrap_or(0), kind: BlockKind::Tool, buf: String::new(), tool, dirty: false });
                        }
                    }
                    _ => {}
                }
            }
            "content_block_delta" => {
                let idx = e["index"].as_i64().unwrap_or(0);
                if let Some(b) = st.blocks.get_mut(&idx) {
                    let d = &e["delta"];
                    if let Some(t) = d["text"].as_str() {
                        b.buf.push_str(t);
                        b.dirty = true;
                    } else if let Some(j) = d["partial_json"].as_str() {
                        b.buf.push_str(j);
                        b.dirty = true;
                    }
                }
                if st.last_flush.elapsed() > Duration::from_millis(180) {
                    self.flush_stream(sid, st, false)?;
                }
            }
            "content_block_stop" => {
                let idx = e["index"].as_i64().unwrap_or(0);
                if let Some(b) = st.blocks.remove(&idx) {
                    self.finalize_block(sid, b)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Persist in-progress text so a reload mid-stream shows what was already written.
    fn flush_stream(&self, sid: &str, st: &mut StreamState, finalize: bool) -> Result<()> {
        st.last_flush = Instant::now();
        if finalize {
            for (_, b) in std::mem::take(&mut st.blocks) {
                self.finalize_block(sid, b)?;
            }
            return Ok(());
        }
        for b in st.blocks.values_mut() {
            if !b.dirty {
                continue;
            }
            b.dirty = false;
            match b.kind {
                BlockKind::Text => self.journal_update(sid, b.seq, json!({ "text": b.buf, "streaming": true }), false)?,
                // A tool call being written (a long mockup, a spec): say how far it got, not the whole input.
                BlockKind::Tool => {
                    let mut p = json!({ "id": b.tool["id"], "name": b.tool["name"], "input": {}, "streaming": true, "chars": b.buf.len() });
                    for k in ["title", "kind"] {
                        if let Some(v) = partial_str(&b.buf, k) {
                            p["input"][k] = json!(v);
                        }
                    }
                    self.journal_update(sid, b.seq, p, false)?;
                }
            }
        }
        Ok(())
    }

    fn finalize_block(&self, sid: &str, b: Block) -> Result<()> {
        match b.kind {
            BlockKind::Text => self.journal_update(sid, b.seq, json!({ "text": b.buf }), true),
            BlockKind::Tool => {
                let input: Value = serde_json::from_str(&b.buf).unwrap_or(json!({}));
                self.journal_update(sid, b.seq, json!({ "id": b.tool["id"], "name": b.tool["name"], "input": input }), false)
            }
        }
    }

    fn handle_control_request(self: &Arc<Self>, sid: &str, v: &Value) -> Result<()> {
        let req = &v["request"];
        let request_id = v["request_id"].as_str().unwrap_or_default();
        if req["subtype"] != "can_use_tool" {
            return Ok(());
        }
        let tool = req["tool_name"].as_str().unwrap_or_default();
        let reply = |response: Value| {
            let line = json!({ "type": "control_response", "response": { "subtype": "success", "request_id": request_id, "response": response } }).to_string();
            self.agents.send_line(sid, line);
        };
        if tool.starts_with("mcp__buli__") {
            reply(json!({ "behavior": "allow", "updatedInput": req["input"] }));
            return Ok(());
        }
        let s = self.session(sid)?;
        if let Some(reason) = crate::phases::write_block_reason(&s, tool) {
            reply(json!({ "behavior": "deny", "message": reason }));
            return Ok(());
        }
        let turn = self.ensure_turn(sid)?;
        let description = req["description"].as_str().unwrap_or("");
        let gate = crate::gates::gate_for_tool_call(tool, &req["input"]);
        let suggestions = if gate.is_some() { json!([]) } else { req["permission_suggestions"].clone() };
        let row = self.journal_append(
            sid,
            "permission",
            json!({ "requestId": request_id, "tool": tool, "input": req["input"], "description": description, "status": "pending", "remember": remember_options(&suggestions), "clickLabel": gate.map(crate::gates::Gate::label) }),
            None,
            Some(&turn),
        )?;
        self.store.exec(
            "INSERT INTO permission_requests (id, session_id, tool, input_json, suggestions_json, description, status, created_at, journal_seq) VALUES (?, ?, ?, ?, ?, ?, 'pending', ?, ?)",
            &[
                json!(request_id),
                json!(sid),
                json!(tool),
                json!(req["input"].to_string()),
                json!(suggestions.to_string()),
                json!(description),
                json!(now_ms()),
                row.map(|r| r["seq"].clone()).unwrap_or(Value::Null),
            ],
        )?;
        self.recompute_status(sid)?;
        self.notify(
            sid,
            &match tool {
                "AskUserQuestion" => "Claude has a question for you".to_string(),
                "ExitPlanMode" => "Claude has a plan to approve".to_string(),
                _ => format!("Claude asks permission: {tool}"),
            },
        );
        self.changed();
        Ok(())
    }

    // ------------------------------------------------------------------ recovery

    /// Runs once at daemon start: nothing is running any more, so close what was left open and
    /// catch up from Claude's own transcripts.
    pub(crate) fn recover_after_restart(&self) -> Result<()> {
        self.promote_held(None, None)?;
        let stale = self.store.rows("SELECT DISTINCT session_id FROM turns WHERE status = 'running'", &[])?;
        for r in &stale {
            let sid = r["sessionId"].as_str().unwrap_or_default();
            let added = self.reconcile_transcript(sid).unwrap_or(0);
            self.store.exec("UPDATE turns SET status = 'interrupted', ended_at = ? WHERE session_id = ? AND status = 'running'", &[json!(now_ms()), json!(sid)])?;
            let note = if added > 0 {
                format!("Buli was restarted while Claude was working. Recovered {added} step(s) from Claude's transcript. Send a message or press Resume to continue.")
            } else {
                "Buli was restarted while Claude was working. Send a message or press Resume to continue.".to_string()
            };
            self.journal_append(sid, "system", json!({ "text": note, "resume": true }), None, None)?;
        }
        let pend = self.store.rows("SELECT DISTINCT session_id FROM permission_requests WHERE status = 'pending'", &[])?;
        for r in &pend {
            self.expire_permissions(r["sessionId"].as_str().unwrap_or_default())?;
        }
        self.store.exec("UPDATE environments SET status = 'exited', ended_at = ? WHERE status = 'running'", &[json!(now_ms())])?;
        self.store.exec("UPDATE e2e_runs SET status = 'failed', ended_at = ? WHERE status = 'running'", &[json!(now_ms())])?;
        self.store.exec("UPDATE automation_runs SET status = 'failed', ended_at = ?, summary = 'Interrupted by a restart' WHERE status = 'running'", &[json!(now_ms())])?;
        for r in self.store.rows("SELECT id FROM sessions WHERE status IN ('running', 'review')", &[])? {
            self.recompute_status(r["id"].as_str().unwrap_or_default())?;
        }
        Ok(())
    }

    /// Insert anything Claude wrote to its transcript that never reached our journal, and settle
    /// the outbox: messages present in the transcript are acked, the others are queued again.
    pub fn reconcile_transcript(&self, session_id: &str) -> Result<usize> {
        let s = self.session(session_id)?;
        let pid = s["providerSessionId"].as_str().unwrap_or_default();
        let Some(path) = find_transcript(pid) else {
            self.store.exec("UPDATE outbox SET state = 'queued' WHERE session_id = ? AND state = 'sent'", &[json!(session_id)])?;
            return Ok(0);
        };
        let text = std::fs::read_to_string(path)?;
        let mut added = 0;
        let mut idx: HashMap<String, i64> = HashMap::new();
        let mut user_texts: Vec<String> = Vec::new();
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            match v["type"].as_str().unwrap_or("") {
                "assistant" => {
                    let mid = v["message"]["id"].as_str().unwrap_or_default().to_string();
                    for b in v["message"]["content"].as_array().cloned().unwrap_or_default() {
                        let n = idx.entry(mid.clone()).or_insert(0);
                        let i = *n;
                        *n += 1;
                        let done = match b["type"].as_str().unwrap_or("") {
                            "text" => self.journal_append(session_id, "text", json!({ "text": b["text"] }), Some(&format!("tx:{mid}:{i}")), None)?,
                            "tool_use" => {
                                let id = b["id"].as_str().unwrap_or_default();
                                self.journal_append(session_id, "tool_use", json!({ "id": id, "name": b["name"], "input": b["input"] }), Some(&format!("tu:{id}")), None)?
                            }
                            _ => None,
                        };
                        if done.is_some() {
                            added += 1;
                        }
                    }
                }
                "user" => match &v["message"]["content"] {
                    Value::String(t) => user_texts.push(t.clone()),
                    Value::Array(blocks) => {
                        for b in blocks {
                            if b["type"] == "tool_result" {
                                let id = b["tool_use_id"].as_str().unwrap_or_default();
                                if self.journal_append(session_id, "tool_result", json!({ "toolUseId": id, "isError": b["is_error"] == true, "text": truncate(&content_text(&b["content"]), 4000) }), Some(&format!("tr:{id}")), None)?.is_some() {
                                    added += 1;
                                }
                            } else if let Some(t) = b["text"].as_str() {
                                user_texts.push(t.to_string());
                            }
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        // A streamed text row left half-written is completed by the transcript's full text.
        for r in self.store.rows("SELECT seq, provider_key, payload_json FROM journal WHERE session_id = ? AND kind IN ('text','tool_use')", &[json!(session_id)])? {
            if r["payload"]["streaming"] == true {
                let mut p = r["payload"].clone();
                p.as_object_mut().map(|o| o.remove("streaming"));
                self.journal_update(session_id, r["seq"].as_i64().unwrap_or(0), p, true)?;
            }
        }
        for o in self.store.rows("SELECT id, text FROM outbox WHERE session_id = ? AND state = 'sent'", &[json!(session_id)])? {
            let t = o["text"].as_str().unwrap_or_default();
            let seen = user_texts.iter().any(|u| u == t);
            self.store.exec("UPDATE outbox SET state = ? WHERE id = ?", &[json!(if seen { "acked" } else { "queued" }), o["id"].clone()])?;
        }
        Ok(added)
    }

    /// Continue an interrupted session: re-deliver queued messages, or nudge the agent to carry on.
    pub async fn resume(self: &Arc<Self>, session_id: &str) -> Result<()> {
        let queued = self.store.scalar_i64("SELECT COUNT(*) FROM outbox WHERE session_id = ? AND state = 'queued'", &[json!(session_id)])?;
        if queued > 0 {
            self.ensure_turn(session_id)?;
            self.recompute_status(session_id)?;
            self.ensure_process(session_id).await?;
            self.flush_outbox(session_id)
        } else {
            self.send_message(session_id, "Continue where you left off.", None, false).await
        }
    }

    pub(crate) fn notify(&self, session_id: &str, text: &str) {
        let title = self.store.row("SELECT title FROM sessions WHERE id = ?", &[json!(session_id)]).ok().flatten().and_then(|r| crate::util::string_of(&r, "title")).unwrap_or_default();
        self.emit(json!({ "type": "notify", "sessionId": session_id, "title": title, "text": text }));
        let enabled = self.store.setting("notifications").map(|v| v != json!(false)).unwrap_or(true);
        // With no window listening, fall back to a system notification.
        if enabled && self.bus.receiver_count() == 0 && self.cfg.claude_bin.is_none() {
            let script = format!("display notification {} with title {}", applescript_str(&format!("{title} — {text}")), applescript_str("Buli"));
            let _ = std::process::Command::new("osascript").args(["-e", &script]).spawn();
        }
    }
}

fn applescript_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Claude Code stores transcripts at `~/.claude/projects/<encoded-cwd>/<session-id>.jsonl`.
pub fn find_transcript(provider_session_id: &str) -> Option<std::path::PathBuf> {
    if provider_session_id.is_empty() {
        return None;
    }
    let root = std::env::var_os("BULI_CLAUDE_PROJECTS_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| crate::util::expand_home("~/.claude/projects"));
    for dir in std::fs::read_dir(root).ok()?.flatten() {
        let p = dir.path().join(format!("{provider_session_id}.jsonl"));
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn content_text(c: &Value) -> String {
    match c {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The value of a top-level string field in JSON still being streamed, once its closing quote has arrived.
fn partial_str(buf: &str, key: &str) -> Option<String> {
    let start = buf.find(&format!("\"{key}\""))? + key.len() + 2;
    let rest = buf[start..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut escaped = false;
    for (i, c) in rest.char_indices() {
        match c {
            '\\' if !escaped => escaped = true,
            '"' if !escaped => return serde_json::from_str(&format!("\"{}\"", &rest[..i])).ok(),
            _ => escaped = false,
        }
    }
    None
}

enum BlockKind {
    Text,
    Tool,
}

struct Block {
    seq: i64,
    kind: BlockKind,
    buf: String,
    tool: Value,
    dirty: bool,
}

impl StreamState {
    fn has_dirty(&self) -> bool {
        self.blocks.values().any(|b| b.dirty)
    }
}

struct StreamState {
    msg_id: String,
    blocks: HashMap<i64, Block>,
    streamed: HashSet<String>,
    fallback_idx: HashMap<String, i64>,
    last_flush: Instant,
    background_tasks: Arc<AtomicUsize>,
    previous_total_cost: f64,
}

impl Default for StreamState {
    fn default() -> Self {
        StreamState { msg_id: String::new(), blocks: HashMap::new(), streamed: HashSet::new(), fallback_idx: HashMap::new(), last_flush: Instant::now(), background_tasks: Arc::new(AtomicUsize::new(0)), previous_total_cost: 0.0 }
    }
}
