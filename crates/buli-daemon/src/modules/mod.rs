//! Modules: optional parts of Buli the user turns on and off in Settings.
//!
//! A module owns its RPC methods, its share of the snapshot and what it does around a session's
//! creation. The rest of the daemon only goes through [`ALL`]: it never names a module.

pub mod cook;
pub mod git_tree;
pub mod ide;
pub mod issues;
pub mod services;
pub mod todos;

use crate::{Core, Buli};
use anyhow::{bail, Result};
use serde_json::{json, Map, Value};
use std::future::Future;
use std::pin::Pin;

pub type RpcFuture<'a> = Pin<Box<dyn Future<Output = Result<Value>> + Send + 'a>>;

pub struct Module {
    /// Stable identifier, shared with the UI's manifest.
    pub id: &'static str,
    /// As shown to the user.
    pub name: &'static str,
    /// Whether it is on until the user decides. Off suits what only some people need.
    pub default_on: bool,
    /// The RPC methods it answers; refused while it is off.
    pub methods: &'static [&'static str],
    pub rpc: for<'a> fn(&'a Core, &'a str, &'a Value) -> RpcFuture<'a>,
    /// Its data in the snapshot, under `modules.<id>`.
    pub snapshot: fn(&Buli) -> Result<Option<Value>>,
    /// Before a session is created in `space_id` with these parameters: an error refuses it.
    pub before_session_create: fn(&Buli, space_id: &str, params: &Value) -> Result<()>,
    pub on_session_created: fn(&Buli, session_id: &str, params: &Value) -> Result<()>,
    /// Turned off: stop whatever it had running.
    pub on_disable: fn(&Buli),
}

pub static ALL: &[&Module] = &[&ide::MODULE, &git_tree::MODULE, &issues::MODULE, &todos::MODULE, &services::MODULE, &cook::MODULE];

/// The module a method belongs to; `None` for the daemon's own.
pub fn owner(method: &str) -> Option<&'static Module> {
    ALL.iter().copied().find(|m| m.methods.contains(&method))
}

pub(crate) fn no_snapshot(_: &Buli) -> Result<Option<Value>> {
    Ok(None)
}
pub(crate) fn no_session_hook(_: &Buli, _: &str, _: &Value) -> Result<()> {
    Ok(())
}
pub(crate) fn nothing_to_stop(_: &Buli) {}

impl Buli {
    /// What the user chose, else the module's default.
    pub fn module_enabled(&self, id: &str) -> bool {
        let chosen = self.store.setting("modules").and_then(|v| v[id].as_bool());
        chosen.unwrap_or_else(|| ALL.iter().any(|m| m.id == id && m.default_on))
    }

    /// `{ id: on }` for every module.
    pub fn modules_state(&self) -> Value {
        Value::Object(ALL.iter().map(|m| (m.id.to_string(), json!(self.module_enabled(m.id)))).collect())
    }

    /// Save which modules are on (`{ id: bool }`, a missing one takes its default) and stop those turned off.
    pub fn modules_set(&self, value: &Value) -> Result<()> {
        let Some(given) = value.as_object() else { bail!("modules is an object of module id → on/off") };
        let mut next = Map::new();
        for (id, on) in given {
            let (Some(_), Some(on)) = (ALL.iter().find(|m| m.id == id), on.as_bool()) else { bail!("Unknown module: {id}") };
            next.insert(id.clone(), json!(on));
        }
        let were_on: Vec<&Module> = ALL.iter().copied().filter(|m| self.module_enabled(m.id)).collect();
        self.store.set_setting("modules", &Value::Object(next))?;
        for m in were_on.into_iter().filter(|m| !self.module_enabled(m.id)) {
            (m.on_disable)(self);
        }
        Ok(())
    }

    /// What the modules that are on add to the snapshot.
    pub fn modules_snapshot(&self) -> Result<Value> {
        let mut out = Map::new();
        for m in ALL.iter().filter(|m| self.module_enabled(m.id)) {
            if let Some(v) = (m.snapshot)(self)? {
                out.insert(m.id.to_string(), v);
            }
        }
        Ok(Value::Object(out))
    }

    pub fn modules_before_session_create(&self, space_id: &str, params: &Value) -> Result<()> {
        ALL.iter().filter(|m| self.module_enabled(m.id)).try_for_each(|m| (m.before_session_create)(self, space_id, params))
    }

    pub fn modules_session_created(&self, session_id: &str, params: &Value) -> Result<()> {
        ALL.iter().filter(|m| self.module_enabled(m.id)).try_for_each(|m| (m.on_session_created)(self, session_id, params))
    }
}
