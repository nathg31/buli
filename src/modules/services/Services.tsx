import clsx from "clsx";
import { Play, ScrollText, Square } from "lucide-react";
import { useEffect, useState } from "react";
import { rpc } from "../../api";
import { TerminalView } from "../../components/RunPanel";
import { useQuery, useStore } from "../../store";
import type { Family } from "../../types";
import { canStart, portsOf, stateLabel } from "./model";
import type { Service, ServicesList, Ticket } from "./types";

const POLL_MS = 3000;

export function Services({ space }: { space: Family }) {
  const { snap, act } = useStore();
  const list = useQuery<ServicesList>("services.list", { spaceId: space.id });
  const [logsEnvId, setLogsEnvId] = useState<string>();
  const [starting, setStarting] = useState<string[]>([]);

  useEffect(() => {
    const timer = setInterval(list.reload, POLL_MS);
    return () => clearInterval(timer);
  }, [list.reload]);

  const start = async (ticket: Ticket, service: Service) => {
    const key = `${ticket.name}/${service.name}`;
    setStarting((keys) => [...keys, key]);
    const started = await act(rpc<{ envId: string }>("services.start", { spaceId: space.id, ticket: ticket.name, service: service.name }));
    setStarting((keys) => keys.filter((k) => k !== key));
    if (started) setLogsEnvId(started.envId);
    list.reload();
  };
  const stop = async (ticket: Ticket, service: Service) => {
    await act(rpc("services.stop", { spaceId: space.id, ticket: ticket.name, service: service.name }));
    list.reload();
  };

  const tickets = list.data?.tickets ?? [];
  return (
    <section className="sv" aria-label="Services">
      <header className="sv-head" data-tauri-drag-region>
        <h2>Services</h2>
        <span>{space.name}</span>
      </header>
      <div className="sv-body">
        {list.error && <div className="sv-empty">{list.error}</div>}
        {list.data && tickets.length === 0 && (
          <div className="sv-empty">
            <b>No ticket folders in {space.name}</b>
            The space folder, or its ws folder, must hold .wt/slots.json and ticket folders with a .slot.env.
          </div>
        )}
        {tickets.map((ticket) => (
          <div key={ticket.name} className="sv-ticket" role="group" aria-label={ticket.name}>
            <div className="sv-ticket-head">
              <h3>{ticket.name}</h3>
              <span className="muted">
                Slot {ticket.slot} · Redis DB {ticket.redisDb}
              </span>
              <span className="spacer" />
              <span className="muted">{portsOf(ticket)}</span>
            </div>
            {ticket.services.map((service) => (
              <div key={service.name} className="sv-row" data-service={service.name}>
                <span className={clsx("sv-dot", service.state)} />
                <span className="sv-name">{service.name}</span>
                <span className="sv-port mono">{service.port ?? ""}</span>
                <span className="sv-state muted">{service.command === null ? "Not startable from Buli" : stateLabel[service.state]}</span>
                <span className="spacer" />
                {service.envId && (
                  <button className="btn sm" onClick={() => setLogsEnvId(service.envId!)} aria-label={`Logs of ${service.name} in ${ticket.name}`}>
                    <ScrollText size={12} strokeWidth={1.75} /> Logs
                  </button>
                )}
                {service.state === "started" && (
                  <button className="btn sm" onClick={() => stop(ticket, service)} aria-label={`Stop ${service.name} in ${ticket.name}`}>
                    <Square size={10} fill="currentColor" /> Stop
                  </button>
                )}
                {service.state !== "started" && (
                  <button className="btn sm primary" disabled={!canStart(service, starting.includes(`${ticket.name}/${service.name}`))} onClick={() => start(ticket, service)} aria-label={`Start ${service.name} in ${ticket.name}`}>
                    <Play size={11} fill="currentColor" /> Start
                  </button>
                )}
              </div>
            ))}
          </div>
        ))}
      </div>
      {logsEnvId && (
        <div className="sv-logs">
          <TerminalView key={logsEnvId} envId={logsEnvId} env={snap.envs.find((e) => e.id === logsEnvId)} onStop={() => act(rpc("run.stop", { id: logsEnvId }))} />
        </div>
      )}
    </section>
  );
}
