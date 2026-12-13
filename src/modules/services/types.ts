export type ServiceState = "started" | "listening" | "stopped";

export interface Service {
  name: string;
  port: number | null;
  command: string | null;
  state: ServiceState;
  envId: string | null;
}

export interface Ticket {
  name: string;
  folder: string;
  slot: number;
  redisDb: number;
  services: Service[];
}

export interface ServicesList {
  tickets: Ticket[];
}
