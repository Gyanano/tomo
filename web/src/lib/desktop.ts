export interface ActiveBackendInfo {
  base_url: string;
  token: string;
  repo_path: string;
  is_workbench?: boolean;
}

export interface ActiveBackendResponse {
  active: ActiveBackendInfo | null;
  /** Why nothing is active: `git_missing`, or the message of the error. */
  problem?: string | null;
  recent_repos: string[];
}

export interface OpenRepositoryResponse {
  base_url: string;
  token: string;
  repo_path: string;
  recent_repos: string[];
}

export interface DesktopMenuHandlers {
  onNewThread: () => void;
  onOpenRepo: () => void;
  onSettings: () => void;
  onToggleSidebar: () => void;
  onToggleInspector: () => void;
  onCommandPalette: () => void;
}

export const isWindows =
  typeof navigator !== "undefined" && navigator.userAgent.includes("Windows");

/** Shortcut with the main key of the system, for display. */
export function shortcut(key: string): string {
  return isWindows ? `Ctrl+${key}` : `⌘${key}`;
}

export function isTauriRuntime(): boolean {
  return (
    typeof window !== "undefined" &&
    ("__TAURI_INTERNALS__" in window || "__TAURI__" in window)
  );
}

/** On macOS a bar of the page takes the place of the title bar. Windows has its own. */
export const drawsTitlebar = isTauriRuntime() && !isWindows;

/** Gives the title bar of the system the colors of the page. */
export async function setTitlebarTheme(theme: "dark" | "light" | "system"): Promise<void> {
  if (!isTauriRuntime() || !isWindows) return;
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("set_titlebar_theme", { dark: theme === "system" ? null : theme === "dark" }).catch(() => {});
}

/** Gives the icon next to the clock of Windows its words. */
export async function setTrayWords(words: { open: string; quit: string; still_here: string }): Promise<void> {
  if (!isTauriRuntime() || !isWindows) return;
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("set_tray_words", { words }).catch(() => {});
}

export function isNeedsGitInitError(err: unknown): string | null {
  const msg = err instanceof Error ? err.message : String(err);
  if (msg.startsWith("NEEDS_GIT_INIT:")) {
    return msg.slice("NEEDS_GIT_INIT:".length).trim() || null;
  }
  return null;
}

export async function getActiveBackend(): Promise<ActiveBackendResponse> {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<ActiveBackendResponse>("get_active_backend");
}

export async function openRepository(params: {
  path: string;
  autoInit: boolean;
}): Promise<OpenRepositoryResponse> {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<OpenRepositoryResponse>("open_repository", params);
}

export async function pickRepositoryFolder(): Promise<string | null> {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<string | null>("pick_repository_folder");
}

export async function removeRecentRepo(path: string): Promise<string[]> {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<string[]>("remove_recent_repo", { path });
}

export async function setDockBadge(count: number): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("set_dock_badge", { count: Math.max(0, Math.floor(count)) });
  } catch {
    // Best-effort desktop integration.
  }
}

/** Opens the window of a call, or brings the one that is open to the front. */
export async function openCall(bot: string, title: string): Promise<void> {
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("open_call", { bot, title });
}

export async function endCall(): Promise<void> {
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("end_call").catch(() => {});
}

export async function onCallClosed(closed: () => void): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen("call:closed", closed);
}

export async function notifyCall(title: string, body: string, onClick: () => void) {
  if (isTauriRuntime()) {
    const { invoke } = await import("@tauri-apps/api/core");
    if (await invoke<boolean>("notify_call", { title, body })) onClick();
  } else if ("Notification" in window &&
    (Notification.permission === "granted" ||
      (Notification.permission === "default" && await Notification.requestPermission() === "granted"))) {
    const note = new Notification(title, { body });
    note.onclick = () => {
      note.close();
      window.focus();
      onClick();
    };
  }
}

export async function sendDesktopNotification(
  title: string,
  body: string,
): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("send_desktop_notification", { title, body });
  } catch {
    // Best-effort desktop integration.
  }
}

export async function setWebviewZoom(factor: number): Promise<void> {
  const clamped = Number.isFinite(factor)
    ? Math.min(1.25, Math.max(0.9, factor))
    : 1;
  if (isTauriRuntime()) {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("set_webview_zoom", { factor: clamped });
      return;
    } catch {
      // Fall back to CSS zoom below if webview API unavailable.
    }
  }
  if (typeof document !== "undefined") {
    (document.documentElement.style as CSSStyleDeclaration & { zoom?: string }).zoom =
      clamped === 1 ? "" : String(clamped);
  }
}

export type ExternalLinkTarget = "linear_api_key" | "github_token";

export async function openExternalLink(
  target: ExternalLinkTarget,
): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("open_external_link", { target });
  return true;
}

/** Opens a Linear or GitHub ticket in the browser of the user. */
export async function openTicketPage(url: string): Promise<void> {
  if (!isTauriRuntime()) {
    window.open(url, "_blank", "noopener,noreferrer");
    return;
  }
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("open_external_link", { target: url });
}

export async function listenDesktopMenuEvents(
  handlers: DesktopMenuHandlers,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  const unlisteners = await Promise.all([
    listen("menu:new-thread", () => handlers.onNewThread()),
    listen("menu:open-repo", () => handlers.onOpenRepo()),
    listen("menu:settings", () => handlers.onSettings()),
    listen("menu:toggle-sidebar", () => handlers.onToggleSidebar()),
    listen("menu:toggle-inspector", () => handlers.onToggleInspector()),
    listen("menu:command-palette", () => handlers.onCommandPalette()),
  ]);
  return () => {
    for (const unlisten of unlisteners) {
      unlisten();
    }
  };
}
