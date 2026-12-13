import { describe, expect, it } from "vitest";
import { canStart, portsOf, ticketOfFolder } from "../modules/services/model";
import type { Service, Ticket } from "../modules/services/types";

const service = (extra: Partial<Service> = {}): Service => ({ name: "cts", port: 8002, command: "./mvnw spring-boot:run", state: "stopped", envId: null, ...extra });
const ticket = (name: string, services: Service[] = []): Ticket => ({ name, folder: `/ws/${name}`, slot: 3, redisDb: 4, services });

describe("which ticket a folder belongs to", () => {
  const tickets = [ticket("VOL-4218"), ticket("VOL-4218-more")];

  it("is the ticket whose folder holds it", () => {
    expect(ticketOfFolder(tickets, "/ws/VOL-4218")?.name).toBe("VOL-4218");
    expect(ticketOfFolder(tickets, "/ws/VOL-4218/cts/src")?.name).toBe("VOL-4218");
    expect(ticketOfFolder(tickets, "/ws/VOL-4218-more/aihub")?.name).toBe("VOL-4218-more");
  });

  it("is none for a folder outside every ticket, even one that starts with a ticket's name", () => {
    expect(ticketOfFolder(tickets, "/ws/main/cts")).toBeUndefined();
    expect(ticketOfFolder(tickets, "/ws/VOL-42180")).toBeUndefined();
  });
});

describe("ports of a ticket", () => {
  it("lists the services that have one, in order", () => {
    expect(portsOf(ticket("VOL-1", [service(), service({ name: "ccs", port: null }), service({ name: "aihub", port: 8004 })]))).toBe("cts 8002 · aihub 8004");
  });

  it("is empty when no service has a port", () => {
    expect(portsOf(ticket("VOL-1", [service({ port: null })]))).toBe("");
  });
});

describe("starting a service", () => {
  it("is possible only when it has a command, nothing runs it and no start is in progress", () => {
    expect(canStart(service(), false)).toBe(true);
    expect(canStart(service({ command: null }), false)).toBe(false);
    expect(canStart(service({ state: "started" }), false)).toBe(false);
    expect(canStart(service({ state: "listening" }), false)).toBe(false);
    expect(canStart(service(), true)).toBe(false);
  });
});
