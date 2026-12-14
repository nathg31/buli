use super::files::{read_file, Action, ActionsDoneFile, ActionsFile, BuildFile, FileHeader, ShipFile, StartFile, TriageFile};
use crate::Buli;
use anyhow::{bail, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

#[derive(Serialize)]
pub struct FailedAction {
    pub kind: String,
    pub target: String,
    pub note: Option<String>,
}

#[derive(Serialize)]
pub struct Ticket {
    pub folder: String,
    pub key: Option<String>,
    pub title: String,
    pub stage: Option<&'static str>,
    pub pull_request_count: usize,
    pub updated_at: Option<String>,
    pub errors: Vec<String>,
    pub start: Option<StartFile>,
    pub build: Option<BuildFile>,
    pub ship: Option<ShipFile>,
    pub triage: Option<TriageFile>,
    pub pending_actions: Vec<Action>,
    pub failed_actions: Vec<FailedAction>,
}

impl Ticket {
    pub fn summary(&self) -> Value {
        json!({
            "folder": self.folder,
            "key": self.key,
            "title": self.title,
            "stage": self.stage,
            "pull_request_count": self.pull_request_count,
            "updated_at": self.updated_at,
            "error": if self.errors.is_empty() { None } else { Some(self.errors.join("; ")) },
        })
    }
}

pub fn workspace_dir(space_folder: &Path) -> Option<PathBuf> {
    [space_folder.to_path_buf(), space_folder.join("ws")].into_iter().find(|dir| dir.join("wt.sh").is_file())
}

pub fn cook_dir(workspace: &Path, folder: &str) -> Result<PathBuf> {
    let mut parts = Path::new(folder).components();
    let (Some(Component::Normal(name)), None) = (parts.next(), parts.next()) else { bail!("{folder:?} is not a ticket folder name") };
    let dir = workspace.join(name).join(".cook");
    if !dir.is_dir() {
        bail!("{folder} has no .cook folder");
    }
    Ok(dir)
}

pub fn list_tickets(workspace: &Path) -> Result<Vec<Ticket>> {
    let mut tickets = vec![];
    for entry in std::fs::read_dir(workspace)?.flatten() {
        let ticket_folder = entry.path();
        if ticket_folder.join(".cook").is_dir() {
            tickets.push(read_ticket(&entry.file_name().to_string_lossy(), &ticket_folder.join(".cook")));
        }
    }
    tickets.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.folder.cmp(&b.folder)));
    Ok(tickets)
}

fn keep_or_report<T>(file: Option<Result<T, String>>, errors: &mut Vec<String>) -> Option<T> {
    match file {
        Some(Ok(parsed)) => Some(parsed),
        Some(Err(message)) => {
            errors.push(message);
            None
        }
        None => None,
    }
}

pub fn load_ticket(workspace: &Path, folder: &str) -> Result<Ticket> {
    Ok(read_ticket(folder, &cook_dir(workspace, folder)?))
}

fn read_ticket(folder: &str, dir: &Path) -> Ticket {
    let (start, build, ship, triage) = (read_file::<StartFile>(dir, "start.json"), read_file::<BuildFile>(dir, "build.json"), read_file::<ShipFile>(dir, "ship.json"), read_file::<TriageFile>(dir, "triage.json"));
    let stage = [("triage", triage.is_some()), ("ship", ship.is_some()), ("build", build.is_some()), ("start", start.is_some())].into_iter().find(|(_, present)| *present).map(|(name, _)| name);
    let actions = read_file::<ActionsFile>(dir, "actions.json");
    let actions_done = read_file::<ActionsDoneFile>(dir, "actions_done.json");

    let mut errors = vec![];
    let (start, build, ship, triage) = (keep_or_report(start, &mut errors), keep_or_report(build, &mut errors), keep_or_report(ship, &mut errors), keep_or_report(triage, &mut errors));
    let actions = keep_or_report(actions, &mut errors).map(|file| file.actions).unwrap_or_default();
    let done = keep_or_report(actions_done, &mut errors).map(|file| file.done).unwrap_or_default();
    let failed_actions = actions
        .iter()
        .enumerate()
        .filter(|(at, action)| !actions[at + 1..].iter().any(|later| later.target == action.target && later.kind == action.kind))
        .filter_map(|(_, action)| done.iter().find(|d| d.id == action.id && d.result == "failed").map(|d| FailedAction { kind: action.kind.clone(), target: action.target.clone(), note: d.note.clone() }))
        .collect();

    let headers: Vec<&FileHeader> = [start.as_ref().map(|f| &f.header), build.as_ref().map(|f| &f.header), ship.as_ref().map(|f| &f.header), triage.as_ref().map(|f| &f.header)].into_iter().flatten().collect();
    let pull_request_count = match (&ship, &start) {
        (Some(ship), _) => ship.pull_requests.len(),
        (None, Some(start)) => start.pull_requests.len(),
        (None, None) => 0,
    };
    Ticket {
        folder: folder.to_string(),
        key: headers.iter().find_map(|h| h.ticket.clone()),
        title: start.as_ref().map(|f| f.title.clone()).unwrap_or_else(|| folder.to_string()),
        stage,
        pull_request_count,
        updated_at: headers.iter().map(|h| h.updated_at.clone()).max(),
        errors,
        pending_actions: actions.into_iter().filter(|a| !done.iter().any(|d| d.id == a.id)).collect(),
        failed_actions,
        start,
        build,
        ship,
        triage,
    }
}

impl Buli {
    pub fn cook_sessions(&self, ticket_folder: &Path) -> Result<Vec<Value>> {
        let sessions = self.store.rows("SELECT id, title, status, cwd, worktree_path FROM sessions WHERE archived_at IS NULL", &[])?;
        Ok(sessions
            .into_iter()
            .filter(|s| ["cwd", "worktreePath"].iter().find_map(|k| s[*k].as_str()).is_some_and(|dir| Path::new(dir).starts_with(ticket_folder)))
            .map(|s| json!({ "id": s["id"], "title": s["title"], "status": s["status"] }))
            .collect())
    }
}
