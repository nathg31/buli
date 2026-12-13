//! The chat next to the code.

use crate::domain::SESSION_COLS;
use crate::util::{new_id, new_uuid, now_ms, str_of};
use crate::{git, Buli};
use anyhow::{anyhow, Result};
use serde_json::{json, Value};

impl Buli {
    /// A chat opened from the IDE, about the code it shows: no phases, kept out of the sidebar and
    /// the inbox, and run in the checkout the IDE has open (the main one when that is a branch
    /// with no folder). It borrows the space's first section.
    pub(super) async fn ide_chat_create(&self, p: &Value) -> Result<Value> {
        let space_id = str_of(p, "spaceId").ok_or_else(|| anyhow!("spaceId required"))?;
        let co = self.resolve_checkout(space_id, str_of(p, "checkoutId").unwrap_or("main")).await?;
        let dir = co.dir.clone().unwrap_or_else(|| co.repo.clone());
        let section = self
            .store
            .row("SELECT id FROM sections WHERE space_id = ? ORDER BY position, created_at LIMIT 1", &[json!(space_id)])?
            .ok_or_else(|| anyhow!("This space has no section"))?;
        let id = new_id("ses");
        let now = now_ms();
        self.store.exec(
            "INSERT INTO sessions (id, section_id, title, status, branch, provider_session_id, model, effort, fast, permission_mode, provisional, surface, cwd, created_at, updated_at) \
             VALUES (?, ?, 'New chat', 'idle', ?, ?, ?, ?, ?, ?, 1, 'ide', ?, ?, ?)",
            &[
                json!(id),
                section["id"].clone(),
                json!(if co.dir.is_some() { co.branch.clone() } else { git::current_branch(&co.repo).await.unwrap_or_default() }),
                json!(new_uuid()),
                json!(str_of(p, "model").map(String::from).unwrap_or_else(|| self.default_model())),
                json!(str_of(p, "effort").unwrap_or("medium")),
                json!(p["fast"].as_bool().unwrap_or(false)),
                json!(self.checked_mode(str_of(p, "permissionMode"))?.unwrap_or_else(|| self.default_permission_mode())),
                json!(dir.to_string_lossy()),
                json!(now),
                json!(now),
            ],
        )?;
        self.changed();
        Ok(json!({ "id": id }))
    }

    /// The chats of every space, most recent first.
    pub(super) fn ide_chats(&self) -> Result<Vec<Value>> {
        self.store.rows(
            &format!("SELECT {SESSION_COLS}, sp.id AS space_id, s.cwd FROM sessions s JOIN sections c ON c.id = s.section_id JOIN spaces sp ON sp.id = c.space_id WHERE s.surface = 'ide' ORDER BY s.updated_at DESC"),
            &[],
        )
    }
}
