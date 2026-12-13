use crate::Buli;
use anyhow::Result;
use notify::{RecursiveMode, Watcher};
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::mpsc;

const DEBOUNCE: Duration = Duration::from_millis(250);

struct Entry {
    users: usize,
    _watcher: notify::RecommendedWatcher,
}

fn registry() -> &'static parking_lot::Mutex<HashMap<String, Entry>> {
    static REGISTRY: OnceLock<parking_lot::Mutex<HashMap<String, Entry>>> = OnceLock::new();
    REGISTRY.get_or_init(Default::default)
}

fn is_in_cook_folder(path: &Path) -> bool {
    path.components().any(|c| c.as_os_str() == ".cook")
}

pub fn unwatch_all() {
    registry().lock().clear();
}

pub fn is_watching(space_id: &str) -> bool {
    registry().lock().contains_key(space_id)
}

pub fn unwatch(space_id: &str) {
    let mut registry = registry().lock();
    if let Some(entry) = registry.get_mut(space_id) {
        entry.users -= 1;
        if entry.users == 0 {
            registry.remove(space_id);
        }
    }
}

pub fn watch(buli: &Buli, space_id: &str, workspace: &Path) -> Result<()> {
    let mut registry = registry().lock();
    if let Some(entry) = registry.get_mut(space_id) {
        entry.users += 1;
        return Ok(());
    }
    let (cook_file_changed, mut changes) = mpsc::unbounded_channel::<()>();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|e| e.paths.iter().any(|p| is_in_cook_folder(p))) {
            let _ = cook_file_changed.send(());
        }
    })?;
    watcher.watch(workspace, RecursiveMode::Recursive)?;
    let bus = buli.bus.clone();
    let space_id_for_events = space_id.to_string();
    tokio::spawn(async move {
        while changes.recv().await.is_some() {
            tokio::time::sleep(DEBOUNCE).await;
            while changes.try_recv().is_ok() {}
            let _ = bus.send(json!({ "type": "cook", "spaceId": space_id_for_events }));
        }
    });
    registry.insert(space_id.to_string(), Entry { users: 1, _watcher: watcher });
    Ok(())
}
