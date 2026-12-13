//! Modules: turned off in Settings, a module's RPC is refused, its data leaves the snapshot and
//! what it had running stops; everything comes back when it is turned on again.

use buli_daemon::{api::dispatch, Config, Core, Buli};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

struct T {
    buli: Core,
    space: String,
    section: String,
    _dir: tempfile::TempDir,
}

async fn rpc(buli: &Core, method: &str, params: Value) -> Value {
    dispatch(buli, method, &params).await.unwrap_or_else(|e| panic!("{method} failed: {e}"))
}

async fn rpc_err(buli: &Core, method: &str, params: Value) -> String {
    dispatch(buli, method, &params).await.err().map(|e| e.to_string()).unwrap_or_else(|| panic!("{method} should have failed"))
}

fn make_repo(root: &Path) -> PathBuf {
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("README.md"), "# Demo\n").unwrap();
    let out = std::process::Command::new("sh").arg("-c").arg("git init -q -b main && git config user.email t@t.t && git config user.name T && git add -A && git commit -q -m init").current_dir(&repo).output().unwrap();
    assert!(out.status.success());
    repo.canonicalize().unwrap()
}

async fn boot() -> T {
    let dir = tempfile::tempdir().unwrap();
    let buli = Buli::open(&dir.path().join("data"), Config { token: "test-token".into(), claude_bin: Some("/usr/bin/true".into()), idle_secs: 900 }).unwrap();
    let repo = make_repo(dir.path());
    let project = rpc(&buli, "project.create", json!({ "name": "Demo" })).await["id"].as_str().unwrap().to_string();
    let space = rpc(&buli, "space.create", json!({ "projectId": project, "name": "App", "kind": "dev", "repoPath": repo })).await["id"].as_str().unwrap().to_string();
    let snap = rpc(&buli, "snapshot", json!({})).await;
    let section = snap["sections"].as_array().unwrap().iter().find(|s| s["familyId"] == space.as_str()).expect("a dev space starts with a section")["id"].as_str().unwrap().to_string();
    T { buli, space, section, _dir: dir }
}

async fn set(buli: &Core, modules: Value) {
    rpc(buli, "settings.set", json!({ "key": "modules", "value": modules })).await;
}

#[tokio::test]
async fn modules_start_on_except_issues_and_services_until_the_user_decides() {
    let t = boot().await;
    let snap = rpc(&t.buli, "snapshot", json!({})).await;
    assert_eq!(snap["settings"]["modules"], json!({ "ide": true, "git": true, "issues": false, "todos": true, "services": false, "cook": true }));
    assert!(snap["modules"].get("issues").is_none());
    assert!(snap["modules"]["ide"]["chats"].is_array());

    set(&t.buli, json!({ "git": false })).await;
    assert_eq!(rpc(&t.buli, "snapshot", json!({})).await["settings"]["modules"], json!({ "ide": true, "git": false, "issues": false, "todos": true, "services": false, "cook": true }));
    set(&t.buli, json!({ "git": false, "issues": true })).await;
    let snap = rpc(&t.buli, "snapshot", json!({})).await;
    assert_eq!(snap["settings"]["modules"], json!({ "ide": true, "git": false, "issues": true, "todos": true, "services": false, "cook": true }));
    assert!(snap["modules"]["issues"]["tickets"].is_array());
}

#[tokio::test]
async fn a_module_turned_off_refuses_its_rpc_and_only_its_own() {
    let t = boot().await;
    rpc(&t.buli, "git.refs", json!({ "spaceId": t.space })).await;

    set(&t.buli, json!({ "git": false })).await;
    assert_eq!(rpc_err(&t.buli, "git.refs", json!({ "spaceId": t.space })).await, "The Git Tree module is turned off. Turn it on in Settings → Modules.");
    assert!(rpc_err(&t.buli, "git.log", json!({ "spaceId": t.space })).await.contains("turned off"));
    // The other modules and the daemon's own methods keep answering: sessions still read their files and branches.
    rpc(&t.buli, "files.checkouts", json!({ "spaceId": t.space })).await;
    rpc(&t.buli, "files.tree", json!({ "spaceId": t.space })).await;
    rpc(&t.buli, "git.branches", json!({ "spaceId": t.space })).await;

    set(&t.buli, json!({ "git": true })).await;
    rpc(&t.buli, "git.refs", json!({ "spaceId": t.space })).await;
}

#[tokio::test]
async fn turning_git_tree_off_stops_watching_the_repositories() {
    let t = boot().await;
    rpc(&t.buli, "git.watch", json!({ "spaceId": t.space })).await;
    assert!(buli_daemon::modules::git_tree::watch::is_watching(&t.space));
    set(&t.buli, json!({ "git": false })).await;
    assert!(!buli_daemon::modules::git_tree::watch::is_watching(&t.space));
}

#[tokio::test]
async fn turning_tickets_off_stops_watching_the_ticket_folders_and_refuses_its_rpc() {
    let t = boot().await;
    let workspace = t._dir.path().join("ws");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("wt.sh"), "").unwrap();
    let space = rpc(&t.buli, "space.create", json!({ "projectId": rpc(&t.buli, "project.create", json!({ "name": "Cook" })).await["id"], "name": "Work", "kind": "general", "repoPath": workspace })).await["id"].as_str().unwrap().to_string();
    rpc(&t.buli, "cook.tickets", json!({ "spaceId": space })).await;
    let workspace = workspace.canonicalize().unwrap();
    assert!(buli_daemon::modules::cook::watch::is_watching(&workspace));

    set(&t.buli, json!({ "cook": false })).await;
    assert!(!buli_daemon::modules::cook::watch::is_watching(&workspace));
    assert!(rpc_err(&t.buli, "cook.tickets", json!({ "spaceId": space })).await.contains("Tickets module is turned off"));
}

#[tokio::test]
async fn issues_turned_off_keeps_its_data_out_of_sight_and_brings_it_back() {
    let t = boot().await;
    set(&t.buli, json!({ "issues": true })).await;
    let ticket = rpc(&t.buli, "ticket.create", json!({ "spaceId": t.space, "title": "Crash on launch" })).await["id"].as_str().unwrap().to_string();
    let sid = rpc(&t.buli, "session.create", json!({ "sectionId": t.section, "title": "Fix the crash", "ticketId": ticket, "workspace": "local" })).await["id"].as_str().unwrap().to_string();
    let linked = |snap: &Value| snap["modules"]["issues"]["tickets"][0]["sessionIds"].clone();
    assert_eq!(linked(&rpc(&t.buli, "snapshot", json!({})).await), json!([sid]));

    set(&t.buli, json!({ "issues": false })).await;
    let snap = rpc(&t.buli, "snapshot", json!({})).await;
    assert!(snap["modules"].get("issues").is_none(), "no tickets in the snapshot while the module is off");
    assert!(rpc_err(&t.buli, "ticket.create", json!({ "spaceId": t.space, "title": "Another" })).await.contains("Issues & feedback module is turned off"));
    // Sessions do not depend on it.
    rpc(&t.buli, "session.create", json!({ "sectionId": t.section, "title": "Unrelated", "workspace": "local" })).await;

    set(&t.buli, json!({ "issues": true })).await;
    let snap = rpc(&t.buli, "snapshot", json!({})).await;
    assert_eq!(snap["modules"]["issues"]["tickets"].as_array().unwrap().len(), 1);
    assert_eq!(linked(&snap), json!([sid]));
}

#[tokio::test]
async fn an_unknown_module_is_refused() {
    let t = boot().await;
    assert_eq!(rpc_err(&t.buli, "settings.set", json!({ "key": "modules", "value": { "nope": false } })).await, "Unknown module: nope");
    assert!(rpc_err(&t.buli, "settings.set", json!({ "key": "modules", "value": "off" })).await.contains("modules is an object"));
}
