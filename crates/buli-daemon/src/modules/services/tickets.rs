use super::run_config::{self, RunConfig};
use std::path::{Path, PathBuf};

pub struct Ticket {
    pub name: String,
    pub folder: PathBuf,
    pub slot: u32,
    pub redis_db: u32,
}

pub fn ticket_root(space_folder: &Path) -> Option<PathBuf> {
    [space_folder.to_path_buf(), space_folder.join("ws")].into_iter().find(|folder| folder.join(".wt/slots.json").is_file())
}

fn number_in(slot_env: &str, key: &str) -> Option<u32> {
    slot_env.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix('=')?.trim().parse().ok())
}

pub fn tickets_in(root: &Path) -> Vec<Ticket> {
    let mut tickets: Vec<Ticket> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let slot_env = std::fs::read_to_string(entry.path().join(".slot.env")).ok()?;
            Some(Ticket { name: entry.file_name().to_string_lossy().to_string(), folder: entry.path(), slot: number_in(&slot_env, "SLOT")?, redis_db: number_in(&slot_env, "REDIS_DB")? })
        })
        .collect();
    tickets.sort_by(|a, b| a.name.cmp(&b.name));
    tickets
}

pub fn services_of(ticket: &Ticket) -> Vec<RunConfig> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(ticket.folder.join(".idea/runConfigurations")).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|ext| ext == "xml")).collect();
    files.sort();
    files.iter().filter_map(|file| run_config::parse(&std::fs::read_to_string(file).ok()?, &ticket.folder)).collect()
}
