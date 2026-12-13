use crate::util::new_uuid;
use anyhow::{bail, Result};
use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

const SUPPORTED_VERSION: i64 = 1;
const ACTION_KINDS: [&str; 4] = ["set_verdict", "edit_reply", "fix_finding", "rerun_self_review"];
const VERDICTS: [&str; 3] = ["take", "not_taken", "later"];
static ACTIONS_WRITE: Mutex<()> = Mutex::new(());

#[derive(Debug, Deserialize, Serialize)]
pub struct FileHeader {
    pub version: i64,
    pub ticket: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct StartPullRequest {
    pub repo: String,
    pub branch: String,
    pub base: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct StartFile {
    #[serde(flatten)]
    pub header: FileHeader,
    pub title: String,
    pub goal: String,
    pub done_criteria: Vec<String>,
    pub pull_requests: Vec<StartPullRequest>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Finding {
    pub id: String,
    pub severity: String,
    pub location: String,
    pub text: String,
    pub status: String,
    pub fix_sha: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct BuildRepo {
    pub repo: String,
    pub reviewed_sha: String,
    pub production_lines: u64,
    pub reviewers: Vec<String>,
    pub findings: Vec<Finding>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct BuildFile {
    #[serde(flatten)]
    pub header: FileHeader,
    pub repos: Vec<BuildRepo>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct CloseChecklist {
    pub merged: bool,
    pub local_branch_deleted: bool,
    pub remote_refs_pruned: bool,
    pub stashes_dropped: bool,
    pub scratch_files_removed: bool,
    pub claude_context_committed: bool,
    pub no_stacked_pr_left: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ShipPullRequest {
    pub repo: String,
    pub number: u64,
    pub url: String,
    pub coderabbit_round: u8,
    pub proposed_reviewers: Vec<String>,
    pub reviewers_requested: bool,
    pub close_checklist: CloseChecklist,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ShipFile {
    #[serde(flatten)]
    pub header: FileHeader,
    pub pull_requests: Vec<ShipPullRequest>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Thread {
    pub id: String,
    pub path: String,
    pub line: Option<i64>,
    pub author: String,
    pub severity: Option<String>,
    pub verdict: String,
    pub reason: String,
    pub fix_sha: Option<String>,
    pub reply: Option<String>,
    pub reply_posted: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct TriagePullRequest {
    pub repo: String,
    pub number: u64,
    pub threads: Vec<Thread>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct TriageFile {
    #[serde(flatten)]
    pub header: FileHeader,
    pub pull_requests: Vec<TriagePullRequest>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Action {
    pub id: String,
    pub kind: String,
    pub target: String,
    pub value: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ActionsFile {
    pub version: i64,
    pub actions: Vec<Action>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct DoneAction {
    pub id: String,
    pub done_at: String,
    pub result: String,
    pub note: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ActionsDoneFile {
    #[serde(flatten)]
    pub header: FileHeader,
    pub done: Vec<DoneAction>,
}

pub fn read_file<T: DeserializeOwned>(cook_dir: &Path, name: &str) -> Option<Result<T, String>> {
    let text = match std::fs::read_to_string(cook_dir.join(name)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => return Some(Err(format!("{name}: {e}"))),
    };
    Some(parse(name, &text))
}

fn parse<T: DeserializeOwned>(name: &str, text: &str) -> Result<T, String> {
    let raw: Value = serde_json::from_str(text).map_err(|e| format!("{name}: {e}"))?;
    if raw["version"] != SUPPORTED_VERSION {
        return Err(format!("{name}: version {} is not supported, this Buli reads version {SUPPORTED_VERSION}", raw["version"]));
    }
    serde_json::from_value(raw).map_err(|e| format!("{name}: {e}"))
}

fn checked_value(kind: &str, value: &Value) -> Result<Option<String>> {
    match (kind, value) {
        ("set_verdict", Value::String(verdict)) if VERDICTS.contains(&verdict.as_str()) => Ok(Some(verdict.clone())),
        ("set_verdict", _) => bail!("set_verdict needs a value of {}.", VERDICTS.join(", ")),
        ("edit_reply", Value::String(reply)) => Ok(Some(reply.clone())),
        ("edit_reply", _) => bail!("edit_reply needs the new reply text as its value."),
        ("fix_finding", Value::Null) => Ok(None),
        ("fix_finding", Value::String(hint)) => Ok(Some(hint.clone())),
        ("fix_finding", _) => bail!("fix_finding takes no value, or a hint as text."),
        ("rerun_self_review", Value::Null) => Ok(None),
        _ => bail!("{kind} takes no value."),
    }
}

pub fn add_action(cook_dir: &Path, kind: &str, target: &str, value: &Value) -> Result<Action> {
    if !ACTION_KINDS.contains(&kind) {
        bail!("Unknown action kind: {kind}. Use one of {}.", ACTION_KINDS.join(", "));
    }
    let value = checked_value(kind, value)?;
    let _one_writer = ACTIONS_WRITE.lock();
    let mut file = match read_file::<ActionsFile>(cook_dir, "actions.json") {
        Some(Ok(file)) => file,
        Some(Err(e)) => bail!("{e}. Fix or delete the file, then try again."),
        None => ActionsFile { version: SUPPORTED_VERSION, actions: vec![] },
    };
    let action = Action { id: new_uuid(), kind: kind.into(), target: target.into(), value, created_at: chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string() };
    file.actions.push(action.clone());
    let temp_file = cook_dir.join(format!(".tmp-{}", new_uuid()));
    std::fs::write(&temp_file, serde_json::to_string_pretty(&file)?)?;
    std::fs::rename(&temp_file, cook_dir.join("actions.json"))?;
    Ok(action)
}
