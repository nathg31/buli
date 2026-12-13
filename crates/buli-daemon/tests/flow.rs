//! Functional tests: the real daemon core driven through its RPC surface, with a scripted
//! stand-in for the Claude CLI (`fake-claude.mjs`) so no network or quota is needed.

use buli_daemon::{api::dispatch, Config, Core, Buli};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

fn fake_bin() -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fake-claude.mjs");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755));
    }
    p.to_string_lossy().to_string()
}

/// One transcripts dir for the whole test binary (session ids are unique, so tests don't collide).
fn init_env() {
    static ONCE: OnceLock<tempfile::TempDir> = OnceLock::new();
    let d = ONCE.get_or_init(|| tempfile::tempdir().unwrap());
    // SAFETY: set once, before any test spawns a child process that reads it.
    unsafe {
        std::env::set_var("BULI_CLAUDE_PROJECTS_DIR", d.path());
        std::env::set_var("BULI_NO_OPEN", "1");
        std::env::set_var("FAKE_CLAUDE_DELAY", "5");
    }
}

struct T {
    buli: Core,
    dir: tempfile::TempDir,
}

async fn boot_in(dir: &Path) -> Core {
    init_env();
    let buli = Buli::open(dir, Config { token: "test-token".into(), claude_bin: Some(fake_bin()), idle_secs: 900 }).unwrap();
    // Most tests exercise the permission prompts, so sessions ask unless a test says otherwise.
    if buli.store.setting("permissionMode").is_none() {
        buli.store.set_setting("permissionMode", &json!("ask")).unwrap();
    }
    buli_daemon::server::serve(buli.clone(), 0).await.unwrap();
    buli
}

async fn boot() -> T {
    let dir = tempfile::tempdir().unwrap();
    let buli = boot_in(dir.path()).await;
    T { buli, dir }
}

async fn rpc(buli: &Core, method: &str, params: Value) -> Value {
    dispatch(buli, method, &params).await.unwrap_or_else(|e| panic!("{method} failed: {e}"))
}

async fn rpc_err(buli: &Core, method: &str, params: Value) -> String {
    dispatch(buli, method, &params).await.err().map(|e| e.to_string()).unwrap_or_else(|| panic!("{method} should have failed"))
}

async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..400 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out waiting for: {what}");
}

fn sh(dir: &Path, cmd: &str) -> String {
    let out = std::process::Command::new("sh").arg("-c").arg(cmd).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "`{cmd}` failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn make_repo(root: &Path) -> PathBuf {
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("README.md"), "# Demo\n").unwrap();
    std::fs::write(repo.join("package.json"), r#"{"name":"demo","scripts":{"dev":"echo dev","e2e":"echo '  ✓ app.spec.ts › boots (1.2s)'"}}"#).unwrap();
    sh(&repo, "git init -q -b main && git config user.email t@t.t && git config user.name T && git add -A && git commit -q -m init");
    repo.canonicalize().unwrap()
}

/// Project with a General space; returns (space id, section id).
async fn general_space(buli: &Core) -> (String, String) {
    let p = rpc(buli, "project.create", json!({ "name": "Orbit", "spaces": [{ "name": "Strategy", "kind": "general" }] })).await;
    let space = p["firstSpaceId"].as_str().unwrap().to_string();
    let snap = rpc(buli, "snapshot", json!({})).await;
    let section = snap["sections"].as_array().unwrap().iter().find(|s| s["familyId"] == space.as_str()).unwrap()["id"].as_str().unwrap().to_string();
    (space, section)
}

async fn dev_space(t: &T) -> (String, String, PathBuf) {
    let repo = make_repo(t.dir.path());
    let p = rpc(&t.buli, "project.create", json!({ "name": "Orbit", "repoPath": repo, "spaces": [{ "name": "Desktop", "kind": "dev" }] })).await;
    let space = p["firstSpaceId"].as_str().unwrap().to_string();
    let snap = rpc(&t.buli, "snapshot", json!({})).await;
    let section = snap["sections"].as_array().unwrap().iter().find(|s| s["familyId"] == space.as_str()).unwrap()["id"].as_str().unwrap().to_string();
    (space, section, repo)
}

async fn new_session(buli: &Core, section: &str, title: &str) -> String {
    rpc(buli, "session.create", json!({ "sectionId": section, "title": title })).await["id"].as_str().unwrap().to_string()
}

fn journal(buli: &Core, sid: &str) -> Vec<Value> {
    buli.journal_list(sid, 0).unwrap()
}

fn kinds(buli: &Core, sid: &str) -> Vec<String> {
    journal(buli, sid).iter().map(|r| r["kind"].as_str().unwrap().to_string()).collect()
}

fn status(buli: &Core, sid: &str) -> String {
    buli.session(sid).unwrap()["status"].as_str().unwrap().to_string()
}

fn turn_done(buli: &Core, sid: &str) -> bool {
    buli.store.scalar_i64("SELECT COUNT(*) FROM turns WHERE session_id = ? AND status = 'running'", &[json!(sid)]).unwrap() == 0
        && buli.store.scalar_i64("SELECT COUNT(*) FROM turns WHERE session_id = ?", &[json!(sid)]).unwrap() > 0
}

// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn chat_roundtrip_is_journaled_and_acked() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Q1 priorities").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "hello there" })).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;

    let j = journal(&t.buli, &sid);
    assert_eq!(j[0]["kind"], "user");
    assert_eq!(j[0]["payload"]["text"], "hello there");
    let text = j.iter().find(|r| r["kind"] == "text").expect("assistant text");
    assert_eq!(text["payload"]["text"], "Echo: hello there");
    assert!(text["payload"].get("streaming").is_none(), "final text must not be marked streaming");
    assert_eq!(j.last().unwrap()["kind"], "result");
    // seq is contiguous from 1
    for (i, r) in j.iter().enumerate() {
        assert_eq!(r["seq"].as_i64().unwrap(), i as i64 + 1);
    }
    assert_eq!(t.buli.store.scalar_i64("SELECT COUNT(*) FROM outbox WHERE state = 'acked'", &[]).unwrap(), 1);
    let turn = t.buli.store.row("SELECT status, cost_usd, input_tokens, output_tokens FROM turns WHERE session_id = ?", &[json!(sid)]).unwrap().unwrap();
    assert_eq!(turn["status"], "success");
    assert_eq!(turn["outputTokens"], 340);
    // finished and unread → waiting on the user
    assert_eq!(status(&t.buli, &sid), "review");
    // reading it leaves it waiting on the user: only a new message changes that
    rpc(&t.buli, "session.update", json!({ "id": sid, "unread": false })).await;
    assert_eq!(status(&t.buli, &sid), "review");
    // quota windows came from the stream
    let usage = rpc(&t.buli, "usage.get", json!({})).await;
    let windows = usage["windows"].as_array().unwrap();
    assert!(windows.iter().any(|w| w["window"] == "seven_day" && w["utilization"] == 0.63));
    assert!(windows.iter().any(|w| w["window"] == "five_hour"));
    assert_eq!(usage["month"]["sessions"], 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_in_a_new_process_keeps_context() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Memory").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "remember the word kiwi" })).await;
    wait_for("first turn", || turn_done(&t.buli, &sid)).await;
    // Close the agent process, as the idle reaper or an app restart would.
    t.buli.agents.stop(&sid);
    wait_for("process gone", || !t.buli.agents.is_alive(&sid)).await;
    assert_eq!(t.buli.session(&sid).unwrap()["providerStarted"], 1);

    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "recall please" })).await;
    wait_for("second reply", || journal(&t.buli, &sid).iter().filter(|r| r["kind"] == "text").count() == 2).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    let last = journal(&t.buli, &sid).into_iter().filter(|r| r["kind"] == "text").last().unwrap();
    let text = last["payload"]["text"].as_str().unwrap();
    assert!(text.contains("1 earlier message"), "{text}");
    assert!(text.contains("remember the word kiwi"), "{text}");
}

fn finished_turn_costs(buli: &Core, sid: &str) -> Vec<f64> {
    buli.store.rows("SELECT cost_usd FROM turns WHERE session_id = ? AND status != 'running' ORDER BY started_at, id", &[json!(sid)]).unwrap().iter().map(|r| r["costUsd"].as_f64().unwrap()).collect()
}

fn result_costs_in_journal(buli: &Core, sid: &str) -> Vec<f64> {
    journal(buli, sid).iter().filter(|r| r["kind"] == "result").map(|r| r["payload"]["cost"].as_f64().unwrap()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_costs_what_it_added_to_the_process_total() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Cost").await;
    for (n, text) in ["first", "second"].iter().enumerate() {
        rpc(&t.buli, "session.send", json!({ "id": sid, "text": text })).await;
        wait_for("turn end", || finished_turn_costs(&t.buli, &sid).len() == n + 1).await;
    }
    for costs in [finished_turn_costs(&t.buli, &sid), result_costs_in_journal(&t.buli, &sid)] {
        assert_eq!(costs.len(), 2);
        assert!((costs[0] - 0.0123).abs() < 1e-9, "{costs:?}");
        assert!((costs[1] - 0.0123).abs() < 1e-9, "{costs:?}");
    }
    let usage = rpc(&t.buli, "usage.get", json!({})).await;
    assert!((usage["month"]["cost"].as_f64().unwrap() - 0.0246).abs() < 1e-9, "{usage}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resumed_follow_up_thread_costs_only_its_own_turns() {
    let t = boot().await;
    let (_space, section, _repo) = dev_space(&t).await;
    let sid = rpc(&t.buli, "session.create", json!({ "sectionId": section, "title": "Cost in threads", "workspace": "worktree", "branch": "john/cost-in-threads" })).await["id"].as_str().unwrap().to_string();
    t.buli.store.exec("UPDATE sessions SET phase = 'summary' WHERE id = ?", &[json!(sid)]).unwrap();
    let follow_up = rpc(&t.buli, "thread.create", json!({ "sessionId": sid })).await["id"].as_str().unwrap().to_string();
    let sends: [(&str, Option<&str>); 6] = [("main one", None), ("main two", None), ("main three", None), ("follow-up one", Some(&follow_up)), ("main four", None), ("follow-up two", Some(&follow_up))];
    for (n, (text, thread)) in sends.iter().enumerate() {
        rpc(&t.buli, "session.send", json!({ "id": sid, "text": text, "thread": thread })).await;
        wait_for("turn end", || finished_turn_costs(&t.buli, &sid).len() == n + 1).await;
    }
    let costs = finished_turn_costs(&t.buli, &sid);
    for cost in &costs {
        assert!((cost - 0.0123).abs() < 1e-9, "{costs:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resume_reporting_less_than_what_is_stored_stores_the_reported_total() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Cost drift").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "first" })).await;
    wait_for("turn end", || finished_turn_costs(&t.buli, &sid).len() == 1).await;
    t.buli.store.exec("UPDATE turns SET cost_usd = 5 WHERE session_id = ?", &[json!(sid)]).unwrap();
    t.buli.agents.stop(&sid);
    wait_for("process gone", || !t.buli.agents.is_alive(&sid)).await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "second" })).await;
    wait_for("turn end", || finished_turn_costs(&t.buli, &sid).len() == 2).await;
    let costs = finished_turn_costs(&t.buli, &sid);
    assert!((costs[1] - 0.0246).abs() < 1e-9, "{costs:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resumed_process_costs_only_its_own_turns() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Cost after restart").await;
    for n in 1..=2 {
        rpc(&t.buli, "session.send", json!({ "id": sid, "text": "before the restart" })).await;
        wait_for("turn end", || finished_turn_costs(&t.buli, &sid).len() == n).await;
    }
    t.buli.agents.stop(&sid);
    wait_for("process gone", || !t.buli.agents.is_alive(&sid)).await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "after the restart" })).await;
    wait_for("turn end", || finished_turn_costs(&t.buli, &sid).len() == 3).await;
    let costs = finished_turn_costs(&t.buli, &sid);
    assert!((costs[2] - 0.0123).abs() < 1e-9, "{costs:?}");
    assert!((result_costs_in_journal(&t.buli, &sid)[2] - 0.0123).abs() < 1e-9);
}

#[tokio::test(flavor = "multi_thread")]
async fn streaming_text_is_checkpointed_so_a_reload_sees_it() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Stream").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[slow]] one two three four five six seven eight nine ten eleven twelve" })).await;
    // Mid-stream: the row exists, is marked streaming, and already holds part of the text.
    wait_for("partial text", || journal(&t.buli, &sid).iter().any(|r| r["kind"] == "text" && r["payload"]["streaming"] == true && r["payload"]["text"].as_str().is_some_and(|s| s.len() > 8))).await;
    let partial = journal(&t.buli, &sid).into_iter().find(|r| r["kind"] == "text").unwrap();
    let seq = partial["seq"].as_i64().unwrap();
    assert!(partial["payload"]["text"].as_str().unwrap().len() < "Echo: one two three four five six seven eight nine ten eleven twelve".len());
    // A client that already rendered up to `seq - 1` only gets what it is missing.
    let replay = rpc(&t.buli, "journal.list", json!({ "sessionId": sid, "after": seq - 1 })).await;
    assert_eq!(replay[0]["seq"], seq);
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    let done = journal(&t.buli, &sid).into_iter().find(|r| r["kind"] == "text").unwrap();
    assert_eq!(done["seq"], seq, "the same row is updated in place, not duplicated");
    assert_eq!(done["payload"]["text"], "Echo: one two three four five six seven eight nine ten eleven twelve");
    assert!(done["revision"].as_i64().unwrap() > 1);
    assert_eq!(journal(&t.buli, &sid).iter().filter(|r| r["kind"] == "text").count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn permission_request_waits_for_the_user_then_allows() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Perm").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[perm]] write it" })).await;
    wait_for("permission row", || kinds(&t.buli, &sid).contains(&"permission".to_string())).await;
    assert_eq!(status(&t.buli, &sid), "review", "a pending permission means the session waits on the user");
    let att = rpc(&t.buli, "attention.list", json!({})).await;
    let item = att.as_array().unwrap().iter().find(|i| i["kind"] == "permission").expect("in the inbox").clone();
    assert_eq!(item["permission"]["tool"], "Write");
    let rid = item["permission"]["id"].as_str().unwrap().to_string();

    rpc(&t.buli, "permission.answer", json!({ "id": rid, "allow": true })).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    let cwd = t.buli.session_cwd(&t.buli.session(&sid).unwrap());
    assert_eq!(std::fs::read_to_string(cwd.join("perm.txt")).unwrap(), "hello");
    let p = journal(&t.buli, &sid).into_iter().find(|r| r["kind"] == "permission").unwrap();
    assert_eq!(p["payload"]["status"], "allowed");
    assert!(rpc_err(&t.buli, "permission.answer", json!({ "id": rid, "allow": true })).await.contains("no longer pending"));
}

#[tokio::test(flavor = "multi_thread")]
async fn denied_permission_is_reported_to_the_agent() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Deny").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[perm]]" })).await;
    wait_for("permission row", || kinds(&t.buli, &sid).contains(&"permission".to_string())).await;
    let rid = t.buli.store.row("SELECT id FROM permission_requests WHERE session_id = ?", &[json!(sid)]).unwrap().unwrap()["id"].as_str().unwrap().to_string();
    rpc(&t.buli, "permission.answer", json!({ "id": rid, "allow": false })).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    let cwd = t.buli.session_cwd(&t.buli.session(&sid).unwrap());
    assert!(!cwd.join("perm.txt").exists());
    let text = journal(&t.buli, &sid).into_iter().filter(|r| r["kind"] == "text").last().unwrap();
    assert!(text["payload"]["text"].as_str().unwrap().contains("declined"));
    assert!(journal(&t.buli, &sid).iter().any(|r| r["kind"] == "tool_result" && r["payload"]["isError"] == true));
}

fn perm_count(buli: &Core, sid: &str) -> usize {
    kinds(buli, sid).iter().filter(|k| *k == "permission").count()
}

/// Waits for the reply that ends a turn; `text` is unique to that turn.
async fn replied(buli: &Core, sid: &str, text: &str) {
    wait_for(text, || journal(buli, sid).iter().any(|r| r["kind"] == "text" && r["payload"]["text"].as_str().unwrap_or("").contains(text)) && turn_done(buli, sid)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn always_allow_keeps_a_rule_for_the_whole_project() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Rules").await;
    let project = t.buli.session(&sid).unwrap()["projectId"].as_str().unwrap().to_string();

    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[bash:pnpm lint]]" })).await;
    wait_for("permission row", || perm_count(&t.buli, &sid) == 1).await;
    let row = journal(&t.buli, &sid).into_iter().find(|r| r["kind"] == "permission").unwrap();
    assert_eq!(row["payload"]["remember"], json!({ "rules": ["Bash(pnpm lint)"], "edits": false }));
    let item = rpc(&t.buli, "attention.list", json!({})).await.as_array().unwrap().iter().find(|i| i["kind"] == "permission").unwrap().clone();
    assert_eq!(item["permission"]["remember"]["rules"], json!(["Bash(pnpm lint)"]), "the inbox offers the same choice");
    let rid = row["payload"]["requestId"].as_str().unwrap().to_string();
    assert!(rpc_err(&t.buli, "permission.answer", json!({ "id": rid, "allow": true, "remember": "edits" })).await.contains("did not offer"));

    rpc(&t.buli, "permission.answer", json!({ "id": rid, "allow": true, "remember": "rules" })).await;
    replied(&t.buli, &sid, "Ran pnpm lint.").await;
    let row = journal(&t.buli, &sid).into_iter().find(|r| r["kind"] == "permission").unwrap();
    assert_eq!(row["payload"]["status"], "allowed");
    assert_eq!(row["payload"]["remembered"], "rules");
    assert_eq!(rpc(&t.buli, "permission.rules", json!({ "projectId": project })).await, json!(["Bash(pnpm lint)"]));

    // Same process: not asked again. Another command still is.
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "second [[bash:pnpm lint]]" })).await;
    wait_for("second run", || journal(&t.buli, &sid).iter().filter(|r| r["kind"] == "tool_result").count() == 2 && turn_done(&t.buli, &sid)).await;
    assert_eq!(perm_count(&t.buli, &sid), 1);

    // Another session of the project starts with the rule.
    let other = new_session(&t.buli, &section, "Other").await;
    rpc(&t.buli, "session.send", json!({ "id": other, "text": "[[bash:pnpm lint]]" })).await;
    replied(&t.buli, &other, "Ran pnpm lint.").await;
    assert_eq!(perm_count(&t.buli, &other), 0);
    rpc(&t.buli, "session.send", json!({ "id": other, "text": "[[bash:rm -rf dist]]" })).await;
    wait_for("asks for a different command", || perm_count(&t.buli, &other) == 1).await;
    let rid = t.buli.store.row("SELECT id FROM permission_requests WHERE session_id = ?", &[json!(other)]).unwrap().unwrap()["id"].as_str().unwrap().to_string();
    rpc(&t.buli, "permission.answer", json!({ "id": rid, "allow": false })).await;
    replied(&t.buli, &other, "declined").await;

    // Forgetting the rule brings the question back.
    rpc(&t.buli, "permission.removeRule", json!({ "projectId": project, "rule": "Bash(pnpm lint)" })).await;
    assert_eq!(rpc(&t.buli, "permission.rules", json!({ "projectId": project })).await, json!([]));
    rpc(&t.buli, "session.send", json!({ "id": other, "text": "third [[bash:pnpm lint]]" })).await;
    wait_for("asks again", || perm_count(&t.buli, &other) == 2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn allow_all_edits_switches_the_session_to_accept_edits() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Edits").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[perm]]" })).await;
    wait_for("permission row", || perm_count(&t.buli, &sid) == 1).await;
    let row = journal(&t.buli, &sid).into_iter().find(|r| r["kind"] == "permission").unwrap();
    assert_eq!(row["payload"]["remember"], json!({ "rules": [], "edits": true }));
    let rid = row["payload"]["requestId"].as_str().unwrap().to_string();
    assert!(rpc_err(&t.buli, "permission.answer", json!({ "id": rid, "allow": true, "remember": "rules" })).await.contains("no rule"));
    rpc(&t.buli, "permission.answer", json!({ "id": rid, "allow": true, "remember": "edits" })).await;
    replied(&t.buli, &sid, "Wrote perm.txt.").await;
    assert_eq!(t.buli.session(&sid).unwrap()["permissionMode"], "acceptEdits");

    // Not asked again, in this process or in the next one.
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "again [[perm]]" })).await;
    wait_for("second write", || journal(&t.buli, &sid).iter().filter(|r| r["kind"] == "tool_result").count() == 2 && turn_done(&t.buli, &sid)).await;
    t.buli.agents.stop(&sid);
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "once more [[perm]]" })).await;
    wait_for("third write", || journal(&t.buli, &sid).iter().filter(|r| r["kind"] == "tool_result").count() == 3 && turn_done(&t.buli, &sid)).await;
    assert_eq!(perm_count(&t.buli, &sid), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn e2e_run_can_be_skipped_and_switched_off() {
    let t = boot().await;
    let (_, section, repo) = dev_space(&t).await;
    let marker = t.dir.path().join("e2e-finished");
    std::fs::write(repo.join("buli.yaml"), format!("e2e:\n  command: sleep 2 && touch {}\n", marker.display())).unwrap();
    sh(&repo, "git add -A && git commit -qm 'slow e2e'");
    let sid = new_session(&t.buli, &section, "Skip e2e").await;
    assert_eq!(rpc(&t.buli, "review.get", json!({ "sessionId": sid })).await["autoE2e"], true);
    assert!(rpc_err(&t.buli, "review.skipE2e", json!({ "sessionId": sid })).await.contains("No end-to-end run"));

    // Skipping stops the suite: its status sticks and the command never gets to finish.
    assert_eq!(rpc(&t.buli, "review.rerun", json!({ "sessionId": sid })).await["status"], "running");
    rpc(&t.buli, "review.skipE2e", json!({ "sessionId": sid })).await;
    assert_eq!(rpc(&t.buli, "review.get", json!({ "sessionId": sid })).await["e2e"]["status"], "stopped");
    tokio::time::sleep(std::time::Duration::from_millis(2600)).await;
    assert!(!marker.exists(), "the command was stopped");
    assert_eq!(rpc(&t.buli, "review.get", json!({ "sessionId": sid })).await["e2e"]["status"], "stopped");

    // Switched off for the space: other sessions of the space see it too.
    rpc(&t.buli, "review.setAutoE2e", json!({ "sessionId": sid, "auto": false })).await;
    let other = new_session(&t.buli, &section, "Other").await;
    assert_eq!(rpc(&t.buli, "review.get", json!({ "sessionId": other })).await["autoE2e"], false);
    assert!(!t.buli.e2e_auto(&other).unwrap());
    rpc(&t.buli, "review.setAutoE2e", json!({ "sessionId": other, "auto": true })).await;
    assert!(t.buli.e2e_auto(&sid).unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn new_sessions_do_not_ask_unless_the_user_wants_them_to() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    // Out of the box (no setting), sessions start in auto mode: edits and commands go through.
    t.buli.store.exec("DELETE FROM settings WHERE key = 'permissionMode'", &[]).unwrap();
    assert_eq!(rpc(&t.buli, "snapshot", json!({})).await["settings"]["permissionMode"], "auto");
    let sid = new_session(&t.buli, &section, "Auto").await;
    assert_eq!(t.buli.session(&sid).unwrap()["permissionMode"], "auto");
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[perm]]" })).await;
    replied(&t.buli, &sid, "Wrote perm.txt.").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[bash:pnpm lint]]" })).await;
    replied(&t.buli, &sid, "Ran pnpm lint.").await;
    assert_eq!(perm_count(&t.buli, &sid), 0);

    // The default is a setting; an explicit choice at creation wins over it.
    rpc(&t.buli, "settings.set", json!({ "key": "permissionMode", "value": "acceptEdits" })).await;
    let edits = new_session(&t.buli, &section, "Edits").await;
    assert_eq!(t.buli.session(&edits).unwrap()["permissionMode"], "acceptEdits");
    let ask = rpc(&t.buli, "session.create", json!({ "sectionId": section, "title": "Ask", "permissionMode": "ask" })).await["id"].as_str().unwrap().to_string();
    assert_eq!(t.buli.session(&ask).unwrap()["permissionMode"], "ask");
    rpc(&t.buli, "settings.set", json!({ "key": "permissionMode", "value": "nonsense" })).await;
    assert_eq!(t.buli.default_permission_mode(), "auto");
}

#[tokio::test(flavor = "multi_thread")]
async fn new_sessions_start_on_the_model_chosen_in_settings() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    assert_eq!(rpc(&t.buli, "snapshot", json!({})).await["settings"]["defaultModel"], "opusplan");
    let planner = new_session(&t.buli, &section, "Planner").await;
    assert_eq!(t.buli.session(&planner).unwrap()["model"], "opusplan");

    rpc(&t.buli, "settings.set", json!({ "key": "defaultModel", "value": "sonnet" })).await;
    let coder = new_session(&t.buli, &section, "Coder").await;
    assert_eq!(t.buli.session(&coder).unwrap()["model"], "sonnet");
    assert_eq!(t.buli.session(&planner).unwrap()["model"], "opusplan");
    let fast = rpc(&t.buli, "session.create", json!({ "sectionId": section, "title": "Fast", "model": "haiku" })).await["id"].as_str().unwrap().to_string();
    assert_eq!(t.buli.session(&fast).unwrap()["model"], "haiku");
}

#[tokio::test(flavor = "multi_thread")]
async fn usage_by_model_names_the_model_the_session_ran_on() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Plan then code").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "hello" })).await;
    replied(&t.buli, &sid, "Echo: hello").await;
    let usage = rpc(&t.buli, "usage.get", json!({})).await;
    assert_eq!(usage["byModel"], json!([{ "name": "opusplan", "share": 100.0 }]));
}

#[tokio::test(flavor = "multi_thread")]
async fn dont_ask_again_and_mode_changes_reach_the_running_process() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Stop asking").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[bash:pnpm lint]]" })).await;
    wait_for("asked", || perm_count(&t.buli, &sid) == 1).await;
    let rid = t.buli.store.row("SELECT id FROM permission_requests WHERE session_id = ?", &[json!(sid)]).unwrap().unwrap()["id"].as_str().unwrap().to_string();
    rpc(&t.buli, "permission.answer", json!({ "id": rid, "allow": true, "remember": "auto" })).await;
    replied(&t.buli, &sid, "Ran pnpm lint.").await;
    assert_eq!(t.buli.session(&sid).unwrap()["permissionMode"], "auto");
    let row = journal(&t.buli, &sid).into_iter().find(|r| r["kind"] == "permission").unwrap();
    assert_eq!(row["payload"]["remembered"], "auto");
    // Same process, another command and an edit: neither asks.
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[bash:rm -rf dist]]" })).await;
    replied(&t.buli, &sid, "Ran rm -rf dist.").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[perm]]" })).await;
    replied(&t.buli, &sid, "Wrote perm.txt.").await;
    assert_eq!(perm_count(&t.buli, &sid), 1);

    // Back to Ask from the message box, without restarting anything: the live process asks again.
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[hang]]" })).await;
    wait_for("busy", || status(&t.buli, &sid) == "running").await;
    rpc(&t.buli, "session.setOptions", json!({ "id": sid, "permissionMode": "ask" })).await;
    rpc(&t.buli, "session.interrupt", json!({ "id": sid })).await;
    wait_for("stopped", || turn_done(&t.buli, &sid)).await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[bash:pnpm build]]" })).await;
    wait_for("asked again", || perm_count(&t.buli, &sid) == 2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn interrupt_stops_a_running_turn() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Hang").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[hang]]" })).await;
    wait_for("running", || status(&t.buli, &sid) == "running" && kinds(&t.buli, &sid).contains(&"text".to_string())).await;
    rpc(&t.buli, "session.interrupt", json!({ "id": sid })).await;
    wait_for("interrupted", || turn_done(&t.buli, &sid)).await;
    let turn = t.buli.store.row("SELECT status FROM turns WHERE session_id = ?", &[json!(sid)]).unwrap().unwrap();
    assert_eq!(turn["status"], "interrupted");
    assert_ne!(status(&t.buli, &sid), "running");
    assert_ne!(status(&t.buli, &sid), "error", "an interrupt is not a failure");
    assert!(journal(&t.buli, &sid).iter().any(|r| r["kind"] == "system" && r["payload"]["text"] == "Interrupted."));
    // The session is still usable afterwards.
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "still there?" })).await;
    wait_for("reply after interrupt", || journal(&t.buli, &sid).iter().any(|r| r["payload"]["text"] == "Echo: still there?")).await;
}

fn turn_statuses(buli: &Core, sid: &str) -> Vec<String> {
    buli.store.rows("SELECT status FROM turns WHERE session_id = ? ORDER BY started_at, id", &[json!(sid)]).unwrap().iter().map(|r| r["status"].as_str().unwrap().to_string()).collect()
}

fn echoed(buli: &Core, sid: &str, text: &str) -> bool {
    journal(buli, sid).iter().any(|r| r["kind"] == "text" && r["payload"]["text"] == format!("Echo: {text}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_sent_while_claude_works_interrupts_and_is_handled() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Change of mind").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[hang]]" })).await;
    wait_for("running", || status(&t.buli, &sid) == "running" && kinds(&t.buli, &sid).contains(&"text".to_string())).await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "do this instead", "whenBusy": "interrupt" })).await;
    wait_for("handled", || echoed(&t.buli, &sid, "do this instead") && turn_done(&t.buli, &sid)).await;
    assert_eq!(turn_statuses(&t.buli, &sid), ["interrupted", "success"]);
    assert_ne!(status(&t.buli, &sid), "error");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_message_waits_for_the_turn_to_finish() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Queue").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[slow]] one two three four five six seven eight nine ten eleven twelve" })).await;
    wait_for("running", || status(&t.buli, &sid) == "running" && kinds(&t.buli, &sid).contains(&"text".to_string())).await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "and then this", "whenBusy": "queue" })).await;
    let info = rpc(&t.buli, "session.get", json!({ "id": sid })).await;
    assert_eq!(info["queue"].as_array().unwrap().len(), 1, "shown as queued while the turn runs");
    assert_eq!(info["queue"][0]["text"], "and then this");
    assert!(!journal(&t.buli, &sid).iter().any(|r| r["kind"] == "user" && r["payload"]["text"] == "and then this"), "kept out of the conversation until it is sent");
    assert_eq!(turn_statuses(&t.buli, &sid), ["running"], "the turn in progress is left alone");
    wait_for("handled afterwards", || echoed(&t.buli, &sid, "and then this") && turn_done(&t.buli, &sid)).await;
    assert_eq!(turn_statuses(&t.buli, &sid), ["success", "success"]);
    let texts: Vec<String> = journal(&t.buli, &sid).iter().filter(|r| r["kind"] == "text").map(|r| r["payload"]["text"].as_str().unwrap_or("").to_string()).collect();
    assert!(texts[0].ends_with("eleven twelve"), "the first reply was not cut short: {texts:?}");
    assert_eq!(rpc(&t.buli, "session.get", json!({ "id": sid })).await["queue"], json!([]));
    // It joined the conversation when it was sent: after the first reply, not where it was typed.
    let kinds: Vec<(String, String)> = journal(&t.buli, &sid).iter().filter(|r| r["kind"] == "user" || r["kind"] == "text").map(|r| (r["kind"].as_str().unwrap_or("").to_string(), r["payload"]["text"].as_str().unwrap_or("").to_string())).collect();
    let at = kinds.iter().position(|(k, t)| k == "user" && t == "and then this").unwrap();
    assert!(kinds[..at].iter().any(|(k, t)| k == "text" && t.ends_with("eleven twelve")), "{kinds:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_message_can_be_taken_back_or_sent_now() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Queue actions").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[hang]]" })).await;
    wait_for("running", || status(&t.buli, &sid) == "running" && kinds(&t.buli, &sid).contains(&"text".to_string())).await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "never mind", "whenBusy": "queue" })).await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "right now", "whenBusy": "queue" })).await;
    let queue = rpc(&t.buli, "session.get", json!({ "id": sid })).await["queue"].clone();
    assert_eq!(queue.as_array().unwrap().len(), 2);
    // Taken back (to edit, or dropped): what it held comes back, nothing is sent.
    let back = rpc(&t.buli, "queue.remove", json!({ "id": queue[0]["id"] })).await;
    assert_eq!(back["text"], "never mind");
    // Sent now: the running turn stops and handles it.
    rpc(&t.buli, "queue.sendNow", json!({ "id": queue[1]["id"] })).await;
    wait_for("handled now", || echoed(&t.buli, &sid, "right now") && turn_done(&t.buli, &sid)).await;
    assert_eq!(turn_statuses(&t.buli, &sid), ["interrupted", "success"]);
    assert!(!echoed(&t.buli, &sid, "never mind"));
    assert_eq!(rpc(&t.buli, "session.get", json!({ "id": sid })).await["queue"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_keeps_queued_messages_for_resume() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Stop with a queue").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[hang]]" })).await;
    wait_for("running", || status(&t.buli, &sid) == "running" && kinds(&t.buli, &sid).contains(&"text".to_string())).await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "later", "whenBusy": "queue" })).await;
    rpc(&t.buli, "session.interrupt", json!({ "id": sid })).await;
    wait_for("interrupted", || turn_done(&t.buli, &sid)).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(turn_statuses(&t.buli, &sid), ["interrupted"], "Stop means stop");
    assert_eq!(rpc(&t.buli, "session.get", json!({ "id": sid })).await["queued"], 1);
    rpc(&t.buli, "session.resume", json!({ "id": sid })).await;
    wait_for("delivered on resume", || echoed(&t.buli, &sid, "later")).await;
}

/// Found with the real CLI: the kill that backs up an interrupt must not hit the turn that follows it.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_started_right_after_an_interrupt_is_left_alone() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Hang then go").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[hang]]" })).await;
    wait_for("running", || status(&t.buli, &sid) == "running" && kinds(&t.buli, &sid).contains(&"text".to_string())).await;
    rpc(&t.buli, "session.interrupt", json!({ "id": sid })).await;
    wait_for("interrupted", || turn_done(&t.buli, &sid)).await;
    // A slow turn that is still running when the 3-second fallback of the interrupt fires.
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[slow]] one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen" })).await;
    tokio::time::sleep(std::time::Duration::from_millis(3600)).await;
    wait_for("slow turn done", || turn_done(&t.buli, &sid)).await;
    let last = t.buli.store.row("SELECT status FROM turns WHERE session_id = ? ORDER BY started_at DESC LIMIT 1", &[json!(sid)]).unwrap().unwrap();
    assert_eq!(last["status"], "success", "the follow-up turn must finish normally");
    assert!(journal(&t.buli, &sid).iter().any(|r| r["kind"] == "text" && r["payload"]["text"].as_str().is_some_and(|x| x.ends_with("fifteen sixteen"))));
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_crash_marks_the_session_failed_and_it_recovers() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Crash").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[crash]]" })).await;
    wait_for("error status", || status(&t.buli, &sid) == "error").await;
    let s = t.buli.session(&sid).unwrap();
    assert!(s["error"].as_str().unwrap().contains("simulated crash"), "{}", s["error"]);
    assert!(kinds(&t.buli, &sid).contains(&"error".to_string()));
    let att = rpc(&t.buli, "attention.list", json!({})).await;
    assert!(att.as_array().unwrap().iter().any(|i| i["kind"] == "error"));
    // Sending again resumes the same conversation and clears the error.
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "recall" })).await;
    wait_for("recovered reply", || journal(&t.buli, &sid).iter().any(|r| r["kind"] == "text" && r["payload"]["text"].as_str().is_some_and(|x| x.contains("I remember")))).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    assert_ne!(status(&t.buli, &sid), "error");
}

#[tokio::test(flavor = "multi_thread")]
async fn daemon_restart_recovers_from_claudes_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let sid;
    {
        let buli = boot_in(dir.path()).await;
        let (_, section) = general_space(&buli).await;
        sid = new_session(&buli, &section, "Restart").await;
        rpc(&buli, "session.send", json!({ "id": sid, "text": "[[hang]] long job" })).await;
        wait_for("partial text", || journal(&buli, &sid).iter().any(|r| r["kind"] == "text" && r["payload"]["streaming"] == true)).await;
        rpc(&buli, "draft.set", json!({ "sessionId": sid, "text": "half-typed thought" })).await;
        // Simulate a hard daemon death: the process dies, and the store is left as it was mid-turn.
        buli.stop_all_agents();
        wait_for("turn closed", || turn_done(&buli, &sid)).await;
        buli.store.exec("UPDATE turns SET status = 'running', ended_at = NULL WHERE session_id = ?", &[json!(sid)]).unwrap();
        buli.store.exec("DELETE FROM journal WHERE session_id = ? AND kind = 'system'", &[json!(sid)]).unwrap();
        buli.store.exec("UPDATE sessions SET status = 'running' WHERE id = ?", &[json!(sid)]).unwrap();
        let text = journal(&buli, &sid).into_iter().find(|r| r["kind"] == "text").unwrap();
        buli.journal_update(&sid, text["seq"].as_i64().unwrap(), json!({ "text": "Working on it", "streaming": true }), false).unwrap();
    }
    // A new daemon on the same data.
    let buli = boot_in(dir.path()).await;
    assert_eq!(buli.store.scalar_i64("SELECT COUNT(*) FROM turns WHERE status = 'running'", &[]).unwrap(), 0);
    assert_eq!(status(&buli, &sid), "idle");
    let j = journal(&buli, &sid);
    let note = j.iter().find(|r| r["kind"] == "system").expect("restart note");
    assert_eq!(note["payload"]["resume"], true);
    let text = j.iter().find(|r| r["kind"] == "text").unwrap();
    assert!(text["payload"].get("streaming").is_none(), "half-written rows are closed");
    // Nothing the user typed is lost, sent or not.
    assert_eq!(j[0]["payload"]["text"], "[[hang]] long job");
    assert_eq!(rpc(&buli, "session.get", json!({ "id": sid })).await["draft"], "half-typed thought");
    let info = rpc(&buli, "session.get", json!({ "id": sid })).await;
    assert_eq!(info["interrupted"], true);
    // And the conversation continues with its context.
    rpc(&buli, "session.send", json!({ "id": sid, "text": "recall" })).await;
    wait_for("reply after restart", || journal(&buli, &sid).iter().any(|r| r["kind"] == "text" && r["payload"]["text"].as_str().is_some_and(|x| x.contains("[[hang]] long job")))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unacknowledged_message_is_redelivered_once() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Outbox").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "first" })).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    t.buli.agents.stop(&sid);
    wait_for("process gone", || !t.buli.agents.is_alive(&sid)).await;
    // A message recorded but never delivered (daemon died right after the write).
    let row = t.buli.journal_append(&sid, "user", json!({ "text": "second, never delivered" }), None, None).unwrap().unwrap();
    t.buli.store.exec("INSERT INTO outbox (id, session_id, created_at, text, state, journal_seq) VALUES ('o2', ?, 1, 'second, never delivered', 'sent', ?)", &[json!(sid), row["seq"].clone()]).unwrap();
    t.buli.reconcile_transcript(&sid).unwrap();
    assert_eq!(t.buli.store.row("SELECT state FROM outbox WHERE id = 'o2'", &[]).unwrap().unwrap()["state"], "queued");
    assert_eq!(rpc(&t.buli, "session.get", json!({ "id": sid })).await["queued"], 1);

    rpc(&t.buli, "session.resume", json!({ "id": sid })).await;
    wait_for("redelivered reply", || journal(&t.buli, &sid).iter().any(|r| r["payload"]["text"] == "Echo: second, never delivered")).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    assert_eq!(journal(&t.buli, &sid).iter().filter(|r| r["kind"] == "user" && r["payload"]["text"] == "second, never delivered").count(), 1);
    assert_eq!(journal(&t.buli, &sid).iter().filter(|r| r["payload"]["text"] == "Echo: second, never delivered").count(), 1);
    assert_eq!(t.buli.store.row("SELECT state FROM outbox WHERE id = 'o2'", &[]).unwrap().unwrap()["state"], "acked");
}

#[tokio::test(flavor = "multi_thread")]
async fn question_goes_to_the_inbox_and_the_answer_reaches_the_agent() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Ask").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[ask]]" })).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    assert_eq!(status(&t.buli, &sid), "review");
    let att = rpc(&t.buli, "attention.list", json!({})).await;
    let q = att.as_array().unwrap().iter().find(|i| i["kind"] == "question").unwrap().clone();
    assert_eq!(q["question"]["options"][0], "Keep it silent");
    rpc(&t.buli, "question.answer", json!({ "id": q["question"]["id"], "answer": "Keep it silent" })).await;
    wait_for("agent got the answer", || journal(&t.buli, &sid).iter().any(|r| r["kind"] == "text" && r["payload"]["text"].as_str().is_some_and(|x| x.contains("Keep it silent")))).await;
    let row = journal(&t.buli, &sid).into_iter().find(|r| r["kind"] == "question").unwrap();
    assert_eq!(row["payload"]["answer"], "Keep it silent");
    let att = rpc(&t.buli, "attention.list", json!({})).await;
    assert!(!att.as_array().unwrap().iter().any(|i| i["kind"] == "question"));
}

#[tokio::test(flavor = "multi_thread")]
async fn dev_session_goes_from_plan_to_summary_with_commits() {
    let t = boot().await;
    let (space, section, repo) = dev_space(&t).await;
    let sid = rpc(&t.buli, "session.create", json!({ "sectionId": section, "title": "Email link on todos", "workspace": "worktree", "branch": "john/email-link", "base": "main" })).await["id"].as_str().unwrap().to_string();
    let s = t.buli.session(&sid).unwrap();
    assert_eq!(s["phase"], "plan");
    let wt = PathBuf::from(s["worktreePath"].as_str().unwrap());
    assert_eq!(wt, repo.join(".worktrees/email-link"));
    assert!(wt.join("README.md").exists());
    assert!(std::fs::read_to_string(repo.join(".git/info/exclude")).unwrap().contains(".worktrees/"));

    // Plan: the first message carries the phase instructions; the agent saves intent.md and asks for the gate.
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "Todos from email should link back to the thread" })).await;
    wait_for("plan gate", || t.buli.gate(&sid, "plan").unwrap()["status"] == "requested").await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    assert_eq!(journal(&t.buli, &sid)[0]["payload"]["text"], "Todos from email should link back to the thread", "instructions are not shown as user text");
    let arts = rpc(&t.buli, "artifacts.list", json!({ "sessionId": sid })).await;
    assert_eq!(arts[0]["kind"], "intent");
    assert!(arts[0]["versions"][0]["content"].as_str().unwrap().contains("## Problem"));
    let att = rpc(&t.buli, "attention.list", json!({})).await;
    assert!(att.as_array().unwrap().iter().any(|i| i["kind"] == "gate" && i["ask"] == "Approve the Plan phase"));

    // Approve → Design starts by itself.
    assert_eq!(rpc(&t.buli, "gate.approve", json!({ "sessionId": sid })).await["phase"], "design");
    wait_for("design gate", || t.buli.gate(&sid, "design").unwrap()["status"] == "requested").await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    let log = sh(&wt, "git log --oneline -- intent");
    assert!(log.contains("intent.md"), "intent.md is committed when Plan is approved: {log}");
    let arts = rpc(&t.buli, "artifacts.list", json!({ "sessionId": sid })).await;
    let designs: Vec<&Value> = arts.as_array().unwrap().iter().filter(|a| a["kind"] == "design").collect();
    assert_eq!(designs.len(), 2);
    assert_eq!(designs[0]["group"], "Screens");
    assert!(designs[0]["versions"][0]["content"].as_str().unwrap().starts_with("<!doctype html>"));
    let att = rpc(&t.buli, "attention.list", json!({})).await;
    assert_eq!(att.as_array().unwrap().iter().filter(|i| i["kind"] == "design").count(), 2);
    rpc(&t.buli, "artifact.setStatus", json!({ "id": designs[0]["id"], "status": "approved" })).await;
    let att = rpc(&t.buli, "attention.list", json!({})).await;
    assert_eq!(att.as_array().unwrap().iter().filter(|i| i["kind"] == "design").count(), 1);

    // Approve → Build: plan.md, a real file change, then the gate.
    assert_eq!(rpc(&t.buli, "gate.approve", json!({ "sessionId": sid })).await["phase"], "build");
    wait_for("build gate", || t.buli.gate(&sid, "build").unwrap()["status"] == "requested").await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    // What a tool call adds to the journal comes after the steps Claude took before it: the gate
    // is requested once the command has run, not in the middle of the work. (The call arrives over
    // HTTP while its steps travel on the agent's output: the daemon keeps the two in step.)
    let build: Vec<Value> = journal(&t.buli, &sid).into_iter().filter(|r| r["phase"] == "build").collect();
    let at = |f: &dyn Fn(&Value) -> bool| build.iter().position(|r| f(r)).expect("row is in the journal");
    let gate_at = at(&|r| r["kind"] == "gate" && r["payload"]["status"] == "requested");
    let bash = at(&|r| r["kind"] == "tool_use" && r["payload"]["name"] == "Bash");
    let bash_result = at(&|r| r["kind"] == "tool_result" && r["payload"]["toolUseId"] == build[bash]["payload"]["id"]);
    let asked = at(&|r| r["kind"] == "tool_use" && r["payload"]["name"] == "mcp__buli__request_gate");
    assert!(bash < bash_result && bash_result < asked && asked < gate_at, "out of order: {:?}", build.iter().map(|r| format!("{}:{}", r["kind"].as_str().unwrap_or(""), r["payload"]["name"].as_str().unwrap_or(""))).collect::<Vec<_>>());
    let changes = rpc(&t.buli, "git.changes", json!({ "sessionId": sid })).await;
    let link = changes.as_array().unwrap().iter().find(|c| c["path"] == "src/link.ts").expect("new file listed");
    assert_eq!(link["kind"], "added");
    let diff = rpc(&t.buli, "git.diff", json!({ "sessionId": sid, "path": "src/link.ts" })).await;
    assert!(diff.as_array().unwrap().iter().any(|l| l["k"] == "a" && l["s"].as_str().unwrap().contains("thread://")));
    assert!(sh(&wt, "git log --oneline -- intent").contains("spec.md"));

    // Approve → Review: e2e runs by itself, the agent reports, manual tests gate the merge.
    assert_eq!(rpc(&t.buli, "gate.approve", json!({ "sessionId": sid })).await["phase"], "review");
    wait_for("review gate", || t.buli.gate(&sid, "review").unwrap()["status"] == "requested").await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    wait_for("e2e finished", || t.buli.store.scalar_i64("SELECT COUNT(*) FROM e2e_runs WHERE session_id = ? AND status = 'passed'", &[json!(sid)]).unwrap() == 1).await;
    let review = rpc(&t.buli, "review.get", json!({ "sessionId": sid })).await;
    assert_eq!(review["findings"].as_array().unwrap().len(), 2);
    assert_eq!(review["findings"][0]["severity"], "high");
    assert_eq!(review["e2e"]["results"][0]["name"], "boots");
    assert_eq!(review["manual"].as_array().unwrap().len(), 2);
    let err = rpc_err(&t.buli, "gate.approve", json!({ "sessionId": sid })).await;
    assert!(err.contains("2 manual test(s)"), "{err}");
    for m in review["manual"].as_array().unwrap() {
        rpc(&t.buli, "manual.toggle", json!({ "id": m["id"] })).await;
    }

    // Approve → Summary, then closing the session.
    assert_eq!(rpc(&t.buli, "gate.approve", json!({ "sessionId": sid })).await["phase"], "summary");
    wait_for("summary saved", || t.buli.store.scalar_i64("SELECT COUNT(*) FROM summaries WHERE session_id = ?", &[json!(sid)]).unwrap_or(0) == 1).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    assert_ne!(t.buli.gate(&sid, "summary").unwrap()["status"], "requested", "Summary asks for no approval");
    let att = rpc(&t.buli, "attention.list", json!({})).await;
    assert!(!att.as_array().unwrap().iter().any(|i| i["kind"] == "gate" && i["session"]["id"] == sid.as_str()), "nothing in Needs review: {att}");
    let sum = rpc(&t.buli, "summary.get", json!({ "sessionId": sid })).await;
    assert!(sum["doc"]["outcome"].as_str().unwrap().contains("working link"));
    assert!(sum["files"].as_array().unwrap().iter().any(|f| f["path"] == "src/link.ts"));
    assert_eq!(rpc(&t.buli, "gate.approve", json!({ "sessionId": sid })).await["done"], true);
    assert_eq!(status(&t.buli, &sid), "done");
    assert!(sh(&wt, "git log --oneline -- intent").contains("summary.md"));
    let files = sh(&wt, "git ls-files intent");
    for f in ["intent.md", "spec.md", "plan.md", "summary.md"] {
        assert!(files.contains(f), "{f} committed under intent/: {files}");
    }

    // IDE: checkouts, tree, file content with added lines.
    let cos = rpc(&t.buli, "files.checkouts", json!({ "spaceId": space })).await;
    assert_eq!(cos[0]["kind"], "main");
    let wt_co = cos.as_array().unwrap().iter().find(|c| c["kind"] == "worktree").unwrap();
    assert_eq!(wt_co["branch"], "john/email-link");
    let tree = rpc(&t.buli, "files.tree", json!({ "spaceId": space, "checkoutId": sid })).await;
    assert!(tree["paths"].as_array().unwrap().iter().any(|p| p == "src/link.ts"));
    assert!(tree["changes"].as_array().unwrap().iter().any(|c| c["path"] == "src/link.ts"));
    let file = rpc(&t.buli, "files.read", json!({ "spaceId": space, "checkoutId": sid, "path": "src/link.ts" })).await;
    assert!(file["text"].as_str().unwrap().contains("thread://"));
    assert_eq!(file["added"], json!([1]));
    let main_tree = rpc(&t.buli, "files.tree", json!({ "spaceId": space, "checkoutId": "main" })).await;
    assert!(!main_tree["paths"].as_array().unwrap().iter().any(|p| p == "src/link.ts"), "main does not have the branch's file");
    assert!(rpc_err(&t.buli, "files.read", json!({ "spaceId": space, "checkoutId": "main", "path": "../secret" })).await.contains("Invalid path"));

    // Search finds the user's message, the artifact and the session.
    let hits = rpc(&t.buli, "search", json!({ "q": "thread", "spaceId": space })).await;
    let kinds: Vec<&str> = hits.as_array().unwrap().iter().map(|h| h["kind"].as_str().unwrap()).collect();
    assert!(kinds.contains(&"mine") && kinds.contains(&"artifact"), "{kinds:?}");
    let hits = rpc(&t.buli, "search", json!({ "q": "email link", "spaceId": space })).await;
    assert_eq!(hits[0]["kind"], "session");
    assert!(rpc(&t.buli, "search", json!({ "q": "zzzznotthere", "spaceId": space })).await.as_array().unwrap().is_empty());

    // Deleting the session removes its worktree.
    rpc(&t.buli, "session.delete", json!({ "id": sid, "removeWorktree": true })).await;
    assert!(!wt.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn edits_are_refused_before_build() {
    let t = boot().await;
    let (_, section, _) = dev_space(&t).await;
    let sid = rpc(&t.buli, "session.create", json!({ "sectionId": section, "title": "Guard", "workspace": "local" })).await["id"].as_str().unwrap().to_string();
    assert_eq!(t.buli.session(&sid).unwrap()["branch"], "main");
    // The fake asks permission for a Write while the session is still in Plan.
    t.buli.send_message(&sid, "[[perm]]", None, false).await.unwrap();
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    assert!(!kinds(&t.buli, &sid).contains(&"permission".to_string()), "Buli answers by itself, the user is not asked");
    let text = journal(&t.buli, &sid).into_iter().filter(|r| r["kind"] == "text").last().unwrap();
    assert!(text["payload"]["text"].as_str().unwrap().contains("Plan phase"), "{}", text["payload"]["text"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn request_changes_sends_the_note_to_the_agent() {
    let t = boot().await;
    let (_, section, _) = dev_space(&t).await;
    let sid = rpc(&t.buli, "session.create", json!({ "sectionId": section, "title": "Changes", "workspace": "local" })).await["id"].as_str().unwrap().to_string();
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "plan it" })).await;
    wait_for("plan gate", || t.buli.gate(&sid, "plan").unwrap()["status"] == "requested").await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    rpc(&t.buli, "gate.requestChanges", json!({ "sessionId": sid, "note": "Add the offline case" })).await;
    assert_eq!(t.buli.gate(&sid, "plan").unwrap()["status"], "changes");
    wait_for("agent saw the note", || journal(&t.buli, &sid).iter().any(|r| r["kind"] == "text" && r["payload"]["text"].as_str().is_some_and(|x| x.contains("Add the offline case")))).await;
    assert_eq!(t.buli.session(&sid).unwrap()["phase"], "plan", "the phase does not advance");
}

#[tokio::test(flavor = "multi_thread")]
async fn structure_crud_and_guards() {
    let t = boot().await;
    let repo = make_repo(t.dir.path());
    let p1 = rpc(&t.buli, "project.create", json!({ "name": "Orbit", "org": "github.com/orbit", "repoPath": repo, "spaces": [{ "name": "App", "kind": "dev" }, { "name": "Strategy", "kind": "general" }] })).await;
    // A project whose Development space points at a bad folder is refused as a whole.
    let err = rpc_err(&t.buli, "project.create", json!({ "name": "Broken", "repoPath": "/definitely/not/here", "spaces": [{ "name": "Notes", "kind": "general" }, { "name": "App", "kind": "dev" }] })).await;
    assert!(!err.is_empty());
    let snap = rpc(&t.buli, "snapshot", json!({})).await;
    assert_eq!(snap["projects"].as_array().unwrap().len(), 1);
    assert_eq!(snap["families"].as_array().unwrap().len(), 2);
    let dev = snap["families"].as_array().unwrap().iter().find(|f| f["kind"] == "dev").unwrap().clone();
    assert_eq!(dev["repo"], "repo");
    // Each space starts with one section: a current release for dev, "General" otherwise.
    let secs = snap["sections"].as_array().unwrap();
    assert!(secs.iter().any(|s| s["familyId"] == dev["id"] && s["title"] == "0.1.0" && s["stage"] == "current"));
    assert!(secs.iter().any(|s| s["title"] == "General" && s["stage"].is_null()));

    // Releases: "v" prefix is dropped, new ones are planned, only one is current.
    let r2 = rpc(&t.buli, "section.create", json!({ "familyId": dev["id"], "title": "v0.2.0" })).await;
    let sec = t.buli.store.row("SELECT title, stage FROM sections WHERE id = ?", &[r2["id"].clone()]).unwrap().unwrap();
    assert_eq!((sec["title"].as_str().unwrap(), sec["stage"].as_str().unwrap()), ("0.2.0", "planned"));
    rpc(&t.buli, "section.update", json!({ "id": r2["id"], "stage": "current" })).await;
    assert_eq!(t.buli.store.scalar_i64("SELECT COUNT(*) FROM sections WHERE space_id = ? AND stage = 'current'", &[dev["id"].clone()]).unwrap(), 1);

    // Guards.
    assert!(rpc_err(&t.buli, "space.create", json!({ "projectId": p1["id"], "name": "Bad", "kind": "dev", "repoPath": t.dir.path() })).await.contains("not a git repository"));
    // A Development space may start without a repository; sessions then ask for one.
    let bare = rpc(&t.buli, "space.create", json!({ "projectId": p1["id"], "name": "Later", "kind": "dev" })).await;
    let bare_sec = t.buli.store.row("SELECT id FROM sections WHERE space_id = ?", &[bare["id"].clone()]).unwrap().unwrap();
    assert!(rpc_err(&t.buli, "session.create", json!({ "sectionId": bare_sec["id"], "title": "x" })).await.contains("no repository"));
    rpc(&t.buli, "space.update", json!({ "id": bare["id"], "repoPath": repo })).await;
    assert!(t.buli.space(bare["id"].as_str().unwrap()).unwrap()["repoPath"].is_string());
    rpc(&t.buli, "space.delete", json!({ "id": bare["id"] })).await;
    assert!(rpc_err(&t.buli, "project.delete", json!({ "id": p1["id"] })).await.contains("at least one project"));
    let sid = new_session(&t.buli, r2["id"].as_str().unwrap(), "Occupied").await;
    assert!(rpc_err(&t.buli, "section.delete", json!({ "id": r2["id"] })).await.contains("still has 1 session"));
    rpc(&t.buli, "session.delete", json!({ "id": sid, "removeWorktree": true })).await;
    rpc(&t.buli, "section.delete", json!({ "id": r2["id"] })).await;

    // Space context and rename; project rename and delete (repositories are never touched).
    rpc(&t.buli, "space.update", json!({ "id": dev["id"], "name": "Desktop", "context": "Focus on src/", "icon": "desktop" })).await;
    let sp = t.buli.space(dev["id"].as_str().unwrap()).unwrap();
    assert_eq!((sp["name"].as_str().unwrap(), sp["context"].as_str().unwrap()), ("Desktop", "Focus on src/"));
    rpc(&t.buli, "project.update", json!({ "id": p1["id"], "name": "Orbit Two" })).await;
    let p2 = rpc(&t.buli, "project.create", json!({ "name": "Side", "spaces": [{ "name": "Notes", "kind": "general" }] })).await;
    rpc(&t.buli, "project.delete", json!({ "id": p1["id"] })).await;
    let snap = rpc(&t.buli, "snapshot", json!({})).await;
    assert_eq!(snap["projects"][0]["id"], p2["id"]);
    assert_eq!(snap["families"].as_array().unwrap().len(), 1);
    assert!(repo.join("README.md").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn archive_stops_the_turn_hides_the_session_and_restore_brings_it_back() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;

    // A session waiting on a question is in Needs review until it is archived.
    let asked = new_session(&t.buli, &section, "Asked").await;
    rpc(&t.buli, "session.send", json!({ "id": asked, "text": "[[ask]]" })).await;
    wait_for("question", || turn_done(&t.buli, &asked)).await;
    assert_eq!(status(&t.buli, &asked), "review");
    let in_inbox = |att: &Value| att.as_array().unwrap().iter().any(|i| i["session"]["id"] == asked.as_str());
    assert!(in_inbox(&rpc(&t.buli, "attention.list", json!({})).await));
    let updated = t.buli.session(&asked).unwrap()["updatedAt"].clone();
    rpc(&t.buli, "session.archive", json!({ "id": asked })).await;
    assert!(!t.buli.session(&asked).unwrap()["archivedAt"].is_null());
    assert!(!in_inbox(&rpc(&t.buli, "attention.list", json!({})).await));
    assert_eq!(rpc(&t.buli, "snapshot", json!({})).await["attentionCount"].as_object().unwrap().len(), 0);
    // Archived sessions are read-only.
    assert!(rpc_err(&t.buli, "session.send", json!({ "id": asked, "text": "hello?" })).await.contains("archived"));
    // Archiving twice is a no-op.
    rpc(&t.buli, "session.archive", json!({ "id": asked })).await;

    // Restore: same status, same place, back in the inbox.
    rpc(&t.buli, "session.restore", json!({ "id": asked })).await;
    let s = t.buli.session(&asked).unwrap();
    assert!(s["archivedAt"].is_null());
    assert_eq!(s["status"], "review");
    assert_eq!(s["updatedAt"], updated, "archive/restore must not move the session in the list");
    assert!(in_inbox(&rpc(&t.buli, "attention.list", json!({})).await));

    // Archiving a running session interrupts its turn.
    let busy = new_session(&t.buli, &section, "Busy").await;
    rpc(&t.buli, "session.send", json!({ "id": busy, "text": "[[hang]]" })).await;
    wait_for("running", || status(&t.buli, &busy) == "running" && kinds(&t.buli, &busy).contains(&"text".to_string())).await;
    rpc(&t.buli, "session.archive", json!({ "id": busy })).await;
    wait_for("interrupted", || turn_done(&t.buli, &busy)).await;
    let turn = t.buli.store.row("SELECT status FROM turns WHERE session_id = ?", &[json!(busy)]).unwrap().unwrap();
    assert_eq!(turn["status"], "interrupted");
    assert_ne!(status(&t.buli, &busy), "running");
    // Nothing is deleted: the snapshot still lists it, flagged.
    let snap = rpc(&t.buli, "snapshot", json!({})).await;
    let row = snap["sessions"].as_array().unwrap().iter().find(|s| s["id"] == busy.as_str()).unwrap().clone();
    assert!(row["archivedAt"].as_i64().is_some());

    // A section that only holds archived sessions explains why it can't be deleted.
    let err = rpc_err(&t.buli, "section.delete", json!({ "id": section })).await;
    assert!(err.contains("1 of them archived"), "{err}");
    rpc(&t.buli, "session.restore", json!({ "id": busy })).await;
    rpc(&t.buli, "session.send", json!({ "id": busy, "text": "back" })).await;
    wait_for("reply after restore", || journal(&t.buli, &busy).iter().any(|r| r["payload"]["text"] == "Echo: back")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn run_environment_streams_output_and_reports_exit() {
    let t = boot().await;
    let (_, section, _) = dev_space(&t).await;
    let sid = rpc(&t.buli, "session.create", json!({ "sectionId": section, "title": "Run", "workspace": "local" })).await["id"].as_str().unwrap().to_string();
    let targets = rpc(&t.buli, "run.targets", json!({ "sessionId": sid })).await;
    assert_eq!(targets[0]["command"], "npm run dev");
    let mut rx = t.buli.bus.subscribe();
    let env = rpc(&t.buli, "run.start", json!({ "sessionId": sid, "command": "echo hello-from-buli && echo line-two", "label": "Echo", "resource": "port:1420" })).await;
    let eid = env["id"].as_str().unwrap().to_string();
    wait_for("exit", || t.buli.store.row("SELECT status FROM environments WHERE id = ?", &[json!(eid)]).unwrap().unwrap()["status"] == "exited").await;
    let out = rpc(&t.buli, "run.output", json!({ "id": eid, "after": 0 })).await;
    let text: String = out["chunks"].as_array().unwrap().iter().map(|c| c["data"].as_str().unwrap()).collect();
    assert!(text.contains("hello-from-buli") && text.contains("line-two"), "{text}");
    assert_eq!(out["env"]["exitCode"], 0);
    // Replay from a chunk number returns only what follows.
    let n = out["chunks"].as_array().unwrap().len() as i64;
    assert!(rpc(&t.buli, "run.output", json!({ "id": eid, "after": n })).await["chunks"].as_array().unwrap().is_empty());
    // Live events were emitted too.
    let mut saw_term = false;
    while let Ok(ev) = rx.try_recv() {
        saw_term |= ev["type"] == "term" && ev["envId"] == eid.as_str();
    }
    assert!(saw_term);
    assert_eq!(rpc(&t.buli, "run.latest", json!({ "sessionId": sid })).await["id"], eid.as_str());
}

#[tokio::test(flavor = "multi_thread")]
async fn long_running_environment_is_listed_and_can_be_stopped() {
    let t = boot().await;
    let (_, section, _) = dev_space(&t).await;
    let sid = rpc(&t.buli, "session.create", json!({ "sectionId": section, "title": "Server", "workspace": "local" })).await["id"].as_str().unwrap().to_string();
    let env = rpc(&t.buli, "run.start", json!({ "sessionId": sid, "command": "echo up; sleep 30", "resource": "port:1420" })).await;
    let eid = env["id"].as_str().unwrap();
    wait_for("output", || !rpc_sync_chunks(&t.buli, eid).is_empty()).await;
    let snap = rpc(&t.buli, "snapshot", json!({})).await;
    let listed = &snap["envs"][0];
    assert_eq!((listed["resource"].as_str().unwrap(), listed["sessionTitle"].as_str().unwrap()), ("port:1420", "Server"));
    rpc(&t.buli, "run.stop", json!({ "id": eid })).await;
    wait_for("stopped", || rpc_sync_status(&t.buli, eid) == "exited").await;
    assert!(rpc(&t.buli, "snapshot", json!({})).await["envs"].as_array().unwrap().is_empty());
}

fn rpc_sync_chunks(buli: &Core, id: &str) -> Vec<Value> {
    buli.env_output(id, 0).unwrap()["chunks"].as_array().cloned().unwrap_or_default()
}

fn rpc_sync_status(buli: &Core, id: &str) -> String {
    buli.store.row("SELECT status FROM environments WHERE id = ?", &[json!(id)]).unwrap().unwrap()["status"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn automation_runs_create_a_session_and_record_the_outcome() {
    let t = boot().await;
    let (space, section) = general_space(&t.buli).await;
    let a = rpc(&t.buli, "automation.save", json!({ "familyId": space, "name": "Friday recap", "prompt": "Recap the week", "schedule": { "kind": "weekly", "day": 5, "time": "17:00" }, "sectionId": section, "model": "haiku", "notify": "always" })).await;
    let aid = a["id"].as_str().unwrap();
    let list = rpc(&t.buli, "snapshot", json!({})).await["automations"].clone();
    assert_eq!(list[0]["enabled"], true);
    assert!(list[0]["nextRunAt"].as_i64().unwrap() > buli_daemon::util::now_ms());

    let run = rpc(&t.buli, "automation.run", json!({ "id": aid })).await;
    let sid = run["sessionId"].as_str().unwrap().to_string();
    wait_for("run finished", || t.buli.store.row("SELECT status FROM automation_runs WHERE id = ?", &[run["runId"].clone()]).unwrap().unwrap()["status"] == "success").await;
    let r = t.buli.store.row("SELECT summary, session_id FROM automation_runs WHERE id = ?", &[run["runId"].clone()]).unwrap().unwrap();
    assert_eq!(r["summary"], "Echo: Recap the week");
    assert!(t.buli.session(&sid).unwrap()["title"].as_str().unwrap().starts_with("Friday recap · "));
    assert_eq!(t.buli.session(&sid).unwrap()["model"], "haiku");

    // Pause clears the next run; resume computes it again. A due automation fires on the tick.
    rpc(&t.buli, "automation.toggle", json!({ "id": aid })).await;
    assert!(t.buli.store.row("SELECT next_run_at FROM automations WHERE id = ?", &[json!(aid)]).unwrap().unwrap()["nextRunAt"].is_null());
    rpc(&t.buli, "automation.toggle", json!({ "id": aid })).await;
    t.buli.store.exec("UPDATE automations SET next_run_at = ? WHERE id = ?", &[json!(buli_daemon::util::now_ms() - 1000), json!(aid)]).unwrap();
    t.buli.automations_tick().await;
    assert_eq!(t.buli.store.scalar_i64("SELECT COUNT(*) FROM automation_runs WHERE automation_id = ?", &[json!(aid)]).unwrap(), 2);
    assert!(t.buli.store.row("SELECT next_run_at FROM automations WHERE id = ?", &[json!(aid)]).unwrap().unwrap()["nextRunAt"].as_i64().unwrap() > buli_daemon::util::now_ms());
    // A slot missed long ago (Mac asleep) is skipped, not replayed.
    t.buli.store.exec("UPDATE automations SET next_run_at = ? WHERE id = ?", &[json!(buli_daemon::util::now_ms() - 3_600_000), json!(aid)]).unwrap();
    t.buli.automations_tick().await;
    assert_eq!(t.buli.store.scalar_i64("SELECT COUNT(*) FROM automation_runs WHERE automation_id = ?", &[json!(aid)]).unwrap(), 2);

    assert!(rpc_err(&t.buli, "automation.save", json!({ "familyId": space, "name": "Bad", "prompt": "x", "schedule": { "kind": "cron", "cron": "not a cron" } })).await.contains("never runs"));
    rpc(&t.buli, "automation.delete", json!({ "id": aid })).await;
    assert!(rpc(&t.buli, "snapshot", json!({})).await["automations"].as_array().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_detection_and_validation() {
    let t = boot().await;
    let d = rpc(&t.buli, "agent.detect", json!({ "id": "claude" })).await;
    assert_eq!(d["status"], "found");
    assert_eq!(d["version"], "9.9.9");
    let v = rpc(&t.buli, "agent.validate", json!({ "id": "claude" })).await;
    assert_eq!((v["status"].as_str().unwrap(), v["plan"].as_str().unwrap()), ("ready", "Max"));
    assert_eq!(rpc(&t.buli, "snapshot", json!({})).await["defaultAgent"], "claude", "the first validated agent becomes the default");
    assert!(rpc_err(&t.buli, "agent.detect", json!({ "id": "claude", "path": "/nope/claude" })).await.contains("No file at"));
    assert!(rpc_err(&t.buli, "agent.validate", json!({ "id": "gemini" })).await.contains("Detect the agent first"));
}

#[tokio::test(flavor = "multi_thread")]
async fn options_clear_and_settings() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Options").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "one" })).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    let meta = rpc(&t.buli, "session.get", json!({ "id": sid })).await;
    assert!(meta["meta"]["slashCommands"].as_array().unwrap().iter().any(|c| c == "compact"), "slash commands come from the CLI's init event");
    assert_eq!(meta["alive"], true);

    // Changing the model closes the idle process; the next message starts one with the new flag.
    rpc(&t.buli, "session.setOptions", json!({ "id": sid, "model": "haiku", "effort": "low", "permissionMode": "plan" })).await;
    wait_for("process closed", || !t.buli.agents.is_alive(&sid)).await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "two" })).await;
    wait_for("second turn", || journal(&t.buli, &sid).iter().any(|r| r["payload"]["text"] == "Echo: two")).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    let m = rpc(&t.buli, "session.get", json!({ "id": sid })).await["meta"].clone();
    assert_eq!((m["model"].as_str().unwrap(), m["permissionMode"].as_str().unwrap()), ("haiku", "plan"));

    // /clear starts a fresh Claude conversation but keeps the Buli history.
    let before = t.buli.session(&sid).unwrap()["providerSessionId"].clone();
    rpc(&t.buli, "session.clear", json!({ "id": sid })).await;
    assert_ne!(t.buli.session(&sid).unwrap()["providerSessionId"], before);
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "recall" })).await;
    wait_for("fresh context", || journal(&t.buli, &sid).iter().any(|r| r["kind"] == "text" && r["payload"]["text"].as_str().is_some_and(|x| x.contains("0 earlier message")))).await;
    assert!(journal(&t.buli, &sid).iter().any(|r| r["payload"]["text"] == "Echo: one"), "earlier history is still there");

    rpc(&t.buli, "settings.set", json!({ "key": "theme", "value": "dark" })).await;
    assert_eq!(rpc(&t.buli, "snapshot", json!({})).await["settings"]["theme"], "dark");
    let turns = rpc(&t.buli, "session.turns", json!({ "id": sid })).await;
    assert!(turns.as_array().unwrap().len() >= 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn http_api_requires_the_token_and_serves_mcp() {
    let t = boot().await;
    let base = t.buli.base_url.read().clone();
    let post = |path: &str, token: Option<&str>, body: Value| {
        let mut args = vec!["-s".to_string(), "-o".into(), "/dev/stderr".into(), "-w".into(), "%{http_code}".into(), "-X".into(), "POST".into(), format!("{base}{path}"), "-H".into(), "content-type: application/json".into(), "-d".into(), body.to_string()];
        if let Some(tk) = token {
            args.extend(["-H".into(), format!("Authorization: Bearer {tk}")]);
        }
        let out = std::process::Command::new("curl").args(&args).output().unwrap();
        (String::from_utf8_lossy(&out.stdout).to_string(), String::from_utf8_lossy(&out.stderr).to_string())
    };
    assert_eq!(post("/rpc", None, json!({ "method": "snapshot" })).0, "401");
    assert_eq!(post("/rpc", Some("wrong"), json!({ "method": "snapshot" })).0, "401");
    let (code, body) = post("/rpc", Some("test-token"), json!({ "method": "snapshot" }));
    assert_eq!(code, "200");
    assert!(serde_json::from_str::<Value>(&body).unwrap()["result"]["projects"].is_array());
    let (_, body) = post("/rpc", Some("test-token"), json!({ "method": "nope" }));
    assert!(serde_json::from_str::<Value>(&body).unwrap()["error"].as_str().unwrap().contains("Unknown method"));

    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "MCP").await;
    assert_eq!(post(&format!("/mcp/{sid}"), None, json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).0, "401");
    let (_, body) = post(&format!("/mcp/{sid}"), Some("test-token"), json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }));
    let tools = serde_json::from_str::<Value>(&body).unwrap()["result"]["tools"].clone();
    let names: Vec<&str> = tools.as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for n in ["save_artifact", "save_design", "report_review", "add_manual_test", "save_summary", "ask_user", "request_gate", "set_title", "start_session", "send_message", "list_events", "list_sessions", "set_session_title", "set_session_model"] {
        assert!(names.contains(&n), "{n} missing");
    }
    assert_eq!(post(&format!("/mcp/{sid}"), Some("test-token"), json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).0, "202");
    let (_, body) = post(&format!("/mcp/{sid}"), Some("test-token"), json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "set_title", "arguments": { "title": "Renamed by agent" } } }));
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["result"]["content"][0]["text"], "Renamed.");
    assert_eq!(t.buli.session(&sid).unwrap()["title"], "Renamed by agent");
    let (_, body) = post(&format!("/mcp/{sid}"), Some("test-token"), json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "request_gate", "arguments": { "phase": "plan" } } }));
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["result"]["isError"], true, "general sessions have no phases");
}

// ---------------------------------------------------------------------------------------------
// Untitled sessions, follow-up threads, shipping from Summary

fn has_note(buli: &Core, sid: &str, needle: &str) -> bool {
    journal(buli, sid).iter().any(|r| r["kind"] == "system" && r["payload"]["text"].as_str().unwrap_or("").contains(needle))
}

#[tokio::test(flavor = "multi_thread")]
async fn untitled_session_is_named_after_its_first_message_and_its_branch_follows() {
    let t = boot().await;
    let (_space, section, repo) = dev_space(&t).await;
    let sid = rpc(&t.buli, "session.create", json!({ "sectionId": section, "workspace": "worktree", "branchPrefix": "john", "base": "main" })).await["id"].as_str().unwrap().to_string();
    let id6 = &sid[sid.len() - 6..];
    let s = t.buli.session(&sid).unwrap();
    assert_eq!(s["title"], "New session");
    assert_eq!(s["provisional"], 1);
    assert_eq!(s["branch"], format!("john/session-{id6}"));
    let wt = PathBuf::from(s["worktreePath"].as_str().unwrap());
    assert_eq!(wt, repo.join(format!(".worktrees/session-{id6}")));

    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[title:Fix sidebar scroll]] the sidebar jumps" })).await;
    wait_for("branch renamed", || t.buli.session(&sid).unwrap()["branch"] == "john/fix-sidebar-scroll").await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    let s = t.buli.session(&sid).unwrap();
    assert_eq!(s["title"], "Fix sidebar scroll");
    assert_eq!(s["provisional"], 0);
    assert_eq!(s["worktreePath"].as_str().unwrap(), wt.to_str().unwrap(), "the worktree folder keeps its name");
    assert_eq!(sh(&wt, "git branch --show-current").trim(), "john/fix-sidebar-scroll");
    assert!(has_note(&t.buli, &sid, "Branch renamed to `john/fix-sidebar-scroll`"));

    // Renaming again later does not touch the branch.
    rpc(&t.buli, "session.update", json!({ "id": sid, "title": "Sidebar scroll" })).await;
    assert_eq!(t.buli.session(&sid).unwrap()["branch"], "john/fix-sidebar-scroll");

    // The target branch already exists: the title changes, the branch is kept.
    sh(&repo, "git branch john/taken");
    let sid2 = rpc(&t.buli, "session.create", json!({ "sectionId": section, "workspace": "worktree", "branchPrefix": "john" })).await["id"].as_str().unwrap().to_string();
    let b2 = t.buli.session(&sid2).unwrap()["branch"].as_str().unwrap().to_string();
    rpc(&t.buli, "session.send", json!({ "id": sid2, "text": "[[title:Taken]] hello" })).await;
    wait_for("kept note", || has_note(&t.buli, &sid2, "`john/taken` already exists")).await;
    assert_eq!(t.buli.session(&sid2).unwrap()["title"], "Taken");
    assert_eq!(t.buli.session(&sid2).unwrap()["branch"], b2.as_str());

    // A branch typed by the user is never renamed.
    let sid3 = rpc(&t.buli, "session.create", json!({ "sectionId": section, "workspace": "worktree", "branch": "john/mine" })).await["id"].as_str().unwrap().to_string();
    rpc(&t.buli, "session.send", json!({ "id": sid3, "text": "[[title:Something else]] hi" })).await;
    wait_for("turn end", || turn_done(&t.buli, &sid3)).await;
    assert_eq!(t.buli.session(&sid3).unwrap()["title"], "Something else");
    assert_eq!(t.buli.session(&sid3).unwrap()["branch"], "john/mine");
}

#[tokio::test(flavor = "multi_thread")]
async fn untitled_session_falls_back_to_its_first_message() {
    let t = boot().await;
    let (_space, section) = general_space(&t.buli).await;
    let sid = rpc(&t.buli, "session.create", json!({ "sectionId": section, "title": "  " })).await["id"].as_str().unwrap().to_string();
    assert_eq!(t.buli.session(&sid).unwrap()["provisional"], 1);
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[sys]] Plan the offsite agenda for March\nwith details" })).await;
    wait_for("fallback title", || t.buli.session(&sid).unwrap()["title"] == "[[sys]] Plan the offsite agenda for March").await;
    assert_eq!(t.buli.session(&sid).unwrap()["provisional"], 0);
    // The agent was asked to name the session.
    let reply = journal(&t.buli, &sid).iter().rev().find(|r| r["kind"] == "text").unwrap()["payload"]["text"].as_str().unwrap().to_string();
    assert!(reply.contains("has no title yet"), "{reply}");
}

#[tokio::test(flavor = "multi_thread")]
async fn follow_up_threads_have_their_own_conversation() {
    let t = boot().await;
    let (_space, section, _repo) = dev_space(&t).await;
    let sid = rpc(&t.buli, "session.create", json!({ "sectionId": section, "title": "Email link", "workspace": "worktree", "branch": "john/email-link" })).await["id"].as_str().unwrap().to_string();
    assert!(rpc_err(&t.buli, "thread.create", json!({ "sessionId": sid })).await.contains("reaches Summary"));

    // Fast-forward to Summary; the first message there makes the agent save its summary.
    t.buli.store.exec("UPDATE sessions SET phase = 'summary' WHERE id = ?", &[json!(sid)]).unwrap();
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "main conversation" })).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;

    let t1 = rpc(&t.buli, "thread.create", json!({ "sessionId": sid })).await;
    assert_eq!(t1["n"], 1);
    let t1 = t1["id"].as_str().unwrap().to_string();
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[title:Fix flaky test]] look at the flaky test", "thread": t1 })).await;
    wait_for("thread turn end", || t.buli.store.scalar_i64("SELECT COUNT(*) FROM turns WHERE thread = ? AND status = 'success'", &[json!(t1)]).unwrap() == 1).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;

    let log = journal(&t.buli, &sid);
    let in_thread: Vec<&Value> = log.iter().filter(|r| r["thread"] == t1.as_str()).collect();
    assert_eq!(in_thread[0]["kind"], "user");
    assert_eq!(in_thread[0]["payload"]["text"], "[[title:Fix flaky test]] look at the flaky test", "the preamble is not shown");
    let reply = in_thread.iter().find(|r| r["kind"] == "text").unwrap()["payload"]["text"].as_str().unwrap();
    assert!(reply.contains("What was done:\nTodos created from email now keep a working link"), "the summary reaches Claude: {reply}");
    assert!(log.iter().filter(|r| r["thread"].is_null()).any(|r| r["payload"]["text"] == "main conversation"));

    let threads = rpc(&t.buli, "thread.list", json!({ "sessionId": sid })).await;
    assert_eq!(threads[0]["title"], "Fix flaky test", "set_title names the follow-up");
    assert_eq!(t.buli.session(&sid).unwrap()["title"], "Email link", "not the session");
    let ids = t.buli.store.row("SELECT s.provider_session_id AS a, t.provider_session_id AS b FROM sessions s JOIN threads t ON t.session_id = s.id WHERE s.id = ?", &[json!(sid)]).unwrap().unwrap();
    assert_ne!(ids["a"], ids["b"]);

    // Each conversation remembers only its own messages.
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "recall", "thread": t1 })).await;
    wait_for("turn end", || t.buli.store.scalar_i64("SELECT COUNT(*) FROM turns WHERE thread = ? AND status = 'success'", &[json!(t1)]).unwrap() == 2).await;
    let last = journal(&t.buli, &sid).iter().rev().find(|r| r["kind"] == "text").unwrap()["payload"]["text"].as_str().unwrap().to_string();
    assert!(last.contains("I remember 1 earlier message(s)"), "{last}");
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "recall" })).await;
    wait_for("main turn end", || t.buli.store.scalar_i64("SELECT COUNT(*) FROM turns WHERE session_id = ? AND thread IS NULL AND status = 'success'", &[json!(sid)]).unwrap() == 2).await;
    let last = journal(&t.buli, &sid).iter().rev().find(|r| r["kind"] == "text").unwrap()["payload"]["text"].as_str().unwrap().to_string();
    assert!(last.contains("I remember 1 earlier message(s)") && last.ends_with("main conversation"), "{last}");
    assert!(t.buli.session(&sid).unwrap()["activeThread"].is_null());

    // Switching is refused while the other conversation works.
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[hang]]" })).await;
    wait_for("hanging", || t.buli.journal_list(&sid, 0).unwrap().iter().any(|r| r["kind"] == "text" && r["payload"]["text"].as_str().unwrap_or("").starts_with("Working on it"))).await;
    let err = rpc_err(&t.buli, "session.send", json!({ "id": sid, "text": "hi", "thread": t1 })).await;
    assert!(err.contains("Claude is working in “Summary”"), "{err}");
    rpc(&t.buli, "session.interrupt", json!({ "id": sid })).await;
    wait_for("interrupted", || turn_done(&t.buli, &sid)).await;

    // A closed session reopens for a follow-up turn, then closes again once read.
    assert_eq!(rpc(&t.buli, "gate.approve", json!({ "sessionId": sid })).await["done"], true);
    assert_eq!(status(&t.buli, &sid), "done");
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "one more thing", "thread": t1 })).await;
    wait_for("turn end", || t.buli.store.scalar_i64("SELECT COUNT(*) FROM turns WHERE thread = ? AND status = 'success'", &[json!(t1)]).unwrap() == 3).await;
    wait_for("review", || status(&t.buli, &sid) == "review").await;
    rpc(&t.buli, "session.update", json!({ "id": sid, "unread": false })).await;
    assert_eq!(status(&t.buli, &sid), "done");
}

#[tokio::test(flavor = "multi_thread")]
async fn ship_commit_merge_locally_and_clean_up() {
    let t = boot().await;
    let (_space, section, repo) = dev_space(&t).await;
    let sid = rpc(&t.buli, "session.create", json!({ "sectionId": section, "title": "Add link helper", "workspace": "worktree", "branch": "john/link", "base": "main" })).await["id"].as_str().unwrap().to_string();
    let wt = PathBuf::from(t.buli.session(&sid).unwrap()["worktreePath"].as_str().unwrap());
    std::fs::write(wt.join("link.ts"), "export const link = 1;\n").unwrap();

    let st = rpc(&t.buli, "ship.status", json!({ "sessionId": sid })).await;
    assert_eq!(st["dirty"], 1);
    assert_eq!(st["ahead"], 0);
    assert_eq!(st["hasRemote"], false);
    assert_eq!(st["mainCheckout"]["branch"], "main");
    assert_eq!(st["mainCheckout"]["clean"], true);

    assert!(rpc_err(&t.buli, "git.mergeLocal", json!({ "sessionId": sid })).await.contains("Commit the remaining changes first"));
    assert!(rpc_err(&t.buli, "git.commit", json!({ "sessionId": sid, "message": " " })).await.contains("commit message"));
    rpc(&t.buli, "git.commit", json!({ "sessionId": sid, "message": "Add link helper" })).await;
    assert!(has_note(&t.buli, &sid, "Committed 1 file on `john/link`"));
    let st = rpc(&t.buli, "ship.status", json!({ "sessionId": sid })).await;
    assert_eq!(st["dirty"], 0);
    assert_eq!(st["ahead"], 1);
    assert!(rpc_err(&t.buli, "git.commit", json!({ "sessionId": sid, "message": "again" })).await.contains("Nothing to commit"));

    // The main checkout must be on the base branch and clean.
    std::fs::write(repo.join("scratch.txt"), "wip").unwrap();
    assert!(rpc_err(&t.buli, "git.mergeLocal", json!({ "sessionId": sid })).await.contains("uncommitted changes"));
    std::fs::remove_file(repo.join("scratch.txt")).unwrap();
    sh(&repo, "git checkout -q -b other");
    assert!(rpc_err(&t.buli, "git.mergeLocal", json!({ "sessionId": sid })).await.contains("Your main checkout is on `other`. Switch it to `main`"));
    sh(&repo, "git checkout -q main");

    rpc(&t.buli, "git.mergeLocal", json!({ "sessionId": sid })).await;
    assert!(repo.join("link.ts").exists());
    assert_eq!(sh(&repo, "git log -1 --format=%s").trim(), "Add link helper");
    assert!(t.buli.session(&sid).unwrap()["mergedAt"].is_number());

    let r = rpc(&t.buli, "session.cleanup", json!({ "sessionId": sid })).await;
    assert_eq!(r["branchDeleted"], true);
    assert!(!wt.exists());
    assert!(sh(&repo, "git branch --list john/link").trim().is_empty());
    let s = t.buli.session(&sid).unwrap();
    assert_eq!(s["status"], "done");
    assert!(s["worktreeRemovedAt"].is_number());
    assert!(has_note(&t.buli, &sid, "This session is read-only"));
    assert!(rpc_err(&t.buli, "session.send", json!({ "id": sid, "text": "hi" })).await.contains("read-only"));
    assert_eq!(rpc(&t.buli, "git.changes", json!({ "sessionId": sid })).await, json!([]));
    assert_eq!(rpc(&t.buli, "ship.status", json!({ "sessionId": sid })).await["worktreeRemoved"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn clean_up_keeps_an_unmerged_branch_and_conflicts_are_reported() {
    let t = boot().await;
    let (_space, section, repo) = dev_space(&t).await;
    let sid = rpc(&t.buli, "session.create", json!({ "sectionId": section, "title": "Readme", "workspace": "worktree", "branch": "john/readme" })).await["id"].as_str().unwrap().to_string();
    let wt = PathBuf::from(t.buli.session(&sid).unwrap()["worktreePath"].as_str().unwrap());
    std::fs::write(wt.join("README.md"), "# Branch\n").unwrap();
    rpc(&t.buli, "git.commit", json!({ "sessionId": sid, "message": "Branch readme" })).await;
    std::fs::write(repo.join("README.md"), "# Main\n").unwrap();
    sh(&repo, "git commit -qam 'Main readme'");
    let err = rpc_err(&t.buli, "git.mergeLocal", json!({ "sessionId": sid })).await;
    assert!(err.contains("Conflicts with `main` in 1 file"), "{err}");
    assert!(sh(&repo, "git status --porcelain").trim().is_empty(), "the failed merge is undone");

    let r = rpc(&t.buli, "session.cleanup", json!({ "sessionId": sid })).await;
    assert_eq!(r["branchDeleted"], false, "an unmerged branch is kept");
    assert!(!sh(&repo, "git branch --list john/readme").trim().is_empty());
    assert!(has_note(&t.buli, &sid, "the branch is kept in git"));
}

// --------------------------------------------------------------------------------- attachments

/// Raw `POST /upload` over loopback (the tests have no HTTP client dependency).
async fn http_upload(buli: &Core, name: &str, body: &[u8], token: Option<&str>) -> (u16, Value) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let base = buli.base_url.read().clone();
    let addr = base.trim_start_matches("http://").to_string();
    let mut s = tokio::net::TcpStream::connect(&addr).await.unwrap();
    let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
    let head = format!("POST /upload?name={name} HTTP/1.1\r\nHost: {addr}\r\n{auth}Content-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    s.write_all(head.as_bytes()).await.unwrap();
    s.write_all(body).await.unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).await.unwrap();
    let text = String::from_utf8_lossy(&out).to_string();
    let code: u16 = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    let json_body = text.split("\r\n\r\n").nth(1).unwrap_or("");
    (code, serde_json::from_str(json_body).unwrap_or(Value::Null))
}

#[tokio::test(flavor = "multi_thread")]
async fn upload_stores_bytes_and_stat_classifies_paths() {
    let t = boot().await;
    let (code, _) = http_upload(&t.buli, "shot.png", b"png-bytes", None).await;
    assert_eq!(code, 401, "upload needs the token");

    let (code, body) = http_upload(&t.buli, "..%2F..%2Fevil%20shot.png", b"png-bytes", Some("test-token")).await;
    assert_eq!(code, 200);
    let a = &body["result"];
    assert_eq!(a["kind"], "image");
    assert_eq!(a["name"], "evil shot.png");
    assert_eq!(a["size"], 9);
    let path = PathBuf::from(a["path"].as_str().unwrap());
    assert!(path.starts_with(t.dir.path().join("attachments")), "stored under the data dir: {}", path.display());
    assert!(path.file_name().unwrap().to_string_lossy().ends_with("-evil shot.png"));
    assert_eq!(std::fs::read(&path).unwrap(), b"png-bytes");

    let folder = t.dir.path().join("notes");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("plan.md"), "# Plan").unwrap();
    let stat = rpc(&t.buli, "files.stat", json!({ "paths": [folder, folder.join("plan.md"), "/nope/gone.txt", path] })).await;
    let stat = stat.as_array().unwrap();
    assert_eq!(stat.len(), 3, "missing paths are left out: {stat:?}");
    assert_eq!(stat[0]["kind"], "folder");
    assert_eq!(stat[0]["name"], "notes");
    assert_eq!(stat[1]["kind"], "file");
    assert_eq!(stat[1]["size"], 6);
    assert_eq!(stat[2]["kind"], "image");
}

#[tokio::test(flavor = "multi_thread")]
async fn attachments_are_journaled_and_listed_for_claude() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Files").await;
    let file = t.dir.path().join("login.tsx");
    std::fs::write(&file, "export {}").unwrap();
    let shot = t.buli.upload("Pasted image.png", b"img").unwrap();

    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "Fix the layout", "attachments": [{ "path": file, "name": "login.tsx" }, shot, { "path": file }] })).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;

    let j = journal(&t.buli, &sid);
    assert_eq!(j[0]["payload"]["text"], "Fix the layout", "the transcript keeps only what the user typed");
    let att = j[0]["payload"]["attachments"].as_array().unwrap();
    assert_eq!(att.len(), 2, "duplicates are dropped");
    assert_eq!(att[0]["kind"], "file");
    assert_eq!(att[1]["kind"], "image");
    assert_eq!(att[1]["name"], "Pasted image.png");
    // Claude got the paths after the text: exactly what was written to its stdin.
    let wire = t.buli.store.row("SELECT text FROM outbox WHERE session_id = ? ORDER BY created_at LIMIT 1", &[json!(sid)]).unwrap().unwrap()["text"].as_str().unwrap().to_string();
    let expected = format!("Fix the layout\n\n[Buli] The user attached these files. Read them with your tools:\n- {}\n- {} (image)", file.display(), shot["path"].as_str().unwrap());
    assert_eq!(wire, expected);
    let echo = j.iter().find(|r| r["kind"] == "text").unwrap()["payload"]["text"].as_str().unwrap().to_string();
    assert!(echo.contains("[Buli] The user attached these files."), "the agent received the list: {echo}");

    // Files alone, without text, are a valid message.
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "", "attachments": [{ "path": file }] })).await;
    wait_for("second turn", || journal(&t.buli, &sid).iter().filter(|r| r["kind"] == "result").count() == 2).await;
    let j = journal(&t.buli, &sid);
    let last_user = j.iter().filter(|r| r["kind"] == "user").last().unwrap();
    assert_eq!(last_user["payload"]["text"], "");
    assert_eq!(last_user["payload"]["attachments"][0]["name"], "login.tsx");

    // Neither text nor files: refused. Relative paths: refused.
    assert!(rpc_err(&t.buli, "session.send", json!({ "id": sid, "text": "  " })).await.contains("text"));
    assert!(rpc_err(&t.buli, "session.send", json!({ "id": sid, "text": "x", "attachments": [{ "path": "src/a.ts" }] })).await.contains("absolute"));
}

#[tokio::test(flavor = "multi_thread")]
async fn draft_keeps_attachments() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Draft").await;
    let file = t.dir.path().join("a.md");
    std::fs::write(&file, "a").unwrap();

    rpc(&t.buli, "draft.set", json!({ "sessionId": sid, "text": "", "attachments": [{ "path": file, "name": "a.md" }] })).await;
    let got = rpc(&t.buli, "session.get", json!({ "id": sid })).await;
    assert_eq!(got["draft"], "");
    assert_eq!(got["draftAttachments"][0]["name"], "a.md");
    assert_eq!(got["draftAttachments"][0]["kind"], "file");

    rpc(&t.buli, "draft.set", json!({ "sessionId": sid, "text": "", "attachments": [] })).await;
    let got = rpc(&t.buli, "session.get", json!({ "id": sid })).await;
    assert_eq!(got["draftAttachments"], json!([]));
    assert_eq!(t.buli.store.scalar_i64("SELECT COUNT(*) FROM drafts WHERE session_id = ?", &[json!(sid)]).unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn session_options_cover_fast_mode_extra_effort_and_bypass() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Options").await;
    let s = rpc(&t.buli, "session.get", json!({ "id": sid })).await;
    assert_eq!(s["session"]["effort"].as_str().or(s["effort"].as_str()), Some("medium"), "Medium is the default effort: {s}");
    rpc(&t.buli, "session.setOptions", json!({ "id": sid, "model": "fable", "effort": "xhigh", "fast": true })).await;
    let row = t.buli.store.row("SELECT model, effort, fast FROM sessions WHERE id = ?", &[json!(sid)]).unwrap().unwrap();
    assert_eq!((row["model"].as_str(), row["effort"].as_str(), row["fast"].as_i64()), (Some("fable"), Some("xhigh"), Some(1)));

    let err = rpc_err(&t.buli, "session.setOptions", json!({ "id": sid, "permissionMode": "bypass" })).await;
    assert!(err.contains("Settings"), "{err}");
    rpc(&t.buli, "settings.set", json!({ "key": "allowBypass", "value": true })).await;
    rpc(&t.buli, "session.setOptions", json!({ "id": sid, "permissionMode": "bypass" })).await;
    let row = t.buli.store.row("SELECT permission_mode FROM sessions WHERE id = ?", &[json!(sid)]).unwrap().unwrap();
    assert_eq!(row["permissionMode"], "bypass");
}

/// Found in real use: "Ask Claude to fix" sent right after entering Review took the turn over and
/// the code review was never reported. A turn that ends in Review without a report asks once more.
#[tokio::test(flavor = "multi_thread")]
async fn a_review_taken_over_by_another_request_is_asked_for_again() {
    let t = boot().await;
    let (_, section, _) = dev_space(&t).await;
    let sid = new_session(&t.buli, &section, "Review hijack").await;
    t.buli.store.exec("UPDATE sessions SET phase = 'review' WHERE id = ?", &[json!(sid)]).unwrap();
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[off-phase]] The end-to-end run is failing. Fix the failing tests." })).await;
    wait_for("review reported", || t.buli.store.scalar_i64("SELECT COUNT(*) FROM review_reports WHERE session_id = ?", &[json!(sid)]).unwrap() == 1).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    let reminders = journal(&t.buli, &sid).iter().filter(|r| r["kind"] == "user" && r["payload"]["text"] == buli_daemon::phases::REVIEW_REMINDER).count();
    assert_eq!(reminders, 1);
    assert_eq!(journal(&t.buli, &sid).iter().find(|r| r["kind"] == "user" && r["payload"]["text"] == buli_daemon::phases::REVIEW_REMINDER).unwrap()["payload"]["hidden"], true);
}

/// IDE chat: a phase-less conversation in the checkout the IDE shows, out of the sidebar and the
/// inbox; code selected in the IDE goes to Claude with the message and shows as excerpts.
#[tokio::test(flavor = "multi_thread")]
async fn an_ide_chat_runs_in_the_checkout_and_carries_code_excerpts() {
    let t = boot().await;
    let (space, section, repo) = dev_space(&t).await;
    let work = new_session(&t.buli, &section, "Some work").await;
    let wt = t.buli.session(&work).unwrap()["worktreePath"].as_str().unwrap().to_string();

    let id = rpc(&t.buli, "ide.chatCreate", json!({ "spaceId": space, "checkoutId": work })).await["id"].as_str().unwrap().to_string();
    let s = t.buli.session(&id).unwrap();
    assert_eq!(s["surface"], "ide");
    assert_eq!(s["model"], "opusplan");
    assert!(s["phase"].is_null(), "no phases in an IDE chat");
    assert_eq!(t.buli.session_cwd(&s), PathBuf::from(&wt), "runs in the worktree the IDE had open");
    let main = rpc(&t.buli, "ide.chatCreate", json!({ "spaceId": space, "checkoutId": "main" })).await["id"].as_str().unwrap().to_string();
    assert_eq!(t.buli.session_cwd(&t.buli.session(&main).unwrap()), repo);

    let snap = rpc(&t.buli, "snapshot", json!({})).await;
    assert!(!snap["sessions"].as_array().unwrap().iter().any(|x| x["id"] == id.as_str()), "not listed with the sessions");
    assert_eq!(snap["modules"]["ide"]["chats"].as_array().unwrap().len(), 2);

    let excerpt = json!({ "path": "src/todo.ts", "from": 2, "to": 3, "text": "export const answer = 42;\nexport const other = 1;" });
    rpc(&t.buli, "session.send", json!({ "id": id, "text": "what is this?", "excerpts": [excerpt] })).await;
    wait_for("reply", || turn_done(&t.buli, &id)).await;
    let user = journal(&t.buli, &id).into_iter().find(|r| r["kind"] == "user").unwrap();
    assert_eq!(user["payload"]["text"], "what is this?", "the transcript keeps the question as typed");
    assert_eq!(user["payload"]["excerpts"][0]["from"], 2);
    let reply = journal(&t.buli, &id).into_iter().find(|r| r["kind"] == "text").unwrap()["payload"]["text"].as_str().unwrap().to_string();
    assert!(reply.contains("`src/todo.ts` lines 2-3") && reply.contains("```ts\nexport const answer = 42;"), "Claude got the code: {reply}");

    let att = rpc(&t.buli, "attention.list", json!({})).await;
    assert!(!att.as_array().unwrap().iter().any(|i| i["session"]["id"] == id.as_str()), "nothing in Needs review");
}

/// ⇧⌘K in the IDE: text search over the checkout, untracked files included, or a branch from git.
#[tokio::test(flavor = "multi_thread")]
async fn find_in_files_searches_the_checkout_and_branches() {
    let t = boot().await;
    let (space, _, repo) = dev_space(&t).await;
    sh(&repo, "git checkout -q -b feature && printf 'const Answer = 42;\\n' > lib.ts && git add lib.ts && git commit -q -m lib && git checkout -q main");
    std::fs::write(repo.join("notes.md"), "line one\nthe Answer is here\n").unwrap();
    let search = |q: Value| rpc(&t.buli, "files.search", q);

    let r = search(json!({ "spaceId": space, "checkoutId": "main", "query": "answer" })).await;
    let m = r["matches"].as_array().unwrap();
    assert_eq!(m.len(), 1, "untracked notes.md is searched, lib.ts is on another branch: {r}");
    assert_eq!((m[0]["path"].as_str(), m[0]["line"].as_i64(), m[0]["col"].as_i64(), m[0]["len"].as_i64()), (Some("notes.md"), Some(2), Some(4), Some(6)));
    assert_eq!(search(json!({ "spaceId": space, "checkoutId": "main", "query": "answer", "case": true })).await["matches"], json!([]));
    assert_eq!(search(json!({ "spaceId": space, "checkoutId": "main", "query": "A.s+wer", "regex": true })).await["matches"].as_array().unwrap().len(), 1);

    let b = search(json!({ "spaceId": space, "checkoutId": "br:feature", "query": "Answer =" })).await;
    assert_eq!(b["matches"][0]["path"], "lib.ts", "a branch without a folder is searched from git: {b}");
    assert!(rpc_err(&t.buli, "files.search", json!({ "spaceId": space, "checkoutId": "main", "query": "(", "regex": true })).await.len() > 0);
}

/// A fast-track session in a Development space: its own worktree, but no phases — a plain chat.
#[tokio::test(flavor = "multi_thread")]
async fn a_fast_track_session_has_a_checkout_but_no_phases() {
    let t = boot().await;
    let (_, section, _) = dev_space(&t).await;
    let sdlc = new_session(&t.buli, &section, "With phases").await;
    assert_eq!(t.buli.session(&sdlc).unwrap()["phase"], "plan", "SDLC stays the default");

    let id = rpc(&t.buli, "session.create", json!({ "sectionId": section, "title": "Quick fix", "flow": "fast", "branch": "buli/quick-fix" })).await["id"].as_str().unwrap().to_string();
    let s = t.buli.session(&id).unwrap();
    assert!(s["phase"].is_null());
    assert_eq!(s["workspace"], "worktree");
    assert!(PathBuf::from(s["worktreePath"].as_str().unwrap()).exists());
    let prompt = buli_daemon::phases::system_prompt(&s);
    assert!(prompt.contains("fast-track") && !prompt.contains("five phases"));

    rpc(&t.buli, "session.send", json!({ "id": id, "text": "Describe the cache problem" })).await;
    wait_for("reply", || turn_done(&t.buli, &id)).await;
    let user = journal(&t.buli, &id).into_iter().find(|r| r["kind"] == "user").unwrap();
    assert!(!user.to_string().contains("[Buli · phase"), "no phase instructions");
    assert!(rpc(&t.buli, "artifacts.list", json!({ "sessionId": id })).await.as_array().unwrap().is_empty());
    assert!(t.buli.session(&id).unwrap()["phase"].is_null());
    // Its answer waits in Needs review like a General-space chat, not as a phase to approve.
    let att = rpc(&t.buli, "attention.list", json!({})).await;
    let kinds: Vec<&str> = att.as_array().unwrap().iter().filter(|i| i["session"]["id"] == id.as_str()).filter_map(|i| i["kind"].as_str()).collect();
    assert_eq!(kinds, ["read"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_variable_reaches_its_sessions_and_its_value_never_comes_back() {
    let t = boot().await;
    let (space, section) = general_space(&t.buli).await;
    let snap = rpc(&t.buli, "snapshot", json!({})).await;
    let project = snap["families"].as_array().unwrap().iter().find(|f| f["id"] == space.as_str()).unwrap()["projectId"].as_str().unwrap().to_string();
    let last_text = |sid: &str| journal(&t.buli, sid).iter().filter(|r| r["kind"] == "text").last().map(|r| r["payload"]["text"].as_str().unwrap_or("").to_string()).unwrap_or_default();

    rpc(&t.buli, "project.envSet", json!({ "projectId": project, "name": "SCRIPT_KEY", "value": "s3cret-value" })).await;
    // Names Buli or the system own are refused, and so is a name that is not one.
    assert!(rpc_err(&t.buli, "project.envSet", json!({ "projectId": project, "name": "PATH", "value": "/tmp" })).await.contains("set by Buli or the system"));
    assert!(rpc_err(&t.buli, "project.envSet", json!({ "projectId": project, "name": "BULI_SESSION_ID", "value": "x" })).await.contains("set by Buli or the system"));
    assert!(rpc_err(&t.buli, "project.envSet", json!({ "projectId": project, "name": "A-B", "value": "x" })).await.contains("letters, digits and underscores"));
    assert!(rpc_err(&t.buli, "project.envSet", json!({ "projectId": project, "name": "EMPTY", "value": "" })).await.contains("A value is required"));

    // The UI learns the name, never the value: not from the list, not from the snapshot.
    let list = rpc(&t.buli, "project.envList", json!({ "projectId": project })).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["name"], "SCRIPT_KEY");
    assert!(!list.to_string().contains("s3cret-value"));
    assert!(!rpc(&t.buli, "snapshot", json!({})).await.to_string().contains("s3cret-value"));

    // A session of the project has it; one of another project does not.
    let sid = new_session(&t.buli, &section, "Uses the key").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[env:SCRIPT_KEY]]" })).await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    assert_eq!(last_text(&sid), "SCRIPT_KEY is set (12 characters)");
    let other = rpc(&t.buli, "project.create", json!({ "name": "Other", "spaces": [{ "name": "Notes", "kind": "general" }] })).await;
    let other_space = other["firstSpaceId"].as_str().unwrap().to_string();
    let snap = rpc(&t.buli, "snapshot", json!({})).await;
    let other_section = snap["sections"].as_array().unwrap().iter().find(|s| s["familyId"] == other_space.as_str()).unwrap()["id"].as_str().unwrap().to_string();
    let elsewhere = new_session(&t.buli, &other_section, "No key here").await;
    rpc(&t.buli, "session.send", json!({ "id": elsewhere, "text": "[[env:SCRIPT_KEY]]" })).await;
    wait_for("turn end", || turn_done(&t.buli, &elsewhere)).await;
    assert_eq!(last_text(&elsewhere), "SCRIPT_KEY is not set");

    // Removed: gone from the list, and a session started afterwards no longer has it.
    rpc(&t.buli, "project.envDelete", json!({ "projectId": project, "name": "SCRIPT_KEY" })).await;
    assert_eq!(rpc(&t.buli, "project.envList", json!({ "projectId": project })).await, json!([]));
    let later = new_session(&t.buli, &section, "After removal").await;
    rpc(&t.buli, "session.send", json!({ "id": later, "text": "[[env:SCRIPT_KEY]]" })).await;
    wait_for("turn end", || turn_done(&t.buli, &later)).await;
    assert_eq!(last_text(&later), "SCRIPT_KEY is not set");
}

fn plain_folder(root: &Path) -> PathBuf {
    let folder = root.join("workspace");
    std::fs::create_dir_all(folder.join("services/api")).unwrap();
    std::fs::write(folder.join("notes.md"), "# Notes\n").unwrap();
    folder.canonicalize().unwrap()
}

async fn space_on_plain_folder(t: &T, kind: &str) -> Result<Value, String> {
    let project = rpc(&t.buli, "project.create", json!({ "name": "Orbit" })).await;
    let folder = plain_folder(t.dir.path());
    dispatch(&t.buli, "space.create", &json!({ "projectId": project["id"], "name": "Workspace", "kind": kind, "repoPath": folder })).await.map_err(|e| e.to_string())
}

fn first_section_of(buli: &Core, space: &Value) -> String {
    buli.store.row("SELECT id FROM sections WHERE space_id = ?", &[space["id"].clone()]).unwrap().unwrap()["id"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn general_space_accepts_a_folder_without_git_and_dev_space_does_not() {
    let t = boot().await;
    let space = space_on_plain_folder(&t, "general").await.unwrap();
    assert_eq!(t.buli.space(space["id"].as_str().unwrap()).unwrap()["repoPath"], plain_folder(t.dir.path()).to_string_lossy().as_ref());
    assert!(space_on_plain_folder(&t, "dev").await.unwrap_err().contains("not a git repository"));

    let err = rpc_err(&t.buli, "space.update", json!({ "id": space["id"], "kind": "dev" })).await;
    assert!(err.contains("not a git repository"));
    let err = rpc_err(&t.buli, "space.update", json!({ "id": space["id"], "kind": "dev", "repoPath": plain_folder(t.dir.path()) })).await;
    assert!(err.contains("not a git repository"));
    assert_eq!(t.buli.space(space["id"].as_str().unwrap()).unwrap()["kind"], "general");

    let repo = make_repo(t.dir.path());
    rpc(&t.buli, "space.update", json!({ "id": space["id"], "kind": "dev", "repoPath": repo })).await;
    assert_eq!(t.buli.space(space["id"].as_str().unwrap()).unwrap()["kind"], "dev");
}

#[tokio::test(flavor = "multi_thread")]
async fn readers_answer_on_a_general_space_without_git() {
    let t = boot().await;
    let space = space_on_plain_folder(&t, "general").await.unwrap();
    let space_id = space["id"].as_str().unwrap();
    let sid = new_session(&t.buli, &first_section_of(&t.buli, &space), "In a plain folder").await;

    let snap = rpc(&t.buli, "snapshot", json!({})).await;
    assert!(snap["sessions"].as_array().unwrap().iter().any(|s| s["id"] == sid.as_str()));
    assert_eq!(rpc(&t.buli, "ship.status", json!({ "sessionId": sid })).await["workspace"], Value::Null);
    let branches = rpc(&t.buli, "git.branches", json!({ "spaceId": space_id })).await;
    assert_eq!(branches["branches"], json!([]));
    assert_eq!(branches["current"], Value::Null);
    let tree = rpc(&t.buli, "files.tree", json!({ "spaceId": space_id, "checkoutId": "main" })).await;
    assert!(tree["paths"].as_array().unwrap().iter().any(|p| p == "notes.md"));
    let search = rpc(&t.buli, "files.search", json!({ "spaceId": space_id, "checkoutId": "main", "query": "Notes" })).await;
    assert_eq!(search["matches"][0]["path"], "notes.md");
}

#[tokio::test(flavor = "multi_thread")]
async fn session_cwd_stays_inside_the_space_folder() {
    let t = boot().await;
    let space = space_on_plain_folder(&t, "general").await.unwrap();
    let section = first_section_of(&t.buli, &space);
    let folder = plain_folder(t.dir.path());
    let api = folder.join("services/api");

    let session_cwd = |sid: &str| t.buli.session(sid).unwrap()["cwd"].as_str().unwrap().to_string();
    let whole_space = new_session(&t.buli, &section, "Whole space").await;
    assert_eq!(session_cwd(&whole_space), folder.to_string_lossy());
    let absolute = rpc(&t.buli, "session.create", json!({ "sectionId": section, "cwd": api })).await;
    assert_eq!(session_cwd(absolute["id"].as_str().unwrap()), api.to_string_lossy());
    let relative = rpc(&t.buli, "session.create", json!({ "sectionId": section, "cwd": "services/api" })).await;
    assert_eq!(session_cwd(relative["id"].as_str().unwrap()), api.to_string_lossy());

    let outside = t.dir.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, folder.join("link-out")).unwrap();
    let sessions_before = t.buli.store.scalar_i64("SELECT COUNT(*) FROM sessions", &[]).unwrap();
    for escaping in [json!("../outside"), json!("services/../../outside"), json!(outside), json!("link-out"), json!(folder.join("link-out"))] {
        let err = rpc_err(&t.buli, "session.create", json!({ "sectionId": section, "cwd": escaping })).await;
        assert!(err.contains("outside the space folder"), "{escaping}: {err}");
    }
    for missing in [json!("services/missing"), json!("notes.md")] {
        let err = rpc_err(&t.buli, "session.create", json!({ "sectionId": section, "cwd": missing })).await;
        assert!(err.contains("Folder not found"), "{missing}: {err}");
    }
    assert_eq!(t.buli.store.scalar_i64("SELECT COUNT(*) FROM sessions", &[]).unwrap(), sessions_before);
}

fn pending_request(buli: &Core, sid: &str, tool: &str) -> Option<Value> {
    buli.store.row("SELECT id, input_json FROM permission_requests WHERE session_id = ? AND tool = ? AND status = 'pending'", &[json!(sid), json!(tool)]).unwrap()
}

fn permission_payload(buli: &Core, sid: &str, tool: &str) -> Value {
    journal(buli, sid).into_iter().find(|r| r["kind"] == "permission" && r["payload"]["tool"] == tool).unwrap()["payload"].clone()
}

fn session_mode(buli: &Core, sid: &str) -> String {
    buli.session(sid).unwrap()["permissionMode"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn choice_answers_reach_claude_and_are_shown_back() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Choices").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[askq]]" })).await;
    wait_for("question", || pending_request(&t.buli, &sid, "AskUserQuestion").is_some()).await;
    assert_eq!(status(&t.buli, &sid), "review");
    let request = pending_request(&t.buli, &sid, "AskUserQuestion").unwrap();
    assert_eq!(request["input"]["questions"][1]["multiSelect"], true);
    let item = rpc(&t.buli, "attention.list", json!({})).await.as_array().unwrap().iter().find(|i| i["kind"] == "permission").unwrap().clone();
    assert_eq!(item["ask"], "Answer Claude's questions");
    let rid = request["id"].as_str().unwrap();

    assert!(rpc_err(&t.buli, "permission.answer", json!({ "id": rid, "allow": true, "answers": ["Blue"] })).await.contains("Answers must be"));
    assert!(rpc_err(&t.buli, "permission.answer", json!({ "id": rid, "allow": true, "answers": { "Which colour?": null } })).await.contains("Answers must be"));
    assert!(pending_request(&t.buli, &sid, "AskUserQuestion").is_some(), "a refused answer leaves the question open");

    let answers = json!({ "Which colour?": "Blue", "Which days?": "Mon, Wed" });
    rpc(&t.buli, "permission.answer", json!({ "id": rid, "allow": true, "answers": answers })).await;
    replied(&t.buli, &sid, r#""Which colour?"="Blue", "Which days?"="Mon, Wed""#).await;
    let payload = permission_payload(&t.buli, &sid, "AskUserQuestion");
    assert_eq!((payload["status"].as_str().unwrap(), &payload["answers"]), ("allowed", &answers));
}

#[tokio::test(flavor = "multi_thread")]
async fn plan_is_sent_back_with_a_note_then_approved() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Plan").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[exitplan]]" })).await;
    wait_for("plan", || pending_request(&t.buli, &sid, "ExitPlanMode").is_some()).await;
    let request = pending_request(&t.buli, &sid, "ExitPlanMode").unwrap();
    assert!(request["input"]["plan"].as_str().unwrap().contains("Add the link helper"));
    let item = rpc(&t.buli, "attention.list", json!({})).await.as_array().unwrap().iter().find(|i| i["kind"] == "permission").unwrap().clone();
    assert_eq!(item["ask"], "Approve Claude's plan or ask for changes");

    rpc(&t.buli, "permission.answer", json!({ "id": request["id"], "allow": false, "message": "Split step 2 in two" })).await;
    replied(&t.buli, &sid, "Plan to revise: Split step 2 in two").await;
    let payload = permission_payload(&t.buli, &sid, "ExitPlanMode");
    assert_eq!((payload["status"].as_str().unwrap(), payload["note"].as_str().unwrap()), ("denied", "Split step 2 in two"));

    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[exitplan]] again" })).await;
    wait_for("revised plan", || pending_request(&t.buli, &sid, "ExitPlanMode").is_some()).await;
    let revised = pending_request(&t.buli, &sid, "ExitPlanMode").unwrap();
    rpc(&t.buli, "permission.answer", json!({ "id": revised["id"], "allow": true })).await;
    replied(&t.buli, &sid, "Plan approved.").await;
    assert!(journal(&t.buli, &sid).iter().filter(|r| r["kind"] == "permission").all(|r| r["payload"]["status"] != "pending"));
}

#[tokio::test(flavor = "multi_thread")]
async fn session_mode_follows_the_cli_through_a_plan_and_a_restart() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Modes").await;
    assert_eq!(session_mode(&t.buli, &sid), "ask");

    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[enterplan]]" })).await;
    wait_for("plan mode", || session_mode(&t.buli, &sid) == "plan").await;
    replied(&t.buli, &sid, "Planning.").await;

    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[exitplan]]" })).await;
    wait_for("plan", || pending_request(&t.buli, &sid, "ExitPlanMode").is_some()).await;
    assert_eq!(session_mode(&t.buli, &sid), "plan", "still planning until the plan is approved");
    let rid = pending_request(&t.buli, &sid, "ExitPlanMode").unwrap()["id"].as_str().unwrap().to_string();
    rpc(&t.buli, "permission.answer", json!({ "id": rid, "allow": true })).await;
    replied(&t.buli, &sid, "Plan approved.").await;
    assert_eq!(session_mode(&t.buli, &sid), "ask", "approval returns to the mode before the plan");

    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[enterplan]] once more" })).await;
    wait_for("plan mode again", || session_mode(&t.buli, &sid) == "plan").await;
    wait_for("turn end", || turn_done(&t.buli, &sid)).await;
    rpc(&t.buli, "session.setOptions", json!({ "id": sid, "effort": "low" })).await;
    wait_for("process closed", || !t.buli.agents.is_alive(&sid)).await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "continue" })).await;
    replied(&t.buli, &sid, "Echo: continue").await;
    assert_eq!(rpc(&t.buli, "session.get", json!({ "id": sid })).await["meta"]["permissionMode"], "plan");
}

async fn mcp_tool(buli: &Core, sid: &str, tool: &str, args: Value) -> Result<String, String> {
    let url = format!("{}/mcp/{sid}", buli.base_url.read().clone());
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": args } }).to_string();
    let out = tokio::task::spawn_blocking(move || {
        std::process::Command::new("curl")
            .args(["-s", "-X", "POST", &url, "-H", "content-type: application/json", "-H", "Authorization: Bearer test-token", "-d", &body])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    let text = reply["result"]["content"][0]["text"].as_str().unwrap().to_string();
    if reply["result"]["isError"] == true { Err(text) } else { Ok(text) }
}

async fn start_child(buli: &Core, parent: &str, title: &str, prompt: &str) -> String {
    let started = mcp_tool(buli, parent, "start_session", json!({ "title": title, "prompt": prompt })).await.unwrap();
    serde_json::from_str::<Value>(&started).unwrap()["session_id"].as_str().unwrap().to_string()
}

fn turn_models(buli: &Core, sid: &str) -> Vec<String> {
    buli.store.rows("SELECT model FROM turns WHERE session_id = ? ORDER BY started_at", &[json!(sid)]).unwrap().iter().filter_map(|r| r["model"].as_str().map(String::from)).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_starts_a_child_then_reads_messages_renames_and_changes_its_model() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;

    let started = mcp_tool(
        &t.buli,
        &parent,
        "start_session",
        json!({ "title": "Child A", "prompt": "do the thing", "background": "standing rules", "model": "haiku", "effort": "low",
                "initiation": "user_asked", "context": "fresh", "use_worktree": false, "source_branch": "main" }),
    )
    .await
    .unwrap();
    let child = serde_json::from_str::<Value>(&started).unwrap()["session_id"].as_str().unwrap().to_string();
    let c = t.buli.session(&child).unwrap();
    assert_eq!((c["parentSessionId"].as_str().unwrap(), c["sectionId"].as_str().unwrap(), c["title"].as_str().unwrap()), (parent.as_str(), section.as_str(), "Child A"));
    assert_eq!((c["phase"].is_null(), c["model"].as_str().unwrap(), c["effort"].as_str().unwrap()), (true, "haiku", "low"));
    let folder = t.buli.session_cwd(&c).to_string_lossy().to_string();
    wait_for("child turn", || turn_done(&t.buli, &child)).await;
    assert_eq!(turn_models(&t.buli, &child), ["haiku"]);
    let shown_user_text: Vec<String> = journal(&t.buli, &child).iter().filter(|r| r["kind"] == "user").map(|r| r["payload"]["text"].as_str().unwrap().to_string()).collect();
    assert_eq!(shown_user_text, ["do the thing"]);
    t.buli.journal_append(&child, "user", json!({ "text": "internal note", "hidden": true }), None, None).unwrap();
    let events: Value = serde_json::from_str(&mcp_tool(&t.buli, &parent, "list_events", json!({ "session_id": child })).await.unwrap()).unwrap();
    let last_message = events["messages"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last_message["role"], "assistant");
    let reply = last_message["text"].as_str().unwrap();
    assert!(reply.contains("standing rules") && reply.contains("do the thing"), "{reply}");
    assert_eq!(events["messages"].as_array().unwrap().len(), 2);
    let one: Value = serde_json::from_str(&mcp_tool(&t.buli, &parent, "list_events", json!({ "session_id": child, "limit": 1 })).await.unwrap()).unwrap();
    assert_eq!(one["messages"].as_array().unwrap().len(), 1);

    let from_parent: Value = serde_json::from_str(&mcp_tool(&t.buli, &parent, "list_sessions", json!({ "linked": true })).await.unwrap()).unwrap();
    assert_eq!(from_parent, json!([{ "session_id": child, "relation": "child", "title": "Child A", "status": status(&t.buli, &child), "branch": null, "cwd": folder, "model": "haiku" }]));
    let from_child: Value = serde_json::from_str(&mcp_tool(&t.buli, &child, "list_sessions", json!({})).await.unwrap()).unwrap();
    assert_eq!((from_child[0]["session_id"].as_str().unwrap(), from_child[0]["relation"].as_str().unwrap()), (parent.as_str(), "parent"));

    mcp_tool(&t.buli, &parent, "set_session_title", json!({ "session_id": child, "title": "Child A renamed" })).await.unwrap();
    mcp_tool(&t.buli, &child, "set_session_title", json!({ "session_id": "self", "title": "Child A by itself" })).await.unwrap();
    mcp_tool(&t.buli, &child, "set_session_title", json!({ "session_id": parent, "title": "Supervisor renamed by child" })).await.unwrap();
    assert_eq!(t.buli.session(&child).unwrap()["title"], "Child A by itself");
    assert_eq!(t.buli.session(&parent).unwrap()["title"], "Supervisor renamed by child");

    assert!(t.buli.agents.is_alive(&child));
    mcp_tool(&t.buli, &parent, "set_session_model", json!({ "session_id": child, "model": "sonnet" })).await.unwrap();
    assert_eq!(t.buli.session(&child).unwrap()["model"], "sonnet");
    wait_for("child restarted", || !t.buli.agents.is_alive(&child)).await;
    assert_eq!(mcp_tool(&t.buli, &parent, "send_message", json!({ "session_id": child, "message": "next" })).await.unwrap(), "delivered");
    wait_for("second turn", || turn_models(&t.buli, &child).len() == 2 && turn_done(&t.buli, &child)).await;
    assert_eq!(turn_models(&t.buli, &child), ["haiku", "sonnet"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_to_a_busy_session_waits_for_its_turn_to_end() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    let child = start_child(&t.buli, &parent, "Slow child", "[[slow]] one two three four five six seven eight nine ten eleven twelve").await;
    wait_for("child turn running", || t.buli.is_working(&child).unwrap()).await;

    assert_eq!(mcp_tool(&t.buli, &parent, "send_message", json!({ "session_id": child, "message": "second" })).await.unwrap(), "queued");
    assert!(!journal(&t.buli, &child).iter().any(|r| r["kind"] == "user" && r["payload"]["text"] == "second"), "not in the conversation yet");
    assert_eq!(t.buli.store.scalar_i64("SELECT COUNT(*) FROM outbox WHERE session_id = ? AND state = 'held'", &[json!(child)]).unwrap(), 1);

    wait_for("queued message delivered", || journal(&t.buli, &child).iter().any(|r| r["kind"] == "text" && r["payload"]["text"] == "Echo: second")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_cannot_reach_sessions_outside_its_family() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    let stranger = new_session(&t.buli, &section, "Stranger").await;
    let first_child = start_child(&t.buli, &parent, "First child", "one").await;
    let second_child = start_child(&t.buli, &parent, "Second child", "two").await;
    wait_for("children turns", || turn_done(&t.buli, &first_child) && turn_done(&t.buli, &second_child)).await;
    let stranger_journal_before = journal(&t.buli, &stranger).len();
    let stranger_model_before = t.buli.session(&stranger).unwrap()["model"].clone();

    let attempts = |target: &str| {
        vec![
            ("send_message", json!({ "session_id": target, "message": "hello" })),
            ("list_events", json!({ "session_id": target })),
            ("set_session_title", json!({ "session_id": target, "title": "Taken over" })),
            ("set_session_model", json!({ "session_id": target, "model": "haiku" })),
        ]
    };
    for (caller, target) in [(&parent, &stranger), (&stranger, &first_child), (&first_child, &second_child), (&first_child, &stranger)] {
        for (tool, args) in attempts(target) {
            let refused = mcp_tool(&t.buli, caller, tool, args).await.unwrap_err();
            assert!(refused.contains("is not this session, its parent or one started from it"), "{tool}: {refused}");
        }
    }
    assert_eq!(t.buli.session(&stranger).unwrap()["title"], "Stranger");
    assert_eq!(t.buli.session(&stranger).unwrap()["model"], stranger_model_before);
    assert_eq!(t.buli.session(&first_child).unwrap()["title"], "First child");
    assert_eq!(journal(&t.buli, &stranger).len(), stranger_journal_before);
    assert_eq!(turn_models(&t.buli, &second_child).len(), 1);
    assert_eq!(mcp_tool(&t.buli, &stranger, "list_sessions", json!({})).await.unwrap(), "[]");

    for (tool, args) in attempts(&parent) {
        mcp_tool(&t.buli, &first_child, tool, args).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_that_failed_to_start_no_longer_counts_as_live() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    let failed_child = start_child(&t.buli, &parent, "Child 1", "[[fail]]").await;
    for n in 2..=6 {
        start_child(&t.buli, &parent, &format!("Child {n}"), "go").await;
    }
    wait_for("failed child in error", || t.buli.store.scalar_i64("SELECT COUNT(*) FROM sessions WHERE id = ? AND status = 'error'", &[json!(failed_child)]).unwrap() == 1).await;
    start_child(&t.buli, &parent, "Child 7", "go").await;
    let refused = mcp_tool(&t.buli, &parent, "start_session", json!({ "title": "Child 8", "prompt": "go" })).await.unwrap_err();
    assert!(refused.contains("still live"), "{refused}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_seventh_live_child_is_refused_until_one_is_done_or_archived() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    let mut children = vec![];
    for n in 1..=6 {
        children.push(start_child(&t.buli, &parent, &format!("Child {n}"), "go").await);
    }
    let refused = mcp_tool(&t.buli, &parent, "start_session", json!({ "title": "Child 7", "prompt": "go" })).await.unwrap_err();
    assert!(refused.contains("still live"), "{refused}");
    assert_eq!(t.buli.store.scalar_i64("SELECT COUNT(*) FROM sessions WHERE parent_session_id = ?", &[json!(parent)]).unwrap(), 6);

    rpc(&t.buli, "session.update", json!({ "id": children[0], "status": "done" })).await;
    start_child(&t.buli, &parent, "Child 7", "go").await;
    assert!(mcp_tool(&t.buli, &parent, "start_session", json!({ "title": "Child 8", "prompt": "go" })).await.is_err());

    rpc(&t.buli, "session.archive", json!({ "id": children[1] })).await;
    start_child(&t.buli, &parent, "Child 8", "go").await;
    assert!(mcp_tool(&t.buli, &parent, "start_session", json!({ "title": "Child 9", "prompt": "go" })).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_or_archiving_a_parent_leaves_its_children_alone() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let archived_parent = new_session(&t.buli, &section, "Archived supervisor").await;
    let deleted_parent = new_session(&t.buli, &section, "Deleted supervisor").await;
    let child_of_archived = start_child(&t.buli, &archived_parent, "Child of archived", "go").await;
    let child_of_deleted = start_child(&t.buli, &deleted_parent, "Child of deleted", "go").await;
    wait_for("children turns", || turn_done(&t.buli, &child_of_archived) && turn_done(&t.buli, &child_of_deleted)).await;

    rpc(&t.buli, "session.archive", json!({ "id": archived_parent })).await;
    rpc(&t.buli, "session.delete", json!({ "id": deleted_parent })).await;

    let archived_child = t.buli.session(&child_of_archived).unwrap();
    assert!(archived_child["archivedAt"].is_null());
    assert_eq!(archived_child["parentSessionId"], archived_parent.as_str());
    let orphan = t.buli.session(&child_of_deleted).unwrap();
    assert!(orphan["archivedAt"].is_null() && orphan["parentSessionId"].is_null());
    let snapshot = rpc(&t.buli, "snapshot", json!({})).await;
    let listed: Vec<&str> = snapshot["sessions"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap()).collect();
    assert!(listed.contains(&child_of_archived.as_str()) && listed.contains(&child_of_deleted.as_str()));
    assert!(mcp_tool(&t.buli, &child_of_deleted, "list_sessions", json!({})).await.unwrap() == "[]");
    rpc(&t.buli, "session.send", json!({ "id": child_of_deleted, "text": "still here" })).await;
    wait_for("orphan answers", || journal(&t.buli, &child_of_deleted).iter().any(|r| r["payload"]["text"] == "Echo: still here")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_turn_can_start_a_session_through_the_tool() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    rpc(&t.buli, "session.send", json!({ "id": parent, "text": "[[start:Worker|do the work]]" })).await;
    wait_for("parent turn", || turn_done(&t.buli, &parent)).await;
    let child = t.buli.store.row("SELECT id FROM sessions WHERE parent_session_id = ?", &[json!(parent)]).unwrap().unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(t.buli.session(&child).unwrap()["title"], "Worker");
    assert!(journal(&t.buli, &parent).iter().any(|r| r["kind"] == "text" && r["payload"]["text"].as_str().is_some_and(|x| x.contains(&child))));
    wait_for("child answers", || journal(&t.buli, &child).iter().any(|r| r["payload"]["text"] == "Echo: do the work")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn start_session_accepts_a_folder_inside_the_space() {
    let t = boot().await;
    let space = space_on_plain_folder(&t, "general").await.unwrap();
    let parent = new_session(&t.buli, &first_section_of(&t.buli, &space), "Supervisor").await;
    let api = plain_folder(t.dir.path()).join("services/api");

    for folder in [json!("services/api"), json!(api)] {
        let started = mcp_tool(&t.buli, &parent, "start_session", json!({ "title": "In api", "prompt": "go", "cwd": folder })).await.unwrap();
        let child = serde_json::from_str::<Value>(&started).unwrap()["session_id"].as_str().unwrap().to_string();
        assert_eq!(t.buli.session(&child).unwrap()["cwd"], api.to_string_lossy().as_ref());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn start_session_refuses_a_folder_outside_the_space() {
    let t = boot().await;
    let space = space_on_plain_folder(&t, "general").await.unwrap();
    let parent = new_session(&t.buli, &first_section_of(&t.buli, &space), "Supervisor").await;
    let outside = t.dir.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();

    for escaping in [json!("../outside"), json!(outside)] {
        let refused = mcp_tool(&t.buli, &parent, "start_session", json!({ "title": "Out", "prompt": "go", "cwd": escaping })).await.unwrap_err();
        assert!(refused.contains("outside the space folder"), "{escaping}: {refused}");
    }
    assert_eq!(t.buli.store.scalar_i64("SELECT COUNT(*) FROM sessions WHERE parent_session_id = ?", &[json!(parent)]).unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn start_session_names_the_child_when_its_first_message_fails() {
    let t = boot().await;
    let space = space_on_plain_folder(&t, "general").await.unwrap();
    let parent = new_session(&t.buli, &first_section_of(&t.buli, &space), "Supervisor").await;
    std::fs::remove_dir_all(plain_folder(t.dir.path())).unwrap();

    let refused = mcp_tool(&t.buli, &parent, "start_session", json!({ "title": "Doomed", "prompt": "go" })).await.unwrap_err();
    let child = t.buli.store.row("SELECT id FROM sessions WHERE parent_session_id = ?", &[json!(parent)]).unwrap().unwrap()["id"].as_str().unwrap().to_string();
    assert!(refused.contains(&format!("Session {child} was created but its first message failed")), "{refused}");
    assert_eq!(status(&t.buli, &child), "error");
}

#[tokio::test(flavor = "multi_thread")]
async fn calls_made_at_the_same_time_still_stop_at_six_live_children() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;

    let calls: Vec<_> = (1..=10)
        .map(|n| {
            let (buli, parent) = (t.buli.clone(), parent.clone());
            tokio::spawn(async move { mcp_tool(&buli, &parent, "start_session", json!({ "title": format!("Child {n}"), "prompt": "go" })).await })
        })
        .collect();
    let mut started = 0;
    for call in calls {
        started += call.await.unwrap().is_ok() as i64;
    }
    assert_eq!(started, 6);
    assert_eq!(t.buli.store.scalar_i64("SELECT COUNT(*) FROM sessions WHERE parent_session_id = ?", &[json!(parent)]).unwrap(), 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_from_a_child_keeps_the_draft_typed_in_its_parent() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    let child = start_child(&t.buli, &parent, "Child", "go").await;
    wait_for("child turn", || turn_done(&t.buli, &child)).await;
    t.buli.draft_set(&parent, "half-written answer", &[]).unwrap();

    assert_eq!(mcp_tool(&t.buli, &child, "send_message", json!({ "session_id": parent, "message": "done" })).await.unwrap(), "delivered");
    wait_for("parent answers", || journal(&t.buli, &parent).iter().any(|r| r["payload"]["text"] == "Echo: done")).await;
    assert_eq!(t.buli.draft_get(&parent).unwrap().0, "half-written answer");
}

fn notes_received(buli: &Core, parent: &str) -> Vec<String> {
    journal(buli, parent).iter().filter(|r| r["kind"] == "user" && r["payload"]["hidden"] == true).map(|r| r["payload"]["text"].as_str().unwrap().to_string()).collect()
}

fn notes_in_outbox(buli: &Core, parent: &str, state: &str) -> i64 {
    buli.store.scalar_i64("SELECT COUNT(*) FROM outbox WHERE session_id = ? AND state = ?", &[json!(parent), json!(state)]).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parent_is_told_when_its_child_finishes_a_turn() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    let child = start_child(&t.buli, &parent, "Child A", "do the thing").await;

    wait_for("note", || notes_received(&t.buli, &parent).len() == 1).await;
    let note = notes_received(&t.buli, &parent).remove(0);
    assert_eq!(
        note,
        format!("Buli note: session \"Child A\" ({child}), outcome: done.\n\nLast text: Echo: do the thing\n\nRead its full report with list_events.")
    );
    wait_for("parent answered the note", || journal(&t.buli, &parent).iter().any(|r| r["kind"] == "text" && r["payload"]["text"].as_str().unwrap().contains("outcome: done")) && turn_done(&t.buli, &parent)).await;
    assert_eq!(notes_received(&t.buli, &child).len(), 0, "the parent's own turn sends nothing down to the child");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parent_is_told_when_its_child_ends_a_turn_with_an_error() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    let child = start_child(&t.buli, &parent, "Child B", "[[fail]]").await;

    wait_for("note", || notes_received(&t.buli, &parent).len() == 1).await;
    assert_eq!(
        notes_received(&t.buli, &parent)[0],
        format!("Buli note: session \"Child B\" ({child}), outcome: error.\n\nLast text: (no text)\n\nRead its full report with list_events.")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_last_text_becomes_no_text() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    start_child(&t.buli, &parent, "Quiet child", "[[silent]]").await;

    wait_for("note", || notes_received(&t.buli, &parent).len() == 1).await;
    let note = notes_received(&t.buli, &parent).remove(0);
    assert!(note.contains("outcome: done.\n\nLast text: (no text)\n"), "{note}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_note_carries_the_first_400_characters_of_the_last_text() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    start_child(&t.buli, &parent, "Talkative child", &"x".repeat(500)).await;

    wait_for("note", || notes_received(&t.buli, &parent).len() == 1).await;
    let note = notes_received(&t.buli, &parent).remove(0);
    let kept = format!("Echo: {}…\n", "x".repeat(394));
    assert!(note.contains(&kept), "{note}");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_note_for_a_session_without_parent() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    let alone = new_session(&t.buli, &section, "Alone").await;
    rpc(&t.buli, "session.send", json!({ "id": alone, "text": "hello" })).await;
    wait_for("alone answered", || turn_done(&t.buli, &alone)).await;

    start_child(&t.buli, &parent, "Last child", "after").await;
    wait_for("note", || !notes_received(&t.buli, &parent).is_empty()).await;
    wait_for("parent idle", || turn_done(&t.buli, &parent)).await;
    assert_eq!(notes_received(&t.buli, &parent).len(), 1);
    assert_eq!(t.buli.store.scalar_i64("SELECT COUNT(*) FROM journal WHERE kind = 'user' AND json_extract(payload_json, '$.hidden') = 1", &[]).unwrap(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_note_for_an_interrupted_turn() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    let hanging = start_child(&t.buli, &parent, "Hanging child", "[[hang]]").await;
    wait_for("running", || t.buli.is_working(&hanging).unwrap() && kinds(&t.buli, &hanging).contains(&"text".to_string())).await;
    rpc(&t.buli, "session.interrupt", json!({ "id": hanging })).await;
    wait_for("interrupted", || turn_done(&t.buli, &hanging)).await;

    start_child(&t.buli, &parent, "Last child", "after").await;
    wait_for("note", || !notes_received(&t.buli, &parent).is_empty()).await;
    wait_for("parent idle", || turn_done(&t.buli, &parent)).await;
    let notes = notes_received(&t.buli, &parent);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("\"Last child\""), "{}", notes[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_note_does_not_erase_the_draft_of_the_parent() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    rpc(&t.buli, "draft.set", json!({ "sessionId": parent, "text": "half-typed thought" })).await;
    start_child(&t.buli, &parent, "Child A", "go").await;

    wait_for("note", || notes_received(&t.buli, &parent).len() == 1).await;
    assert_eq!(rpc(&t.buli, "session.get", json!({ "id": parent })).await["draft"], "half-typed thought");
    rpc(&t.buli, "session.send", json!({ "id": parent, "text": "typed it" })).await;
    assert_eq!(rpc(&t.buli, "session.get", json!({ "id": parent })).await["draft"], "");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_eleventh_note_in_a_row_waits_for_a_message_from_the_user() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    let child = start_child(&t.buli, &parent, "Busy child", "m1").await;
    for n in 2..=10 {
        wait_for("previous note", || notes_received(&t.buli, &parent).len() == n - 1).await;
        rpc(&t.buli, "session.send", json!({ "id": child, "text": format!("m{n}") })).await;
    }
    wait_for("tenth note", || notes_received(&t.buli, &parent).len() == 10).await;
    wait_for("parent idle", || turn_done(&t.buli, &parent)).await;

    rpc(&t.buli, "session.send", json!({ "id": child, "text": "m11" })).await;
    wait_for("eleventh note waiting", || notes_in_outbox(&t.buli, &parent, "waiting_for_user") == 1).await;
    wait_for("child idle", || turn_done(&t.buli, &child)).await;
    assert_eq!(notes_received(&t.buli, &parent).len(), 10);

    rpc(&t.buli, "session.send", json!({ "id": parent, "text": "continue" })).await;
    wait_for("eleventh note delivered", || notes_received(&t.buli, &parent).len() == 11).await;
    assert!(notes_received(&t.buli, &parent)[10].contains("Echo: m11"));
    assert_eq!(notes_in_outbox(&t.buli, &parent, "waiting_for_user"), 0);

    rpc(&t.buli, "session.send", json!({ "id": child, "text": "m12" })).await;
    wait_for("twelfth note delivered", || notes_received(&t.buli, &parent).len() == 12).await;
    assert_eq!(notes_in_outbox(&t.buli, &parent, "waiting_for_user"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_note_goes_only_to_the_direct_parent() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let grandparent = new_session(&t.buli, &section, "Grandparent").await;
    let stranger = new_session(&t.buli, &section, "Stranger").await;
    let parent = start_child(&t.buli, &grandparent, "Parent", "[[start:Grandchild|work]]").await;

    wait_for("two notes reached the grandparent", || notes_received(&t.buli, &grandparent).len() == 2).await;
    let grandchild = t.buli.store.row("SELECT id FROM sessions WHERE parent_session_id = ?", &[json!(parent)]).unwrap().unwrap()["id"].as_str().unwrap().to_string();
    for id in [&grandparent, &parent, &grandchild] {
        wait_for("idle", || turn_done(&t.buli, id)).await;
    }
    assert_eq!(notes_received(&t.buli, &grandparent).len(), 2);
    assert_eq!(notes_received(&t.buli, &parent).len(), 1);
    assert!(notes_received(&t.buli, &parent)[0].contains("\"Grandchild\""));
    assert_eq!(notes_received(&t.buli, &grandchild).len(), 0);
    assert_eq!(notes_received(&t.buli, &stranger).len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn notes_waiting_for_a_busy_parent_count_in_the_row_of_ten() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    rpc(&t.buli, "session.send", json!({ "id": parent, "text": "[[hang]]" })).await;
    wait_for("parent running", || t.buli.is_working(&parent).unwrap()).await;
    let held_notes = || notes_in_outbox(&t.buli, &parent, "held");

    let child = start_child(&t.buli, &parent, "Busy child", "m1").await;
    for n in 2..=11 {
        wait_for("previous note held", || held_notes() == n - 1).await;
        rpc(&t.buli, "session.send", json!({ "id": child, "text": format!("m{n}") })).await;
    }
    wait_for("eleventh note waiting", || notes_in_outbox(&t.buli, &parent, "waiting_for_user") == 1).await;
    assert_eq!(held_notes(), 10);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parent_is_told_when_its_child_crashes_in_a_turn() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    let child = start_child(&t.buli, &parent, "Crashing child", "[[crash]]").await;

    wait_for("note", || notes_received(&t.buli, &parent).len() == 1).await;
    let note = notes_received(&t.buli, &parent).remove(0);
    assert!(note.contains(&format!("\"Crashing child\" ({child}), outcome: error.\n\nLast text: Claude Code stopped: fake-claude: simulated crash")), "{note}");
}

fn arguments_of(buli: &Core, sid: &str) -> String {
    journal(buli, sid).iter().filter_map(|r| r["payload"]["text"].as_str()).find(|text| text.starts_with("Arguments: ")).unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn tools_left_out_of_child_sessions_default_to_none_and_keep_what_was_set() {
    let t = boot().await;
    assert_eq!(rpc(&t.buli, "snapshot", json!({})).await["settings"]["childDisallowedTools"], json!([]));
    rpc(&t.buli, "settings.set", json!({ "key": "childDisallowedTools", "value": ["mcp__betterstack", "mcp__playwright"] })).await;
    assert_eq!(rpc(&t.buli, "snapshot", json!({})).await["settings"]["childDisallowedTools"], json!(["mcp__betterstack", "mcp__playwright"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_session_starts_without_the_tools_left_out_and_other_sessions_keep_them() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    let child_without_setting = start_child(&t.buli, &parent, "Child before", "[[argv]]").await;
    replied(&t.buli, &child_without_setting, "Arguments: ").await;
    assert!(!arguments_of(&t.buli, &child_without_setting).contains("--disallowedTools"));

    rpc(&t.buli, "settings.set", json!({ "key": "childDisallowedTools", "value": ["mcp__betterstack", "mcp__playwright"] })).await;
    let child = start_child(&t.buli, &parent, "Child after", "[[argv]]").await;
    replied(&t.buli, &child, "Arguments: ").await;
    assert!(arguments_of(&t.buli, &child).contains(r#""--disallowedTools","mcp__betterstack,mcp__playwright""#), "{}", arguments_of(&t.buli, &child));

    let alone = new_session(&t.buli, &section, "Alone").await;
    rpc(&t.buli, "session.send", json!({ "id": alone, "text": "[[argv]]" })).await;
    replied(&t.buli, &alone, "Arguments: ").await;
    assert!(!arguments_of(&t.buli, &alone).contains("--disallowedTools"));
    wait_for("parent idle", || turn_done(&t.buli, &parent)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_note_while_a_background_command_runs_then_one_note_when_it_ends() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    let child = start_child(&t.buli, &parent, "Background child", "[[background]] build it").await;

    wait_for("first turn ended", || turn_done(&t.buli, &child) && kinds(&t.buli, &child).contains(&"result".to_string())).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(notes_received(&t.buli, &parent).len(), 0, "the command is still running");

    wait_for("note", || notes_received(&t.buli, &parent).len() == 1).await;
    let note = notes_received(&t.buli, &parent).remove(0);
    assert!(note.contains("outcome: done.\n\nLast text: Background command finished.\n"), "{note}");
    assert_eq!(kinds(&t.buli, &child).iter().filter(|k| *k == "result").count(), 2);
    wait_for("parent idle", || turn_done(&t.buli, &parent)).await;
    assert_eq!(notes_received(&t.buli, &parent).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_error_note_goes_out_even_while_a_background_command_runs() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let parent = new_session(&t.buli, &section, "Supervisor").await;
    let child = start_child(&t.buli, &parent, "Failing background child", "[[background]] [[fail]]").await;

    wait_for("note", || notes_received(&t.buli, &parent).len() == 1).await;
    assert!(notes_received(&t.buli, &parent)[0].contains("outcome: error."));
    assert_eq!(kinds(&t.buli, &child).iter().filter(|k| *k == "result").count(), 1, "the command is still running");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_process_is_kept_while_its_background_command_runs() {
    init_env();
    let dir = tempfile::tempdir().unwrap();
    let buli = Buli::open(dir.path(), Config { token: "test-token".into(), claude_bin: Some(fake_bin()), idle_secs: 0 }).unwrap();
    buli_daemon::server::serve(buli.clone(), 0).await.unwrap();
    let (_, section) = general_space(&buli).await;
    let parent = new_session(&buli, &section, "Supervisor").await;
    let child = start_child(&buli, &parent, "Background child", "[[background]] build it").await;

    wait_for("first turn ended", || turn_done(&buli, &child) && kinds(&buli, &child).contains(&"result".to_string())).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    buli.reap_idle();
    assert!(buli.agents.is_alive(&child), "the command is still running");

    wait_for("second turn ended", || kinds(&buli, &child).iter().filter(|k| *k == "result").count() == 2 && turn_done(&buli, &child)).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    buli.reap_idle();
    assert!(!buli.agents.is_alive(&child), "nothing runs any more");
}

#[tokio::test(flavor = "multi_thread")]
async fn hook_endpoint_needs_the_token_and_asks_only_for_commands_that_need_a_click() {
    let t = boot().await;
    let base = t.buli.base_url.read().clone();
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Hook").await;
    let post = |token: Option<&str>, body: Value| {
        let mut args = vec!["-s".to_string(), "-o".into(), "/dev/stderr".into(), "-w".into(), "%{http_code}".into(), "-X".into(), "POST".into(), format!("{base}/hook/{sid}"), "-H".into(), "content-type: application/json".into(), "-d".into(), body.to_string()];
        if let Some(tk) = token {
            args.extend(["-H".into(), format!("Authorization: Bearer {tk}")]);
        }
        let out = std::process::Command::new("curl").args(&args).output().unwrap();
        (String::from_utf8_lossy(&out.stdout).to_string(), serde_json::from_slice::<Value>(&out.stderr).unwrap_or(Value::Null))
    };
    let push = json!({ "hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": { "command": "git push origin main" } });
    assert_eq!(post(None, push.clone()).0, "401");
    assert_eq!(post(Some("wrong"), push.clone()).0, "401");
    let (code, answer) = post(Some("test-token"), push);
    assert_eq!(code, "200");
    assert_eq!(answer["hookSpecificOutput"]["permissionDecision"], "ask");
    assert_eq!(answer["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    assert_eq!(answer["hookSpecificOutput"]["permissionDecisionReason"], "Push to approve");
    assert_eq!(post(Some("test-token"), json!({ "tool_name": "Bash", "tool_input": { "command": "git status" } })), ("200".to_string(), json!({})));
    assert_eq!(post(Some("test-token"), json!({ "tool_name": "Bash" })), ("200".to_string(), json!({})));
    assert_eq!(post(Some("test-token"), json!({})), ("200".to_string(), json!({})));
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_starts_with_the_click_hook_except_in_an_ephemeral_chat() {
    let t = boot().await;
    let (space, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Settings").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[settings]]" })).await;
    replied(&t.buli, &sid, "Settings: ").await;
    let reply = journal(&t.buli, &sid).into_iter().filter(|r| r["kind"] == "text").last().unwrap()["payload"]["text"].as_str().unwrap().to_string();
    let settings: Value = serde_json::from_str(reply.strip_prefix("Settings: ").unwrap()).unwrap();
    let base = t.buli.base_url.read().clone();
    assert_eq!(
        settings["hooks"]["PreToolUse"],
        json!([{ "matcher": "Bash", "hooks": [{ "type": "http", "url": format!("{base}/hook/{sid}"), "headers": { "Authorization": "Bearer test-token" } }] }])
    );

    let chat = rpc(&t.buli, "ephemeral.create", json!({ "spaceId": space })).await["id"].as_str().unwrap().to_string();
    rpc(&t.buli, "session.send", json!({ "id": chat, "text": "[[settings]]" })).await;
    replied(&t.buli, &chat, "Settings: ").await;
    let reply = journal(&t.buli, &chat).into_iter().filter(|r| r["kind"] == "text").last().unwrap()["payload"]["text"].as_str().unwrap().to_string();
    assert!(!reply.contains("hooks"), "{reply}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_asks_for_a_click_with_no_way_to_remember_it() {
    let t = boot().await;
    let (_, section) = general_space(&t.buli).await;
    let sid = new_session(&t.buli, &section, "Push").await;
    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[bash:git push origin main]]" })).await;
    wait_for("permission row", || perm_count(&t.buli, &sid) == 1).await;
    let row = journal(&t.buli, &sid).into_iter().find(|r| r["kind"] == "permission").unwrap();
    assert_eq!(row["payload"]["clickLabel"], "Push to approve");
    assert_eq!(row["payload"]["remember"], json!({ "rules": [], "edits": false }));
    let item = rpc(&t.buli, "attention.list", json!({})).await.as_array().unwrap().iter().find(|i| i["kind"] == "permission").unwrap().clone();
    assert_eq!(item["permission"]["clickLabel"], "Push to approve");
    assert_eq!(item["permission"]["remember"], json!({ "rules": [], "edits": false }));
    let rid = row["payload"]["requestId"].as_str().unwrap().to_string();
    assert!(rpc_err(&t.buli, "permission.answer", json!({ "id": rid, "allow": true, "remember": "rules" })).await.contains("offered no rule"));

    rpc(&t.buli, "permission.answer", json!({ "id": rid, "allow": true })).await;
    replied(&t.buli, &sid, "Ran git push origin main.").await;
    let rules = rpc(&t.buli, "permission.rules", json!({ "projectId": t.buli.session(&sid).unwrap()["projectId"] })).await;
    assert_eq!(rules, json!([]));

    rpc(&t.buli, "session.send", json!({ "id": sid, "text": "[[bash:pnpm lint]]" })).await;
    wait_for("second permission row", || perm_count(&t.buli, &sid) == 2).await;
    let row = journal(&t.buli, &sid).into_iter().filter(|r| r["kind"] == "permission").last().unwrap();
    assert_eq!(row["payload"]["clickLabel"], Value::Null);
    assert_eq!(row["payload"]["remember"]["rules"], json!(["Bash(pnpm lint)"]));
}
