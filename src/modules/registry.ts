/** Every module shipped with Buli. The only place that knows them by name. */
import type { Family } from "../types";
import { cook } from "./cook";
import { git } from "./git";
import { ide } from "./ide";
import { issues } from "./issues";
import { services } from "./services";
import { todos } from "./todos";
import type { BuliModule } from "./types";

export const allModules: BuliModule[] = [ide, git, issues, todos, services, cook];

/** The daemon fills in the default of the modules the user has not decided on. */
export const moduleOn = (settings: Record<string, boolean> | undefined, id: string) => settings?.[id] !== false;

/** The modules to show in a space: those that are on — in Development spaces, or everywhere for the ones made for every space. */
export function activeModules(settings: Record<string, boolean> | undefined, space: Family | undefined, all: BuliModule[] = allModules): BuliModule[] {
  if (!space) return [];
  return all.filter((m) => (m.spaces === "all" || space.kind === "dev") && moduleOn(settings, m.id));
}
