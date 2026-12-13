use crate::Core;
use anyhow::Result;
use notify::{RecursiveMode, Watcher};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::mpsc;

const DEBOUNCE: Duration = Duration::from_millis(250);

fn watchers() -> &'static parking_lot::Mutex<HashMap<PathBuf, notify::RecommendedWatcher>> {
    static WATCHERS: OnceLock<parking_lot::Mutex<HashMap<PathBuf, notify::RecommendedWatcher>>> = OnceLock::new();
    WATCHERS.get_or_init(Default::default)
}

fn is_in_cook_folder(path: &Path) -> bool {
    path.components().any(|c| c.as_os_str() == ".cook")
}

pub fn unwatch_all() {
    watchers().lock().clear();
}

pub fn is_watching(workspace: &Path) -> bool {
    watchers().lock().contains_key(workspace)
}

pub fn watch_workspace(buli: &Core, workspace: &Path) -> Result<()> {
    let mut watchers = watchers().lock();
    if watchers.contains_key(workspace) {
        return Ok(());
    }
    let (cook_file_changed, mut changes) = mpsc::unbounded_channel::<()>();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|e| e.paths.iter().any(|p| is_in_cook_folder(p))) {
            let _ = cook_file_changed.send(());
        }
    })?;
    watcher.watch(workspace, RecursiveMode::Recursive)?;
    let buli = buli.clone();
    tokio::spawn(async move {
        while changes.recv().await.is_some() {
            tokio::time::sleep(DEBOUNCE).await;
            while changes.try_recv().is_ok() {}
            buli.changed();
        }
    });
    watchers.insert(workspace.to_path_buf(), watcher);
    Ok(())
}
