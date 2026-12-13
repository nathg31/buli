import { Server } from "lucide-react";
import type { BuliModule, ScreenProps } from "../types";
import { Services } from "./Services";
import { SessionServices } from "./SessionServices";
import "./styles.css";

function Screen({ space }: ScreenProps) {
  return <Services space={space} />;
}

export const services: BuliModule = {
  id: "services",
  name: "Services",
  description: "The slot and ports of each ticket folder, and its services started and stopped from here, with their logs.",
  offNote: "Services started from here keep running.",
  icon: Server,
  spaces: "all",
  Screen,
  nav: { label: "Services", slot: "list" },
  commands: [{ id: "services", label: "Go to Services", icon: Server, run: (ctx) => ctx.open("services") }],
  SessionDetails: SessionServices,
};
