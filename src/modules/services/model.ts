import type { Service, ServiceState, Ticket } from "./types";

export const ticketOfFolder = (tickets: Ticket[], folder: string): Ticket | undefined => tickets.find((t) => folder === t.folder || folder.startsWith(`${t.folder}/`));

export const portsOf = (ticket: Ticket): string => ticket.services.filter((s) => s.port !== null).map((s) => `${s.name} ${s.port}`).join(" · ");

export const stateLabel: Record<ServiceState, string> = {
  started: "Started by Buli",
  listening: "Running elsewhere",
  stopped: "Stopped",
};

export const canStart = (s: Service, startInProgress: boolean): boolean => s.command !== null && s.state === "stopped" && !startInProgress;
