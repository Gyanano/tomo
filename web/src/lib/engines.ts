import list from "../../../crates/ade-harness/engines.json";

/** An engine that speaks the Agent Client Protocol. The kernel reads the same list. */
export interface AcpEngine {
  id: string;
  name: string;
  vendor: string;
  bins: string[];
  /** Command with which the user signs in. */
  login: string;
  /** It was tried out with TOMO. */
  tested?: boolean;
}

export const ACP_ENGINES: readonly AcpEngine[] = list;

/** Command with which the user signs in to an engine, if there is one. */
export function loginCommand(driver: string): string | undefined {
  if (driver === "claude") return "claude auth login";
  if (driver === "codex") return "codex login";
  return acpEngine(driver)?.login;
}

export function acpEngine(driver: string): AcpEngine | undefined {
  return ACP_ENGINES.find((e) => e.id === driver);
}
