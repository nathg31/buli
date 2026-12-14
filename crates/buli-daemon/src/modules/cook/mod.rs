pub mod files;
pub mod pull_requests;
pub mod self_review;
pub mod threads;
pub mod tickets;
pub mod watch;

use crate::api::need;
use crate::modules::{no_session_hook, no_snapshot, Module, RpcFuture};
use crate::util::str_of;
use crate::{Buli, Core};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::PathBuf;

pub static MODULE: Module = Module {
    id: "cook",
    name: "Tickets",
    default_on: true,
    methods: &["cook.tickets", "cook.ticket", "cook.addAction", "cook.watch", "cook.unwatch", "cook.notifySession", "cook.pullRequests", "cook.threads"],
    rpc,
    snapshot: no_snapshot,
    before_session_create: no_session_hook,
    on_session_created: no_session_hook,
    on_disable,
};

fn rpc<'a>(buli: &'a Core, method: &'a str, p: &'a Value) -> RpcFuture<'a> {
    Box::pin(dispatch(buli, method, p))
}

fn on_disable(_: &Buli) {
    watch::unwatch_all();
}

fn workspace_of_space(buli: &Buli, p: &Value) -> Result<Option<PathBuf>> {
    let space = buli.space(need(p, "spaceId")?)?;
    Ok(str_of(&space, "repoPath").and_then(|folder| tickets::workspace_dir(&PathBuf::from(folder))))
}

fn need_workspace(buli: &Buli, p: &Value) -> Result<PathBuf> {
    match workspace_of_space(buli, p)? {
        Some(workspace) => Ok(workspace),
        None => bail!("This space has no ticket folders. Open a space on the folder that holds wt.sh."),
    }
}

async fn dispatch(buli: &Core, method: &str, p: &Value) -> Result<Value> {
    Ok(match method {
        "cook.tickets" => {
            let Some(workspace) = workspace_of_space(buli, p)? else { return Ok(json!([])) };
            json!(tickets::list_tickets(&workspace)?.iter().map(|t| t.summary()).collect::<Vec<_>>())
        }
        "cook.watch" => {
            if let Some(workspace) = workspace_of_space(buli, p)? {
                watch::watch(buli, need(p, "spaceId")?, &workspace)?;
            }
            json!({})
        }
        "cook.unwatch" => {
            watch::unwatch(need(p, "spaceId")?);
            json!({})
        }
        "cook.ticket" => {
            let workspace = need_workspace(buli, p)?;
            let ticket = tickets::load_ticket(&workspace, need(p, "folder")?)?;
            let mut detail = json!(ticket);
            let ticket_dir = workspace.join(&ticket.folder);
            detail["sessions"] = json!(buli.cook_sessions(&ticket_dir)?);
            detail["repo_heads"] = match &ticket.build {
                Some(build) => self_review::repo_heads(&ticket_dir, build).await,
                None => json!({}),
            };
            detail
        }
        "cook.addAction" => {
            let workspace = need_workspace(buli, p)?;
            let cook_dir = tickets::cook_dir(&workspace, need(p, "folder")?)?;
            json!(files::add_action(&cook_dir, need(p, "kind")?, need(p, "target")?, &p["value"])?)
        }
        "cook.notifySession" => {
            let workspace = need_workspace(buli, p)?;
            let folder = need(p, "folder")?;
            tickets::cook_dir(&workspace, folder)?;
            buli.notify_ticket_session(&workspace.join(folder), need(p, "sessionId")?, p["ask"] == "triage").await?;
            json!({})
        }
        "cook.pullRequests" => {
            let workspace = need_workspace(buli, p)?;
            let ticket = tickets::load_ticket(&workspace, need(p, "folder")?)?;
            let Some(ship) = &ticket.ship else { return Ok(json!([])) };
            json!(pull_requests::live_pull_requests(&workspace.join(&ticket.folder), ship, p["refresh"].as_bool().unwrap_or(false)).await)
        }
        "cook.threads" => {
            let workspace = need_workspace(buli, p)?;
            let ticket = tickets::load_ticket(&workspace, need(p, "folder")?)?;
            json!(threads::open_threads(&workspace.join(&ticket.folder), &ticket, p["refresh"].as_bool().unwrap_or(false)).await)
        }
        other => bail!("Unknown method: {other}"),
    })
}
