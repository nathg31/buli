use crate::util::{new_id, now_ms, str_of, truncate};
use crate::Buli;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::sync::Arc;

const MAX_LIVE_CHILDREN: i64 = 6;
const EVENT_TEXT_MAX_CHARS: usize = 8000;
const NOTE_PREFIX: &str = "Buli note: ";
const NOTE_TEXT_MAX_CHARS: usize = 400;
const MAX_NOTES_IN_A_ROW: i64 = 10;

static ONE_START_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub const SESSION_TOOL_NAMES: &[&str] = &["start_session", "send_message", "list_events", "list_sessions", "set_session_title", "set_session_model"];

pub fn session_tools() -> Value {
    let s = |desc: &str| json!({ "type": "string", "description": desc });
    let target = s("A session id from list_sessions or start_session, or \"self\". Only this session, its parent and the sessions it started are reachable.");
    json!([
        {
            "name": "start_session",
            "description": "Start a new session that works on its own, next to this one, and send it its first message. At most 6 sessions started from this one can be live (not done, not failed, not archived) at once. Returns its session_id. Its progress and report come back through list_events.",
            "inputSchema": { "type": "object", "required": ["title", "prompt"], "properties": {
                "title": s("Name of the session."),
                "prompt": s("The task, as the first message of the session."),
                "background": s("Context the session should have before the task: standing rules, shared notes."),
                "cwd": s("Folder the session works in, inside the folder of this session's space. Default: the folder of the space."),
                "model": s("Model of the session. Default: Buli's default."),
                "effort": s("Effort of the session. Default: Buli's default."),
                "initiation": s("Accepted and ignored."),
                "context": s("Accepted and ignored."),
                "use_worktree": { "type": "boolean", "description": "Accepted and ignored." },
                "source_branch": s("Accepted and ignored.")
            } }
        },
        {
            "name": "send_message",
            "description": "Send a message to this session's parent or to a session it started. If that session is in the middle of a turn, the message waits for the turn to end. Returns \"delivered\" or \"queued\".",
            "inputSchema": { "type": "object", "required": ["session_id", "message"], "properties": { "session_id": target.clone(), "message": s("The message.") } }
        },
        {
            "name": "list_events",
            "description": "Read the last messages of this session's parent or of a session it started, oldest first, with its status. Long messages are cut.",
            "inputSchema": { "type": "object", "required": ["session_id"], "properties": {
                "session_id": target.clone(),
                "limit": { "type": "integer", "description": "How many messages, 1 to 50. Default: 10." }
            } }
        },
        {
            "name": "list_sessions",
            "description": "List this session's parent and the sessions it started: id, relation, title, status, branch, folder, model.",
            "inputSchema": { "type": "object", "properties": { "linked": { "type": "boolean", "description": "Accepted and ignored: only linked sessions are listed." } } }
        },
        {
            "name": "set_session_title",
            "description": "Rename this session, its parent or a session it started.",
            "inputSchema": { "type": "object", "required": ["session_id", "title"], "properties": { "session_id": target.clone(), "title": s("The new title.") } }
        },
        {
            "name": "set_session_model",
            "description": "Change the model of this session, its parent or a session it started. It applies from the next time that session's Claude starts.",
            "inputSchema": { "type": "object", "required": ["session_id", "model"], "properties": { "session_id": target, "model": s("Model name, as in Buli's model picker.") } }
        }
    ])
}

impl Buli {
    pub async fn send_queued_message(self: &Arc<Self>, session_id: &str, message: &str) -> Result<bool> {
        let queued = self.is_working(session_id)?;
        let (draft_text, draft_attachments) = self.draft_get(session_id)?;
        self.send_message_with(session_id, message, &[], &[], None, false, Some("queue")).await?;
        self.draft_set(session_id, &draft_text, draft_attachments.as_array().map(Vec::as_slice).unwrap_or_default())?;
        Ok(queued)
    }

    pub async fn session_tool(self: &Arc<Self>, caller_id: &str, name: &str, a: &Value) -> Result<String> {
        let caller = self.session(caller_id)?;
        match name {
            "start_session" => self.start_child_session(&caller, a).await,
            "send_message" => {
                let message = str_of(a, "message").ok_or_else(|| anyhow!("message is required"))?;
                let target = self.session_in_family(&caller, a)?;
                let target_id = target["id"].as_str().unwrap_or_default();
                let queued = self.send_queued_message(target_id, message).await?;
                Ok(if queued { "queued" } else { "delivered" }.into())
            }
            "list_events" => {
                let target = self.session_in_family(&caller, a)?;
                let limit = a["limit"].as_i64().unwrap_or(10).clamp(1, 50);
                let mut rows = self.store.rows(
                    "SELECT seq, kind, payload_json FROM journal WHERE session_id = ? AND kind IN ('user', 'text') \
                     AND COALESCE(json_extract(payload_json, '$.hidden'), 0) = 0 ORDER BY seq DESC LIMIT ?",
                    &[target["id"].clone(), json!(limit)],
                )?;
                rows.reverse();
                let messages: Vec<Value> = rows
                    .iter()
                    .map(|r| json!({ "seq": r["seq"], "role": if r["kind"] == "user" { "user" } else { "assistant" }, "text": truncate(r["payload"]["text"].as_str().unwrap_or(""), EVENT_TEXT_MAX_CHARS) }))
                    .collect();
                Ok(json!({ "status": target["status"], "messages": messages }).to_string())
            }
            "list_sessions" => {
                let mut linked = vec![];
                if let Some(parent_id) = str_of(&caller, "parentSessionId") {
                    linked.push(self.linked_session_row(&self.session(parent_id)?, "parent"));
                }
                for child in self.store.rows("SELECT id FROM sessions WHERE parent_session_id = ? AND archived_at IS NULL ORDER BY created_at", &[caller["id"].clone()])? {
                    linked.push(self.linked_session_row(&self.session(child["id"].as_str().unwrap_or_default())?, "child"));
                }
                Ok(json!(linked).to_string())
            }
            "set_session_title" => {
                let title = str_of(a, "title").ok_or_else(|| anyhow!("title is required"))?;
                let target = self.session_in_family(&caller, a)?;
                self.agent_set_title(target["id"].as_str().unwrap_or_default(), title)?;
                Ok("Renamed.".into())
            }
            "set_session_model" => {
                let model = str_of(a, "model").ok_or_else(|| anyhow!("model is required"))?;
                let target = self.session_in_family(&caller, a)?;
                let target_id = target["id"].as_str().unwrap_or_default();
                self.session_update(&json!({ "id": target_id, "model": model }))?;
                self.restart_if_idle(target_id)?;
                Ok(format!("Model set to {model}."))
            }
            other => bail!("Unknown tool: {other}"),
        }
    }

    pub fn send_turn_end_note_to_parent(self: &Arc<Self>, child_id: &str, failed: bool, last_text: &str) {
        let (buli, child_id, last_text) = (self.clone(), child_id.to_string(), last_text.to_string());
        tokio::spawn(async move {
            if let Err(e) = buli.send_note_to_parent(&child_id, failed, &last_text).await {
                eprintln!("[buli-daemon] turn end note of {child_id} failed: {e}");
            }
        });
    }

    async fn send_note_to_parent(self: &Arc<Self>, child_id: &str, failed: bool, last_text: &str) -> Result<()> {
        let child = self.session(child_id)?;
        let Some(parent_id) = str_of(&child, "parentSessionId") else { return Ok(()) };
        let shown_text = if last_text.is_empty() { "(no text)".to_string() } else { truncate(last_text, NOTE_TEXT_MAX_CHARS) };
        let note = format!(
            "{NOTE_PREFIX}session \"{}\" ({child_id}), outcome: {}.\n\nLast text: {shown_text}\n\nRead its full report with list_events.",
            child["title"].as_str().unwrap_or_default(),
            if failed { "error" } else { "done" }
        );
        let notes_in_a_row = self.store.scalar_i64(
            "SELECT (SELECT COUNT(*) FROM journal WHERE session_id = ?1 AND kind = 'user' AND json_extract(payload_json, '$.text') LIKE ?2 \
               AND seq > COALESCE((SELECT MAX(seq) FROM journal WHERE session_id = ?1 AND kind = 'user' AND COALESCE(json_extract(payload_json, '$.hidden'), 0) = 0), 0)) \
             + (SELECT COUNT(*) FROM outbox WHERE session_id = ?1 AND state = 'held' AND text LIKE ?2)",
            &[json!(parent_id), json!(format!("{NOTE_PREFIX}%"))],
        )?;
        if notes_in_a_row >= MAX_NOTES_IN_A_ROW {
            self.store.exec(
                "INSERT INTO outbox (id, session_id, created_at, text, state, payload_json) VALUES (?, ?, ?, ?, 'waiting_for_user', ?)",
                &[json!(new_id("out")), json!(parent_id), json!(now_ms()), json!(note), json!(json!({ "text": note, "hidden": true }).to_string())],
            )?;
            return Ok(());
        }
        self.send_message_with(parent_id, &note, &[], &[], None, true, Some("queue")).await
    }

    async fn start_child_session(self: &Arc<Self>, caller: &Value, a: &Value) -> Result<String> {
        let title = str_of(a, "title").ok_or_else(|| anyhow!("title is required"))?;
        let prompt = str_of(a, "prompt").ok_or_else(|| anyhow!("prompt is required"))?;
        let caller_id = caller["id"].as_str().unwrap_or_default();
        let start_lock = ONE_START_AT_A_TIME.lock().await;
        let live_children = self.store.scalar_i64("SELECT COUNT(*) FROM sessions WHERE parent_session_id = ? AND archived_at IS NULL AND status NOT IN ('done', 'error')", &[json!(caller_id)])?;
        if live_children >= MAX_LIVE_CHILDREN {
            bail!("{live_children} sessions started from this one are still live. Wait until one is done, or archive it, before starting another.");
        }
        let created = self
            .session_create(&json!({ "sectionId": caller["sectionId"], "title": title, "model": a["model"], "effort": a["effort"], "cwd": a["cwd"], "flow": "fast", "workspace": "local" }))
            .await?;
        let child_id = created["id"].as_str().unwrap_or_default();
        self.store.exec("UPDATE sessions SET parent_session_id = ? WHERE id = ?", &[json!(caller_id), json!(child_id)])?;
        self.changed();
        drop(start_lock);
        self.send_message(child_id, prompt, str_of(a, "background"), false)
            .await
            .map_err(|e| anyhow!("Session {child_id} was created but its first message failed: {e}. Send it again with send_message, or archive it."))?;
        Ok(json!({ "session_id": child_id }).to_string())
    }

    fn session_in_family(&self, caller: &Value, a: &Value) -> Result<Value> {
        let wanted = str_of(a, "session_id").ok_or_else(|| anyhow!("session_id is required"))?;
        if wanted == "self" || wanted == caller["id"] {
            return Ok(caller.clone());
        }
        let target = self.session(wanted)?;
        if target["parentSessionId"] == caller["id"] || (!caller["parentSessionId"].is_null() && caller["parentSessionId"] == target["id"]) {
            return Ok(target);
        }
        bail!("Session {wanted} is not this session, its parent or one started from it.")
    }

    fn linked_session_row(&self, linked: &Value, relation: &str) -> Value {
        json!({
            "session_id": linked["id"], "relation": relation, "title": linked["title"], "status": linked["status"],
            "branch": linked["branch"], "cwd": self.session_cwd(linked).to_string_lossy(), "model": linked["model"]
        })
    }
}
