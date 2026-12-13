use buli_daemon::{api::dispatch, Buli, Config, Core};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

struct T {
    buli: Core,
    space: String,
    section: String,
    space_folder: PathBuf,
    workspace: PathBuf,
    _dir: tempfile::TempDir,
}

async fn rpc(buli: &Core, method: &str, params: Value) -> Value {
    dispatch(buli, method, &params).await.unwrap_or_else(|e| panic!("{method} failed: {e}"))
}

async fn rpc_err(buli: &Core, method: &str, params: Value) -> String {
    dispatch(buli, method, &params).await.err().map(|e| e.to_string()).unwrap_or_else(|| panic!("{method} should have failed"))
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cook").join(name)).unwrap()
}

async fn boot_in(workspace_inside_space: bool) -> T {
    let dir = tempfile::tempdir().unwrap();
    let buli = Buli::open(&dir.path().join("data"), Config { token: "test-token".into(), claude_bin: Some("/usr/bin/true".into()), idle_secs: 900 }).unwrap();
    let space_folder = dir.path().join("space").canonicalize_after_create();
    let workspace = if workspace_inside_space { space_folder.join("ws") } else { space_folder.clone() };
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("wt.sh"), "#!/bin/sh\n").unwrap();
    let project = rpc(&buli, "project.create", json!({ "name": "Demo" })).await["id"].as_str().unwrap().to_string();
    let space = rpc(&buli, "space.create", json!({ "projectId": project, "name": "Work", "kind": "general", "repoPath": space_folder })).await["id"].as_str().unwrap().to_string();
    let snap = rpc(&buli, "snapshot", json!({})).await;
    let section = snap["sections"].as_array().unwrap().iter().find(|s| s["familyId"] == space.as_str()).unwrap()["id"].as_str().unwrap().to_string();
    T { buli, space, section, space_folder, workspace, _dir: dir }
}

trait CanonicalizeAfterCreate {
    fn canonicalize_after_create(self) -> PathBuf;
}

impl CanonicalizeAfterCreate for PathBuf {
    fn canonicalize_after_create(self) -> PathBuf {
        std::fs::create_dir_all(&self).unwrap();
        self.canonicalize().unwrap()
    }
}

async fn boot() -> T {
    boot_in(true).await
}

fn write_cook_file(t: &T, folder: &str, name: &str, content: &str) {
    let cook = t.workspace.join(folder).join(".cook");
    std::fs::create_dir_all(&cook).unwrap();
    std::fs::write(cook.join(name), content).unwrap();
}

fn write_all_examples(t: &T, folder: &str) {
    for name in ["start", "build", "ship", "triage", "actions", "actions_done"] {
        write_cook_file(t, folder, &format!("{name}.json"), &fixture(&format!("{name}.json")));
    }
}

async fn ticket(t: &T, folder: &str) -> Value {
    rpc(&t.buli, "cook.ticket", json!({ "spaceId": t.space, "folder": folder })).await
}

async fn summaries(t: &T) -> Value {
    rpc(&t.buli, "cook.tickets", json!({ "spaceId": t.space })).await
}

fn summary_of(list: &Value, folder: &str) -> Value {
    list.as_array().unwrap().iter().find(|s| s["folder"] == folder).unwrap_or_else(|| panic!("{folder} is not listed")).clone()
}

#[tokio::test]
async fn every_example_of_the_schema_parses_and_shows_in_the_ticket() {
    let t = boot().await;
    write_all_examples(&t, "VOL-1234-1-gather-filter");

    let ticket = ticket(&t, "VOL-1234-1-gather-filter").await;
    assert_eq!(ticket["errors"], json!([]));
    assert_eq!(ticket["key"], "VOL-1234");
    assert_eq!(ticket["title"], "Skip empty tags when filtering HTML");
    assert_eq!(ticket["stage"], "triage");
    assert_eq!(ticket["updated_at"], "2026-12-13T12:40:00Z");
    assert_eq!(ticket["start"]["done_criteria"].as_array().unwrap().len(), 2);
    assert_eq!(ticket["start"]["pull_requests"][1]["base"], "VOL-1234-1-gather-filter");
    assert_eq!(ticket["build"]["repos"][0]["findings"][1]["status"], "later");
    assert_eq!(ticket["build"]["repos"][0]["findings"][1]["fix_sha"], Value::Null);
    assert_eq!(ticket["ship"]["pull_requests"][0]["coderabbit_round"], 1);
    assert_eq!(ticket["ship"]["pull_requests"][0]["close_checklist"]["merged"], false);
    assert_eq!(ticket["triage"]["pull_requests"][0]["threads"][1]["line"], Value::Null);
    assert_eq!(ticket["triage"]["pull_requests"][0]["threads"][0]["reply_posted"], true);
}

#[tokio::test]
async fn the_list_gives_key_title_stage_pull_requests_and_when() {
    let t = boot().await;
    write_all_examples(&t, "VOL-1234-1-gather-filter");

    let list = summaries(&t).await;
    assert_eq!(
        summary_of(&list, "VOL-1234-1-gather-filter"),
        json!({ "folder": "VOL-1234-1-gather-filter", "key": "VOL-1234", "title": "Skip empty tags when filtering HTML", "stage": "triage", "pull_request_count": 1, "updated_at": "2026-12-13T12:40:00Z", "error": null })
    );
}

#[tokio::test]
async fn the_stage_is_the_latest_file_and_the_pull_requests_come_from_ship_then_start() {
    let t = boot().await;
    write_cook_file(&t, "only-start", "start.json", &fixture("start.json"));
    write_cook_file(&t, "start-build", "start.json", &fixture("start.json"));
    write_cook_file(&t, "start-build", "build.json", &fixture("build.json"));
    write_cook_file(&t, "start-ship", "start.json", &fixture("start.json"));
    write_cook_file(&t, "start-ship", "ship.json", &fixture("ship.json"));
    write_cook_file(&t, "start-triage", "start.json", &fixture("start.json"));
    write_cook_file(&t, "start-triage", "triage.json", &fixture("triage.json"));
    write_cook_file(&t, "no-file-yet", "actions.json", &fixture("actions.json"));
    std::fs::create_dir_all(t.workspace.join("not-a-ticket/cts")).unwrap();

    let list = summaries(&t).await;
    assert_eq!(list.as_array().unwrap().len(), 5);
    let stage_and_prs = |folder: &str| {
        let s = summary_of(&list, folder);
        (s["stage"].clone(), s["pull_request_count"].clone())
    };
    assert_eq!(stage_and_prs("only-start"), (json!("start"), json!(2)));
    assert_eq!(stage_and_prs("start-build"), (json!("build"), json!(2)));
    assert_eq!(stage_and_prs("start-ship"), (json!("ship"), json!(1)));
    assert_eq!(stage_and_prs("start-triage"), (json!("triage"), json!(2)));
    assert_eq!(stage_and_prs("no-file-yet"), (Value::Null, json!(0)));
    assert_eq!(summary_of(&list, "no-file-yet")["title"], "no-file-yet");
    assert_eq!(summary_of(&list, "no-file-yet")["key"], Value::Null);
}

#[tokio::test]
async fn the_list_puts_the_latest_write_first_and_the_ticket_without_a_date_last() {
    let t = boot().await;
    write_cook_file(&t, "y-old", "start.json", &fixture("start.json").replace("2026-12-13T09:30:00Z", "2026-12-01T09:30:00Z"));
    write_cook_file(&t, "z-new", "start.json", &fixture("start.json"));
    write_cook_file(&t, "a-broken", "start.json", "{");

    let folders: Vec<String> = summaries(&t).await.as_array().unwrap().iter().map(|s| s["folder"].as_str().unwrap().to_string()).collect();
    assert_eq!(folders, ["z-new", "y-old", "a-broken"]);
}

#[tokio::test]
async fn a_bad_file_is_an_error_on_its_ticket_and_the_others_still_load() {
    let t = boot().await;
    write_all_examples(&t, "fine");
    write_cook_file(&t, "half-written", "start.json", &fixture("start.json"));
    write_cook_file(&t, "half-written", "ship.json", "{\n  \"version\": 1,\n  \"pull_requests\": [");
    write_cook_file(&t, "future", "start.json", &fixture("start.json").replace("\"version\": 1", "\"version\": 2"));
    write_cook_file(&t, "missing-key", "start.json", &fixture("start.json").replace("\"goal\"", "\"aim\""));

    let list = summaries(&t).await;
    assert_eq!(summary_of(&list, "fine")["error"], Value::Null);
    let half_written = summary_of(&list, "half-written");
    assert!(half_written["error"].as_str().unwrap().starts_with("ship.json: "), "{half_written}");
    assert_eq!(half_written["stage"], "ship");
    assert_eq!(half_written["pull_request_count"], 2);
    assert_eq!(half_written["title"], "Skip empty tags when filtering HTML");
    assert!(summary_of(&list, "future")["error"].as_str().unwrap().contains("start.json: version 2 is not supported"));
    assert!(summary_of(&list, "missing-key")["error"].as_str().unwrap().contains("missing field `goal`"));

    let detail = ticket(&t, "half-written").await;
    assert_eq!(detail["ship"], Value::Null);
    assert_eq!(detail["start"]["title"], "Skip empty tags when filtering HTML");
    assert_eq!(detail["errors"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn pending_actions_leave_out_those_the_skill_has_recorded() {
    let t = boot().await;
    write_all_examples(&t, "with-actions");
    let ids = |detail: &Value| detail["pending_actions"].as_array().unwrap().iter().map(|a| a["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(ids(&ticket(&t, "with-actions").await), ["b3a1c2d4-5e6f-4a7b-8c9d-0e1f2a3b4c5d"]);

    std::fs::remove_file(t.workspace.join("with-actions/.cook/actions_done.json")).unwrap();
    assert_eq!(ids(&ticket(&t, "with-actions").await), ["7c9e6679-7425-40de-944b-e07fc1f90ae7", "b3a1c2d4-5e6f-4a7b-8c9d-0e1f2a3b4c5d"]);
}

#[tokio::test]
async fn add_action_appends_to_actions_json_without_touching_the_earlier_ones() {
    let t = boot().await;
    write_cook_file(&t, "VOL-1", "start.json", &fixture("start.json"));
    let call = |kind: &str, target: &str, value: Value| {
        let params = json!({ "spaceId": t.space, "folder": "VOL-1", "kind": kind, "target": target, "value": value });
        let buli = t.buli.clone();
        async move { rpc(&buli, "cook.addAction", params).await }
    };

    let first = call("set_verdict", "PRRT_kwDOExample0002", json!("take")).await;
    let second = call("fix_finding", "f2", Value::Null).await;
    assert_ne!(first["id"], second["id"]);

    let cook = t.workspace.join("VOL-1/.cook");
    let written: Value = serde_json::from_str(&std::fs::read_to_string(cook.join("actions.json")).unwrap()).unwrap();
    assert_eq!(written["version"], 1);
    assert_eq!(written["actions"][0], first);
    assert_eq!(written["actions"][1], second);
    assert_eq!((first["kind"].clone(), first["target"].clone(), first["value"].clone()), (json!("set_verdict"), json!("PRRT_kwDOExample0002"), json!("take")));
    assert_eq!(second["value"], Value::Null);
    assert!(first["created_at"].as_str().unwrap().ends_with('Z') && first["created_at"].as_str().unwrap().len() == 20, "{first}");
    let leftovers: Vec<String> = std::fs::read_dir(&cook).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).filter(|n| n.starts_with(".tmp-")).collect();
    assert_eq!(leftovers, Vec::<String>::new());
    assert_eq!(ticket(&t, "VOL-1").await["pending_actions"].as_array().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn add_action_keeps_the_actions_a_concurrent_call_wrote() {
    let t = boot().await;
    write_cook_file(&t, "VOL-1", "start.json", &fixture("start.json"));
    let calls = (0..32).map(|n| {
        let buli = t.buli.clone();
        let params = json!({ "spaceId": t.space, "folder": "VOL-1", "kind": "edit_reply", "target": format!("PRRT_{n}"), "value": "Done." });
        tokio::spawn(async move { rpc(&buli, "cook.addAction", params).await })
    });
    for call in calls.collect::<Vec<_>>() {
        call.await.unwrap();
    }
    assert_eq!(ticket(&t, "VOL-1").await["pending_actions"].as_array().unwrap().len(), 32);
}

#[tokio::test]
async fn add_action_refuses_an_unknown_kind_and_writes_nothing() {
    let t = boot().await;
    write_cook_file(&t, "VOL-1", "start.json", &fixture("start.json"));
    let error = rpc_err(&t.buli, "cook.addAction", json!({ "spaceId": t.space, "folder": "VOL-1", "kind": "merge_pr", "target": "x" })).await;
    assert_eq!(error, "Unknown action kind: merge_pr. Use one of set_verdict, edit_reply, fix_finding, rerun_self_review.");
    assert!(!t.workspace.join("VOL-1/.cook/actions.json").exists());
}

async fn add_action_params(t: &T, kind: &str, value: Option<Value>) -> Value {
    let mut params = json!({ "spaceId": t.space, "folder": "VOL-1", "kind": kind, "target": "x" });
    if let Some(value) = value {
        params["value"] = value;
    }
    params
}

#[tokio::test]
async fn add_action_refuses_a_value_the_kind_does_not_take_and_writes_nothing() {
    let t = boot().await;
    write_cook_file(&t, "VOL-1", "start.json", &fixture("start.json"));
    let refused = [
        ("set_verdict", None, "set_verdict needs a value of take, not_taken, later."),
        ("set_verdict", Some(Value::Null), "set_verdict needs a value of take, not_taken, later."),
        ("set_verdict", Some(json!("maybe")), "set_verdict needs a value of take, not_taken, later."),
        ("set_verdict", Some(json!(1)), "set_verdict needs a value of take, not_taken, later."),
        ("edit_reply", None, "edit_reply needs the new reply text as its value."),
        ("edit_reply", Some(Value::Null), "edit_reply needs the new reply text as its value."),
        ("edit_reply", Some(json!(["Done."])), "edit_reply needs the new reply text as its value."),
        ("fix_finding", Some(json!(true)), "fix_finding takes no value, or a hint as text."),
        ("rerun_self_review", Some(json!("now")), "rerun_self_review takes no value."),
    ];
    for (kind, value, message) in refused {
        let params = add_action_params(&t, kind, value.clone()).await;
        assert_eq!(rpc_err(&t.buli, "cook.addAction", params).await, message, "{kind} {value:?}");
    }
    assert!(!t.workspace.join("VOL-1/.cook/actions.json").exists());
}

#[tokio::test]
async fn add_action_takes_each_kinds_value_and_keeps_an_empty_reply_empty() {
    let t = boot().await;
    write_cook_file(&t, "VOL-1", "start.json", &fixture("start.json"));
    let accepted = [
        ("set_verdict", Some(json!("take")), json!("take")),
        ("set_verdict", Some(json!("not_taken")), json!("not_taken")),
        ("set_verdict", Some(json!("later")), json!("later")),
        ("edit_reply", Some(json!("")), json!("")),
        ("edit_reply", Some(json!("Done in 0f1e2d3.")), json!("Done in 0f1e2d3.")),
        ("fix_finding", None, Value::Null),
        ("fix_finding", Some(Value::Null), Value::Null),
        ("fix_finding", Some(json!("keep the null check")), json!("keep the null check")),
        ("rerun_self_review", None, Value::Null),
        ("rerun_self_review", Some(Value::Null), Value::Null),
    ];
    for (kind, value, stored) in accepted {
        let params = add_action_params(&t, kind, value.clone()).await;
        assert_eq!(rpc(&t.buli, "cook.addAction", params).await["value"], stored, "{kind} {value:?}");
    }
    let written: Value = serde_json::from_str(&std::fs::read_to_string(t.workspace.join("VOL-1/.cook/actions.json")).unwrap()).unwrap();
    assert_eq!(written["actions"].as_array().unwrap().len(), 10);
    assert_eq!(written["actions"][3]["value"], "");
}

#[tokio::test]
async fn add_action_never_overwrites_an_actions_file_it_cannot_read() {
    let t = boot().await;
    write_cook_file(&t, "VOL-1", "actions.json", "{ \"version\": 1, \"actions\": [ {");
    let error = rpc_err(&t.buli, "cook.addAction", json!({ "spaceId": t.space, "folder": "VOL-1", "kind": "edit_reply", "target": "x", "value": "y" })).await;
    assert!(error.starts_with("actions.json: ") && error.ends_with("Fix or delete the file, then try again."), "{error}");
    assert_eq!(std::fs::read_to_string(t.workspace.join("VOL-1/.cook/actions.json")).unwrap(), "{ \"version\": 1, \"actions\": [ {");
}

#[tokio::test]
async fn a_folder_that_is_not_a_ticket_folder_is_refused() {
    let t = boot().await;
    std::fs::create_dir_all(t.workspace.join("plain")).unwrap();
    std::fs::create_dir_all(t.space_folder.join("elsewhere/.cook")).unwrap();
    for folder in ["../elsewhere", "a/b", "/etc", ".", "plain", "missing"] {
        let error = rpc_err(&t.buli, "cook.ticket", json!({ "spaceId": t.space, "folder": folder })).await;
        assert!(error.contains("ticket folder name") || error.contains("has no .cook folder"), "{folder}: {error}");
        let error = rpc_err(&t.buli, "cook.addAction", json!({ "spaceId": t.space, "folder": folder, "kind": "edit_reply", "target": "x" })).await;
        assert!(error.contains("ticket folder name") || error.contains("has no .cook folder"), "{folder}: {error}");
    }
    assert!(!t.space_folder.join("elsewhere/.cook/actions.json").exists());
}

#[tokio::test]
async fn the_workspace_is_the_space_folder_or_its_ws_child_whichever_holds_wt_sh() {
    let inside = boot_in(false).await;
    write_cook_file(&inside, "VOL-1", "start.json", &fixture("start.json"));
    assert_eq!(summaries(&inside).await.as_array().unwrap().len(), 1);

    let child = boot_in(true).await;
    write_cook_file(&child, "VOL-1", "start.json", &fixture("start.json"));
    assert_eq!(summaries(&child).await.as_array().unwrap().len(), 1);

    std::fs::remove_file(child.workspace.join("wt.sh")).unwrap();
    assert_eq!(summaries(&child).await, json!([]));
    assert!(rpc_err(&child.buli, "cook.ticket", json!({ "spaceId": child.space, "folder": "VOL-1" })).await.contains("no ticket folders"));
}

#[tokio::test]
async fn the_ticket_lists_the_sessions_working_inside_its_folder() {
    let t = boot().await;
    write_cook_file(&t, "VOL-1", "start.json", &fixture("start.json"));
    std::fs::create_dir_all(t.workspace.join("VOL-1/cts")).unwrap();
    std::fs::create_dir_all(t.workspace.join("VOL-10/cts")).unwrap();
    let new_session = |title: &str, cwd: &str| {
        let buli = t.buli.clone();
        let params = json!({ "sectionId": t.section, "title": title, "cwd": cwd });
        async move { rpc(&buli, "session.create", params).await["id"].as_str().unwrap().to_string() }
    };
    let in_folder = new_session("At the folder", "ws/VOL-1").await;
    let in_repo = new_session("In a repo", "ws/VOL-1/cts").await;
    new_session("Next ticket", "ws/VOL-10/cts").await;
    new_session("Elsewhere", ".").await;
    let archived = new_session("Put away", "ws/VOL-1").await;
    rpc(&t.buli, "session.archive", json!({ "id": archived })).await;

    let sessions = ticket(&t, "VOL-1").await["sessions"].clone();
    let mut found: Vec<String> = sessions.as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap().to_string()).collect();
    found.sort();
    let mut expected = vec![in_folder, in_repo];
    expected.sort();
    assert_eq!(found, expected);
    assert_eq!(sessions[0].as_object().unwrap().keys().cloned().collect::<std::collections::BTreeSet<_>>(), ["id", "status", "title"].map(String::from).into());
}

async fn watch_screen(t: &T) -> tokio::sync::broadcast::Receiver<Value> {
    rpc(&t.buli, "cook.watch", json!({ "spaceId": t.space })).await;
    let mut events = t.buli.bus.subscribe();
    events_during(&mut events, Duration::from_millis(1000)).await;
    events
}

async fn events_during(events: &mut tokio::sync::broadcast::Receiver<Value>, window: Duration) -> Vec<Value> {
    let mut seen = vec![];
    let end = tokio::time::Instant::now() + window;
    while let Ok(Ok(event)) = tokio::time::timeout_at(end, events.recv()).await {
        seen.push(event);
    }
    seen
}

#[tokio::test]
async fn a_write_in_a_cook_folder_sends_one_cook_event_for_the_space() {
    let t = boot().await;
    write_cook_file(&t, "VOL-1", "start.json", &fixture("start.json"));
    let mut events = watch_screen(&t).await;
    let cook_event = json!({ "type": "cook", "spaceId": t.space });

    write_cook_file(&t, "VOL-1", "build.json", &fixture("build.json"));
    assert_eq!(events_during(&mut events, Duration::from_millis(1500)).await, [cook_event.clone()]);
    assert_eq!(summary_of(&summaries(&t).await, "VOL-1")["stage"], "build");

    write_cook_file(&t, "VOL-2", "start.json", &fixture("start.json"));
    assert_eq!(events_during(&mut events, Duration::from_millis(1500)).await, [cook_event]);
    assert_eq!(summaries(&t).await.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_temp_file_written_then_renamed_sends_one_event() {
    let t = boot().await;
    write_cook_file(&t, "VOL-1", "start.json", &fixture("start.json"));
    let mut events = watch_screen(&t).await;
    let cook = t.workspace.join("VOL-1/.cook");

    std::fs::write(cook.join(".tmp-abc123"), fixture("build.json")).unwrap();
    std::fs::rename(cook.join(".tmp-abc123"), cook.join("build.json")).unwrap();
    assert_eq!(events_during(&mut events, Duration::from_millis(1500)).await.len(), 1);
}

#[tokio::test]
async fn a_write_outside_the_cook_folders_sends_nothing() {
    let t = boot().await;
    write_cook_file(&t, "VOL-1", "start.json", &fixture("start.json"));
    let mut events = watch_screen(&t).await;

    std::fs::create_dir_all(t.workspace.join("VOL-1/cts")).unwrap();
    std::fs::write(t.workspace.join("VOL-1/cts/main.rs"), "fn main() {}").unwrap();
    assert_eq!(events_during(&mut events, Duration::from_millis(1500)).await, Vec::<Value>::new());
}

#[tokio::test]
async fn the_folders_are_watched_until_the_last_screen_leaves() {
    let t = boot().await;
    let params = json!({ "spaceId": t.space });
    rpc(&t.buli, "cook.watch", params.clone()).await;
    rpc(&t.buli, "cook.watch", params.clone()).await;
    assert!(buli_daemon::modules::cook::watch::is_watching(&t.space));
    rpc(&t.buli, "cook.unwatch", params.clone()).await;
    assert!(buli_daemon::modules::cook::watch::is_watching(&t.space));
    rpc(&t.buli, "cook.unwatch", params).await;
    assert!(!buli_daemon::modules::cook::watch::is_watching(&t.space));
}

#[tokio::test]
async fn listing_does_not_start_a_watcher() {
    let t = boot().await;
    summaries(&t).await;
    assert!(!buli_daemon::modules::cook::watch::is_watching(&t.space));
}

#[tokio::test]
async fn a_file_that_cannot_be_read_is_an_error_on_its_ticket_not_on_the_list() {
    let t = boot().await;
    write_all_examples(&t, "fine");
    std::fs::create_dir_all(t.workspace.join("odd/.cook/start.json")).unwrap();

    let list = summaries(&t).await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert!(summary_of(&list, "odd")["error"].as_str().unwrap().starts_with("start.json: "));
    assert_eq!(summary_of(&list, "fine")["error"], Value::Null);
}

#[tokio::test]
async fn nothing_to_list_for_a_space_without_a_folder() {
    let t = boot().await;
    let project = rpc(&t.buli, "project.create", json!({ "name": "Other" })).await["id"].as_str().unwrap().to_string();
    let bare = rpc(&t.buli, "space.create", json!({ "projectId": project, "name": "Bare", "kind": "general" })).await["id"].as_str().unwrap().to_string();
    assert_eq!(rpc(&t.buli, "cook.tickets", json!({ "spaceId": bare })).await, json!([]));
}
