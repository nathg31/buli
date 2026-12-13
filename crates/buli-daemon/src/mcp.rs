//! The local `buli` MCP server. Each agent session gets it via `--mcp-config`, so Claude hands
//! structured results (artifacts, mockups, review report, manual tests, questions) to the app
//! instead of us guessing them out of prose. Transport: MCP streamable HTTP, JSON responses.

use crate::phases::cap;
use crate::session_tools::{session_tools, SESSION_TOOL_NAMES};
use crate::util::{new_id, now_ms, str_of, truncate};
use crate::Buli;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

fn tools() -> Value {
    let s = |desc: &str| json!({ "type": "string", "description": desc });
    let list = |desc: &str| json!({ "type": "array", "items": { "type": "string" }, "description": desc });
    json!([
        {
            "name": "save_artifact",
            "description": "Save or update a phase document. kind: intent (Plan), spec (Design), plan (Build). Content is Markdown. Saving again creates a new version.",
            "inputSchema": { "type": "object", "required": ["kind", "content"], "properties": {
                "kind": { "type": "string", "enum": ["intent", "spec", "plan"] },
                "content": s("Full Markdown content."),
                "note": s("One line on what changed in this version.")
            } }
        },
        {
            "name": "save_design",
            "description": "Save a UI mockup the user can view, compare across versions and approve. HTML must be self-contained (inline CSS, no external requests, no scripts). Reusing a title creates a new version.",
            "inputSchema": { "type": "object", "required": ["title", "html"], "properties": {
                "title": s("Short name of the screen or state."),
                "group": { "type": "string", "enum": ["Screens", "States", "Docs"] },
                "html": s("Complete HTML document."),
                "note": s("One line on what this version shows or changes.")
            } }
        },
        {
            "name": "report_review",
            "description": "Report the code review of this branch. Replaces any previous report.",
            "inputSchema": { "type": "object", "required": ["findings"], "properties": {
                "findings": { "type": "array", "items": { "type": "object", "required": ["severity", "title"], "properties": {
                    "severity": { "type": "string", "enum": ["high", "medium", "low"] }, "title": s("What is wrong."),
                    "file": s("Path relative to the repo."), "line": { "type": "integer" }, "detail": s("Why it matters."), "fix": s("Suggested fix.")
                } } },
                "regressions": { "type": "array", "items": { "type": "object", "required": ["area", "risk", "why"], "properties": {
                    "area": s("Feature or behaviour at risk."), "risk": { "type": "string", "enum": ["high", "medium", "low"] },
                    "why": s("Why this change could break it."), "coverage": s("Which test covers it, or 'Not covered'.")
                } } },
                "perf": { "type": "array", "items": { "type": "object", "required": ["title", "impact", "detail"], "properties": {
                    "title": s("What is affected."), "impact": { "type": "string", "enum": ["high", "medium", "low"] }, "detail": s("Explanation."), "metric": s("Measured or estimated figure.")
                } } }
            } }
        },
        {
            "name": "add_manual_test",
            "description": "Add a manual test the user must perform before merging, for things automation cannot cover. Be precise enough that someone unfamiliar can follow it.",
            "inputSchema": { "type": "object", "required": ["title", "steps", "expect"], "properties": {
                "title": s("Short imperative title."), "why": s("Why this needs a human."), "platform": s("Where to test, e.g. macOS, iOS Simulator."),
                "setup": list("Preconditions."), "steps": list("Numbered steps."), "expect": list("Expected results.")
            } }
        },
        {
            "name": "save_summary",
            "description": "Save the session summary for a human reader. Keep it short.",
            "inputSchema": { "type": "object", "required": ["outcome", "context", "changes"], "properties": {
                "outcome": s("One sentence: what is now true."), "context": s("Why this work was done."),
                "changes": { "type": "array", "items": { "type": "object", "required": ["area", "items"], "properties": { "area": s("Area name."), "items": list("Plain-language changes.") } } },
                "decisions": list("Decisions taken."), "verify": list("How to check it."), "followUps": list("What is left for later.")
            } }
        },
        {
            "name": "ask_user",
            "description": "Ask the user a question you are blocked on. It appears in their Needs review inbox. Write the question and the options in the language the user writes in. After calling this, end your turn: the answer arrives as the next message.",
            "inputSchema": { "type": "object", "required": ["question"], "properties": {
                "question": s("The question, with the context needed to answer it, in Markdown: short paragraphs separated by blank lines, one numbered point per decision when there are several, choices as a list on their own lines."), "options": list("2–4 short suggested answers.")
            } }
        },
        {
            "name": "request_gate",
            "description": "Tell Buli the current phase is ready for the user's approval. Call it once the phase's artifacts are saved, then end your turn.",
            "inputSchema": { "type": "object", "required": ["phase"], "properties": { "phase": { "type": "string", "enum": ["plan", "design", "build", "review", "summary"] } } }
        },
        {
            "name": "set_title",
            "description": "Name this session (or, in a follow-up conversation, this follow-up) with a short descriptive title.",
            "inputSchema": { "type": "object", "required": ["title"], "properties": { "title": s("At most 6 words.") } }
        }
    ])
}

/// Tools to see and drive the iOS simulator connected to the session. Listed only for
/// Development sessions on a Mac that can drive simulators.
fn sim_tools() -> Value {
    let s = |desc: &str| json!({ "type": "string", "description": desc });
    let n = |desc: &str| json!({ "type": "number", "description": desc });
    let shot = json!({ "type": "boolean", "description": "Set to false to skip the screenshot taken after the action. Default: true." });
    json!([
        {
            "name": "sim_list",
            "description": "List the iOS simulators on this Mac: name, iOS version, state, udid, and which session holds each. A simulator is driven by one session at a time.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "sim_connect",
            "description": "Connect an iOS simulator to this session, booting it if needed. The user watches it live in Buli and can touch it too. Without udid: the session's device, or the only running device that is free.",
            "inputSchema": { "type": "object", "properties": { "udid": s("Device id from sim_list.") } }
        },
        {
            "name": "sim_screenshot",
            "description": "Take a screenshot of the simulator. Coordinates of sim_tap and sim_swipe are pixels of this image, origin at the top left.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "sim_tap",
            "description": "Tap the simulator screen at a point of the last screenshot. Returns a screenshot taken after the tap.",
            "inputSchema": { "type": "object", "required": ["x", "y"], "properties": {
                "x": n("Pixels from the left of the screenshot."), "y": n("Pixels from the top of the screenshot."),
                "hold_ms": n("Hold the touch this long for a long press. Default: a short tap."), "screenshot": shot
            } }
        },
        {
            "name": "sim_swipe",
            "description": "Drag a finger across the simulator screen, to scroll or swipe. To scroll down, drag from low to high on the screen. Returns a screenshot taken after the gesture.",
            "inputSchema": { "type": "object", "required": ["x1", "y1", "x2", "y2"], "properties": {
                "x1": n("Start, pixels from the left."), "y1": n("Start, pixels from the top."), "x2": n("End, pixels from the left."), "y2": n("End, pixels from the top."),
                "duration_ms": n("How long the drag lasts. Default: 300."), "screenshot": shot
            } }
        },
        {
            "name": "sim_type",
            "description": "Type text into the focused field of the simulator. Tap the field first. Use \\n for Return. Accents are typed as keys; emoji and other scripts go through the simulator's pasteboard.",
            "inputSchema": { "type": "object", "required": ["text"], "properties": { "text": s("The text to type."), "screenshot": shot } }
        },
        {
            "name": "sim_press",
            "description": "Press a key or a hardware button on the simulator.",
            "inputSchema": { "type": "object", "required": ["key"], "properties": {
                "key": { "type": "string", "enum": ["home", "enter", "backspace", "tab", "escape", "space", "up", "down", "left", "right"] }, "screenshot": shot
            } }
        },
        {
            "name": "sim_launch",
            "description": "Launch an app that is installed on the simulator. Building and installing it is done with the project's own scripts.",
            "inputSchema": { "type": "object", "required": ["bundle_id"], "properties": {
                "bundle_id": s("Bundle identifier of the app."), "relaunch": { "type": "boolean", "description": "Quit the app first so it starts fresh." }, "screenshot": shot
            } }
        },
        {
            "name": "sim_open_url",
            "description": "Open a URL or a deep link on the simulator.",
            "inputSchema": { "type": "object", "required": ["url"], "properties": { "url": s("The URL to open."), "screenshot": shot } }
        }
    ])
}

impl Buli {
    /// A tool call reaches us over HTTP while its `tool_use` event travels on the agent's output
    /// stream, and the two are read by different tasks. Wait until the stream has caught up, so
    /// that what the call adds to the journal (a gate, an artifact, a question) lands after the
    /// steps Claude took before it, and not in the middle of them.
    async fn mcp_wait_for_stream(&self, session_id: &str, tool: &str) {
        // Called directly, with no agent running: there is no stream to wait for.
        if !self.agents.is_alive(session_id) {
            return;
        }
        let name = format!("mcp__buli__{tool}");
        for _ in 0..150 {
            // The call's own `tool_use` row, still without a result, among the latest rows.
            let seen = self.store.scalar_i64(
                "SELECT COUNT(*) FROM journal u WHERE u.session_id = ? AND u.kind = 'tool_use' \
                 AND u.seq > (SELECT last_seq - 40 FROM sessions WHERE id = ?) \
                 AND json_extract(u.payload_json, '$.name') = ? \
                 AND NOT EXISTS (SELECT 1 FROM journal r WHERE r.session_id = u.session_id AND r.provider_key = 'tr:' || substr(u.provider_key, 4))",
                &[json!(session_id), json!(session_id), json!(name)],
            );
            if seen.unwrap_or(1) > 0 {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
    }

    /// Like `mcp_handle`, in step with the agent's stream, plus the simulator tools, which wait on the device.
    pub async fn mcp_handle_async(self: &std::sync::Arc<Self>, session_id: &str, msg: &Value) -> Option<Value> {
        let name = msg["params"]["name"].as_str().unwrap_or("");
        let call = msg["method"] == "tools/call" && msg.get("id").is_some();
        if call {
            self.mcp_wait_for_stream(session_id, name).await;
        }
        if !call {
            return self.mcp_handle(session_id, msg);
        }
        let args = &msg["params"]["arguments"];
        let outcome = if name.starts_with("sim_") {
            self.sim_tool(session_id, name, args).await
        } else if SESSION_TOOL_NAMES.contains(&name) {
            self.session_tool(session_id, name, args).await.map(|text| vec![json!({ "type": "text", "text": text })])
        } else {
            return self.mcp_handle(session_id, msg);
        };
        let result = match outcome {
            Ok(content) => json!({ "content": content }),
            Err(e) => json!({ "content": [{ "type": "text", "text": format!("Error: {e}") }], "isError": true }),
        };
        Some(json!({ "jsonrpc": "2.0", "id": msg["id"], "result": result }))
    }

    /// Handle one JSON-RPC message. `None` means "accepted, no body" (notifications).
    pub fn mcp_handle(self: &std::sync::Arc<Self>, session_id: &str, msg: &Value) -> Option<Value> {
        let id = msg.get("id").cloned();
        let method = msg["method"].as_str().unwrap_or("");
        if method.starts_with("notifications/") || id.is_none() {
            return None;
        }
        let ok = |result: Value| Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
        match method {
            "initialize" => ok(json!({
                "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-03-26"),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "buli", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Tools to hand results back to Buli."
            })),
            "ping" => ok(json!({})),
            "tools/list" => {
                let mut list = tools().as_array().cloned().unwrap_or_default();
                list.extend(session_tools().as_array().cloned().unwrap_or_default());
                if self.session(session_id).is_ok_and(|s| self.sim_tools_enabled(&s)) {
                    list.extend(sim_tools().as_array().cloned().unwrap_or_default());
                }
                ok(json!({ "tools": list }))
            }
            "tools/call" => {
                let name = msg["params"]["name"].as_str().unwrap_or("");
                let args = &msg["params"]["arguments"];
                match self.mcp_call(session_id, name, args) {
                    Ok(text) => ok(json!({ "content": [{ "type": "text", "text": text }] })),
                    Err(e) => ok(json!({ "content": [{ "type": "text", "text": format!("Error: {e}") }], "isError": true })),
                }
            }
            _ => Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("Method not found: {method}") } })),
        }
    }

    pub fn mcp_call(self: &std::sync::Arc<Self>, sid: &str, name: &str, a: &Value) -> Result<String> {
        let s = self.session(sid)?;
        match name {
            "save_artifact" => {
                let kind = str_of(a, "kind").ok_or_else(|| anyhow!("kind is required"))?;
                let content = str_of(a, "content").ok_or_else(|| anyhow!("content is required"))?;
                let phase = match kind { "intent" => "plan", "spec" => "design", "plan" => "build", _ => bail!("kind must be intent, spec or plan") };
                let title = crate::phases::artifact_file(kind).unwrap_or("artifact.md");
                let v = self.artifact_save(sid, phase, kind, None, title, "md", content, str_of(a, "note"))?;
                Ok(format!("Saved {title} v{v}. Call request_gate(phase=\"{phase}\") when it is ready for approval."))
            }
            "save_design" => {
                let title = str_of(a, "title").ok_or_else(|| anyhow!("title is required"))?;
                let html = str_of(a, "html").ok_or_else(|| anyhow!("html is required"))?;
                let v = self.artifact_save(sid, "design", "design", Some(str_of(a, "group").unwrap_or("Screens")), title, "html", html, str_of(a, "note"))?;
                Ok(format!("Saved mockup “{title}” v{v}. The user can view and approve it in Buli."))
            }
            "report_review" => {
                let payload = json!({ "findings": a["findings"].as_array().cloned().unwrap_or_default(), "regressions": a["regressions"].as_array().cloned().unwrap_or_default(), "perf": a["perf"].as_array().cloned().unwrap_or_default() });
                self.store.exec(
                    "INSERT INTO review_reports (session_id, payload_json, updated_at) VALUES (?, ?, ?) ON CONFLICT(session_id) DO UPDATE SET payload_json = excluded.payload_json, updated_at = excluded.updated_at",
                    &[json!(sid), json!(payload.to_string()), json!(now_ms())],
                )?;
                let n = payload["findings"].as_array().map(|f| f.len()).unwrap_or(0);
                self.journal_append(sid, "artifact", json!({ "kind": "review", "title": "Review report", "note": format!("{n} finding(s)"), "phase": "review" }), None, None)?;
                self.changed();
                Ok(format!("Review recorded with {n} finding(s). Add manual tests with add_manual_test, then request_gate(phase=\"review\")."))
            }
            "add_manual_test" => {
                let title = str_of(a, "title").ok_or_else(|| anyhow!("title is required"))?;
                let pos = self.store.scalar_i64("SELECT COALESCE(MAX(position), 0) + 1 FROM manual_tests WHERE session_id = ?", &[json!(sid)])?;
                let arr = |k: &str| json!(a[k].as_array().cloned().unwrap_or_default()).to_string();
                self.store.exec(
                    "INSERT INTO manual_tests (id, session_id, position, title, why, platform, setup_json, steps_json, expect_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    &[json!(new_id("mt")), json!(sid), json!(pos), json!(title), json!(str_of(a, "why")), json!(str_of(a, "platform").unwrap_or("macOS")), json!(arr("setup")), json!(arr("steps")), json!(arr("expect"))],
                )?;
                self.changed();
                Ok(format!("Manual test #{pos} added."))
            }
            "save_summary" => {
                let payload = json!({
                    "outcome": a["outcome"], "context": a["context"], "changes": a["changes"].as_array().cloned().unwrap_or_default(),
                    "decisions": a["decisions"].as_array().cloned().unwrap_or_default(), "verify": a["verify"].as_array().cloned().unwrap_or_default(),
                    "followUps": a["followUps"].as_array().cloned().unwrap_or_default()
                });
                self.store.exec(
                    "INSERT INTO summaries (session_id, payload_json, updated_at) VALUES (?, ?, ?) ON CONFLICT(session_id) DO UPDATE SET payload_json = excluded.payload_json, updated_at = excluded.updated_at",
                    &[json!(sid), json!(payload.to_string()), json!(now_ms())],
                )?;
                self.artifact_save(sid, "summary", "summary", None, "summary.md", "md", &summary_markdown(&s, &payload), None)?;
                Ok("Summary saved. Nothing to approve: the user ships and closes the session from it.".into())
            }
            "ask_user" => {
                let q = str_of(a, "question").ok_or_else(|| anyhow!("question is required"))?;
                let options = a["options"].as_array().cloned().unwrap_or_default();
                let id = new_id("q");
                let row = self.journal_append(sid, "question", json!({ "id": id, "text": q, "options": options }), None, None)?;
                self.store.exec(
                    "INSERT INTO questions (id, session_id, text, options_json, created_at, journal_seq) VALUES (?, ?, ?, ?, ?, ?)",
                    &[json!(id), json!(sid), json!(q), json!(json!(options).to_string()), json!(now_ms()), row.map(|r| r["seq"].clone()).unwrap_or(Value::Null)],
                )?;
                self.recompute_status(sid)?;
                self.notify(sid, "Claude has a question for you");
                self.changed();
                Ok("Question shown to the user. End your turn now; their answer will arrive as the next message.".into())
            }
            "request_gate" => {
                let phase = str_of(a, "phase").ok_or_else(|| anyhow!("phase is required"))?;
                if s["spaceKind"] != "dev" || s["phase"].is_null() {
                    bail!("This session has no phases.");
                }
                self.gate_request(sid, phase)?;
                Ok(format!("{} is now waiting for the user's approval. End your turn.", cap(phase)))
            }
            "set_title" => {
                let title = str_of(a, "title").ok_or_else(|| anyhow!("title is required"))?;
                self.agent_set_title(sid, title)?;
                Ok("Renamed.".into())
            }
            other => bail!("Unknown tool: {other}"),
        }
    }

    /// Upsert an artifact by (session, kind, title) and add a version. Returns the new version number.
    #[allow(clippy::too_many_arguments)]
    pub fn artifact_save(&self, sid: &str, phase: &str, kind: &str, grp: Option<&str>, title: &str, format: &str, content: &str, note: Option<&str>) -> Result<i64> {
        let existing = self.store.row("SELECT id FROM artifacts WHERE session_id = ? AND kind = ? AND title = ?", &[json!(sid), json!(kind), json!(title)])?;
        let id = match existing {
            Some(r) => r["id"].as_str().unwrap_or_default().to_string(),
            None => {
                let id = new_id("art");
                self.store.exec(
                    "INSERT INTO artifacts (id, session_id, phase, kind, grp, title, status, created_at) VALUES (?, ?, ?, ?, ?, ?, 'draft', ?)",
                    &[json!(id), json!(sid), json!(phase), json!(kind), json!(grp), json!(title), json!(now_ms())],
                )?;
                id
            }
        };
        let v = self.store.scalar_i64("SELECT COALESCE(MAX(v), 0) + 1 FROM artifact_versions WHERE artifact_id = ?", &[json!(id)])?;
        self.store.exec(
            "INSERT INTO artifact_versions (artifact_id, v, format, content, note, created_at) VALUES (?, ?, ?, ?, ?, ?)",
            &[json!(id), json!(v), json!(format), json!(content), json!(note), json!(now_ms())],
        )?;
        self.store.exec("UPDATE artifacts SET status = 'draft' WHERE id = ?", &[json!(id)])?;
        let label = if v == 1 { "Created v1".to_string() } else { format!("Updated to v{v}") };
        let text = if format == "md" { truncate(content, 600) } else { note.unwrap_or("").to_string() };
        self.journal_append(sid, "artifact", json!({ "artifactId": id, "kind": kind, "group": grp, "title": title, "note": label, "text": text, "phase": phase }), None, None)?;
        self.changed();
        Ok(v)
    }

    pub fn artifacts_list(&self, sid: &str) -> Result<Vec<Value>> {
        let mut arts = self.store.rows("SELECT id, session_id, phase, kind, grp AS \"group\", title, status, created_at FROM artifacts WHERE session_id = ? ORDER BY created_at", &[json!(sid)])?;
        for a in arts.iter_mut() {
            a["versions"] = json!(self.store.rows("SELECT v, format, content, note, created_at AS at FROM artifact_versions WHERE artifact_id = ? ORDER BY v", &[a["id"].clone()])?);
        }
        Ok(arts)
    }

    pub fn artifact_set_status(&self, artifact_id: &str, status: &str) -> Result<()> {
        self.store.exec("UPDATE artifacts SET status = ? WHERE id = ?", &[json!(status), json!(artifact_id)])?;
        self.changed();
        Ok(())
    }

    pub fn question_answer(&self, question_id: &str, answer: &str) -> Result<String> {
        let q = self.store.row("SELECT session_id, text, journal_seq, answer FROM questions WHERE id = ?", &[json!(question_id)])?.ok_or_else(|| anyhow!("Question not found"))?;
        if !q["answer"].is_null() {
            bail!("This question was already answered");
        }
        let sid = q["sessionId"].as_str().unwrap_or_default().to_string();
        self.store.exec("UPDATE questions SET answer = ?, answered_at = ? WHERE id = ?", &[json!(answer), json!(now_ms()), json!(question_id)])?;
        self.patch_journal(&sid, q["journalSeq"].as_i64(), json!({ "answer": answer }))?;
        self.recompute_status(&sid)?;
        self.changed();
        Ok(sid)
    }
}

fn summary_markdown(s: &Value, p: &Value) -> String {
    let mut md = format!("# {}\n\n{}\n\n## Context\n\n{}\n\n## What changed\n", s["title"].as_str().unwrap_or("Summary"), p["outcome"].as_str().unwrap_or(""), p["context"].as_str().unwrap_or(""));
    for c in p["changes"].as_array().cloned().unwrap_or_default() {
        md.push_str(&format!("\n### {}\n\n", c["area"].as_str().unwrap_or("")));
        for i in c["items"].as_array().cloned().unwrap_or_default() {
            md.push_str(&format!("- {}\n", i.as_str().unwrap_or("")));
        }
    }
    for (title, key) in [("Decisions", "decisions"), ("How to check it", "verify"), ("Follow-ups", "followUps")] {
        let items = p[key].as_array().cloned().unwrap_or_default();
        if !items.is_empty() {
            md.push_str(&format!("\n## {title}\n\n"));
            for i in items {
                md.push_str(&format!("- {}\n", i.as_str().unwrap_or("")));
            }
        }
    }
    md
}
