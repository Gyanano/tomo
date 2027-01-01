import { useSyncExternalStore } from "react";
import { fetchEngineModels, fetchKnownModels } from "./api";
import type { EngineModel } from "./types";

/** What Tomo knows about the models of one engine. The engine itself names them. */
export interface EngineCatalog {
  models: EngineModel[];
  loading: boolean;
  /** Why the last question failed. */
  error: string;
}

const NOTHING: EngineCatalog = { models: [], loading: false, error: "" };

let catalog: Readonly<Record<string, EngineCatalog>> = {};
let token: string | null = null;
const listeners = new Set<() => void>();

function set(driver: string, next: Partial<EngineCatalog>) {
  catalog = { ...catalog, [driver]: { ...engineCatalog(driver), ...next } };
  listeners.forEach((tell) => tell());
}

export function engineCatalog(driver: string): EngineCatalog {
  return catalog[driver] ?? NOTHING;
}

/** Draws the component again when a list of models arrives. */
export function useCatalog(): Readonly<Record<string, EngineCatalog>> {
  return useSyncExternalStore(
    (tell) => {
      listeners.add(tell);
      return () => listeners.delete(tell);
    },
    () => catalog,
  );
}

/** Takes the lists that the kernel has already. Starts no engine. */
export async function startCatalog(nextToken: string | null): Promise<void> {
  token = nextToken;
  if (!token) return;
  try {
    const { engines } = await fetchKnownModels(token);
    for (const [driver, models] of Object.entries(engines)) set(driver, { models });
  } catch {
    // The pickers ask again.
  }
}

/** Asks for the models of an engine. The kernel keeps its answer for hours, unless `refresh`. */
export async function loadModels(driver: string, refresh = false): Promise<void> {
  if (!token || engineCatalog(driver).loading) return;
  set(driver, { loading: true });
  try {
    const { models, error } = await fetchEngineModels(token, driver, refresh);
    set(driver, { models, error: error ?? "", loading: false });
  } catch (e) {
    set(driver, { error: e instanceof Error ? e.message : String(e), loading: false });
  }
}
