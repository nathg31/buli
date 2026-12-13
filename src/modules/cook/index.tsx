import { Ticket } from "lucide-react";
import type { BuliModule, ScreenProps } from "../types";
import { Cook } from "./Cook";
import "./styles.css";

function Screen({ space, state, setState }: ScreenProps) {
  return <Cook spaceId={space.id} state={state} setState={setState} />;
}

export const cook: BuliModule = {
  id: "cook",
  name: "Tickets",
  description: "The tickets worked with let-him-cook: where each stands, its self-review, its pull requests and the review threads to triage.",
  offNote: "The .cook folders are kept.",
  icon: Ticket,
  spaces: "all",
  Screen,
  nav: { label: "Tickets", slot: "list" },
  commands: [{ id: "cook", label: "Go to Tickets", icon: Ticket, run: (ctx) => ctx.open("cook") }],
};
