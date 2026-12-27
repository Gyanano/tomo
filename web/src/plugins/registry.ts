import type { ComponentType } from "react";
import { Columns, type Icon } from "@phosphor-icons/react";
import type { TranslationKey } from "@/lib/i18n";
import { UiReviewWorkbench } from "./ui-review-workbench/UiReviewWorkbench";

export interface PluginProps {
  isDesktop: boolean;
  isTauri: boolean;
  panelOpen: boolean;
  setPanelOpen: (open: boolean) => void;
  autoHide: boolean;
  onDispatch: (brief: string) => void;
}

export interface PluginDescriptor {
  id: string;
  nameKey: TranslationKey;
  descriptionKey: TranslationKey;
  icon: Icon;
  component: ComponentType<PluginProps>;
}

export const plugins: readonly PluginDescriptor[] = [
  {
    id: "ui-review-workbench",
    nameKey: "review.name",
    descriptionKey: "review.description",
    icon: Columns,
    component: UiReviewWorkbench,
  },
];
