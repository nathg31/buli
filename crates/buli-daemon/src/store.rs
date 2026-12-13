//! SQLite store: the single source of truth. Only the daemon writes to it.
//!
//! Queries return `serde_json::Value` rows with camelCase keys so they can be
//! sent to the UI as-is. Columns named `*_json` are parsed and exposed without
//! the suffix.

use anyhow::{Context, Result};
use parking_lot::Mutex;
use rusqlite::{types::ValueRef, Connection};
use serde_json::{json, Map, Value};
use std::path::Path;

pub struct Store {
    conn: Mutex<Connection>,
}

const MIGRATIONS: &[&str] = &[
    // 001 — initial schema
    r#"
    CREATE TABLE projects (
      id TEXT PRIMARY KEY, name TEXT NOT NULL, org TEXT,
      position INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL
    );
    CREATE TABLE spaces (
      id TEXT PRIMARY KEY,
      project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
      name TEXT NOT NULL, kind TEXT NOT NULL CHECK (kind IN ('dev','general')),
      icon TEXT NOT NULL DEFAULT 'folder', repo_path TEXT, context TEXT,
      position INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL
    );
    CREATE TABLE sections (
      id TEXT PRIMARY KEY,
      space_id TEXT NOT NULL REFERENCES spaces(id) ON DELETE CASCADE,
      title TEXT NOT NULL, stage TEXT, target_date TEXT,
      position INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL
    );
    CREATE TABLE sessions (
      id TEXT PRIMARY KEY,
      section_id TEXT NOT NULL REFERENCES sections(id) ON DELETE CASCADE,
      title TEXT NOT NULL,
      status TEXT NOT NULL DEFAULT 'idle',
      phase TEXT,
      workspace TEXT, worktree_path TEXT, branch TEXT, base_ref TEXT,
      provider_session_id TEXT NOT NULL,
      provider_started INTEGER NOT NULL DEFAULT 0,
      model TEXT NOT NULL DEFAULT 'opus', effort TEXT NOT NULL DEFAULT 'high',
      permission_mode TEXT NOT NULL DEFAULT 'ask',
      pr_number INTEGER, pr_url TEXT,
      unread INTEGER NOT NULL DEFAULT 0,
      last_seq INTEGER NOT NULL DEFAULT 0,
      error TEXT,
      automation_run_id TEXT,
      created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
    );
    CREATE TABLE journal (
      session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
      seq INTEGER NOT NULL, ts INTEGER NOT NULL,
      turn_id TEXT, phase TEXT, kind TEXT NOT NULL,
      provider_key TEXT, revision INTEGER NOT NULL DEFAULT 0,
      payload_json TEXT NOT NULL,
      PRIMARY KEY (session_id, seq)
    );
    CREATE UNIQUE INDEX journal_provider ON journal(session_id, provider_key) WHERE provider_key IS NOT NULL;
    CREATE TABLE turns (
      id TEXT PRIMARY KEY,
      session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
      phase TEXT, started_at INTEGER NOT NULL, ended_at INTEGER,
      status TEXT NOT NULL DEFAULT 'running',
      cost_usd REAL NOT NULL DEFAULT 0, input_tokens INTEGER NOT NULL DEFAULT 0,
      output_tokens INTEGER NOT NULL DEFAULT 0, model TEXT
    );
    CREATE INDEX turns_session ON turns(session_id, started_at);
    CREATE TABLE outbox (
      id TEXT PRIMARY KEY,
      session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
      created_at INTEGER NOT NULL, text TEXT NOT NULL,
      state TEXT NOT NULL DEFAULT 'queued', journal_seq INTEGER
    );
    CREATE TABLE drafts (
      session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
      text TEXT NOT NULL, updated_at INTEGER NOT NULL
    );
    CREATE TABLE permission_requests (
      id TEXT PRIMARY KEY,
      session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
      tool TEXT NOT NULL, input_json TEXT NOT NULL, description TEXT,
      status TEXT NOT NULL DEFAULT 'pending',
      created_at INTEGER NOT NULL, decided_at INTEGER, journal_seq INTEGER
    );
    CREATE TABLE questions (
      id TEXT PRIMARY KEY,
      session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
      text TEXT NOT NULL, options_json TEXT NOT NULL, answer TEXT,
      created_at INTEGER NOT NULL, answered_at INTEGER, journal_seq INTEGER
    );
    CREATE TABLE gates (
      session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
      phase TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'open',
      requested_at INTEGER, decided_at INTEGER, note TEXT,
      PRIMARY KEY (session_id, phase)
    );
    CREATE TABLE artifacts (
      id TEXT PRIMARY KEY,
      session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
      phase TEXT, kind TEXT NOT NULL, grp TEXT, title TEXT NOT NULL,
      status TEXT NOT NULL DEFAULT 'draft', created_at INTEGER NOT NULL
    );
    CREATE TABLE artifact_versions (
      artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
      v INTEGER NOT NULL, format TEXT NOT NULL, content TEXT NOT NULL,
      note TEXT, created_at INTEGER NOT NULL,
      PRIMARY KEY (artifact_id, v)
    );
    CREATE TABLE review_reports (
      session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
      payload_json TEXT NOT NULL, updated_at INTEGER NOT NULL
    );
    CREATE TABLE e2e_runs (
      id TEXT PRIMARY KEY,
      session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
      command TEXT NOT NULL, reason TEXT, started_at INTEGER NOT NULL, ended_at INTEGER,
      status TEXT NOT NULL DEFAULT 'running', results_json TEXT NOT NULL DEFAULT '[]', output TEXT
    );
    CREATE TABLE manual_tests (
      id TEXT PRIMARY KEY,
      session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
      position INTEGER NOT NULL, title TEXT NOT NULL, why TEXT, platform TEXT,
      setup_json TEXT NOT NULL, steps_json TEXT NOT NULL, expect_json TEXT NOT NULL,
      done_at INTEGER
    );
    CREATE TABLE summaries (
      session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
      payload_json TEXT NOT NULL, updated_at INTEGER NOT NULL
    );
    CREATE TABLE environments (
      id TEXT PRIMARY KEY,
      session_id TEXT REFERENCES sessions(id) ON DELETE CASCADE,
      space_id TEXT, kind TEXT NOT NULL DEFAULT 'run',
      label TEXT NOT NULL, command TEXT NOT NULL, cwd TEXT NOT NULL, resource TEXT,
      branch TEXT, pid INTEGER, status TEXT NOT NULL DEFAULT 'running',
      started_at INTEGER NOT NULL, ended_at INTEGER, exit_code INTEGER
    );
    CREATE TABLE terminal_chunks (
      environment_id TEXT NOT NULL REFERENCES environments(id) ON DELETE CASCADE,
      n INTEGER NOT NULL, data TEXT NOT NULL,
      PRIMARY KEY (environment_id, n)
    );
    CREATE TABLE automations (
      id TEXT PRIMARY KEY,
      space_id TEXT NOT NULL REFERENCES spaces(id) ON DELETE CASCADE,
      name TEXT NOT NULL, prompt TEXT NOT NULL, schedule_json TEXT NOT NULL,
      section_id TEXT, workspace TEXT, model TEXT NOT NULL DEFAULT 'sonnet',
      notify TEXT NOT NULL DEFAULT 'attention', enabled INTEGER NOT NULL DEFAULT 1,
      next_run_at INTEGER, created_at INTEGER NOT NULL
    );
    CREATE TABLE automation_runs (
      id TEXT PRIMARY KEY,
      automation_id TEXT NOT NULL REFERENCES automations(id) ON DELETE CASCADE,
      session_id TEXT, started_at INTEGER NOT NULL, ended_at INTEGER,
      status TEXT NOT NULL DEFAULT 'running', summary TEXT NOT NULL DEFAULT ''
    );
    CREATE TABLE agents (
      id TEXT PRIMARY KEY, bin_path TEXT, version TEXT,
      status TEXT NOT NULL DEFAULT 'unknown', account TEXT, plan TEXT, error TEXT,
      checked_at INTEGER
    );
    CREATE TABLE usage_windows (
      window TEXT PRIMARY KEY, utilization REAL NOT NULL, resets_at INTEGER,
      status TEXT, observed_at INTEGER NOT NULL
    );
    CREATE TABLE settings (key TEXT PRIMARY KEY, value_json TEXT NOT NULL);
    CREATE VIRTUAL TABLE journal_fts USING fts5(
      text, session_id UNINDEXED, seq UNINDEXED, kind UNINDEXED,
      tokenize = 'unicode61 remove_diacritics 2'
    );
    "#,
    // 2: files attached to an unsent draft.
    "ALTER TABLE drafts ADD COLUMN attachments_json TEXT;",
    // 3: "always allow" — what Claude offered to remember for a request, and the rules kept per project.
    r#"
    ALTER TABLE permission_requests ADD COLUMN suggestions_json TEXT;
    CREATE TABLE permission_rules (
      project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
      rule TEXT NOT NULL, created_at INTEGER NOT NULL,
      PRIMARY KEY (project_id, rule)
    );
    "#,
    // 4: sessions created while "ask" was the only default move to auto, the new default. A
    // session can be put back on Ask from its message box.
    "UPDATE sessions SET permission_mode = 'auto' WHERE permission_mode = 'ask' AND status != 'done';",
    // 5: same for sessions that "Allow all edits" had put on accept-edits, where commands still ask.
    "UPDATE sessions SET permission_mode = 'auto' WHERE permission_mode = 'acceptEdits' AND status != 'done';",
    // 6: fast mode, chosen per session next to the model.
    "ALTER TABLE sessions ADD COLUMN fast INTEGER NOT NULL DEFAULT 0;",
    // 7: follow-up conversations after Summary, untitled sessions, shipping state.
    r#"
    CREATE TABLE threads (
      id TEXT PRIMARY KEY,
      session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
      n INTEGER NOT NULL,
      title TEXT,
      provider_session_id TEXT NOT NULL,
      provider_started INTEGER NOT NULL DEFAULT 0,
      created_at INTEGER NOT NULL
    );
    CREATE INDEX threads_session ON threads(session_id, n);
    ALTER TABLE sessions ADD COLUMN active_thread TEXT;
    ALTER TABLE sessions ADD COLUMN provisional INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE sessions ADD COLUMN merged_at INTEGER;
    ALTER TABLE sessions ADD COLUMN worktree_removed_at INTEGER;
    ALTER TABLE journal ADD COLUMN thread TEXT;
    ALTER TABLE turns ADD COLUMN thread TEXT;
    "#,
    // 8: chats opened from the IDE: kept out of the sidebar and the inbox, run in the checkout the IDE shows.
    r#"
    ALTER TABLE sessions ADD COLUMN surface TEXT;
    ALTER TABLE sessions ADD COLUMN cwd TEXT;
    "#,
    // 9: archived sessions — hidden from lists, kept on disk and in git, restorable.
    "ALTER TABLE sessions ADD COLUMN archived_at INTEGER;",
    // 10: integrations per project (Sentry first), and the tickets of "Issues & feedback".
    // Tokens are not stored here: see `secrets.rs`.
    r#"
    CREATE TABLE integrations (
      id TEXT PRIMARY KEY,
      project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
      kind TEXT NOT NULL,
      status TEXT NOT NULL DEFAULT 'connecting',
      config_json TEXT NOT NULL DEFAULT '{}',
      error TEXT,
      created_at INTEGER NOT NULL,
      UNIQUE (project_id, kind)
    );
    ALTER TABLE spaces ADD COLUMN sentry_project TEXT;
    ALTER TABLE spaces ADD COLUMN tickets_sync_json TEXT;
    CREATE TABLE tickets (
      id TEXT PRIMARY KEY,
      space_id TEXT NOT NULL REFERENCES spaces(id) ON DELETE CASCADE,
      source TEXT NOT NULL,
      external_id TEXT,
      n INTEGER,
      title TEXT NOT NULL,
      body TEXT NOT NULL DEFAULT '',
      body_fetched_at INTEGER,
      url TEXT,
      status TEXT NOT NULL DEFAULT 'todo' CHECK (status IN ('todo','doing','done')),
      status_by_user INTEGER NOT NULL DEFAULT 0,
      source_status TEXT,
      meta_json TEXT,
      created_at INTEGER NOT NULL,
      updated_at INTEGER NOT NULL
    );
    CREATE UNIQUE INDEX tickets_external ON tickets(space_id, source, external_id) WHERE external_id IS NOT NULL;
    CREATE INDEX tickets_space ON tickets(space_id, status);
    CREATE TABLE labels (
      id TEXT PRIMARY KEY,
      project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
      name TEXT NOT NULL COLLATE NOCASE,
      color TEXT NOT NULL,
      created_at INTEGER NOT NULL,
      UNIQUE (project_id, name)
    );
    CREATE TABLE ticket_labels (
      ticket_id TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
      label_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
      PRIMARY KEY (ticket_id, label_id)
    );
    CREATE TABLE ticket_sessions (
      ticket_id TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
      session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
      created_at INTEGER NOT NULL,
      PRIMARY KEY (ticket_id, session_id)
    );
    "#,
    // 11: iOS simulators — a device is held by one session at a time, and a session holds one device.
    r#"
    CREATE TABLE sim_claims (
      udid TEXT PRIMARY KEY,
      session_id TEXT NOT NULL UNIQUE REFERENCES sessions(id) ON DELETE CASCADE,
      name TEXT NOT NULL, runtime TEXT,
      claimed_at INTEGER NOT NULL
    );
    "#,
    // 12: "Ask AI" blocks of the manual code review: a chat anchored to lines of a session's diff,
    // run in that session's folder and kept out of the sidebar (`surface = 'review'`).
    r#"
    ALTER TABLE sessions ADD COLUMN review_of TEXT;
    ALTER TABLE sessions ADD COLUMN anchor_json TEXT;
    "#,
    // 13: a message queued while Claude works waits beside the message box, out of the
    // conversation: it is written to the journal when it is delivered, from this payload.
    "ALTER TABLE outbox ADD COLUMN payload_json TEXT;",
    // 14: a project's own icon, a small image chosen in Settings (a data URL), shown instead of its initial.
    "ALTER TABLE projects ADD COLUMN icon TEXT;",
    // 15: files copied from the repository into each new worktree (.env and the like), one pattern per line.
    // NULL inherits: a space takes its project's list, a project the default.
    r#"
    ALTER TABLE projects ADD COLUMN worktree_copy TEXT;
    ALTER TABLE spaces ADD COLUMN worktree_copy TEXT;
    "#,
    // 16: made the tables of a module that is gone. Kept empty, so the numbers after it do not move.
    "",
    // 17: "Notes" — a project's to-dos and free notes, shared by its spaces. A to-do sent
    // to a session remembers it; the link goes when the session does, the to-do stays.
    r#"
    CREATE TABLE todos (
      id TEXT PRIMARY KEY,
      project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
      text TEXT NOT NULL,
      done_at INTEGER,
      session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
      created_at INTEGER NOT NULL
    );
    CREATE INDEX todos_project ON todos(project_id, done_at);
    CREATE TABLE notes (
      id TEXT PRIMARY KEY,
      project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
      title TEXT NOT NULL DEFAULT '',
      body TEXT NOT NULL DEFAULT '',
      created_at INTEGER NOT NULL,
      updated_at INTEGER NOT NULL
    );
    CREATE INDEX notes_project ON notes(project_id, updated_at);
    "#,
    // 18: changed those tables. Empty for the same reason.
    "",
    // 19: a session keeps its place in its section's list (dragged there, or on top when created or
    // moved in) instead of jumping with its activity. Existing sessions keep the order they were shown in.
    r#"
    ALTER TABLE sessions ADD COLUMN position REAL NOT NULL DEFAULT 0;
    UPDATE sessions SET position = -updated_at;
    "#,
    "ALTER TABLE sessions ADD COLUMN parent_session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL;",
    r#"
    CREATE TEMP TABLE new_turn_costs AS
      SELECT id, CASE WHEN previous_cost IS NOT NULL AND cost_usd >= previous_cost THEN cost_usd - previous_cost ELSE cost_usd END AS turn_cost
      FROM (
        SELECT t.id, t.cost_usd,
          (SELECT p.cost_usd FROM turns p WHERE p.session_id = t.session_id AND (p.started_at, p.id) < (t.started_at, t.id) AND p.thread IS t.thread AND p.cost_usd > 0
           ORDER BY p.started_at DESC, p.id DESC LIMIT 1) AS previous_cost
        FROM turns t
      );
    UPDATE turns SET cost_usd = (SELECT turn_cost FROM new_turn_costs WHERE new_turn_costs.id = turns.id);
    UPDATE journal SET payload_json = json_set(payload_json, '$.cost', (SELECT cost_usd FROM turns WHERE turns.id = journal.turn_id))
      WHERE kind = 'result' AND turn_id IN (SELECT id FROM turns);
    DROP TABLE new_turn_costs;
    "#,
];

/// Marks a migration that rebuilds a table: it runs with foreign keys off, and is kept only if
/// every reference still points at a row afterwards.
const REBUILD: &str = "-- rebuild";

/// Every table with its number of rows and the names of its columns.
fn shape(conn: &Connection) -> Result<std::collections::BTreeMap<String, (i64, Vec<String>)>> {
    let tables: Vec<String> = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name != 'schema_migrations' AND sql NOT LIKE 'CREATE VIRTUAL%'")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let mut out = std::collections::BTreeMap::new();
    for t in tables {
        // Shadow tables of a full-text index change with it, not with the migration.
        if t.contains("_fts") {
            continue;
        }
        let rows: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM \"{t}\""), [], |r| r.get(0))?;
        let columns: Vec<String> = conn.prepare(&format!("SELECT name FROM pragma_table_info('{t}')"))?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        out.insert(t, (rows, columns));
    }
    Ok(out)
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let store = Store { conn: Mutex::new(conn) };
        store.migrate()?;
        Ok(store)
    }

    pub fn open_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let store = Store { conn: Mutex::new(conn) };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        self.migrate_with(MIGRATIONS)
    }

    /// Apply the migrations of `list` the database does not have yet (tests pass their own).
    fn migrate_with(&self, list: &[&str]) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute_batch("CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL)")?;
        let current: i64 = conn.query_row("SELECT COALESCE(MAX(version), 0) FROM schema_migrations", [], |r| r.get(0))?;
        for (i, sql) in list.iter().enumerate() {
            let v = i as i64 + 1;
            if v <= current {
                continue;
            }
            let rebuild = sql.trim_start().starts_with(REBUILD);
            // A rebuild drops a table: a database that holds something is copied aside first, and
            // what it held is counted so the rebuild can be refused if anything went missing.
            let before = if rebuild { Some(shape(&conn)?) } else { None };
            if rebuild && current > 0 {
                if let Some(path) = conn.path().filter(|p| !p.is_empty()) {
                    let copy = format!("{path}.before-v{v}");
                    if !Path::new(&copy).exists() {
                        conn.execute("VACUUM INTO ?", [&copy]).with_context(|| format!("migration {v}: could not copy the database to {copy}"))?;
                    }
                }
            }
            // A no-op inside a transaction, hence before BEGIN.
            if rebuild {
                conn.pragma_update(None, "foreign_keys", "OFF")?;
            }
            let run = || -> Result<()> {
                conn.execute_batch(&format!("BEGIN; {sql} INSERT INTO schema_migrations VALUES ({v}, {});", crate::util::now_ms()))?;
                if let Some(before) = &before {
                    let broken: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0))?;
                    if broken > 0 {
                        anyhow::bail!("{broken} row(s) would point at nothing");
                    }
                    let after = shape(&conn)?;
                    for (table, (rows, columns)) in before {
                        match after.get(table) {
                            None => anyhow::bail!("the table {table} would be lost"),
                            Some((r, _)) if r != rows => anyhow::bail!("{table} would go from {rows} to {r} row(s)"),
                            Some((_, c)) if !columns.iter().all(|k| c.contains(k)) => anyhow::bail!("{table} would lose a column"),
                            _ => {}
                        }
                    }
                }
                conn.execute_batch("COMMIT;")?;
                Ok(())
            };
            let out = run();
            if out.is_err() {
                let _ = conn.execute_batch("ROLLBACK;");
            }
            if rebuild {
                conn.pragma_update(None, "foreign_keys", "ON")?;
            }
            out.with_context(|| format!("migration {v}"))?;
        }
        Ok(())
    }

    pub fn schema_version(&self) -> i64 {
        self.conn.lock().query_row("SELECT COALESCE(MAX(version), 0) FROM schema_migrations", [], |r| r.get(0)).unwrap_or(0)
    }

    /// Run a statement. Params are JSON values (strings, numbers, bools, null;
    /// arrays/objects are stored as JSON text).
    pub fn exec(&self, sql: &str, params: &[Value]) -> Result<usize> {
        let conn = self.conn.lock();
        exec_on(&conn, sql, params)
    }

    pub fn rows(&self, sql: &str, params: &[Value]) -> Result<Vec<Value>> {
        let conn = self.conn.lock();
        rows_on(&conn, sql, params)
    }

    pub fn row(&self, sql: &str, params: &[Value]) -> Result<Option<Value>> {
        Ok(self.rows(sql, params)?.into_iter().next())
    }

    pub fn scalar_i64(&self, sql: &str, params: &[Value]) -> Result<i64> {
        let r = self.row(sql, params)?;
        Ok(r.and_then(|v| v.as_object().and_then(|o| o.values().next().cloned())).and_then(|v| v.as_i64()).unwrap_or(0))
    }

    /// Run several statements atomically.
    pub fn tx<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn setting(&self, key: &str) -> Option<Value> {
        self.row("SELECT value_json FROM settings WHERE key = ?", &[json!(key)]).ok().flatten().and_then(|r| r.get("value").cloned())
    }

    pub fn set_setting(&self, key: &str, value: &Value) -> Result<()> {
        self.exec(
            "INSERT INTO settings (key, value_json) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
            &[json!(key), json!(value.to_string())],
        )?;
        Ok(())
    }
}

fn bind(params: &[Value]) -> Vec<rusqlite::types::Value> {
    use rusqlite::types::Value as V;
    params
        .iter()
        .map(|p| match p {
            Value::Null => V::Null,
            Value::Bool(b) => V::Integer(*b as i64),
            Value::Number(n) => n.as_i64().map(V::Integer).unwrap_or_else(|| V::Real(n.as_f64().unwrap_or(0.0))),
            Value::String(s) => V::Text(s.clone()),
            other => V::Text(other.to_string()),
        })
        .collect()
}

pub fn exec_on(conn: &Connection, sql: &str, params: &[Value]) -> Result<usize> {
    Ok(conn.execute(sql, rusqlite::params_from_iter(bind(params)))?)
}

pub fn rows_on(conn: &Connection, sql: &str, params: &[Value]) -> Result<Vec<Value>> {
    let mut stmt = conn.prepare(sql)?;
    let names: Vec<String> = stmt.column_names().into_iter().map(|s| s.to_string()).collect();
    let mut rows = stmt.query(rusqlite::params_from_iter(bind(params)))?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let mut m = Map::new();
        for (i, name) in names.iter().enumerate() {
            let is_json = name.ends_with("_json");
            let key = camel(name.strip_suffix("_json").unwrap_or(name));
            let v = match r.get_ref(i)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => json!(n),
                ValueRef::Real(f) => json!(f),
                ValueRef::Text(t) => {
                    let s = String::from_utf8_lossy(t).to_string();
                    if is_json { serde_json::from_str(&s).unwrap_or(Value::Null) } else { Value::String(s) }
                }
                ValueRef::Blob(b) => Value::String(String::from_utf8_lossy(b).to_string()),
            };
            m.insert(key, v);
        }
        out.push(Value::Object(m));
    }
    Ok(out)
}

fn camel(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut up = false;
    for c in s.chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_and_roundtrips() {
        let s = Store::open_memory().unwrap();
        assert_eq!(s.schema_version(), MIGRATIONS.len() as i64);
        s.exec("INSERT INTO projects (id, name, created_at) VALUES (?, ?, ?)", &[json!("p1"), json!("Orbit"), json!(1)]).unwrap();
        let rows = s.rows("SELECT id, name, created_at FROM projects", &[]).unwrap();
        assert_eq!(rows[0]["name"], "Orbit");
        assert_eq!(rows[0]["createdAt"], 1);
        // 002 adds a nullable column to sessions.
        let cols = s.rows("SELECT name FROM pragma_table_info('sessions') WHERE name = 'archived_at'", &[]).unwrap();
        assert_eq!(cols.len(), 1);
    }

    /// A migration that rebuilds a table: SQLite cannot change a CHECK in place, so adding a kind of
    /// space means copying the table. Start from this one when you need to.
    const REBUILD_SPACES: &str = r#"-- rebuild
    CREATE TABLE spaces_new (
      id TEXT PRIMARY KEY,
      project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
      name TEXT NOT NULL, kind TEXT NOT NULL CHECK (kind IN ('dev','general','lab')),
      icon TEXT NOT NULL DEFAULT 'folder', repo_path TEXT, context TEXT,
      position INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL,
      sentry_project TEXT, tickets_sync_json TEXT, worktree_copy TEXT
    );
    INSERT INTO spaces_new (id, project_id, name, kind, icon, repo_path, context, position, created_at, sentry_project, tickets_sync_json, worktree_copy)
      SELECT id, project_id, name, kind, icon, repo_path, context, position, created_at, sentry_project, tickets_sync_json, worktree_copy FROM spaces;
    DROP TABLE spaces;
    ALTER TABLE spaces_new RENAME TO spaces;
    "#;

    fn with_rebuild() -> Vec<&'static str> {
        MIGRATIONS.iter().copied().chain([REBUILD_SPACES]).collect()
    }

    /// Nothing under a space may be lost in a rebuild, and the references to it must still hold.
    #[test]
    fn rebuilding_spaces_keeps_everything_under_them() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        let s = Store { conn: Mutex::new(conn) };
        s.migrate().unwrap();
        s.exec("INSERT INTO projects (id, name, created_at) VALUES ('p','P',1)", &[]).unwrap();
        s.exec("INSERT INTO spaces (id, project_id, name, kind, icon, repo_path, context, position, created_at, sentry_project, worktree_copy) VALUES ('s','p','App','dev','code','/r','ctx',3,7,'web','.env*')", &[]).unwrap();
        s.exec("INSERT INTO spaces (id, project_id, name, kind, created_at) VALUES ('g','p','Notes','general',8)", &[]).unwrap();
        s.exec("INSERT INTO sections (id, space_id, title, stage, created_at) VALUES ('c','s','1.0','current',1)", &[]).unwrap();
        s.exec("INSERT INTO sessions (id, section_id, title, provider_session_id, created_at, updated_at) VALUES ('x','c','Fix','u',1,1)", &[]).unwrap();
        s.exec("INSERT INTO automations (id, space_id, name, prompt, schedule_json, created_at) VALUES ('a','s','Daily','p','{}',1)", &[]).unwrap();
        assert!(s.exec("INSERT INTO spaces (id, project_id, name, kind, created_at) VALUES ('m','p','M','lab',1)", &[]).is_err(), "the schema refuses the kind");

        s.migrate_with(&with_rebuild()).unwrap();
        assert_eq!(s.schema_version(), MIGRATIONS.len() as i64 + 1);
        let space = s.row("SELECT * FROM spaces WHERE id = 's'", &[]).unwrap().unwrap();
        for (k, v) in [("name", json!("App")), ("kind", json!("dev")), ("icon", json!("code")), ("repoPath", json!("/r")), ("context", json!("ctx")), ("position", json!(3)), ("createdAt", json!(7)), ("sentryProject", json!("web")), ("worktreeCopy", json!(".env*"))] {
            assert_eq!(space[k], v, "{k}");
        }
        assert_eq!(s.scalar_i64("SELECT COUNT(*) FROM spaces", &[]).unwrap(), 2);
        assert_eq!(s.scalar_i64("SELECT COUNT(*) FROM sections", &[]).unwrap(), 1);
        assert_eq!(s.scalar_i64("SELECT COUNT(*) FROM sessions", &[]).unwrap(), 1);
        assert_eq!(s.scalar_i64("SELECT COUNT(*) FROM automations", &[]).unwrap(), 1);
        assert_eq!(s.scalar_i64("SELECT COUNT(*) FROM pragma_foreign_key_check", &[]).unwrap(), 0);
        assert_eq!(s.scalar_i64("SELECT foreign_keys FROM pragma_foreign_keys", &[]).unwrap(), 1, "foreign keys are back on");

        // The new kind is accepted, an unknown one still is not, and the cascade still works.
        s.exec("INSERT INTO spaces (id, project_id, name, kind, created_at) VALUES ('m','p','M','lab',1)", &[]).unwrap();
        assert!(s.exec("INSERT INTO spaces (id, project_id, name, kind, created_at) VALUES ('z','p','Z','sales',1)", &[]).is_err());
        s.exec("DELETE FROM spaces WHERE id = 's'", &[]).unwrap();
        assert_eq!(s.scalar_i64("SELECT COUNT(*) FROM sections", &[]).unwrap(), 0);
        assert_eq!(s.scalar_i64("SELECT COUNT(*) FROM sessions", &[]).unwrap(), 0);
    }

    #[test]
    fn a_rebuild_copies_the_database_aside_first() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("buli.db");
        let s = Store { conn: Mutex::new(Connection::open(&path).unwrap()) };
        s.migrate().unwrap();
        s.exec("INSERT INTO projects (id, name, created_at) VALUES ('p','P',1)", &[]).unwrap();
        s.exec("INSERT INTO spaces (id, project_id, name, kind, created_at) VALUES ('s','p','App','dev',1)", &[]).unwrap();
        s.migrate_with(&with_rebuild()).unwrap();
        let copy = Store { conn: Mutex::new(Connection::open(dir.path().join(format!("buli.db.before-v{}", MIGRATIONS.len() + 1))).unwrap()) };
        assert_eq!(copy.schema_version(), MIGRATIONS.len() as i64, "the copy is the database as it was");
        assert_eq!(copy.scalar_i64("SELECT COUNT(*) FROM spaces", &[]).unwrap(), 1);
        // A database created at the current version has nothing to copy.
        let fresh = dir.path().join("fresh.db");
        Store { conn: Mutex::new(Connection::open(&fresh).unwrap()) }.migrate_with(&with_rebuild()).unwrap();
        assert!(!dir.path().join(format!("fresh.db.before-v{}", MIGRATIONS.len() + 1)).exists());
    }

    #[test]
    fn a_rebuild_that_would_lose_something_is_refused_and_changes_nothing() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        let s = Store { conn: Mutex::new(conn) };
        s.migrate().unwrap();
        s.exec("INSERT INTO projects (id, name, created_at) VALUES ('p','P',1)", &[]).unwrap();
        s.exec("INSERT INTO spaces (id, project_id, name, kind, created_at) VALUES ('s','p','App','dev',1)", &[]).unwrap();
        s.exec("INSERT INTO sections (id, space_id, title, created_at) VALUES ('c','s','1.0',1)", &[]).unwrap();
        // A column this migration does not know about: rebuilding would drop what it holds.
        s.exec("ALTER TABLE spaces ADD COLUMN color TEXT", &[]).unwrap();
        s.exec("UPDATE spaces SET color = 'red'", &[]).unwrap();
        let err = format!("{:#}", s.migrate_with(&with_rebuild()).unwrap_err());
        assert!(err.contains(&format!("migration {}", MIGRATIONS.len() + 1)) && err.contains("spaces would lose a column"), "{err}");
        assert_eq!(s.schema_version(), MIGRATIONS.len() as i64);
        assert_eq!(s.row("SELECT color FROM spaces", &[]).unwrap().unwrap()["color"], "red");
        assert_eq!(s.scalar_i64("SELECT COUNT(*) FROM sections", &[]).unwrap(), 1);
        assert_eq!(s.scalar_i64("SELECT foreign_keys FROM pragma_foreign_keys", &[]).unwrap(), 1);
    }

    fn turn_costs_by_start(s: &Store, session_id: &str) -> Vec<f64> {
        s.rows("SELECT cost_usd FROM turns WHERE session_id = ? ORDER BY started_at, id", &[json!(session_id)]).unwrap().iter().map(|r| r["costUsd"].as_f64().unwrap()).collect()
    }

    #[test]
    fn migration_turns_running_totals_into_turn_costs() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        let s = Store { conn: Mutex::new(conn) };
        s.migrate_with(&MIGRATIONS[..MIGRATIONS.len() - 1]).unwrap();
        s.exec("INSERT INTO projects (id, name, created_at) VALUES ('p','P',1)", &[]).unwrap();
        s.exec("INSERT INTO spaces (id, project_id, name, kind, created_at) VALUES ('s','p','App','general',1)", &[]).unwrap();
        s.exec("INSERT INTO sections (id, space_id, title, stage, created_at) VALUES ('c','s','1.0','current',1)", &[]).unwrap();
        for session in ["a", "b", "c"] {
            s.exec("INSERT INTO sessions (id, section_id, title, provider_session_id, created_at, updated_at) VALUES (?,'c','T','u',1,1)", &[json!(session)]).unwrap();
        }
        let turns = [
            ("a", "a1", 10, 0.5),
            ("a", "a2", 20, 0.75),
            ("a", "a2_stopped", 25, 0.0),
            ("a", "a3", 30, 1.25),
            ("a", "a4", 40, 0.25),
            ("a", "a5", 50, 0.5),
            ("a", "a6", 60, 0.5),
            ("b", "b1", 15, 2.0),
            ("b", "b2", 25, 3.0),
            ("c", "c1", 10, 1.0),
            ("c", "c2", 20, 2.0),
            ("c", "c3", 30, 3.0),
            ("c", "c_follow_up", 40, 0.5),
            ("c", "c4", 50, 3.4),
        ];
        for (session, id, started_at, cost) in turns {
            let thread = if id == "c_follow_up" { json!("thr_1") } else { Value::Null };
            s.exec("INSERT INTO turns (id, session_id, started_at, cost_usd, thread) VALUES (?,?,?,?,?)", &[json!(id), json!(session), json!(started_at), json!(cost), thread]).unwrap();
        }

        s.exec("INSERT INTO journal (session_id, seq, ts, turn_id, kind, payload_json) VALUES ('a', 1, 1, 'a3', 'result', '{\"status\":\"success\",\"cost\":1.25}')", &[]).unwrap();
        s.exec("INSERT INTO journal (session_id, seq, ts, turn_id, kind, payload_json) VALUES ('a', 2, 1, 'a3', 'text', '{\"cost\":1.25}')", &[]).unwrap();

        s.migrate_with(MIGRATIONS).unwrap();
        assert_eq!(turn_costs_by_start(&s, "a"), vec![0.5, 0.25, 0.0, 0.5, 0.25, 0.25, 0.0]);
        assert_eq!(turn_costs_by_start(&s, "b"), vec![2.0, 1.0]);
        let costs_of_c = turn_costs_by_start(&s, "c");
        for (got, want) in costs_of_c.iter().zip([1.0, 1.0, 1.0, 0.5, 0.4]) {
            assert!((got - want).abs() < 1e-9, "{costs_of_c:?}");
        }
        let journal = s.rows("SELECT kind, payload_json FROM journal WHERE session_id = 'a' ORDER BY seq", &[]).unwrap();
        assert_eq!(journal[0]["payload"]["cost"], 0.5);
        assert_eq!(journal[1]["payload"]["cost"], 1.25);
    }

    #[test]
    fn json_columns_are_parsed_and_settings_work() {
        let s = Store::open_memory().unwrap();
        s.set_setting("theme", &json!({"mode": "dark"})).unwrap();
        assert_eq!(s.setting("theme").unwrap()["mode"], "dark");
        s.set_setting("theme", &json!("light")).unwrap();
        assert_eq!(s.setting("theme").unwrap(), "light");
    }

    #[test]
    fn cascade_delete_removes_children() {
        let s = Store::open_memory().unwrap();
        s.exec("INSERT INTO projects (id, name, created_at) VALUES ('p','P',1)", &[]).unwrap();
        s.exec("INSERT INTO spaces (id, project_id, name, kind, created_at) VALUES ('s','p','S','dev',1)", &[]).unwrap();
        s.exec("INSERT INTO sections (id, space_id, title, created_at) VALUES ('c','s','1.0',1)", &[]).unwrap();
        s.exec("DELETE FROM projects WHERE id='p'", &[]).unwrap();
        assert_eq!(s.scalar_i64("SELECT COUNT(*) FROM sections", &[]).unwrap(), 0);
    }
}
