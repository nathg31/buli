import clsx from "clsx";
import { AlertTriangle, ArrowUp, AtSign, Check, ChevronDown, ChevronRight, CornerDownLeft, Mic, Paperclip, Pencil, ScrollText, ShieldCheck, Slash, Square, X } from "lucide-react";
import { useEffect, useMemo, useRef, useState, type MutableRefObject } from "react";
import { pickFiles, rpc, statPaths, upload } from "../api";
import type { SlashCommand } from "../commands";
import { useStore } from "../store";
import { bypassMode, effortName, efforts, models, sessionModes, type Attachment, type QueuedMessage, type Session, type SessionOptions } from "../types";
import { useVoice } from "../useVoice";
import { AttachmentChip } from "./AttachmentChip";

/** Most items one message may carry (the daemon enforces the same limit). */
const MAX_ATTACHMENTS = 20;
/** Largest upload the daemon accepts. Files dropped in the desktop app are passed by path, whatever their size. */
const MAX_UPLOAD = 25 * 1024 * 1024;

/** Lets a drop zone outside the composer (the session chat) hand it files. */
export interface ComposerDrop {
  addPaths: (paths: string[]) => void;
  addFiles: (files: File[]) => void;
  /** Files the daemon already stored and described (a simulator screenshot). */
  addAttachments: (list: Attachment[]) => void;
}

interface Upload {
  id: string;
  name: string;
  kind: Attachment["kind"];
}

const imageExt = (type: string) => ({ "image/jpeg": "jpg", "image/gif": "gif", "image/webp": "webp", "image/heic": "heic", "image/tiff": "tiff" })[type] ?? "png";

interface Props {
  /** `options` carries the model / effort / fast mode / permissions picked in a composer that has no session yet. */
  /** `whenBusy` is set while Claude works: stop and handle the message now, or keep it for after the turn. */
  onSend: (text: string, options?: SessionOptions, attachments?: Attachment[], whenBusy?: "interrupt" | "queue") => void;
  /** Called instead of onSend for commands Buli handles itself (`local`). */
  onCommand?: (name: string, args: string) => void;
  commands?: SlashCommand[];
  /** When set, model / effort / plan act on this session and the draft is saved for it. */
  session?: Session;
  initialDraft?: string;
  initialAttachments?: Attachment[];
  /** Filled in by the composer so a drop zone around it can add files. */
  dropApi?: MutableRefObject<ComposerDrop | null>;
  busy?: boolean;
  onStop?: () => void;
  placeholder?: string;
  autoFocus?: boolean;
  /** Text pushed in from outside (e.g. "Discuss" on an artifact). */
  prefill?: { text: string; n: number };
  /** Messages queued while Claude works, shown on top of the box: send now, edit, or drop. */
  queue?: QueuedMessage[];
  startModel?: string;
  /** Space-level instructions sent along with every new session. */
  context?: { label: string; text: string };
  /** Files offered after typing `@`. */
  files?: () => Promise<string[]>;
  /** Shown above the text; sending is disabled while set (e.g. another conversation of the session is running). */
  blocked?: React.ReactNode;
  /** Nothing can be written (e.g. the session's worktree was removed). */
  disabled?: boolean;
  /** Shown at the end of the bottom bar, after the context chip. */
  extra?: React.ReactNode;
}

export function Composer({ onSend, onCommand, commands = [], session, initialDraft, initialAttachments, dropApi, busy, onStop, placeholder, autoFocus, prefill, context, files, blocked, disabled, queue, extra, startModel }: Props) {
  const { act, toast, snap } = useStore();
  const [text, setText] = useState(initialDraft ?? "");
  const [attachments, setAttachments] = useState<Attachment[]>(initialAttachments ?? []);
  const [uploads, setUploads] = useState<Upload[]>([]);
  const [flash, setFlash] = useState<string>();
  // Mirrors of the state, read by async callbacks (uploads finish after renders).
  const attRef = useRef(attachments);
  attRef.current = attachments;
  const uploadsRef = useRef(uploads);
  uploadsRef.current = uploads;
  const [menu, setMenu] = useState<null | "model" | "effort" | "mode">(null);
  const [cursor, setCursor] = useState(0);
  const [dismissed, setDismissed] = useState(false);
  const [localOpts, setLocalOpts] = useState<SessionOptions>({ model: startModel, effort: "medium", fast: false, permissionMode: snap.settings.permissionMode ?? "auto" });
  const [fileList, setFileList] = useState<string[] | null>(null);
  const ref = useRef<HTMLTextAreaElement>(null);
  const wrap = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const fileInput = useRef<HTMLInputElement>(null);

  const modelId = session?.model ?? localOpts.model ?? snap.settings.defaultModel;
  const model = models.find((m) => m.id === modelId) ?? { id: modelId, name: modelId, desc: "" };
  const effort = session?.effort ?? localOpts.effort;
  const fast = session ? session.fast === 1 : localOpts.fast;
  const permissionMode = session?.permissionMode ?? localOpts.permissionMode;
  const plan = permissionMode === "plan";
  // What Plan goes back to when it is switched off.
  const baseMode = useRef(snap.settings.permissionMode ?? "auto");
  if (!plan) baseMode.current = permissionMode;
  const modes = [...sessionModes, bypassMode];
  const mode = modes.find((m) => m.id === permissionMode) ?? sessionModes[0];
  const setOpt = (patch: Partial<SessionOptions>) => {
    if (session) act(rpc("session.setOptions", { id: session.id, ...patch }));
    else setLocalOpts((o) => ({ ...o, ...patch }));
  };
  const togglePlan = () => setOpt({ permissionMode: plan ? baseMode.current : "plan" });

  // Menus open upward, or downward when the message box sits near the top of the window (Home).
  const [down, setDown] = useState(false);
  useEffect(() => {
    if (menu) setDown((wrap.current?.getBoundingClientRect().top ?? 999) < 340);
  }, [menu]);

  // Number keys pick an item while a menu is open, like the shortcuts shown in it.
  useEffect(() => {
    if (!menu) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        setMenu(null);
        ref.current?.focus();
        return;
      }
      const n = Number(e.key);
      if (!n || e.metaKey || e.ctrlKey || e.altKey) return;
      const pick =
        menu === "model" ? models[n - 1] && { model: models[n - 1].id }
        : menu === "effort" ? efforts[n - 1] && { effort: efforts[n - 1].id }
        : sessionModes[n - 1] && { permissionMode: sessionModes[n - 1].id };
      if (!pick) return;
      e.preventDefault();
      setOpt(pick);
      setMenu(null);
      ref.current?.focus();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  });

  // ---- Slash palette: open while the message is a bare "/word" with no space yet.
  const query = /^\/([\w-]*)$/.exec(text)?.[1];
  const matches = useMemo(() => {
    if (query === undefined) return [];
    const q = query.toLowerCase();
    const starts = commands.filter((c) => c.name.startsWith(q));
    const contains = commands.filter((c) => !c.name.startsWith(q) && (c.name.includes(q) || c.description.toLowerCase().includes(q)));
    return [...starts, ...contains];
  }, [query, commands]);

  // ---- File mention: an "@token" right before the caret.
  const mention = /(?:^|\s)@([^\s@]*)$/.exec(text)?.[1];
  const mentionMatches = useMemo(() => {
    if (mention === undefined || !fileList) return [];
    const q = mention.toLowerCase();
    const score = (p: string) => {
      const base = p.split("/").pop()!.toLowerCase();
      return base.startsWith(q) ? 0 : base.includes(q) ? 1 : p.toLowerCase().includes(q) ? 2 : 9;
    };
    return fileList.map((p) => [score(p), p] as const).filter(([s]) => s < 9).sort((a, b) => a[0] - b[0] || a[1].length - b[1].length).slice(0, 8).map(([, p]) => p);
  }, [mention, fileList]);
  useEffect(() => {
    if (mention !== undefined && fileList === null && files) files().then(setFileList).catch(() => setFileList([]));
  }, [mention, fileList, files]);

  const paletteOpen = matches.length > 0 && !dismissed;
  const mentionOpen = !paletteOpen && mentionMatches.length > 0 && !dismissed;
  const openCount = paletteOpen ? matches.length : mentionOpen ? mentionMatches.length : 0;

  useEffect(() => setCursor(0), [query, mention]);
  useEffect(() => {
    listRef.current?.querySelector(".hl")?.scrollIntoView({ block: "nearest" });
  }, [cursor]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.metaKey && !e.ctrlKey && !e.shiftKey && e.key.toLowerCase() === "l") {
        e.preventDefault();
        ref.current?.focus();
      }
    };
    const onDown = (e: MouseEvent) => !wrap.current?.contains(e.target as Node) && setMenu(null);
    window.addEventListener("keydown", onKey);
    window.addEventListener("mousedown", onDown);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("mousedown", onDown);
    };
  }, []);

  useEffect(() => {
    if (!prefill) return;
    setText(prefill.text);
    requestAnimationFrame(() => {
      const el = ref.current;
      if (!el) return;
      el.focus();
      el.setSelectionRange(el.value.length, el.value.length);
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [prefill?.n]);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = el.scrollHeight + "px";
  }, [text]);

  // Unsent text and attachments are saved so they survive a reload or a quit.
  const unsaved = useRef<null | { sessionId: string; text: string; attachments: Attachment[] }>(null);
  useEffect(() => {
    if (!session) return;
    const draft = { sessionId: session.id, text, attachments };
    unsaved.current = draft;
    const t = setTimeout(() => {
      unsaved.current = null;
      rpc("draft.set", draft).catch(() => {});
    }, 350);
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [text, attachments, session?.id]);
  // Leaving the session right after an edit must not lose it.
  useEffect(
    () => () => {
      if (unsaved.current) rpc("draft.set", unsaved.current).catch(() => {});
    },
    [],
  );

  /* ---------- Attachments: chips above the message box ---------- */
  const room = () => MAX_ATTACHMENTS - attRef.current.length - uploadsRef.current.length;
  const tooMany = () => toast(`You can attach up to ${MAX_ATTACHMENTS} items per message.`);
  const addAttachments = (list: Attachment[]) => {
    const current = attRef.current;
    const fresh: Attachment[] = [];
    let dup: string | undefined;
    for (const a of list) {
      if (current.some((c) => c.path === a.path) || fresh.some((c) => c.path === a.path)) dup = a.path;
      else fresh.push(a);
    }
    const free = MAX_ATTACHMENTS - current.length - uploadsRef.current.length;
    if (fresh.length > free) tooMany();
    const next = [...current, ...fresh.slice(0, Math.max(0, free))];
    attRef.current = next;
    setAttachments(next);
    if (dup) {
      setFlash(dup);
      window.setTimeout(() => setFlash((f) => (f === dup ? undefined : f)), 900);
    }
    ref.current?.focus();
  };
  const addPaths = (paths: string[]) => {
    if (!paths.length) return;
    statPaths(paths)
      .then(addAttachments)
      .catch((e) => toast(String(e.message ?? e)));
  };
  const addFiles = (list: File[], pasted = false) => {
    for (const f of list) {
      if (f.size > MAX_UPLOAD) {
        toast(`${f.name || "This file"} is larger than 25 MB and wasn't attached.`);
        continue;
      }
      if (room() <= 0) {
        tooMany();
        break;
      }
      const name = pasted || !f.name ? `Pasted image.${imageExt(f.type)}` : f.name;
      const u: Upload = { id: `${Date.now()}-${Math.random()}`, name, kind: f.type.startsWith("image/") ? "image" : "file" };
      uploadsRef.current = [...uploadsRef.current, u];
      setUploads(uploadsRef.current);
      upload(f, name)
        .then((a) => {
          // Removed while uploading: drop the result.
          if (!uploadsRef.current.some((x) => x.id === u.id)) return;
          uploadsRef.current = uploadsRef.current.filter((x) => x.id !== u.id);
          setUploads(uploadsRef.current);
          addAttachments([a]);
        })
        .catch((e) => {
          uploadsRef.current = uploadsRef.current.filter((x) => x.id !== u.id);
          setUploads(uploadsRef.current);
          toast(String(e.message ?? e));
        });
    }
  };
  const removeAttachment = (path: string) => setAttachments((l) => l.filter((a) => a.path !== path));
  const cancelUpload = (id: string) => {
    uploadsRef.current = uploadsRef.current.filter((x) => x.id !== id);
    setUploads(uploadsRef.current);
  };
  if (dropApi) dropApi.current = { addPaths, addFiles, addAttachments };

  const run = (raw: string, queue = false) => {
    const t = raw.trim();
    if (blocked || disabled) return;
    if (!t && !attRef.current.length) return;
    if (uploadsRef.current.length) return;
    const m = /^\/([\w-]+)\s*([\s\S]*)$/.exec(t);
    const cmd = m && commands.find((c) => c.name === m[1]);
    if (cmd?.local) {
      const [, name, args] = m!;
      if (name === "model") {
        const next = models.find((x) => args && x.id.startsWith(args.toLowerCase()));
        if (next) setOpt({ model: next.id });
        else setMenu("model");
      } else if (name === "plan") togglePlan();
      else onCommand?.(name, args);
    } else {
      if (busy && !session) return;
      const att = attRef.current;
      onSend(t, session ? undefined : localOpts, att.length ? att : undefined, busy ? (queue ? "queue" : "interrupt") : undefined);
      attRef.current = [];
      setAttachments([]);
    }
    setText("");
    setDismissed(false);
  };
  const submit = () => run(text);

  const pick = (c: SlashCommand) => {
    if (c.args) {
      setText(`/${c.name} `);
      ref.current?.focus();
    } else run(`/${c.name}`);
  };
  const pickFile = (p: string) => {
    setText((t) => t.replace(/@([^\s@]*)$/, `@${p} `));
    ref.current?.focus();
  };

  const attach = async () => {
    const paths = await pickFiles();
    if (paths) {
      addPaths(paths);
      ref.current?.focus();
    } else fileInput.current?.click();
  };
  const onBrowserFiles = (list: FileList | null) => {
    addFiles([...(list ?? [])]);
    if (fileInput.current) fileInput.current.value = "";
    ref.current?.focus();
  };

  /* ---------- Push-to-talk: hold right ⌘ (or the mic button), release to insert ---------- */
  // What was said lands in the box, not sent: it can be edited, then sent with ↵.
  const voice = useVoice((spoken) => {
    const next = text.trim() ? `${text.trim()} ${spoken}` : spoken;
    setText(next);
    requestAnimationFrame(() => {
      const el = ref.current;
      if (!el) return;
      el.focus();
      el.setSelectionRange(next.length, next.length);
    });
  });
  const listening = voice.state === "listening";
  const holdTimer = useRef<number>(0);
  const startTalk = () => voice.start();
  useEffect(() => {
    if (voice.error) toast(voice.error);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [voice.error]);
  useEffect(() => {
    const down = (e: KeyboardEvent) => {
      if (e.key === "Escape" && listening) {
        e.preventDefault();
        voice.stop(false);
        return;
      }
      // A bare right ⌘ held for 200 ms starts dictation; ⌘ + another key stays a shortcut.
      if (e.code === "MetaRight" && !e.repeat && !e.altKey && !e.ctrlKey && !e.shiftKey && !document.querySelector(".overlay")) {
        holdTimer.current = window.setTimeout(startTalk, 200);
      } else if (e.code !== "MetaRight") clearTimeout(holdTimer.current);
    };
    const up = (e: KeyboardEvent) => {
      if (e.code !== "MetaRight") return;
      clearTimeout(holdTimer.current);
      if (listening) voice.stop(true);
    };
    window.addEventListener("keydown", down);
    window.addEventListener("keyup", up);
    return () => {
      window.removeEventListener("keydown", down);
      window.removeEventListener("keyup", up);
    };
  });

  // A queued message taken back to edit: its text goes in front of what is typed, its files with it.
  const editQueued = async (q: QueuedMessage) => {
    const back = await act(rpc<{ text?: string; attachments?: Attachment[] }>("queue.remove", { id: q.id }));
    if (!back) return;
    setText((t) => [back.text ?? "", t].filter(Boolean).join("\n"));
    if (back.attachments?.length) {
      const next = [...attRef.current, ...back.attachments.filter((a) => !attRef.current.some((c) => c.path === a.path))];
      attRef.current = next;
      setAttachments(next);
    }
    requestAnimationFrame(() => {
      const el = ref.current;
      el?.focus();
      el?.setSelectionRange(el.value.length, el.value.length);
    });
  };

  return (
    <>
    {!!queue?.length && (
      <div className="queue-bar" role="list" aria-label="Queued messages">
        {queue.map((q) => {
          const files = (q.attachments?.length ?? 0) + (q.excerpts?.length ?? 0);
          return (
            <div key={q.id} className="qb-row" role="listitem">
              <span className="qb-label">Queued</span>
              <span className="qb-text" title={q.text}>
                {q.text || (files ? `${files} file${files > 1 ? "s" : ""}` : "")}
              </span>
              {files > 0 && q.text && (
                <span className="qb-files" title={`${files} attached`}>
                  <Paperclip size={11} />
                  {files}
                </span>
              )}
              <button className="icon-btn sm" onClick={() => act(rpc("queue.sendNow", { id: q.id }))} title="Send now: Claude stops and handles it" aria-label="Send now">
                <CornerDownLeft size={13} />
              </button>
              <button className="icon-btn sm" onClick={() => editQueued(q)} title="Edit: back in the message box" aria-label="Edit">
                <Pencil size={12} />
              </button>
              <button className="icon-btn sm" onClick={() => act(rpc("queue.remove", { id: q.id }), "Queued message removed")} title="Remove" aria-label="Remove">
                <X size={13} />
              </button>
            </div>
          );
        })}
      </div>
    )}
    <div className={clsx("composer", listening && "listening", disabled && "disabled")} ref={wrap}>
      {blocked && (
        <div className="composer-blocked" role="status">
          <span className="dot" />
          {blocked}
        </div>
      )}
      {paletteOpen && (
        <div className="palette" ref={listRef} role="listbox" aria-label="Commands">
          {matches.map((c, i) => (
            <button
              key={c.name}
              role="option"
              aria-selected={i === cursor}
              className={clsx("slash-cmd", i === cursor && "hl")}
              onMouseEnter={() => setCursor(i)}
              onMouseDown={(e) => {
                e.preventDefault();
                pick(c);
              }}
            >
              <span className="cmd-name">
                /{c.name}
                {c.args && <span className="cmd-args"> {c.args}</span>}
              </span>
              <span className="cmd-desc">{c.description}</span>
            </button>
          ))}
          <div className="palette-foot">
            <span>
              <kbd>↑↓</kbd> navigate
            </span>
            <span>
              <kbd>↵</kbd> run
            </span>
            <span>
              <kbd>tab</kbd> complete
            </span>
            <span>
              <kbd>esc</kbd> close
            </span>
          </div>
        </div>
      )}
      {mentionOpen && (
        <div className="palette" ref={listRef} role="listbox" aria-label="Files">
          {mentionMatches.map((f, i) => (
            <button
              key={f}
              role="option"
              aria-selected={i === cursor}
              className={clsx("slash-cmd file", i === cursor && "hl")}
              onMouseEnter={() => setCursor(i)}
              onMouseDown={(e) => {
                e.preventDefault();
                pickFile(f);
              }}
            >
              <span className="cmd-name">{f.split("/").pop()}</span>
              <span className="cmd-desc">{f}</span>
            </button>
          ))}
        </div>
      )}
      {(attachments.length > 0 || uploads.length > 0) && (
        <div className="chips" aria-label="Attachments">
          {attachments.map((a) => (
            <AttachmentChip key={a.path} a={a} flash={flash === a.path} onRemove={() => removeAttachment(a.path)} />
          ))}
          {uploads.map((u) => (
            <AttachmentChip key={u.id} a={u} uploading onRemove={() => cancelUpload(u.id)} />
          ))}
        </div>
      )}
      <textarea
        ref={ref}
        rows={2}
        value={listening ? [text.trim(), voice.transcript].filter(Boolean).join(" ") : text}
        readOnly={listening || disabled}
        autoFocus={autoFocus}
        aria-label="Message"
        placeholder={listening ? "Listening…" : attachments.length ? "Add a message, or send the files as is" : busy && session ? "↵ to send now · ⌘↵ to queue" : (placeholder ?? "Write an instruction…  @ for a file, / for a command")}
        onPaste={(e) => {
          const images = [...e.clipboardData.files].filter((f) => f.type.startsWith("image/"));
          if (!images.length) return;
          e.preventDefault();
          addFiles(images, true);
        }}
        onChange={(e) => {
          setText(e.target.value);
          setDismissed(false);
        }}
        onKeyDown={(e) => {
          if (openCount > 0) {
            if (e.key === "ArrowDown" || e.key === "ArrowUp") {
              e.preventDefault();
              const d = e.key === "ArrowDown" ? 1 : -1;
              setCursor((c) => (c + d + openCount) % openCount);
              return;
            }
            if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
              e.preventDefault();
              if (paletteOpen) e.key === "Tab" ? setText(`/${matches[cursor].name} `) : pick(matches[cursor]);
              else pickFile(mentionMatches[cursor]);
              return;
            }
            if (e.key === "Escape") {
              e.preventDefault();
              setDismissed(true);
              return;
            }
          }
          if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
            e.preventDefault();
            // While Claude works: Enter stops it and handles this now, ⌘Enter queues it for after the turn.
            run(text, e.metaKey);
          }
          if (e.key === "Backspace" && !text && attachments.length && e.currentTarget.selectionStart === 0) {
            e.preventDefault();
            removeAttachment(attachments[attachments.length - 1].path);
          }
        }}
      />
      <div className="composer-bar">
        {listening ? (
          <div className="voice-bar">
            <span className="rec-dot" />
            <span className="wave">
              {voice.levels.map((l, i) => (
                <i key={i} style={{ height: `${Math.max(3, l * 20)}px` }} />
              ))}
            </span>
            <span className="voice-hint">
              {voice.notice || (
                <>
                  Release to insert <kbd>esc</kbd> cancel
                </>
              )}
            </span>
          </div>
        ) : (
          <>
            <button className={menu === "model" || menu === "effort" ? "cbtn on" : "cbtn"} onClick={() => setMenu(menu ? null : "model")} aria-label="Model and effort" aria-haspopup="menu">
              {model.name}
              <span className="dim">{effortName(effort)}</span>
              {fast && <span className="dim">· Fast</span>}
            </button>
            <button className={menu === "mode" ? "cbtn on" : "cbtn"} onClick={() => setMenu(menu === "mode" ? null : "mode")} aria-label="Permissions" aria-haspopup="menu" title="When Claude asks before acting">
              <ShieldCheck size={13} />
              {mode.name}
              <ChevronDown size={12} className="dim" />
            </button>
            {context && (
              <span className="cbtn ctx-chip" title={context.text}>
                <ScrollText size={13} />
                {context.label}
              </span>
            )}
            {extra}
          </>
        )}

        {(menu === "model" || menu === "effort") && (
          <div className={clsx("menu pick-menu", down && "down")} role="menu" aria-label="Model">
            <div className="menu-label">Model · this session</div>
            {models.map((m, i) => (
              <button
                key={m.id}
                role="menuitemradio"
                aria-checked={m.id === model.id}
                className="menu-item"
                onClick={() => {
                  setOpt({ model: m.id });
                  setMenu(null);
                }}
              >
                {m.name}
                <span className="r">{m.id === model.id ? <Check size={14} className="pick-check" /> : i + 1}</span>
              </button>
            ))}
            <div className="menu-sep" />
            <button className={clsx("menu-item", menu === "effort" && "on")} aria-haspopup="menu" aria-expanded={menu === "effort"} onClick={() => setMenu(menu === "effort" ? "model" : "effort")} onMouseEnter={() => setMenu("effort")}>
              Effort
              <span className="r">
                {effortName(effort)}
                <ChevronRight size={13} />
              </span>
            </button>
            <div className="menu-sep" />
            <div className="menu-label">Fast mode</div>
            <button role="menuitemcheckbox" aria-checked={fast} className="menu-item" onClick={() => setOpt({ fast: !fast })} onMouseEnter={() => setMenu("model")}>
              Turn on fast mode
              <span className={clsx("switch r", fast && "on")}>
                <i />
              </span>
            </button>
            {menu === "effort" && (
              <div className="menu pick-sub" role="menu" aria-label="Effort">
                <p className="pick-help">Higher effort means more thorough answers, but takes longer and uses your limits faster.</p>
                {efforts.map((e) => (
                  <button
                    key={e.id}
                    role="menuitemradio"
                    aria-checked={e.id === effort}
                    className="menu-item"
                    onClick={() => {
                      setOpt({ effort: e.id });
                      setMenu(null);
                    }}
                  >
                    {e.name}
                    {e.note && <span className="pick-badge">{e.note}</span>}
                    {e.warn && (
                      <span className="pick-badge warn">
                        <AlertTriangle size={11} />
                        {e.warn}
                      </span>
                    )}
                    <span className="r">{e.id === effort && <Check size={14} className="pick-check" />}</span>
                  </button>
                ))}
              </div>
            )}
          </div>
        )}
        {menu === "mode" && (
          <div className={clsx("menu pick-menu", down && "down")} role="menu" aria-label="Permissions" style={{ left: 120, width: 300 }}>
            <div className="menu-label">Permissions · this session</div>
            {sessionModes.map((m, i) => (
              <button
                key={m.id}
                role="menuitemradio"
                aria-checked={m.id === permissionMode}
                className="menu-item two"
                onClick={() => {
                  setOpt({ permissionMode: m.id });
                  setMenu(null);
                }}
              >
                <span className="two-t">
                  <b>{m.name}</b>
                  <span>{m.desc}</span>
                </span>
                <span className="r">{m.id === permissionMode ? <Check size={14} className="pick-check" /> : i + 1}</span>
              </button>
            ))}
            <div className="menu-sep" />
            <button
              role="menuitemradio"
              aria-checked={permissionMode === "bypass"}
              aria-disabled={!snap.settings.allowBypass}
              className={clsx("menu-item two", !snap.settings.allowBypass && "disabled")}
              onClick={() => {
                if (!snap.settings.allowBypass) return;
                setOpt({ permissionMode: "bypass" });
                setMenu(null);
              }}
            >
              <span className="two-t">
                <b>{bypassMode.name}</b>
                <span>{snap.settings.allowBypass ? bypassMode.desc : "Turn on in Settings"}</span>
              </span>
              <span className="r">{permissionMode === "bypass" && <Check size={14} className="pick-check" />}</span>
            </button>
          </div>
        )}

        <span className="spacer" />
        <button
          className="cbtn icon"
          title="Commands  /"
          aria-label="Commands"
          onClick={() => {
            setText("/");
            setDismissed(false);
            ref.current?.focus();
          }}
        >
          <Slash size={13} />
        </button>
        {files && (
          <button
            className="cbtn icon"
            title="Mention a file  @"
            aria-label="Mention a file"
            onClick={() => {
              setText((t) => `${t}${t && !/\s$/.test(t) ? " " : ""}@`);
              setDismissed(false);
              ref.current?.focus();
            }}
          >
            <AtSign size={14} />
          </button>
        )}
        <button className="cbtn icon" title="Attach files" aria-label="Attach files" onClick={attach}>
          <Paperclip size={14} />
        </button>
        <input ref={fileInput} type="file" multiple hidden onChange={(e) => onBrowserFiles(e.target.files)} />
        <button
          className={clsx("cbtn icon mic", listening && "on")}
          title="Hold to talk — or hold right ⌘"
          aria-label="Hold to talk"
          onPointerDown={(e) => {
            e.preventDefault();
            try {
              e.currentTarget.setPointerCapture(e.pointerId);
            } catch {
              /* capture is best-effort */
            }
            startTalk();
          }}
          onPointerUp={() => listening && voice.stop(true)}
          onPointerCancel={() => voice.stop(false)}
        >
          <Mic size={14} />
        </button>
        {busy && !text.trim() && !attachments.length && !uploads.length ? (
          <button className="send" onClick={onStop} title="Stop" aria-label="Stop">
            <Square size={10} fill="currentColor" />
          </button>
        ) : (
          <button className="send" disabled={(!text.trim() && !attachments.length) || uploads.length > 0 || !!blocked || disabled} onClick={submit} title={uploads.length ? "Waiting for uploads to finish" : busy && session ? "Interrupt and send  ↵   ·   Queue  ⌘↵" : "Send  ↵"} aria-label="Send">
            <ArrowUp size={15} strokeWidth={2.25} />
          </button>
        )}
      </div>
    </div>
    </>
  );
}
