//! Run targets and terminals. Each environment is a pseudo-terminal owned by the daemon, so it
//! keeps running when the window closes; output is numbered and replayed on reattach.

use crate::util::{new_id, now_ms, str_of};
use crate::{Core, Buli};
use anyhow::{anyhow, bail, Result};
use parking_lot::Mutex;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;

const KEEP_CHUNKS: i64 = 3000;
const SECONDS_BEFORE_KILL: u64 = 3;

struct EnvHandle {
    writer: Box<dyn Write + Send>,
    pid: Option<u32>,
    master: Box<dyn MasterPty + Send>,
    session_id: Option<String>,
}

#[derive(Default)]
pub struct RunManager {
    envs: Mutex<HashMap<String, EnvHandle>>,
}

impl RunManager {
    pub fn write(&self, id: &str, data: &str) -> Result<()> {
        let mut envs = self.envs.lock();
        let h = envs.get_mut(id).ok_or_else(|| anyhow!("This process is not running"))?;
        h.writer.write_all(data.as_bytes())?;
        h.writer.flush()?;
        Ok(())
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<()> {
        if let Some(h) = self.envs.lock().get(id) {
            h.master.resize(PtySize { rows: rows.max(2), cols: cols.max(10), pixel_width: 0, pixel_height: 0 })?;
        }
        Ok(())
    }

    pub fn stop(&self, id: &str) {
        if let Some(pid) = self.envs.lock().remove(id).and_then(|h| h.pid) {
            end_process_group(pid as i32);
        }
    }

    pub fn stop_for_session(&self, _buli: &Buli, session_id: &str) {
        let ids: Vec<String> = self.envs.lock().iter().filter(|(_, h)| h.session_id.as_deref() == Some(session_id)).map(|(k, _)| k.clone()).collect();
        for id in ids {
            self.stop(&id);
        }
    }

    pub fn stop_all(&self) {
        let ids: Vec<String> = self.envs.lock().keys().cloned().collect();
        for id in ids {
            self.stop(&id);
        }
    }
}

impl Buli {
    /// Start a command (or an interactive shell when `command` is empty) in a pseudo-terminal.
    pub fn env_start(self: &Core, p: &Value) -> Result<Value> {
        let cwd = str_of(p, "cwd").ok_or_else(|| anyhow!("cwd required"))?;
        if !Path::new(cwd).is_dir() {
            bail!("Folder not found: {cwd}");
        }
        let command = str_of(p, "command").unwrap_or("");
        let kind = if command.is_empty() { "shell" } else { str_of(p, "kind").unwrap_or("run") };
        let id = new_id("env");
        let pty = native_pty_system().openpty(PtySize { rows: 30, cols: 100, pixel_width: 0, pixel_height: 0 }).map_err(|e| anyhow!("pty: {e}"))?;
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        let mut cmd = CommandBuilder::new(&shell);
        if command.is_empty() {
            cmd.arg("-l");
        } else {
            cmd.args(["-l", "-c", command]);
        }
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("PATH", crate::agents_detect::augmented_path());
        if let Some(env) = p.get("env").and_then(|e| e.as_object()) {
            for (k, v) in env {
                cmd.env(k, v.as_str().unwrap_or(""));
            }
        }
        let mut child = pty.slave.spawn_command(cmd).map_err(|e| anyhow!("Could not start `{command}`: {e}"))?;
        drop(pty.slave);
        let pid = child.process_id();
        let mut reader = pty.master.try_clone_reader().map_err(|e| anyhow!("pty reader: {e}"))?;
        let writer = pty.master.take_writer().map_err(|e| anyhow!("pty writer: {e}"))?;
        let session_id = str_of(p, "sessionId").map(|s| s.to_string());

        self.store.exec(
            "INSERT INTO environments (id, session_id, space_id, kind, label, command, cwd, resource, branch, pid, status, started_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'running', ?)",
            &[
                json!(id),
                json!(session_id),
                json!(str_of(p, "spaceId")),
                json!(kind),
                json!(str_of(p, "label").unwrap_or(if command.is_empty() { "Shell" } else { command })),
                json!(command),
                json!(cwd),
                json!(str_of(p, "resource")),
                json!(str_of(p, "branch")),
                json!(pid),
                json!(now_ms()),
            ],
        )?;
        self.runs.envs.lock().insert(id.clone(), EnvHandle { writer, pid, master: pty.master, session_id });

        // Output pump (blocking read on its own thread).
        let buli = self.clone();
        let eid = id.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut carry: Vec<u8> = Vec::new();
            let mut n: i64 = 0;
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(len) => {
                        carry.extend_from_slice(&buf[..len]);
                        // Emit only complete UTF-8; keep a trailing partial sequence for the next read.
                        let valid = match std::str::from_utf8(&carry) {
                            Ok(_) => carry.len(),
                            Err(e) => e.valid_up_to(),
                        };
                        let cut = if valid == 0 && carry.len() > 8 { carry.len() } else { valid };
                        if cut == 0 {
                            continue;
                        }
                        let data = String::from_utf8_lossy(&carry[..cut]).to_string();
                        carry.drain(..cut);
                        n += 1;
                        let _ = buli.store.exec("INSERT INTO terminal_chunks (environment_id, n, data) VALUES (?, ?, ?)", &[json!(eid), json!(n), json!(data)]);
                        if n % 200 == 0 {
                            let _ = buli.store.exec("DELETE FROM terminal_chunks WHERE environment_id = ? AND n <= ?", &[json!(eid), json!(n - KEEP_CHUNKS)]);
                        }
                        buli.emit(json!({ "type": "term", "envId": eid, "n": n, "data": data }));
                    }
                }
            }
        });

        // Exit watcher.
        let buli = self.clone();
        let eid = id.clone();
        std::thread::spawn(move || {
            let code = child.wait().ok().map(|s| s.exit_code() as i64);
            buli.runs.envs.lock().remove(&eid);
            let _ = buli.store.exec("UPDATE environments SET status = 'exited', ended_at = ?, exit_code = ? WHERE id = ?", &[json!(now_ms()), json!(code), json!(eid)]);
            buli.emit(json!({ "type": "term-exit", "envId": eid, "code": code }));
            buli.changed();
        });

        self.changed();
        Ok(json!({ "id": id, "pid": pid }))
    }

    pub fn env_stop(&self, id: &str) -> Result<()> {
        self.runs.stop(id);
        self.store.exec("UPDATE environments SET status = 'exited', ended_at = COALESCE(ended_at, ?) WHERE id = ? AND status = 'running'", &[json!(now_ms()), json!(id)])?;
        self.changed();
        Ok(())
    }

    /// Output after chunk `after`, for replay on (re)attach.
    pub fn env_output(&self, id: &str, after: i64) -> Result<Value> {
        let chunks = self.store.rows("SELECT n, data FROM terminal_chunks WHERE environment_id = ? AND n > ? ORDER BY n", &[json!(id), json!(after)])?;
        let env = self.store.row("SELECT id, status, exit_code, command, label, cwd FROM environments WHERE id = ?", &[json!(id)])?;
        Ok(json!({ "chunks": chunks, "env": env }))
    }

    /// The most recent environment of a session (running or not), so the Terminal tab can show it.
    pub fn env_latest(&self, session_id: &str) -> Result<Option<Value>> {
        self.store.row(
            "SELECT id, session_id, kind, label, command, cwd, resource, status, started_at, exit_code FROM environments WHERE session_id = ? ORDER BY started_at DESC LIMIT 1",
            &[json!(session_id)],
        )
    }

    /// What can be run for this session: `run:` entries of buli.yaml, else scripts detected in the repo.
    pub fn run_targets(&self, session_id: &str) -> Result<Vec<Value>> {
        let s = self.session(session_id)?;
        let cwd = self.session_cwd(&s);
        Ok(targets_in(&cwd))
    }
}

pub async fn port_listens(port: u16) -> bool {
    for host in ["127.0.0.1", "::1"] {
        if tokio::time::timeout(std::time::Duration::from_millis(400), tokio::net::TcpStream::connect((host, port))).await.map(|r| r.is_ok()).unwrap_or(false) {
            return true;
        }
    }
    false
}

fn end_process_group(group: i32) {
    unsafe {
        libc::killpg(group, libc::SIGTERM);
        libc::kill(group, libc::SIGHUP);
    }
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(SECONDS_BEFORE_KILL);
        while std::time::Instant::now() < deadline {
            if unsafe { libc::killpg(group, 0) } != 0 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        unsafe { libc::killpg(group, libc::SIGKILL) };
    });
}

pub fn read_buli_yaml(dir: &Path) -> Option<serde_yaml::Value> {
    let text = std::fs::read_to_string(dir.join("buli.yaml")).or_else(|_| std::fs::read_to_string(dir.join("buli.yml"))).ok()?;
    serde_yaml::from_str(&text).ok()
}

pub fn package_manager(dir: &Path) -> &'static str {
    if dir.join("pnpm-lock.yaml").exists() {
        "pnpm"
    } else if dir.join("yarn.lock").exists() {
        "yarn"
    } else if dir.join("bun.lockb").exists() || dir.join("bun.lock").exists() {
        "bun"
    } else {
        "npm run"
    }
}

pub fn targets_in(dir: &Path) -> Vec<Value> {
    if let Some(y) = read_buli_yaml(dir) {
        if let Some(list) = y.get("run").and_then(|r| r.as_sequence()) {
            let out: Vec<Value> = list
                .iter()
                .filter_map(|t| {
                    let command = t.get("command")?.as_str()?;
                    Some(json!({
                        "label": t.get("label").and_then(|l| l.as_str()).unwrap_or(command),
                        "command": command,
                        "resource": t.get("resource").and_then(|l| l.as_str()),
                    }))
                })
                .collect();
            if !out.is_empty() {
                return out;
            }
        }
    }
    let mut out = Vec::new();
    if let Ok(text) = std::fs::read_to_string(dir.join("package.json")) {
        if let Ok(pkg) = serde_json::from_str::<Value>(&text) {
            let pm = package_manager(dir);
            let scripts = pkg["scripts"].as_object().cloned().unwrap_or_default();
            if scripts.contains_key("tauri") {
                out.push(json!({ "label": "Desktop app (Tauri)", "command": format!("{pm} tauri dev"), "resource": "script:tauri dev" }));
            }
            for (name, label) in [("dev", "Dev server"), ("start", "Start"), ("ios", "iOS"), ("android", "Android"), ("serve", "Serve"), ("preview", "Preview")] {
                if scripts.contains_key(name) {
                    out.push(json!({ "label": format!("{label} · {name}"), "command": format!("{pm} {name}"), "resource": format!("script:{name}") }));
                }
            }
        }
    }
    if out.is_empty() && dir.join("Cargo.toml").exists() {
        out.push(json!({ "label": "cargo run", "command": "cargo run", "resource": "script:cargo run" }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_targets_from_package_json() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("package.json"), r#"{"scripts":{"dev":"vite","tauri":"tauri","build":"x"}}"#).unwrap();
        std::fs::write(d.path().join("pnpm-lock.yaml"), "").unwrap();
        let t = targets_in(d.path());
        assert_eq!(t[0]["command"], "pnpm tauri dev");
        assert_eq!(t[1]["command"], "pnpm dev");
        assert_eq!(t.len(), 2);
    }

    #[test]
    fn buli_yaml_wins_over_detection() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("package.json"), r#"{"scripts":{"dev":"vite"}}"#).unwrap();
        std::fs::write(d.path().join("buli.yaml"), "run:\n  - label: Desktop\n    command: pnpm tauri dev\n    resource: port:1420\n").unwrap();
        let t = targets_in(d.path());
        assert_eq!(t.len(), 1);
        assert_eq!(t[0]["resource"], "port:1420");
    }
}
