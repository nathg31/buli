use super::files::BuildFile;
use crate::git::head_sha;
use crate::Buli;
use anyhow::{bail, Result};
use serde_json::{json, Map, Value};
use std::path::Path;
use std::sync::Arc;

pub async fn repo_heads(ticket_dir: &Path, build: &BuildFile) -> Value {
    let mut heads = Map::new();
    for repo in &build.repos {
        heads.insert(repo.repo.clone(), json!(head_sha(&ticket_dir.join(&repo.repo)).await));
    }
    Value::Object(heads)
}

impl Buli {
    pub async fn notify_ticket_session(self: &Arc<Self>, ticket_dir: &Path, session_id: &str, ask_for_triage: bool) -> Result<()> {
        if !self.cook_sessions(ticket_dir)?.iter().any(|s| s["id"] == session_id) {
            bail!("That session does not work in this ticket folder.");
        }
        let message = if ask_for_triage {
            format!("Triage the open review threads of the pull requests in {}/.cook/ship.json, as the let-him-cook skill says, before anything else.", ticket_dir.display())
        } else {
            format!("Pending actions are waiting in {}/.cook/actions.json. Apply them as the let-him-cook skill says, before anything else.", ticket_dir.display())
        };
        self.send_queued_message(session_id, &message).await?;
        Ok(())
    }
}
