import type { TranslationKey } from "@/lib/i18n";
import type { Service } from "@/lib/types";

/** The kernel has the list, in `connect/services.json`. Here are the words for it. */
export const GROUPS: Array<{ id: Service["group"]; title: TranslationKey }> = [
  { id: "work", title: "connect.groupWork" },
  { id: "code", title: "connect.groupCode" },
  { id: "host", title: "connect.groupHost" },
];

export const ABOUT: Record<string, TranslationKey> = {
  notion: "connect.notion",
  atlassian: "connect.atlassian",
  todoist: "connect.todoist",
  airtable: "connect.airtable",
  granola: "connect.granola",
  zapier: "connect.zapier",
  github: "connect.github",
  linear: "connect.linear",
  sentry: "connect.sentry",
  posthog: "connect.posthog",
  datadog: "connect.datadog",
  vercel: "connect.vercel",
  cloudflare: "connect.cloudflare",
  netlify: "connect.netlify",
  supabase: "connect.supabase",
  neon: "connect.neon",
  stripe: "connect.stripe",
};

/** One address in one form, so the same service is found again. */
export function sameService(a: string, b: string): boolean {
  const plain = (url: string) => url.trim().replace(/\/+$/, "").toLowerCase();
  return plain(a) === plain(b);
}
