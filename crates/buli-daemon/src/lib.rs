//! buli-daemon — the Buli daemon.
//!
//! Owns everything that must outlive the window: the SQLite store, agent
//! processes, terminals, simulator bridges, the MCP server agents call back into, and the
//! automation scheduler. The UI is a client over HTTP + WebSocket on loopback.

pub mod agent;
pub mod agents_detect;
pub mod api;
pub mod attachments;
pub mod attention;
pub mod custom_commands;
pub mod domain;
pub mod ephemeral;
pub mod files;
pub mod gates;
pub mod git;
pub mod integrations;
pub mod mcp;
pub mod mcp_client;
pub mod oneshot;
pub mod modules;
pub mod phases;
pub mod project_env;
pub mod review;
pub mod run;
pub mod sched;
pub mod search;
pub mod secrets;
pub mod server;
pub mod session_tools;
pub mod ship;
pub mod sim;
pub mod store;
pub mod threads;
pub mod usage;
pub mod util;

use anyhow::Result;
use parking_lot::RwLock;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::broadcast;

pub struct Config {
    /// Bearer token the UI must present.
    pub token: String,
    /// Overrides the Claude binary (tests use a scripted fake).
    pub claude_bin: Option<String>,
    /// Seconds of inactivity before an idle agent process is closed.
    pub idle_secs: u64,
}

pub struct Buli {
    pub store: store::Store,
    pub bus: broadcast::Sender<Value>,
    pub data_dir: PathBuf,
    pub cfg: Config,
    /// `http://127.0.0.1:<port>` once the server is bound.
    pub base_url: RwLock<String>,
    pub agents: agent::Supervisor,
    pub runs: run::RunManager,
    pub sims: sim::SimManager,
    pub started_at: i64,
    /// Outgoing HTTP, for the integrations (OAuth and remote MCP servers).
    pub http: reqwest::Client,
    pub oauth: integrations::OAuthState,
}

pub type Core = Arc<Buli>;

impl Buli {
    pub fn open(data_dir: &Path, cfg: Config) -> Result<Core> {
        std::fs::create_dir_all(data_dir)?;
        let store = store::Store::open(&data_dir.join("buli.db"))?;
        let (bus, _) = broadcast::channel(4096);
        let buli = Arc::new(Buli {
            store,
            bus,
            data_dir: data_dir.to_path_buf(),
            cfg,
            base_url: RwLock::new(String::new()),
            agents: agent::Supervisor::default(),
            runs: run::RunManager::default(),
            sims: sim::SimManager::default(),
            started_at: util::now_ms(),
            http: reqwest::Client::builder().user_agent(concat!("buli/", env!("CARGO_PKG_VERSION"))).connect_timeout(std::time::Duration::from_secs(10)).build()?,
            oauth: integrations::OAuthState::default(),
        });
        buli.recover_after_restart()?;
        buli.purge_old_attachments();
        buli.ephemeral_purge();
        Ok(buli)
    }

    pub fn emit(&self, event: Value) {
        let _ = self.bus.send(event);
    }

    /// Tell clients the structural snapshot changed (they refetch, debounced).
    pub fn changed(&self) {
        self.emit(json!({ "type": "changed" }));
    }

    pub fn toast(&self, text: &str) {
        self.emit(json!({ "type": "toast", "text": text }));
    }
}
