import { Server } from "lucide-react";
import { useQuery } from "../../store";
import type { Session } from "../../types";
import type { ModuleCtx } from "../types";
import { portsOf, ticketOfFolder } from "./model";
import type { ServicesList } from "./types";

export function SessionServices({ session, ctx, onLeave }: { session: Session; ctx: ModuleCtx; onLeave?: () => void }) {
  const spaceId = ctx.space?.id;
  const list = useQuery<ServicesList>(session.cwd && spaceId ? "services.list" : null, { spaceId });
  const ticket = session.cwd ? ticketOfFolder(list.data?.tickets ?? [], session.cwd) : undefined;
  if (!ticket) return null;
  return (
    <>
      <div className="menu-sep" />
      <button
        className="sd-row sd-btn"
        onClick={() => {
          onLeave?.();
          ctx.open("services");
        }}
        aria-label={`Services of ${ticket.name}`}
      >
        <Server size={14} strokeWidth={1.75} />
        <span className="mono">Slot {ticket.slot}</span>
        <span className="sd-ellipsis muted">{portsOf(ticket)}</span>
      </button>
    </>
  );
}
