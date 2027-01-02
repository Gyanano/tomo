import { useCallback, useEffect, useMemo, useState } from "react";
import {
  BookOpen,
  Bug,
  CalendarBlank,
  ChartBar,
  ChartLine,
  CheckSquare,
  Clock,
  Code,
  Columns,
  Database,
  File,
  Files,
  FlowArrow,
  Gauge,
  Globe,
  Image,
  Kanban,
  ListBullets,
  MapTrifold,
  Notebook,
  PencilSimple,
  PuzzlePiece,
  Table,
  TreeStructure,
  Wrench,
  type Icon,
} from "@phosphor-icons/react";
import { fetchPlugins } from "@/lib/api";
import type { TranslateFn, TranslationKey } from "@/lib/i18n";
import type { BrokenPlugin, InstalledPlugin, PluginPanel } from "@/lib/types";

/** Icons that a plugin can name in its manifest. */
const ICONS: Record<string, Icon> = {
  book: BookOpen,
  bug: Bug,
  calendar: CalendarBlank,
  "chart-bar": ChartBar,
  "chart-line": ChartLine,
  check: CheckSquare,
  clock: Clock,
  code: Code,
  columns: Columns,
  database: Database,
  file: File,
  files: Files,
  flow: FlowArrow,
  gauge: Gauge,
  globe: Globe,
  image: Image,
  kanban: Kanban,
  list: ListBullets,
  map: MapTrifold,
  notebook: Notebook,
  pencil: PencilSimple,
  table: Table,
  tree: TreeStructure,
  wrench: Wrench,
};

export const pluginIcon = (name?: string): Icon => (name && ICONS[name]) || PuzzlePiece;

/** Plugins that come with Tomo speak the language of the app. */
const OURS: Record<string, { name: TranslationKey; about: TranslationKey }> = {
  "ui-review": { name: "review.name", about: "review.description" },
};

export function pluginWords(t: TranslateFn, plugin: InstalledPlugin) {
  const ours = plugin.builtin ? OURS[plugin.id] : undefined;
  return ours
    ? { name: t(ours.name), about: t(ours.about) }
    : { name: plugin.name, about: plugin.description };
}

/** A page of a plugin that is switched on. */
export interface PluginPage {
  key: string;
  plugin: InstalledPlugin;
  panel: PluginPanel;
  label: string;
  Icon: Icon;
  /** The user wants it in the rail. */
  pinned: boolean;
}

export function pagesOf(t: TranslateFn, plugin: InstalledPlugin): PluginPage[] {
  return plugin.panels.map((panel) => ({
    key: `${plugin.id}/${panel.id}`,
    plugin,
    panel,
    label: plugin.panels.length === 1 ? pluginWords(t, plugin).name : panel.title,
    Icon: pluginIcon(panel.icon),
    pinned: plugin.sidebar,
  }));
}

/** The plugins that work, and the folders that Tomo cannot read as one. */
export function usePlugins(token: string | null) {
  const [all, setAll] = useState<(InstalledPlugin | BrokenPlugin)[] | null>(null);
  const reload = useCallback(async () => {
    if (token) setAll((await fetchPlugins(token)).plugins);
  }, [token]);
  useEffect(() => void reload().catch(() => undefined), [reload]);
  const plugins = useMemo(() => (all ?? []).filter((p): p is InstalledPlugin => !("problem" in p)), [all]);
  return { all, plugins, reload };
}
export type Plugins = ReturnType<typeof usePlugins>;
