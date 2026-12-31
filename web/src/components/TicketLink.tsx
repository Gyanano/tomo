import { ArrowSquareOut } from "@phosphor-icons/react";
import type { ChatTicket } from "@/lib/types";
import { openTicketPage } from "@/lib/desktop";
import { useI18n } from "@/lib/i18n";
import { Button } from "@/components/ui/button";

/** Key of a Linear ticket. A click opens it in the browser. */
export function TicketLink({ ticket }: { ticket?: ChatTicket | null }) {
  const { t } = useI18n();
  if (!ticket?.key) return null;
  return (
    <Button
      type="button"
      variant="ghost"
      size="sm"
      className="h-5 shrink-0 gap-0.5 rounded px-1 text-[10px] font-normal tabular-nums text-fg-subtle hover:text-fg"
      aria-label={t("linear.open", { ticket: ticket.key })}
      onClick={() => void openTicketPage(ticket.url)}
    >
      {ticket.key}
      <ArrowSquareOut className="h-2.5 w-2.5" />
    </Button>
  );
}
