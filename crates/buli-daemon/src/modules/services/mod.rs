mod run_config;
mod tickets;

use crate::api::need;
use crate::domain::folder_inside;
use crate::modules::{no_session_hook, no_snapshot, Module, RpcFuture};
use crate::run::port_listens;
use crate::{Buli, Core};
use anyhow::{anyhow, bail, Result};
use run_config::RunConfig;
use serde_json::{json, Value};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use tickets::{services_of, ticket_root, tickets_in, Ticket};

static STARTS_IN_PROGRESS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

struct StartInProgress(String);

impl StartInProgress {
    fn begin(key: String) -> Result<Self> {
        if STARTS_IN_PROGRESS.lock().insert(key.clone()) {
            Ok(Self(key))
        } else {
            bail!("This service is already being started")
        }
    }
}

impl Drop for StartInProgress {
    fn drop(&mut self) {
        STARTS_IN_PROGRESS.lock().remove(&self.0);
    }
}

pub static MODULE: Module = Module {
    id: "services",
    name: "Services",
    default_on: false,
    methods: &["services.list", "services.start", "services.stop"],
    rpc,
    snapshot: no_snapshot,
    before_session_create: no_session_hook,
    on_session_created: no_session_hook,
    on_disable: stop_started_services,
};

fn stop_started_services(buli: &Buli) {
    let running_services = match buli.store.rows("SELECT id FROM environments WHERE kind = 'run' AND session_id IS NULL AND status = 'running'", &[]) {
        Ok(rows) => rows,
        Err(e) => return eprintln!("[buli-daemon] could not list the started services to stop: {e}"),
    };
    for service_env in running_services {
        let id = service_env["id"].as_str().unwrap();
        if let Err(e) = buli.env_stop(id) {
            eprintln!("[buli-daemon] could not stop service {id}: {e}");
        }
    }
}

fn rpc<'a>(buli: &'a Core, method: &'a str, p: &'a Value) -> RpcFuture<'a> {
    Box::pin(dispatch(buli, method, p))
}

async fn dispatch(buli: &Core, method: &str, p: &Value) -> Result<Value> {
    let space = buli.space(need(p, "spaceId")?)?;
    let repo_path = space["repoPath"].as_str().ok_or_else(|| anyhow!("This space has no folder. Give it the folder that holds your ticket folders."))?;
    let space_folder = PathBuf::from(repo_path).canonicalize().map_err(|_| anyhow!("Folder not found: {repo_path}"))?;
    match method {
        "services.list" => list(buli, &space_folder).await,
        "services.start" => start(buli, p, &space_folder).await,
        "services.stop" => stop(buli, p, &space_folder),
        other => bail!("Unknown method: {other}"),
    }
}

fn resource_of(ticket: &Ticket, service: &RunConfig) -> String {
    match service.port {
        Some(port) => format!("port:{port}"),
        None => format!("service:{}/{}", ticket.name, service.name),
    }
}

fn latest_env(buli: &Buli, ticket: &Ticket, service: &RunConfig) -> Result<Option<Value>> {
    buli.store.row(
        "SELECT id, status FROM environments WHERE kind = 'run' AND resource = ? AND cwd = ? ORDER BY status = 'running' DESC, started_at DESC LIMIT 1",
        &[json!(resource_of(ticket, service)), json!(service.working_dir)],
    )
}

async fn service_json(buli: &Buli, ticket: &Ticket, service: &RunConfig) -> Result<Value> {
    let env = latest_env(buli, ticket, service)?;
    let started = env.as_ref().is_some_and(|e| e["status"] == "running");
    let listening = match service.port {
        Some(port) => port_listens(port).await,
        None => false,
    };
    Ok(json!({
        "name": service.name,
        "port": service.port,
        "command": service.command,
        "state": if started { "started" } else if listening { "listening" } else { "stopped" },
        "envId": env.map(|e| e["id"].clone()),
    }))
}

async fn list(buli: &Buli, space_folder: &Path) -> Result<Value> {
    let Some(root) = ticket_root(space_folder) else { return Ok(json!({ "tickets": [] })) };
    let mut tickets = Vec::new();
    for ticket in tickets_in(&root) {
        let mut services = Vec::new();
        for service in services_of(&ticket) {
            services.push(service_json(buli, &ticket, &service).await?);
        }
        tickets.push(json!({ "name": ticket.name, "folder": ticket.folder, "slot": ticket.slot, "redisDb": ticket.redis_db, "services": services }));
    }
    Ok(json!({ "tickets": tickets }))
}

fn find_service(p: &Value, space_folder: &Path) -> Result<(Ticket, RunConfig)> {
    let (ticket_name, service_name) = (need(p, "ticket")?, need(p, "service")?);
    let root = ticket_root(space_folder).ok_or_else(|| anyhow!("No ticket folders in this space: it has no .wt/slots.json"))?;
    let ticket = tickets_in(&root).into_iter().find(|t| t.name == ticket_name).ok_or_else(|| anyhow!("{ticket_name} is not a ticket folder with a slot"))?;
    let service = services_of(&ticket).into_iter().find(|s| s.name == service_name).ok_or_else(|| anyhow!("{ticket_name} has no run configuration named {service_name}"))?;
    Ok((ticket, service))
}

async fn start(buli: &Core, p: &Value, space_folder: &Path) -> Result<Value> {
    let (ticket, service) = find_service(p, space_folder)?;
    let _start = StartInProgress::begin(format!("{}\n{}", resource_of(&ticket, &service), service.working_dir))?;
    let Some(command) = &service.command else { bail!("{} cannot be started from Buli: its run configuration type is not supported. Start it from IntelliJ.", service.name) };
    if latest_env(buli, &ticket, &service)?.is_some_and(|e| e["status"] == "running") {
        bail!("{} of {} is already started from Buli", service.name, ticket.name);
    }
    if let Some(port) = service.port {
        if port_listens(port).await {
            bail!("Port {port} is already in use, so {} of {} was not started. Stop what listens on it first.", service.name, ticket.name);
        }
    }
    folder_inside(space_folder, &service.working_dir)?;
    let started = buli.env_start(&json!({
        "cwd": service.working_dir,
        "command": command,
        "env": service.env,
        "kind": "run",
        "resource": resource_of(&ticket, &service),
        "label": format!("{} · {}", ticket.name, service.name),
        "spaceId": need(p, "spaceId")?,
    }))?;
    Ok(json!({ "envId": started["id"] }))
}

fn stop(buli: &Core, p: &Value, space_folder: &Path) -> Result<Value> {
    let (ticket, service) = find_service(p, space_folder)?;
    let env = latest_env(buli, &ticket, &service)?.filter(|e| e["status"] == "running");
    let Some(env) = env else { bail!("{} of {} was not started from Buli, so Buli cannot stop it", service.name, ticket.name) };
    buli.env_stop(env["id"].as_str().unwrap_or_default())?;
    Ok(json!({}))
}
