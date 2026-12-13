import { MessageCircleDashed, RotateCcw, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { rpc } from "../api";
import { useStore } from "../store";
import type { Attachment, Family, SessionOptions } from "../types";
import { Composer } from "./Composer";
import { ChatBody, ChatComposer } from "./SideChat";

/**
 * A quick conversation with Claude that leaves nothing behind: no project, no files, no memory,
 * and nothing saved by Claude Code or by Buli. The chat exists while this dialog is open; closing
 * it (or starting over) deletes it.
 */
export function EphemeralChat({ family, onClose }: { family: Family; onClose: () => void }) {
  const { snap, act } = useStore();
  const [chatId, setChatId] = useState<string | null>(null);
  const chat = snap.ephemeralChats?.find((c) => c.id === chatId) ?? null;
  // The chat to delete when the dialog goes away, however it goes.
  const live = useRef<string | null>(null);
  const drop = () => {
    if (live.current) rpc("session.delete", { id: live.current, removeWorktree: false }).catch(() => {});
    live.current = null;
  };
  useEffect(() => drop, []);
  useEffect(() => {
    window.addEventListener("pagehide", drop);
    return () => window.removeEventListener("pagehide", drop);
  }, []);

  const restart = () => {
    drop();
    setChatId(null);
  };
  const send = async (text: string, options?: SessionOptions, attachments?: Attachment[], whenBusy?: "interrupt" | "queue") => {
    let id = live.current;
    if (!id) {
      const r = await act(rpc<{ id: string }>("ephemeral.create", { spaceId: family.id, ...(options ?? {}) }));
      if (!r) return;
      id = live.current = r.id;
      setChatId(id);
    }
    await act(rpc("session.send", { id, text, ...(attachments?.length ? { attachments } : {}), ...(whenBusy ? { whenBusy } : {}) }));
  };

  return (
    <div className="overlay" onMouseDown={onClose}>
      <div
        className="dialog eph"
        role="dialog"
        aria-label="Ephemeral chat"
        onMouseDown={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          // Escape first closes a menu of the message box or stops Claude; then it closes the chat.
          if (e.key === "Escape" && !e.defaultPrevented && chat?.status !== "running") onClose();
        }}
      >
        <div className="dlg-head eph-head">
          <MessageCircleDashed size={15} strokeWidth={1.75} />
          <span className="eph-title">Ephemeral chat</span>
          <span className="eph-sub">Not saved · no project, files or memory</span>
          <span className="spacer" />
          <button className="icon-btn sm" title="Start over" aria-label="Start over" onClick={restart} disabled={!chatId}>
            <RotateCcw size={13} strokeWidth={1.75} />
          </button>
          <button className="icon-btn sm" title="Close and forget  Esc" aria-label="Close" onClick={onClose}>
            <X size={14} />
          </button>
        </div>
        {chat ? (
          <ChatBody key={chat.id} chat={chat} />
        ) : (
          <div className="ichat-empty">
            <b>Ask anything</b>
            <p>Claude answers without your project, your files or anything it remembers. The conversation is gone when you close this.</p>
          </div>
        )}
        <div className="ichat-foot">
          {chat ? <ChatComposer key={chat.id} chat={chat} onSend={send} placeholder="Ask anything…" /> : <Composer key={chatId ?? "new"} startModel="opus" onSend={send} placeholder="Ask anything…" autoFocus />}
        </div>
      </div>
    </div>
  );
}
