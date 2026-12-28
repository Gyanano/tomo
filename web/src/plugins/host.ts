import { useCallback, useMemo, useState } from "react";
import { usePreferences } from "@/lib/preferences";
import {
  plugins,
  type PluginDescriptor,
  type PluginStorage,
} from "./registry";

export const MAX_PINNED_PLUGINS = 3;
export const MAX_ALIVE_PLUGINS = 3;

export function createPluginStorage(pluginId: string): PluginStorage {
  const prefix = `tomo.plugin.${pluginId}.`;
  return {
    get<T>(key: string, fallback: T): T {
      try {
        const raw = localStorage.getItem(prefix + key);
        if (raw === null) return fallback;
        return JSON.parse(raw) as T;
      } catch {
        return fallback;
      }
    },
    set(key: string, value: unknown): void {
      try {
        localStorage.setItem(prefix + key, JSON.stringify(value));
      } catch {
        /* Storage unavailable or full; ignore. */
      }
    },
    remove(key: string): void {
      try {
        localStorage.removeItem(prefix + key);
      } catch {
        /* Ignore storage errors. */
      }
    },
  };
}

function buildDefaultPluginPrefs(): Record<string, boolean> {
  const defaults: Record<string, boolean> = {};
  for (const plugin of plugins) {
    defaults[`enabled:${plugin.id}`] = plugin.defaultEnabled;
    defaults[`pinned:${plugin.id}`] = plugin.defaultPinned;
  }
  return defaults;
}

const DEFAULT_PLUGIN_PREFS = buildDefaultPluginPrefs();

export interface PluginHostState {
  plugins: readonly PluginDescriptor[];
  enabledPlugins: readonly PluginDescriptor[];
  pinnedPlugins: readonly PluginDescriptor[];
  alivePlugins: readonly PluginDescriptor[];
  activePluginId: string | null;
  effectiveActivePluginId: string | null;
  pinnedCount: number;
  canPinMore: boolean;
  isEnabled: (id: string) => boolean;
  isPinned: (id: string) => boolean;
  setEnabled: (id: string, next: boolean) => void;
  setPinned: (id: string, next: boolean) => void;
  openHub: () => void;
  openPlugin: (id: string) => boolean;
}

export function usePluginHost(): PluginHostState {
  const [prefs, setPrefs] = usePreferences<Record<string, boolean>>(
    "tomo.plugins.v1",
    DEFAULT_PLUGIN_PREFS,
  );
  const [activePluginId, setActivePluginId] = useState<string | null>(null);
  const [alivePluginIds, setAlivePluginIds] = useState<string[]>([]);

  const isEnabled = useCallback(
    (id: string) => prefs[`enabled:${id}`] === true,
    [prefs],
  );

  const isPinned = useCallback(
    (id: string) => prefs[`pinned:${id}`] === true,
    [prefs],
  );

  const enabledPlugins = useMemo(
    () => plugins.filter((p) => prefs[`enabled:${p.id}`] === true),
    [prefs],
  );

  const pinnedPlugins = useMemo(
    () =>
      enabledPlugins
        .filter((p) => prefs[`pinned:${p.id}`] === true)
        .slice(0, MAX_PINNED_PLUGINS),
    [enabledPlugins, prefs],
  );

  const pinnedCount = pinnedPlugins.length;
  const canPinMore = pinnedCount < MAX_PINNED_PLUGINS;

  const effectiveActivePluginId = useMemo(() => {
    if (activePluginId === null) return null;
    return enabledPlugins.some((p) => p.id === activePluginId)
      ? activePluginId
      : null;
  }, [activePluginId, enabledPlugins]);

  const alivePlugins = useMemo(() => {
    const enabledById = new Map(enabledPlugins.map((p) => [p.id, p]));
    const out: PluginDescriptor[] = [];
    for (const id of alivePluginIds) {
      const desc = enabledById.get(id);
      if (desc) out.push(desc);
    }
    return out;
  }, [alivePluginIds, enabledPlugins]);

  const setEnabled = useCallback((id: string, next: boolean) => {
    setPrefs((prev) => ({ ...prev, [`enabled:${id}`]: next }));
    if (!next) {
      setAlivePluginIds((prev) => prev.filter((item) => item !== id));
      setActivePluginId((prev) => (prev === id ? null : prev));
    }
  }, [setPrefs]);

  const setPinned = useCallback(
    (id: string, next: boolean) => {
      setPrefs((prev) => {
        if (next && prev[`pinned:${id}`] !== true) {
          const currentPinnedCount = plugins.filter(
            (p) => prev[`enabled:${p.id}`] === true && prev[`pinned:${p.id}`] === true,
          ).length;
          if (currentPinnedCount >= MAX_PINNED_PLUGINS) {
            return prev;
          }
        }
        return { ...prev, [`pinned:${id}`]: next };
      });
    },
    [setPrefs],
  );

  const openHub = useCallback(() => {
    setActivePluginId(null);
  }, []);

  const openPlugin = useCallback(
    (id: string): boolean => {
      if (!isEnabled(id)) return false;
      setActivePluginId(id);
      setAlivePluginIds((prev) => {
        const next = [id, ...prev.filter((item) => item !== id)];
        return next.slice(0, MAX_ALIVE_PLUGINS);
      });
      return true;
    },
    [isEnabled],
  );

  return {
    plugins,
    enabledPlugins,
    pinnedPlugins,
    alivePlugins,
    activePluginId,
    effectiveActivePluginId,
    pinnedCount,
    canPinMore,
    isEnabled,
    isPinned,
    setEnabled,
    setPinned,
    openHub,
    openPlugin,
  };
}
