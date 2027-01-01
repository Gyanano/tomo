import type { TranslationKey } from "@/lib/i18n";
import type { Service } from "@/lib/types";

/** The kernel has the list, in `connect/services.json`. Here are the words for it. */
export const GROUPS: Array<{ id: Service["group"]; title: TranslationKey }> = [
  { id: "mail", title: "connect.groupMail" },
  { id: "bot_mail", title: "connect.groupBotMail" },
  { id: "work", title: "connect.groupWork" },
  { id: "code", title: "connect.groupCode" },
  { id: "host", title: "connect.groupHost" },
];

export const ABOUT: Record<string, TranslationKey> = {
  qq: "connect.byCode",
  163: "connect.byCode",
  126: "connect.byCode",
  gmail: "connect.byAppPassword",
  icloud: "connect.byAppPassword",
  mailbox: "connect.byServer",
  agentmail: "connect.agentmail",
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

/** Names that differ between the languages. */
export const NAMES: Record<string, TranslationKey> = {
  qq: "connect.qq",
  163: "connect.m163",
  126: "connect.m126",
  mailbox: "connect.mailbox",
};

/** Where the user finds the code of a mailbox. */
export const CODES: Record<string, TranslationKey> = {
  qq: "connect.qqCode",
  163: "connect.neteaseCode",
  126: "connect.neteaseCode",
  gmail: "connect.gmailCode",
  icloud: "connect.icloudCode",
  mailbox: "connect.mailboxCode",
};

/** Microsoft takes no passwords of programs any more. */
export const takesNoCode = (address: string) => /@(outlook|hotmail|live|msn)\.[a-z.]+$/i.test(address.trim());

/** One address in one form, so the same service is found again. */
export function sameService(a: string, b: string): boolean {
  const plain = (url: string) => url.trim().replace(/\/+$/, "").toLowerCase();
  return plain(a) === plain(b);
}
