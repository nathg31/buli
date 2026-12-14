use buli_daemon::{api::dispatch, Buli, Config, Core};
use serde_json::{json, Value};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SPRING_XML: &str = include_str!("fixtures/run-configurations/cts.Application.xml");

struct T {
    buli: Core,
    space: String,
    root: PathBuf,
    _dir: tempfile::TempDir,
}

async fn rpc(buli: &Core, method: &str, params: Value) -> Value {
    dispatch(buli, method, &params).await.unwrap_or_else(|e| panic!("{method} failed: {e}"))
}

async fn rpc_err(buli: &Core, method: &str, params: Value) -> String {
    dispatch(buli, method, &params).await.err().map(|e| e.to_string()).unwrap_or_else(|| panic!("{method} should have failed"))
}

async fn boot_in(ticket_folder_inside_space: &str) -> T {
    let dir = tempfile::tempdir().unwrap();
    let buli = Buli::open(&dir.path().join("data"), Config { token: "test-token".into(), claude_bin: Some("/usr/bin/true".into()), idle_secs: 900 }).unwrap();
    rpc(&buli, "settings.set", json!({ "key": "modules", "value": { "services": true } })).await;
    let space_folder = dir.path().canonicalize().unwrap().join("space");
    let root = if ticket_folder_inside_space.is_empty() { space_folder.clone() } else { space_folder.join(ticket_folder_inside_space) };
    std::fs::create_dir_all(root.join(".wt")).unwrap();
    std::fs::write(root.join(".wt/slots.json"), "{}").unwrap();
    let project = rpc(&buli, "project.create", json!({ "name": "Volubile" })).await["id"].as_str().unwrap().to_string();
    let space = rpc(&buli, "space.create", json!({ "projectId": project, "name": "Tickets", "kind": "general", "repoPath": space_folder })).await["id"].as_str().unwrap().to_string();
    T { buli, space, root, _dir: dir }
}

async fn boot() -> T {
    boot_in("ws").await
}

fn write_ticket(root: &Path, name: &str, slot: u32, run_configurations: &[(&str, String)]) -> PathBuf {
    let folder = root.join(name);
    std::fs::create_dir_all(folder.join(".idea/runConfigurations")).unwrap();
    std::fs::write(folder.join(".slot.env"), format!("SLOT={slot}\nREDIS_DB={}\nCTS_URL=http://localhost:{}\n", 1 + slot, 5002 + 1000 * slot)).unwrap();
    for (file, xml) in run_configurations {
        std::fs::write(folder.join(".idea/runConfigurations").join(file), xml).unwrap();
    }
    folder
}

fn spring_on_port(port: u16) -> String {
    SPRING_XML.replace("<method v=\"2\">", &format!("<envs><env name=\"SERVER_PORT\" value=\"{port}\" /></envs>\n    <method v=\"2\">"))
}

const FAKE_PYTHON: &str = "#!/bin/sh\ntrap '' HUP\necho \"started $* on $SERVER_PORT\"\nsleep 300 &\necho $! > \"$PWD/sleep.pid\"\nwait\n";

fn python_xml(name: &str, port: u16, working_dir: &str) -> String {
    format!(
        r#"<component name="ProjectRunConfigurationManager">
  <configuration default="false" name="{name}" type="PythonConfigurationType" factoryName="Python">
    <option name="WORKING_DIRECTORY" value="{working_dir}" />
    <option name="SCRIPT_NAME" value="apps.server" />
    <option name="PARAMETERS" value="--fast" />
    <option name="MODULE_MODE" value="true" />
    <envs>
      <env name="SERVER_PORT" value="{port}" />
    </envs>
    <method v="2" />
  </configuration>
</component>
"#
    )
}

fn write_fake_python(app_folder: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(app_folder.join(".venv/bin")).unwrap();
    let python = app_folder.join(".venv/bin/python");
    std::fs::write(&python, FAKE_PYTHON).unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

async fn service(t: &T, ticket: &str, name: &str) -> Value {
    let listed = rpc(&t.buli, "services.list", json!({ "spaceId": t.space })).await;
    let ticket = listed["tickets"].as_array().unwrap().iter().find(|x| x["name"] == ticket).unwrap_or_else(|| panic!("no ticket {ticket} in {listed}")).clone();
    ticket["services"].as_array().unwrap().iter().find(|x| x["name"] == name).unwrap_or_else(|| panic!("no service {name} in {ticket}")).clone()
}

async fn wait_until<F: Fn() -> bool>(what: &str, done: F) {
    let until = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

fn is_alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

async fn output_of(buli: &Core, env_id: &str) -> String {
    buli.env_output(env_id, 0).unwrap()["chunks"].as_array().unwrap().iter().filter_map(|c| c["data"].as_str()).collect()
}

#[tokio::test]
async fn lists_each_ticket_with_its_slot_redis_db_and_services() {
    let t = boot().await;
    let (cts_port, aihub_port) = (free_port(), free_port());
    write_ticket(&t.root, "VOL-4218", 3, &[("cts.Application.xml", spring_on_port(cts_port))]);
    write_ticket(&t.root, "VOL-4000", 1, &[("aihub.server.xml", python_xml("aihub", aihub_port, "$PROJECT_DIR$/aihub")), ("cts.Application.xml", SPRING_XML.to_string())]);
    std::fs::create_dir_all(t.root.join("main")).unwrap();
    std::fs::create_dir_all(t.root.join("reviews")).unwrap();

    let listed = rpc(&t.buli, "services.list", json!({ "spaceId": t.space })).await;
    let tickets = listed["tickets"].as_array().unwrap();
    assert_eq!(tickets.iter().map(|x| x["name"].as_str().unwrap()).collect::<Vec<_>>(), ["VOL-4000", "VOL-4218"]);
    assert_eq!((tickets[1]["slot"].clone(), tickets[1]["redisDb"].clone()), (json!(3), json!(4)));
    assert_eq!(tickets[1]["folder"], t.root.join("VOL-4218").to_string_lossy().as_ref());
    assert_eq!(tickets[1]["services"], json!([{ "name": "cts", "port": cts_port, "command": "./mvnw spring-boot:run -Dspring-boot.run.profiles=development", "state": "stopped", "envId": null }]));
    assert_eq!(tickets[0]["services"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect::<Vec<_>>(), ["aihub", "cts"]);
    assert_eq!(tickets[0]["services"][1]["port"], Value::Null);
}

#[tokio::test]
async fn the_space_folder_can_be_the_ticket_root_itself() {
    let t = boot_in("").await;
    write_ticket(&t.root, "VOL-1", 2, &[]);
    let listed = rpc(&t.buli, "services.list", json!({ "spaceId": t.space })).await;
    assert_eq!(listed["tickets"][0]["name"], "VOL-1");
    assert_eq!(listed["tickets"][0]["services"], json!([]));
}

#[tokio::test]
async fn a_folder_without_wt_slots_has_no_tickets() {
    let t = boot().await;
    std::fs::remove_file(t.root.join(".wt/slots.json")).unwrap();
    write_ticket(&t.root, "VOL-1", 2, &[]);
    assert_eq!(rpc(&t.buli, "services.list", json!({ "spaceId": t.space })).await, json!({ "tickets": [] }));
}

#[tokio::test]
async fn a_space_without_a_folder_says_so() {
    let t = boot().await;
    let project = rpc(&t.buli, "project.create", json!({ "name": "Other" })).await["id"].as_str().unwrap().to_string();
    let space = rpc(&t.buli, "space.create", json!({ "projectId": project, "name": "Loose", "kind": "general" })).await["id"].as_str().unwrap().to_string();
    assert!(rpc_err(&t.buli, "services.list", json!({ "spaceId": space })).await.contains("has no folder"));
}

#[tokio::test]
async fn a_service_listening_outside_buli_is_listed_as_listening_and_cannot_be_started() {
    let t = boot().await;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let busy_port = listener.local_addr().unwrap().port();
    write_ticket(&t.root, "VOL-1", 1, &[("cts.Application.xml", spring_on_port(busy_port))]);

    assert_eq!(service(&t, "VOL-1", "cts").await["state"], "listening");
    let refused = rpc_err(&t.buli, "services.start", json!({ "spaceId": t.space, "ticket": "VOL-1", "service": "cts" })).await;
    assert!(refused.contains(&format!("Port {busy_port} is already in use")), "{refused}");
    assert_eq!(rpc(&t.buli, "snapshot", json!({})).await["envs"], json!([]));

    drop(listener);
    assert_eq!(service(&t, "VOL-1", "cts").await["state"], "stopped");
}

#[tokio::test]
async fn start_runs_the_command_in_the_service_folder_and_stop_ends_the_whole_process_tree() {
    let t = boot().await;
    let port = free_port();
    let ticket = write_ticket(&t.root, "VOL-1", 1, &[("api.xml", python_xml("api", port, "$PROJECT_DIR$/api"))]);
    write_fake_python(&ticket.join("api"));

    let started = rpc(&t.buli, "services.start", json!({ "spaceId": t.space, "ticket": "VOL-1", "service": "api" })).await;
    let env_id = started["envId"].as_str().unwrap().to_string();
    let snapshot = rpc(&t.buli, "snapshot", json!({})).await;
    let env = &snapshot["envs"][0];
    assert_eq!(env["id"], env_id.as_str());
    assert_eq!((env["kind"].clone(), env["resource"].clone(), env["label"].clone()), (json!("run"), json!(format!("port:{port}")), json!("VOL-1 · api")));
    assert_eq!(env["cwd"], ticket.join("api").to_string_lossy().as_ref());
    assert_eq!(env["spaceId"], t.space.as_str());

    wait_until("the service output", || std::fs::read_to_string(ticket.join("api/sleep.pid")).is_ok()).await;
    assert_eq!(output_of(&t.buli, &env_id).await.trim(), format!("started -m apps.server --fast on {port}"));
    let sleep_pid: i32 = std::fs::read_to_string(ticket.join("api/sleep.pid")).unwrap().trim().parse().unwrap();
    assert!(is_alive(sleep_pid));
    let running = service(&t, "VOL-1", "api").await;
    assert_eq!((running["state"].clone(), running["envId"].clone()), (json!("started"), json!(env_id)));

    let twice = rpc_err(&t.buli, "services.start", json!({ "spaceId": t.space, "ticket": "VOL-1", "service": "api" })).await;
    assert!(twice.contains("already started from Buli"), "{twice}");

    rpc(&t.buli, "services.stop", json!({ "spaceId": t.space, "ticket": "VOL-1", "service": "api" })).await;
    wait_until("the child process to end", || !is_alive(sleep_pid)).await;
    let stopped = service(&t, "VOL-1", "api").await;
    assert_eq!((stopped["state"].clone(), stopped["envId"].clone()), (json!("stopped"), json!(env_id)));
    assert_eq!(rpc(&t.buli, "snapshot", json!({})).await["envs"], json!([]));

    let again = rpc_err(&t.buli, "services.stop", json!({ "spaceId": t.space, "ticket": "VOL-1", "service": "api" })).await;
    assert!(again.contains("was not started from Buli"), "{again}");
    rpc(&t.buli, "services.start", json!({ "spaceId": t.space, "ticket": "VOL-1", "service": "api" })).await;
    rpc(&t.buli, "services.stop", json!({ "spaceId": t.space, "ticket": "VOL-1", "service": "api" })).await;
}

#[tokio::test]
async fn stopping_an_environment_kills_a_process_that_ignores_hangup_and_terminate() {
    let t = boot().await;
    let pid_file = t.root.join("grandchild.pid");
    let command = format!("sh -c 'trap \"\" HUP TERM; sleep 300 & echo $! > {}; wait' & wait", pid_file.display());
    let started = t.buli.env_start(&json!({ "cwd": t.root, "command": command })).unwrap();
    wait_until("the grandchild to start", || std::fs::read_to_string(&pid_file).is_ok_and(|text| text.ends_with('\n'))).await;
    let sleep_pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    assert!(is_alive(sleep_pid));

    t.buli.env_stop(started["id"].as_str().unwrap()).unwrap();
    wait_until("the grandchild to end", || !is_alive(sleep_pid)).await;
}

#[tokio::test]
async fn stopping_an_environment_lets_a_process_shut_down_when_it_is_asked_to_terminate() {
    let t = boot().await;
    let goodbye_file = t.root.join("goodbye");
    let ready_file = t.root.join("ready");
    let command = format!("sh -c 'trap \"echo bye > {}; exit 0\" TERM; touch {}; sleep 300 & wait' & wait", goodbye_file.display(), ready_file.display());
    let started = t.buli.env_start(&json!({ "cwd": t.root, "command": command })).unwrap();
    wait_until("the process to be ready", || ready_file.exists()).await;

    t.buli.env_stop(started["id"].as_str().unwrap()).unwrap();
    wait_until("the process to say goodbye", || goodbye_file.exists()).await;
}

#[tokio::test]
async fn a_server_listening_only_on_ipv6_localhost_counts_as_listening() {
    let listener = TcpListener::bind("[::1]:0").unwrap();
    assert!(buli_daemon::run::port_listens(listener.local_addr().unwrap().port()).await);
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    assert!(!buli_daemon::run::port_listens(port).await);
}

#[tokio::test]
async fn two_starts_at_once_give_one_environment_and_one_refusal() {
    let t = boot().await;
    let ticket = write_ticket(&t.root, "VOL-1", 1, &[("api.xml", python_xml("api", free_port(), "$PROJECT_DIR$/api"))]);
    write_fake_python(&ticket.join("api"));
    let params = json!({ "spaceId": t.space, "ticket": "VOL-1", "service": "api" });

    let (first, second) = tokio::join!(dispatch(&t.buli, "services.start", &params), dispatch(&t.buli, "services.start", &params));
    assert_eq!([first.is_ok(), second.is_ok()].iter().filter(|ok| **ok).count(), 1, "{first:?} {second:?}");
    let refusal = first.err().or(second.err()).unwrap().to_string();
    assert!(refusal.contains("already being started") || refusal.contains("already started"), "{refusal}");
    assert_eq!(rpc(&t.buli, "snapshot", json!({})).await["envs"].as_array().unwrap().len(), 1);
    rpc(&t.buli, "services.stop", params).await;
}

#[tokio::test]
async fn a_running_environment_is_the_service_even_when_a_newer_one_has_exited() {
    let t = boot().await;
    let port = free_port();
    let ticket = write_ticket(&t.root, "VOL-1", 1, &[("api.xml", python_xml("api", port, "$PROJECT_DIR$/api"))]);
    write_fake_python(&ticket.join("api"));
    let started = rpc(&t.buli, "services.start", json!({ "spaceId": t.space, "ticket": "VOL-1", "service": "api" })).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    let failed = t.buli.env_start(&json!({ "cwd": ticket.join("api"), "command": "true", "kind": "run", "resource": format!("port:{port}") })).unwrap();
    wait_until("the second environment to exit", || t.buli.env_output(failed["id"].as_str().unwrap(), 0).unwrap()["env"]["status"] == "exited").await;

    let listed = service(&t, "VOL-1", "api").await;
    assert_eq!((listed["state"].clone(), listed["envId"].clone()), (json!("started"), started["envId"].clone()));
    rpc(&t.buli, "services.stop", json!({ "spaceId": t.space, "ticket": "VOL-1", "service": "api" })).await;
}

#[tokio::test]
async fn a_working_dir_outside_the_space_folder_is_not_started() {
    let t = boot().await;
    let outside = t.root.parent().unwrap().parent().unwrap().join("outside");
    write_fake_python(&outside);
    write_ticket(&t.root, "VOL-1", 1, &[("api.xml", python_xml("api", free_port(), "$PROJECT_DIR$/../../../outside"))]);
    let refused = rpc_err(&t.buli, "services.start", json!({ "spaceId": t.space, "ticket": "VOL-1", "service": "api" })).await;
    assert!(refused.contains("outside the space folder"), "{refused}");
    assert_eq!(rpc(&t.buli, "snapshot", json!({})).await["envs"], json!([]));
}

#[tokio::test]
async fn a_missing_working_dir_is_not_started() {
    let t = boot().await;
    write_ticket(&t.root, "VOL-1", 1, &[("api.xml", python_xml("api", free_port(), "$PROJECT_DIR$/api"))]);
    let refused = rpc_err(&t.buli, "services.start", json!({ "spaceId": t.space, "ticket": "VOL-1", "service": "api" })).await;
    assert!(refused.contains("Folder not found"), "{refused}");
}

#[tokio::test]
async fn an_unknown_configuration_type_is_listed_but_not_started() {
    let t = boot().await;
    write_ticket(&t.root, "VOL-1", 1, &[("jar.xml", SPRING_XML.replace("SpringBootApplicationConfigurationType", "JarApplication"))]);
    let listed = service(&t, "VOL-1", "cts").await;
    assert_eq!((listed["command"].clone(), listed["state"].clone()), (Value::Null, json!("stopped")));
    let refused = rpc_err(&t.buli, "services.start", json!({ "spaceId": t.space, "ticket": "VOL-1", "service": "cts" })).await;
    assert!(refused.contains("cannot be started from Buli"), "{refused}");
}

#[tokio::test]
async fn only_tickets_and_services_of_the_space_can_be_named() {
    let t = boot().await;
    write_ticket(&t.root, "VOL-1", 1, &[("cts.Application.xml", SPRING_XML.to_string())]);
    std::fs::create_dir_all(t.root.parent().unwrap().join("elsewhere")).unwrap();
    let unknown_ticket = rpc_err(&t.buli, "services.start", json!({ "spaceId": t.space, "ticket": "../elsewhere", "service": "cts" })).await;
    assert!(unknown_ticket.contains("is not a ticket folder with a slot"), "{unknown_ticket}");
    let unknown_service = rpc_err(&t.buli, "services.stop", json!({ "spaceId": t.space, "ticket": "VOL-1", "service": "nope" })).await;
    assert!(unknown_service.contains("has no run configuration named nope"), "{unknown_service}");
}

#[tokio::test]
async fn the_module_is_off_until_the_user_turns_it_on() {
    let t = boot().await;
    rpc(&t.buli, "settings.set", json!({ "key": "modules", "value": { "services": false } })).await;
    assert!(rpc_err(&t.buli, "services.list", json!({ "spaceId": t.space })).await.contains("Services module is turned off"));
}

#[tokio::test]
async fn turning_the_module_off_stops_every_started_service_and_leaves_session_runs_alone() {
    let t = boot().await;
    let first_port = free_port();
    let second_port = free_port();
    let ticket = write_ticket(&t.root, "VOL-1", 1, &[("api.xml", python_xml("api", first_port, "$PROJECT_DIR$/api")), ("worker.xml", python_xml("worker", second_port, "$PROJECT_DIR$/worker"))]);
    write_fake_python(&ticket.join("api"));
    write_fake_python(&ticket.join("worker"));
    for name in ["api", "worker"] {
        rpc(&t.buli, "services.start", json!({ "spaceId": t.space, "ticket": "VOL-1", "service": name })).await;
    }
    let snapshot = rpc(&t.buli, "snapshot", json!({})).await;
    let section = snapshot["sections"].as_array().unwrap().iter().find(|s| s["familyId"] == t.space.as_str()).unwrap()["id"].as_str().unwrap().to_string();
    let session = rpc(&t.buli, "session.create", json!({ "sectionId": section, "title": "Run" })).await["id"].as_str().unwrap().to_string();
    let session_run = t.buli.env_start(&json!({ "cwd": t.root, "command": "sleep 300", "sessionId": session, "spaceId": t.space })).unwrap();
    wait_until("both services to write their pid", || ["api", "worker"].iter().all(|name| ticket.join(name).join("sleep.pid").exists())).await;
    let service_pids: Vec<i32> = ["api", "worker"].iter().map(|name| std::fs::read_to_string(ticket.join(name).join("sleep.pid")).unwrap().trim().parse().unwrap()).collect();

    rpc(&t.buli, "settings.set", json!({ "key": "modules", "value": { "services": false } })).await;

    wait_until("both services to end", || service_pids.iter().all(|pid| !is_alive(*pid))).await;
    let running_envs_after_disable = rpc(&t.buli, "snapshot", json!({})).await["envs"].clone();
    assert_eq!(running_envs_after_disable.as_array().unwrap().iter().map(|e| e["id"].clone()).collect::<Vec<_>>(), vec![session_run["id"].clone()]);
    t.buli.env_stop(session_run["id"].as_str().unwrap()).unwrap();
}
