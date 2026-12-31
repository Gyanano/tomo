import type { ComponentType } from "react";
import { Columns, type Icon } from "@phosphor-icons/react";
import type { TranslationKey } from "@/lib/i18n";
import { UiReviewWorkbench } from "./ui-review-workbench/UiReviewWorkbench";

export type PluginCategory = "review";
export type PluginCapability = "dispatch" | "storage" | "fileImport";

export interface PluginStorage {
  get<T>(key: string, fallback: T): T;
  set(key: string, value: unknown): void;
  remove(key: string): void;
}

export interface PluginHostContext {
  pluginId: string;
  env: {
    isDesktop: boolean;
    isTauri: boolean;
  };
  panel: {
    open: boolean;
    setOpen: (open: boolean) => void;
    autoHide: boolean;
  };
  dispatch: (brief: string) => void;
  storage: PluginStorage;
}

export interface PluginProps {
  host: PluginHostContext;
}

export interface PluginDescriptor {
  id: string;
  nameKey: TranslationKey;
  descriptionKey: TranslationKey;
  category: PluginCategory;
  version: string;
  source: "builtin" | "local";
  capabilities: readonly PluginCapability[];
  icon: Icon;
  defaultEnabled: boolean;
  defaultPinned: boolean;
  component: ComponentType<PluginProps>;
}

export const plugins: readonly PluginDescriptor[] = [
  {
    id: "ui-review-workbench",
    nameKey: "review.name",
    descriptionKey: "review.description",
    category: "review",
    version: "0.1.0",
    source: "builtin",
    capabilities: ["dispatch", "storage", "fileImport"],
    icon: Columns,
    // It only compares two pictures so far, and no task comes out of it by itself.
    defaultEnabled: false,
    defaultPinned: false,
    component: UiReviewWorkbench,
  },
];
