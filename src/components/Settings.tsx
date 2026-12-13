import clsx from "clsx";
import { Blocks, Bot, ChartColumn, Check, FolderKanban, Power, RefreshCw, SlidersHorizontal, Terminal, Trash2, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { rpc } from "../api";
import { ago, dateLabel, toolPrefixesFromText, tokens } from "../lib";
import { allModules, moduleOn } from "../modules/registry";
import { useQuery, useStore } from "../store";
import { DEFAULT_WORKTREE_COPY, models, permissionModes, type AgentRow, type AgentStatus, type Integration, type Project } from "../types";
import { InlineText } from "./Markdown";
import { COMPACT_WINDOWS } from "./ContextView";
import { ProjectMark, projectIconFromFile } from "./Sidebar";

export type SettingsTab = "agents" | "usage" | "projects" | "modules" | "general";

const nav: { id: SettingsTab; label: string; icon: typeof Bot }[] = [
  { id: "agents", label: "Agents", icon: Bot },
  { id: "usage", label: "Usage", icon: ChartColumn },
  { id: "projects", label: "Projects", icon: FolderKanban },
  { id: "modules", label: "Modules", icon: Blocks },
  { id: "general", label: "General", icon: SlidersHorizontal },
];

const knownAgents = [
  { id: "claude", name: "Claude Code", vendor: "Anthropic", install: "npm install -g @anthropic-ai/claude-code", supported: true },
  { id: "codex", name: "Codex CLI", vendor: "OpenAI", install: "npm install -g @openai/codex", supported: false },
  { id: "gemini", name: "Gemini CLI", vendor: "Google", install: "npm install -g @google/gemini-cli", supported: false },
  { id: "opencode", name: "OpenCode", vendor: "SST", install: "curl -fsSL https://opencode.ai/install | bash", supported: false },
];

export function Settings({ initialTab, currentProject, onClose, onProjectDeleted }: { initialTab?: SettingsTab; currentProject: string; onClose: () => void; onProjectDeleted: (id: string) => void }) {
  const [tab, setTab] = useState<SettingsTab>(initialTab ?? "agents");
  const { snap } = useStore();

  useEffect(() => {
    const k = (e: KeyboardEvent) => e.key === "Escape" && !document.querySelector(".confirm") && onClose();
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, [onClose]);

  return (
    <div className="overlay settings-overlay" onMouseDown={onClose}>
      <div className="settings" role="dialog" aria-label="Settings" onMouseDown={(e) => e.stopPropagation()}>
        <nav className="st-nav" aria-label="Settings sections">
          <div className="st-nav-title">Settings</div>
          {nav.map((n) => (
            <button key={n.id} className={clsx("nav", tab === n.id && "active")} onClick={() => setTab(n.id)} aria-current={tab === n.id}>
              <n.icon size={15} strokeWidth={1.75} />
              <span className="grow">{n.label}</span>
            </button>
          ))}
          <span className="spacer" />
          <div className="st-version">
            Buli {snap.daemon.version}
            {snap.daemon.demo ? " · demo agent" : ""}
          </div>
        </nav>
        <div className="st-main">
          <button className="icon-btn st-close" onClick={onClose} title="Close  esc" aria-label="Close settings">
            <X size={16} />
          </button>
          {tab === "agents" && <AgentsPane />}
          {tab === "usage" && <UsagePane onConnect={() => setTab("agents")} />}
          {tab === "projects" && <ProjectsPane currentProject={currentProject} onProjectDeleted={onProjectDeleted} />}
          {tab === "modules" && <ModulesPane />}
          {tab === "general" && <GeneralPane />}
        </div>
      </div>
    </div>
  );
}

/* ========================================================= Agents */

function AgentsPane() {
  const { snap, act } = useStore();
  const [busy, setBusy] = useState<Record<string, "scanning" | "validating" | undefined>>({});
  const [custom, setCustom] = useState("");
  const row = (id: string) => snap.agents.find((a) => a.id === id);

  const detect = async (id: string, path?: string) => {
    setBusy((b) => ({ ...b, [id]: "scanning" }));
    await act(rpc("agent.detect", { id, path }));
    setBusy((b) => ({ ...b, [id]: undefined }));
  };
  const validate = async (id: string) => {
    setBusy((b) => ({ ...b, [id]: "validating" }));
    await act(rpc("agent.validate", { id }));
    setBusy((b) => ({ ...b, [id]: undefined }));
  };
  const scanAll = () => Promise.all(knownAgents.map((a) => detect(a.id)));

  return (
    <div className="st-pane">
      <header className="st-head">
        <h2>Agents</h2>
        <p>Command-line agents on this Mac. Detection looks for the binary on your PATH; validation checks you're signed in. Buli drives Claude Code today; the others are detected only.</p>
      </header>

      <div className="st-toolbar">
        <button className="btn sm" onClick={scanAll}>
          <RefreshCw size={12} /> {snap.agents.length ? "Scan again" : "Detect installed CLIs"}
        </button>
        <span className="muted" style={{ fontSize: 13 }}>
          Looks in $PATH, /opt/homebrew/bin, /usr/local/bin, ~/.local/bin
        </span>
      </div>

      <div className="agents">
        {knownAgents.map((a) => {
          const r: AgentRow | undefined = row(a.id);
          const status: AgentStatus = busy[a.id] ?? r?.status ?? "unknown";
          const isDefault = snap.defaultAgent === a.id;
          const label: Record<AgentStatus, string> = {
            unknown: "Not checked",
            scanning: "Looking for the binary…",
            "not-found": "Not installed",
            found: a.supported ? "Installed — not validated yet" : "Installed",
            validating: "Validating…",
            ready: "Ready",
            error: a.supported ? "Needs attention" : "Detected, not driven by Buli",
          };
          return (
            <div key={a.id} className={clsx("agent", status)} data-agent={a.id}>
              <div className="ag-icon">
                <Terminal size={15} strokeWidth={1.75} />
              </div>
              <div className="ag-body">
                <div className="ag-title">
                  {a.name}
                  <span className="ag-vendor">{a.vendor}</span>
                  {isDefault && <span className="ag-default">Default</span>}
                </div>
                <div className="ag-status">
                  <i className={clsx("ag-dot", status)} />
                  {label[status]}
                  {r?.version && <span className="ag-meta">v{r.version}</span>}
                  {r?.binPath && <span className="ag-meta mono">{r.binPath}</span>}
                </div>
                {status === "ready" && r && (
                  <div className="ag-detail">
                    {r.account} · <b>{r.plan}</b> plan{r.checkedAt ? ` · checked ${ago(r.checkedAt)}` : ""}
                  </div>
                )}
                {status === "error" && r?.error && (
                  <div className="ag-detail err">
                    <InlineText text={r.error} />
                  </div>
                )}
                {status === "not-found" && (
                  <div className="ag-detail">
                    Install with <code>{a.install}</code>
                  </div>
                )}
              </div>
              <div className="ag-actions">
                {(status === "unknown" || status === "not-found") && (
                  <button className="btn sm" onClick={() => detect(a.id)}>
                    Detect
                  </button>
                )}
                {a.supported && (status === "found" || status === "error") && (
                  <button className="btn sm primary" onClick={() => validate(a.id)}>
                    Validate
                  </button>
                )}
                {(status === "scanning" || status === "validating") && <span className="spin-dot" />}
                {status === "ready" && !isDefault && (
                  <button className="btn sm" onClick={() => act(rpc("agent.setDefault", { id: a.id }))}>
                    Use by default
                  </button>
                )}
                {status === "ready" && isDefault && <Check size={15} style={{ color: "var(--green)" }} />}
              </div>
            </div>
          );
        })}
      </div>

      <div className="st-sub">
        <h3>Custom Claude binary</h3>
        <p>Using a wrapper or a non-standard install? Point Buli at it directly.</p>
        <div className="st-inline">
          <input className="mono-input st-input" value={custom} onChange={(e) => setCustom(e.target.value)} placeholder="/path/to/claude" aria-label="Path to the Claude binary" onKeyDown={(e) => e.key === "Enter" && custom.trim() && detect("claude", custom.trim())} />
          <button className="btn sm" disabled={!custom.trim()} onClick={() => detect("claude", custom.trim())}>
            Use this binary
          </button>
        </div>
      </div>
    </div>
  );
}

/* ========================================================= Usage */

const windowLabel: Record<string, { label: string; note?: string }> = {
  five_hour: { label: "Current session", note: "5-hour window" },
  seven_day: { label: "This week · all models" },
  seven_day_opus: { label: "This week · Opus" },
  seven_day_sonnet: { label: "This week · Sonnet" },
};

function UsagePane({ onConnect }: { onConnect: () => void }) {
  const { snap } = useStore();
  const u = snap.usage;
  const claude = snap.agents.find((a) => a.id === "claude");
  const max = Math.max(0.0001, ...u.daily);
  const trend = u.month.previousCost > 0 ? Math.round(((u.month.cost - u.month.previousCost) / u.month.previousCost) * 100) : null;
  const order = ["five_hour", "seven_day", "seven_day_opus", "seven_day_sonnet"];
  const windows = [...u.windows].sort((a, b) => (order.indexOf(a.window) + 99) % 99 - ((order.indexOf(b.window) + 99) % 99));

  if (claude?.status !== "ready" && u.windows.length === 0 && u.month.turns === 0)
    return (
      <div className="st-pane">
        <header className="st-head">
          <h2>Usage</h2>
        </header>
        <div className="st-empty">
          <b>Connect Claude Code to see your usage</b>
          Quota windows are reported by the CLI as you use it; tokens and cost are counted from your sessions.
          <button className="btn sm" onClick={onConnect}>
            Go to Agents
          </button>
        </div>
      </div>
    );

  return (
    <div className="st-pane">
      <header className="st-head">
        <h2>Usage</h2>
        <p>
          Claude Code{claude?.plan ? ` · ${claude.plan} plan` : ""}
          {windows[0] ? ` · updated ${ago(Math.max(...windows.map((w) => w.observedAt)))}` : ""}
        </p>
      </header>

      {windows.length === 0 ? (
        <div className="st-empty" style={{ marginTop: 18 }}>
          <b>No quota data yet</b>
          Limits appear after the first message of a session — the CLI reports them with each reply.
        </div>
      ) : (
        <div className="usage-limits">
          {windows.map((w) => {
            const pct = Math.round(w.utilization * 100);
            const meta = windowLabel[w.window] ?? { label: w.window.replace(/_/g, " ") };
            return (
              <div key={w.window} className="limit" data-window={w.window}>
                <div className="limit-top">
                  <span className="limit-label">
                    {meta.label}
                    {meta.note && <em>{meta.note}</em>}
                  </span>
                  <span className="limit-pct">{pct}%</span>
                </div>
                <div className={clsx("limit-bar", pct >= 80 && "hot")} role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100} aria-label={meta.label}>
                  <i style={{ width: `${Math.min(100, pct)}%` }} />
                </div>
                <div className="limit-reset">{w.resetsAt ? `Resets ${dateLabel(w.resetsAt)}` : ""}</div>
              </div>
            );
          })}
        </div>
      )}

      <div className="st-sub">
        <h3>Last 30 days in Buli</h3>
        <div className="kpis st-kpis">
          <div className="kpi">
            <div className="k">Tokens</div>
            <div className="v">{tokens(u.month.tokens)}</div>
          </div>
          <div className="kpi">
            <div className="k">Sessions</div>
            <div className="v">{u.month.sessions}</div>
          </div>
          <div className="kpi">
            <div className="k">API-equivalent</div>
            <div className="v">${u.month.cost.toFixed(2)}</div>
          </div>
          <div className="kpi">
            <div className="k">Trend</div>
            <div className="v" style={{ fontSize: 16 }}>
              {trend === null ? "—" : `${trend >= 0 ? "+" : ""}${trend}% vs previous`}
            </div>
          </div>
        </div>
        <div className="daily" aria-label="Tokens per day, last 30 days">
          {u.daily.map((v, i) => (
            <div key={i} className="day" title={`${v.toFixed(2)} M tokens`}>
              <i style={{ height: `${Math.max(2, (v / max) * 100)}%` }} />
            </div>
          ))}
        </div>
        <div className="daily-axis">
          <span>30 days ago</span>
          <span>Today</span>
        </div>
      </div>

      <div className="st-two">
        <Breakdown title="By space" rows={u.byProject} />
        <Breakdown title="By model" rows={u.byModel} />
      </div>
    </div>
  );
}

function Breakdown({ title, rows }: { title: string; rows: { name: string; share: number }[] }) {
  return (
    <div className="st-sub">
      <h3>{title}</h3>
      {rows.length === 0 && <p>No usage recorded yet.</p>}
      {rows.map((r) => (
        <div key={r.name} className="bd-row">
          <span className="bd-name">{r.name}</span>
          <span className="bd-bar">
            <i style={{ width: `${r.share}%` }} />
          </span>
          <span className="bd-pct">{r.share}%</span>
        </div>
      ))}
    </div>
  );
}

/* ========================================================= Projects */

function ProjectsPane({ currentProject, onProjectDeleted }: { currentProject: string; onProjectDeleted: (id: string) => void }) {
  const { snap, act } = useStore();
  const [editing, setEditing] = useState<string | null>(null);
  const [draft, setDraft] = useState<{ name: string; org: string; icon: string | null }>({ name: "", org: "", icon: null });
  const iconInput = useRef<HTMLInputElement>(null);
  const [confirm, setConfirm] = useState<Project | null>(null);
  const [typed, setTyped] = useState("");

  const stats = (pid: string) => {
    const fams = snap.families.filter((f) => f.projectId === pid);
    const fIds = new Set(fams.map((f) => f.id));
    const sIds = new Set(snap.sections.filter((s) => fIds.has(s.familyId)).map((s) => s.id));
    const n = snap.sessions.filter((s) => sIds.has(s.sectionId)).length;
    const repos = [...new Set(fams.map((f) => f.repo).filter(Boolean))];
    return { spaces: fams.length, sessions: n, repos };
  };

  return (
    <div className="st-pane">
      <header className="st-head">
        <h2>Projects</h2>
        <p>Each project has its own spaces, repositories and sessions.</p>
      </header>

      <div className="proj-list">
        {snap.projects.map((pr) => {
          const st = stats(pr.id);
          const isEditing = editing === pr.id;
          return (
            <div key={pr.id} className="proj-row" data-project={pr.name}>
              {isEditing ? (
                <button className="proj-icon-btn" title="Choose an icon" aria-label="Choose project icon" onClick={() => iconInput.current?.click()}>
                  <ProjectMark name={draft.name || pr.name} icon={draft.icon} />
                </button>
              ) : (
                <ProjectMark name={pr.name} icon={pr.icon} />
              )}
              {isEditing ? (
                <div className="proj-edit">
                  <input autoFocus value={draft.name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} placeholder="Name" aria-label="Project name" />
                  <input className="mono-input" value={draft.org} onChange={(e) => setDraft({ ...draft, org: e.target.value })} placeholder="github.com/org" aria-label="Organisation" />
                </div>
              ) : (
                <div className="proj-info">
                  <div className="proj-n">
                    {pr.name}
                    {pr.id === currentProject && <span className="ag-default">Current</span>}
                  </div>
                  <div className="proj-s">
                    {pr.org ?? "No organisation"} · {st.spaces} space{st.spaces === 1 ? "" : "s"} · {st.sessions} session{st.sessions === 1 ? "" : "s"}
                    {st.repos.length > 0 && <> · {st.repos.join(", ")}</>}
                  </div>
                </div>
              )}
              <div className="ag-actions">
                {isEditing ? (
                  <>
                    {draft.icon ? (
                      <button className="btn sm" onClick={() => setDraft({ ...draft, icon: null })}>
                        Remove icon
                      </button>
                    ) : (
                      <button className="btn sm" onClick={() => iconInput.current?.click()}>
                        Choose icon
                      </button>
                    )}
                    <button className="btn sm" onClick={() => setEditing(null)}>
                      Cancel
                    </button>
                    <button
                      className="btn sm primary"
                      disabled={!draft.name.trim()}
                      onClick={async () => {
                        await act(rpc("project.update", { id: pr.id, name: draft.name.trim(), org: draft.org.trim(), icon: draft.icon }), "Project saved");
                        setEditing(null);
                      }}
                    >
                      Save
                    </button>
                  </>
                ) : (
                  <>
                    <button
                      className="btn sm"
                      onClick={() => {
                        setEditing(pr.id);
                        setDraft({ name: pr.name, org: pr.org ?? "", icon: pr.icon ?? null });
                      }}
                    >
                      Edit
                    </button>
                    <button
                      className="icon-btn danger"
                      title={snap.projects.length === 1 ? "You need at least one project" : "Delete project"}
                      aria-label={`Delete ${pr.name}`}
                      disabled={snap.projects.length === 1}
                      onClick={() => {
                        setConfirm(pr);
                        setTyped("");
                      }}
                    >
                      <Trash2 size={14} strokeWidth={1.75} />
                    </button>
                  </>
                )}
              </div>
            </div>
          );
        })}
      </div>

      <input
        ref={iconInput}
        type="file"
        accept="image/png,image/jpeg,image/svg+xml,image/webp,image/gif"
        hidden
        onChange={async (e) => {
          const file = e.target.files?.[0];
          e.target.value = "";
          if (!file) return;
          const icon = await act(projectIconFromFile(file));
          if (icon) setDraft((d) => ({ ...d, icon }));
        }}
      />

      {snap.projects.map((pr) => (
        <ProjectIntegrations key={pr.id} project={pr} />
      ))}

      {snap.projects.map((pr) => (
        <ProjectEnvironment key={pr.id} project={pr} />
      ))}

      {snap.projects.map((pr) => (
        <ProjectWorktreeCopy key={pr.id} project={pr} />
      ))}

      {snap.projects.map((pr) => (
        <ProjectRules key={pr.id} id={pr.id} name={pr.name} />
      ))}

      {confirm && (
        <div className="confirm" onMouseDown={() => setConfirm(null)}>
          <div className="confirm-box" role="alertdialog" aria-label="Delete project" onMouseDown={(e) => e.stopPropagation()}>
            <h3>Delete “{confirm.name}”?</h3>
            <p>
              This removes its {stats(confirm.id).spaces} spaces and {stats(confirm.id).sessions} sessions from Buli. Repositories and worktrees on disk are not touched.
            </p>
            <label className="ns-field">
              <span>Type the project name to confirm</span>
              <input autoFocus value={typed} onChange={(e) => setTyped(e.target.value)} placeholder={confirm.name} aria-label="Project name confirmation" />
            </label>
            <div className="confirm-foot">
              <button className="btn sm" onClick={() => setConfirm(null)}>
                Cancel
              </button>
              <button
                className="btn sm danger-btn"
                disabled={typed !== confirm.name}
                onClick={async () => {
                  const id = confirm.id;
                  setConfirm(null);
                  const ok = await act(rpc("project.delete", { id }).then(() => true), "Project deleted");
                  if (ok) onProjectDeleted(id);
                }}
              >
                Delete project
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

/* ========================================================= General */

/* ========================================================= Modules */

function ModulesPane() {
  const { snap, act } = useStore();
  const state = snap.settings.modules;
  const set = (id: string, name: string, on: boolean, undo = true) =>
    act(rpc("settings.set", { key: "modules", value: { ...state, [id]: on } }), `${name} turned ${on ? "on" : "off"}`, undo ? { label: "Undo", run: () => void set(id, name, !on, false) } : undefined);
  return (
    <div className="st-pane">
      <header className="st-head">
        <h2>Modules</h2>
        <p>Optional parts of Buli, available in Development spaces. Turn off the ones you don't use.</p>
      </header>
      <div className="mods">
        {allModules.map((m) => {
          const on = moduleOn(state, m.id);
          return (
            <div key={m.id} className={clsx("mod", !on && "off")} data-module={m.id}>
              <div className="mod-icon">
                <m.icon size={15} strokeWidth={1.75} />
              </div>
              <div className="mod-body">
                <div className="mod-title">
                  {m.name}
                  {on && m.nav.hint && <kbd>{m.nav.hint}</kbd>}
                </div>
                <div className="mod-desc">{m.description}</div>
                {!on && m.offNote && <div className="mod-off">{m.offNote}</div>}
              </div>
              <button className="mod-ctl" role="switch" aria-checked={on} aria-label={m.name} onClick={() => set(m.id, m.name, !on)}>
                {on ? "On" : "Off"}
                <span className={clsx("switch", on && "on")}>
                  <i />
                </span>
              </button>
            </div>
          );
        })}
      </div>
      <p className="rules-p">A module that is off disappears from the sidebar, the command palette and the shortcuts. Its data is kept and comes back when you turn it on again.</p>
    </div>
  );
}

function GeneralPane() {
  const { snap, act } = useStore();
  const theme = snap.settings.theme;
  const [confirmQuit, setConfirmQuit] = useState(false);
  const [toolsLeftOut, setToolsLeftOut] = useState(snap.settings.childDisallowedTools.join(", "));
  return (
    <div className="st-pane">
      <header className="st-head">
        <h2>General</h2>
      </header>
      <div className="ns-field" style={{ marginTop: 20 }}>
        <span>Theme</span>
        <div className="theme-picks">
          {(["light", "dark"] as const).map((t) => (
            <button key={t} className={clsx("theme-pick", t, theme === t && "on")} aria-pressed={theme === t} onClick={() => act(rpc("settings.set", { key: "theme", value: t }))}>
              <span className="tp-prev">
                <i />
              </span>
              {t === "light" ? "Light" : "Dark"}
            </button>
          ))}
        </div>
      </div>

      <div className="st-sub">
        <h3>Model for new sessions</h3>
        <div className="ns-field">
          <select className="is-select" value={snap.settings.defaultModel} onChange={(e) => act(rpc("settings.set", { key: "defaultModel", value: e.target.value }))} aria-label="Model for new sessions">
            {models.map((m) => (
              <option key={m.id} value={m.id}>
                {m.name} · {m.desc}
              </option>
            ))}
          </select>
        </div>
        <p className="rules-p">Sessions that already exist keep their own model.</p>
      </div>

      <div className="st-sub">
        <h3>Tools left out of child sessions</h3>
        <div className="ns-field">
          <input
            className="mono-input st-input"
            value={toolsLeftOut}
            onChange={(e) => setToolsLeftOut(e.target.value)}
            onBlur={() => act(rpc("settings.set", { key: "childDisallowedTools", value: toolPrefixesFromText(toolsLeftOut) }))}
            onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
            placeholder="mcp__betterstack, mcp__playwright"
            aria-label="Tools left out of child sessions"
            spellCheck={false}
            autoComplete="off"
            autoCapitalize="off"
          />
        </div>
        <p className="rules-p">Tool names or prefixes, separated by commas. A session started by another session gets them as disallowed tools, so their definitions stay out of its context. Other sessions keep every tool. Applies the next time a child's Claude starts.</p>
      </div>

      <div className="st-sub">
        <h3>Permissions for new sessions</h3>
        <div className="perm-picks" role="radiogroup" aria-label="Permissions for new sessions">
          {permissionModes.map((m) => (
            <button key={m.id} role="radio" aria-checked={snap.settings.permissionMode === m.id} className={clsx("perm-pick", snap.settings.permissionMode === m.id && "on")} onClick={() => act(rpc("settings.set", { key: "permissionMode", value: m.id }))}>
              <b>{m.name}</b>
              <span>{m.long}</span>
            </button>
          ))}
        </div>
        <p className="rules-p">Each session can be switched from its message box. Sessions that already exist keep their own setting.</p>
        <label className="st-check">
          <input type="checkbox" checked={snap.settings.allowBypass === true} onChange={(e) => act(rpc("settings.set", { key: "allowBypass", value: e.target.checked }))} />
          Offer Bypass permissions in the message box — Claude then runs anything without a single check
        </label>
      </div>

      <div className="st-sub">
        <h3>Context</h3>
        <div className="ns-field">
          <span>Autocompact at</span>
          <select className="is-select" value={String(snap.settings.autoCompactWindow ?? 400000)} onChange={(e) => act(rpc("settings.set", { key: "autoCompactWindow", value: e.target.value === "auto" ? "auto" : Number(e.target.value) }))} aria-label="Autocompact window">
            {COMPACT_WINDOWS.map((w) => (
              <option key={String(w.value)} value={String(w.value)}>
                {w.label}
              </option>
            ))}
          </select>
        </div>
        <p className="rules-p">Claude summarizes older messages as the conversation nears this size, or the model's own limit if smaller. A smaller window uses less of your limit. Applies to every session from its next message; the Context tab of the side panel shows what fills it.</p>
      </div>

      <div className="st-sub">
        <h3>Notifications</h3>
        <label className="st-check">
          <input type="checkbox" checked={snap.settings.notifications !== false} onChange={(e) => act(rpc("settings.set", { key: "notifications", value: e.target.checked }))} />
          Notify me when Claude finishes, asks a question or needs a permission while the window is closed
        </label>
      </div>

      <div className="st-sub">
        <h3>Background service</h3>
        <p>
          Agents, terminals and automations run in a background service, so they keep going when you close the window. Data is stored in <code>{snap.daemon.dataDir}</code>. Started {ago(snap.daemon.startedAt)}.
        </p>
        <button className={clsx("btn sm", confirmQuit && "danger-btn")} onClick={() => (confirmQuit ? act(rpc("daemon.shutdown"), "Background service stopped") : setConfirmQuit(true))} onBlur={() => setConfirmQuit(false)}>
          <Power size={12} /> {confirmQuit ? "Confirm: stop agents and terminals" : "Stop the background service"}
        </button>
      </div>
    </div>
  );
}

/** What "Always allow" has kept for a project. Hidden while there is nothing. */
const sentryText: Record<Integration["status"] | "none", string> = {
  none: "Sign in with Sentry in your browser. No token to paste.",
  connecting: "Waiting for you to finish signing in in your browser…",
  connected: "Feeds Issues & feedback; sessions can query it.",
  expired: "Sentry needs you to sign in again.",
};

const ENV_NAME = /^[A-Za-z_][A-Za-z0-9_]*$/;

/**
 * Variables the sessions of a project start with: a key a script of the repository needs, say.
 * Values are kept in the Keychain and never shown again; this only lists their names.
 */
function ProjectEnvironment({ project }: { project: Project }) {
  const { act } = useStore();
  const [vars, setVars] = useState<{ name: string; updatedAt: number }[]>([]);
  const [name, setName] = useState("");
  const [value, setValue] = useState("");
  const [busy, setBusy] = useState(false);
  const load = useCallback(() => {
    rpc<{ name: string; updatedAt: number }[]>("project.envList", { projectId: project.id })
      .then(setVars)
      .catch(() => {});
  }, [project.id]);
  useEffect(load, [load]);
  const clean = name.trim();
  const exists = vars.some((v) => v.name === clean);
  const save = async () => {
    if (!ENV_NAME.test(clean) || !value || busy) return;
    setBusy(true);
    const ok = await act(rpc("project.envSet", { projectId: project.id, name: clean, value }).then(() => true), exists ? `${clean} replaced` : `${clean} added`);
    setBusy(false);
    if (!ok) return;
    setName("");
    setValue("");
    load();
  };
  const remove = async (n: string) => {
    await act(rpc("project.envDelete", { projectId: project.id, name: n }), `${n} removed`);
    load();
  };
  return (
    <section className="rules" aria-label={`Environment of ${project.name}`}>
      <h3>Environment of {project.name}</h3>
      <p className="rules-p">Variables its sessions start with, such as a key one of the repository's scripts needs. Values are kept in the Keychain and are not shown again. Any session of this project can read them, so prefer keys that can only read.</p>
      <div className="proj-list rules-list">
        {vars.map((v) => (
          <div key={v.name} className="proj-row" data-env={v.name}>
            <div className="proj-info">
              <div className="proj-n mono">{v.name}</div>
              <div className="proj-s">Set {ago(v.updatedAt)}. Hidden.</div>
            </div>
            <div className="ag-actions">
              <button className="btn sm" onClick={() => remove(v.name)} aria-label={`Remove ${v.name}`}>
                Remove
              </button>
            </div>
          </div>
        ))}
        <div className="env-form" role="group" aria-label={`Add a variable to ${project.name}`}>
          <input className="mono-input" value={name} onChange={(e) => setName(e.target.value)} placeholder="NAME" aria-label="Variable name" spellCheck={false} autoComplete="off" autoCapitalize="off" />
          <input className="mono-input" type="password" value={value} onChange={(e) => setValue(e.target.value)} onKeyDown={(e) => e.key === "Enter" && save()} placeholder="Value" aria-label="Variable value" autoComplete="off" />
          <button className="btn sm primary" disabled={!ENV_NAME.test(clean) || !value || busy} onClick={save}>
            {exists ? "Replace" : "Add"}
          </button>
        </div>
      </div>
      <p className="rules-p env-note">{clean && !ENV_NAME.test(clean) ? "A name has letters, digits and underscores, and does not start with a digit." : "A session picks up a change the next time it starts."}</p>
    </section>
  );
}

/** What a project is connected to. */
function ProjectIntegrations({ project }: { project: Project }) {
  const { snap, act } = useStore();
  const sentry = snap.integrations.find((i) => i.projectId === project.id && i.kind === "sentry");
  const status = sentry?.status ?? "none";
  const connect = () => act(rpc("integration.connect", { projectId: project.id, kind: "sentry" }), "Finish signing in to Sentry in your browser");
  return (
    <section className="rules" aria-label={`Integrations of ${project.name}`}>
      <h3>Integrations of {project.name}</h3>
      <p className="rules-p">Outside tools this project is connected to.</p>
      <div className="proj-list rules-list">
        <div className="proj-row" data-integration="sentry">
          <span className="ag-icon" aria-hidden>
            S
          </span>
          <div className="proj-info">
            <div className="proj-n">
              Sentry
              {status === "connected" && <span className="ag-default">Connected</span>}
              {status === "expired" && <span className="ag-default warn">Sign-in expired</span>}
            </div>
            <div className="proj-s">
              {status === "connected" && sentry?.config.org ? `Organisation ${sentry.config.org}. ` : ""}
              {status === "connected" && !sentry?.config.org ? "Choose the organisation to use. " : sentryText[status]}
            </div>
          </div>
          <div className="ag-actions">
            {sentry && status === "connected" && sentry.config.orgs.length > 1 && (
              <select className="is-select" value={sentry.config.org ?? ""} onChange={(e) => e.target.value && act(rpc("integration.setOrg", { id: sentry.id, org: e.target.value }), "Organisation saved")} aria-label="Sentry organisation">
                <option value="">Organisation…</option>
                {sentry.config.orgs.map((o) => (
                  <option key={o} value={o}>
                    {o}
                  </option>
                ))}
              </select>
            )}
            {status !== "connected" && (
              <button className="btn sm primary" onClick={connect}>
                {status === "expired" ? "Reconnect" : status === "connecting" ? "Open sign-in again" : "Connect"}
              </button>
            )}
            {sentry && (
              <button className="btn sm" onClick={() => act(rpc("integration.disconnect", { id: sentry.id }), status === "connecting" ? undefined : "Sentry disconnected. Issues already imported are kept.")}>
                {status === "connecting" ? "Cancel" : "Disconnect"}
              </button>
            )}
          </div>
        </div>
      </div>
    </section>
  );
}

/** Files copied from the repository into every new worktree of the project, unless a space sets its own. */
function ProjectWorktreeCopy({ project }: { project: Project }) {
  const { act } = useStore();
  const saved = project.worktreeCopy ?? DEFAULT_WORKTREE_COPY;
  const [text, setText] = useState(saved);
  useEffect(() => setText(saved), [saved]);
  const dirty = text.trim() !== saved.trim();
  return (
    <section className="rules" aria-label={`Files copied into new worktrees of ${project.name}`}>
      <h3>Files copied into new worktrees of {project.name}</h3>
      <p className="rules-p">
        Files git doesn't track, like <code>.env</code>, copied from the repository when a session gets its worktree. One pattern per line, as in .gitignore. A space can set
        its own list.
      </p>
      <textarea
        className="wt-copy"
        rows={3}
        value={text}
        onChange={(e) => setText(e.target.value)}
        placeholder="Nothing is copied"
        spellCheck={false}
        aria-label={`Patterns for ${project.name}`}
      />
      {dirty && (
        <div className="wt-copy-actions">
          <button className="btn sm" onClick={() => setText(saved)}>
            Cancel
          </button>
          <button className="btn sm primary" onClick={() => act(rpc("project.update", { id: project.id, worktreeCopy: text }), "Saved")}>
            Save
          </button>
        </div>
      )}
    </section>
  );
}

function ProjectRules({ id, name }: { id: string; name: string }) {
  const { act } = useStore();
  const rules = useQuery<string[]>("permission.rules", { projectId: id });
  if (!rules.data?.length) return null;
  return (
    <section className="rules" aria-label={`Always allowed in ${name}`}>
      <h3>Always allowed in {name}</h3>
      <p className="rules-p">Claude runs these without asking, in every session of this project.</p>
      <div className="proj-list rules-list">
        {rules.data.map((rule) => (
          <div key={rule} className="proj-row">
            <code className="rule">{rule}</code>
            <button className="btn sm" onClick={() => act(rpc("permission.removeRule", { projectId: id, rule }), "Rule removed — Claude will ask again")}>
              Remove
            </button>
          </div>
        ))}
      </div>
    </section>
  );
}
