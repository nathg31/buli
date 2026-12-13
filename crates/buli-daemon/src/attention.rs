//! "Needs review": everything that is blocked on the human, derived from the store (no table of its own).

use crate::util::str_of;
use crate::Buli;
use anyhow::Result;
use serde_json::{json, Value};

const ORDER: &[&str] = &["permission", "question", "error", "gate", "merge", "design", "read"];

impl Buli {
    pub async fn attention_list(&self, project_id: Option<&str>) -> Result<Vec<Value>> {
        let sessions = self.store.rows(
            &format!(
                "SELECT {}, sp.id AS family_id, sp.name AS family_name, sp.kind AS space_kind, sp.project_id, c.title AS section_title, c.stage AS section_stage \
                 FROM sessions s JOIN sections c ON c.id = s.section_id JOIN spaces sp ON sp.id = c.space_id \
                 WHERE s.status != 'done' AND s.surface IS NULL AND s.archived_at IS NULL AND (? IS NULL OR sp.project_id = ?) ORDER BY s.updated_at DESC",
                crate::domain::SESSION_COLS
            ),
            &[json!(project_id), json!(project_id)],
        )?;
        let mut out = Vec::new();
        for s in sessions {
            let before = out.len();
            let sid = s["id"].as_str().unwrap_or_default();
            // Sessions with phases; a fast-track one is a plain conversation, like in a General space.
            let dev = s["spaceKind"] == "dev" && !s["phase"].is_null();
            let phase = s["phase"].as_str().unwrap_or("");
            let base = |kind: &str, key: &str, ask: String| json!({ "id": format!("{kind}:{key}"), "kind": kind, "session": s, "ask": ask });

            for p in self.store.rows("SELECT id, tool, input_json, suggestions_json, description, created_at FROM permission_requests WHERE session_id = ? AND status = 'pending' ORDER BY created_at", &[json!(sid)])? {
                let mut p = p;
                p["remember"] = crate::agent::remember_options(&p["suggestions"]);
                p.as_object_mut().map(|o| o.remove("suggestions"));
                p["clickLabel"] = json!(crate::gates::gate_for_tool_call(p["tool"].as_str().unwrap_or_default(), &p["input"]).map(crate::gates::Gate::label));
                let ask = match p["tool"].as_str().unwrap_or("tool") {
                    "AskUserQuestion" => "Answer Claude's questions".to_string(),
                    "ExitPlanMode" => "Approve Claude's plan or ask for changes".to_string(),
                    tool => format!("Allow or deny: {tool}"),
                };
                let mut it = base("permission", p["id"].as_str().unwrap_or(""), ask);
                it["permission"] = p;
                out.push(it);
            }
            for q in self.store.rows("SELECT id, text, options_json FROM questions WHERE session_id = ? AND answer IS NULL ORDER BY created_at", &[json!(sid)])? {
                let mut it = base("question", q["id"].as_str().unwrap_or(""), "Answer the agent to unblock it".into());
                it["question"] = q;
                out.push(it);
            }
            if s["status"] == "error" {
                let log = self.store.rows("SELECT payload_json FROM journal WHERE session_id = ? AND kind IN ('error', 'tool_result') ORDER BY seq DESC LIMIT 4", &[json!(sid)])?;
                let lines: Vec<String> = log.iter().rev().filter_map(|r| r["payload"]["text"].as_str().map(|t| crate::util::truncate(t.lines().next().unwrap_or(""), 160))).collect();
                let mut it = base("error", sid, "Decide: retry, or look at the failure".into());
                it["error"] = json!({ "summary": str_of(&s, "error").unwrap_or("The last turn failed."), "log": lines });
                out.push(it);
            }
            if dev && phase == "review" {
                let review = self.review_get(sid).await?;
                let total = review["manual"].as_array().map(|m| m.len()).unwrap_or(0);
                let left = review["manual"].as_array().map(|m| m.iter().filter(|t| t["doneAt"].is_null()).count()).unwrap_or(0);
                let ask = match (s["pr"].as_i64(), total) {
                    (Some(pr), 0) => format!("Review the report, then merge #{pr}"),
                    (Some(pr), _) => format!("Run {left} manual test(s), then merge #{pr}"),
                    (None, 0) => "Review the report and approve".to_string(),
                    (None, _) => format!("Run {left} manual test(s), then approve"),
                };
                let mut it = base("merge", sid, ask);
                it["review"] = review;
                out.push(it);
            } else if dev && phase != "summary" && self.gate(sid, phase)?["status"] == "requested" {
                let arts: Vec<Value> = self.artifacts_list(sid)?.into_iter().filter(|a| a["phase"] == phase && a["kind"] != "design").collect();
                let mut it = base("gate", &format!("{sid}:{phase}"), format!("Approve the {} phase", crate::phases::cap(phase)));
                it["artifacts"] = json!(arts);
                out.push(it);
            }
            if dev && phase == "design" {
                for a in self.artifacts_list(sid)?.into_iter().filter(|a| a["kind"] == "design" && a["status"] != "approved") {
                    let v = a["versions"].as_array().and_then(|v| v.last()).map(|v| v["v"].clone()).unwrap_or(json!(1));
                    let mut it = base("design", a["id"].as_str().unwrap_or(""), format!("Approve “{}” v{v}", a["title"].as_str().unwrap_or("mockup")));
                    it["artifact"] = a;
                    out.push(it);
                }
            }
            // "Answer ready" only when nothing more specific already asks for the user on this session.
            if !dev && out.len() == before && s["status"] == "review" && s["unread"].as_i64().unwrap_or(0) > 0 {
                let last = self.store.row("SELECT payload_json FROM journal WHERE session_id = ? AND kind = 'text' ORDER BY seq DESC LIMIT 1", &[json!(sid)])?;
                let mut it = base("read", sid, "Read Claude's answer and close or follow up".into());
                it["reply"] = last.map(|r| r["payload"]["text"].clone()).unwrap_or(Value::Null);
                out.push(it);
            }
        }
        out.sort_by_key(|i| ORDER.iter().position(|k| i["kind"] == *k).unwrap_or(99));
        Ok(out)
    }

    /// Cheap per-project counts for the sidebar badge.
    pub fn attention_counts(&self) -> Result<Value> {
        let rows = self.store.rows(
            "SELECT sp.project_id, COUNT(*) AS n FROM sessions s JOIN sections c ON c.id = s.section_id JOIN spaces sp ON sp.id = c.space_id \
             WHERE s.surface IS NULL AND s.archived_at IS NULL AND (s.status IN ('review', 'error') OR (sp.kind = 'dev' AND s.phase = 'review' AND s.status != 'done')) GROUP BY sp.project_id",
            &[],
        )?;
        let mut m = serde_json::Map::new();
        for r in rows {
            m.insert(r["projectId"].as_str().unwrap_or_default().to_string(), r["n"].clone());
        }
        Ok(Value::Object(m))
    }
}
