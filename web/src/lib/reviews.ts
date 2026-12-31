import { useCallback, useEffect, useMemo, useState } from "react";
import { decideReviewItem, deleteReview, fetchReviews, sendReview } from "@/lib/api";
import type { Review, ReviewItem, ReviewVerdict } from "@/lib/types";
import { useI18n } from "@/lib/i18n";
import { toast } from "@/components/ui/sonner";

export interface Picked {
  review: Review;
  item: ReviewItem;
  index: number;
}

/** Suggestions of all Bots, and the one that is open. */
export function useReviews(token: string | null, active: boolean, version: string) {
  const { t } = useI18n();
  const [reviews, setReviews] = useState<Review[] | null>(null);
  const [selected, setSelected] = useState<{ review: number; item: number } | null>(null);

  const reload = useCallback(async () => {
    try {
      setReviews((await fetchReviews(token)).reviews);
    } catch (err) {
      setReviews((now) => now ?? []);
      toast.error(err instanceof Error ? err.message : String(err));
    }
  }, [token]);
  useEffect(() => {
    if (active) void reload();
  }, [active, reload, version]);

  /** Everything in the order of the list. */
  const all = useMemo<Picked[]>(
    () => (reviews ?? []).flatMap((review) => review.items.map((item, index) => ({ review, item, index }))),
    [reviews],
  );
  const at = all.findIndex((p) => p.review.id === selected?.review && p.index === selected.item);
  const open = all[at >= 0 ? at : Math.max(0, all.findIndex((p) => p.item.verdict === "pending"))] as
    | Picked
    | undefined;
  const position = open ? all.indexOf(open) : -1;
  const pick = (next: Picked | undefined) => next && setSelected({ review: next.review.id, item: next.index });

  const decide = async (picked: Picked, verdict: ReviewVerdict) => {
    // The next one that is still open, so the user can go through them without the list.
    const rest = [...all.slice(position + 1), ...all.slice(0, position)];
    const next = rest.find((p) => p.item.verdict === "pending" && p.review.id === picked.review.id);
    setReviews((now) =>
      (now ?? []).map((r) =>
        r.id !== picked.review.id
          ? r
          : { ...r, items: r.items.map((i, n) => (n === picked.index ? { ...i, verdict } : i)) },
      ),
    );
    pick(verdict === "pending" ? picked : (next ?? picked));
    try {
      await decideReviewItem(token, picked.review.id, picked.index, verdict);
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
      void reload();
    }
  };
  const send = async (review: Review, start: boolean) => {
    try {
      const { started } = await sendReview(token, review.id, start, t("review.taskTitle", { title: review.title }).slice(0, 110));
      if (start && !started) toast.warning(t("review.onlyPlanned"));
      await reload();
      return true;
    } catch (err) {
      toast.error(t("review.sendFailed"), { description: err instanceof Error ? err.message : String(err) });
      return false;
    }
  };
  const remove = async (review: Review) => {
    try {
      await deleteReview(token, review.id);
      await reload();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    }
  };
  return { reviews, open, position, count: all.length, pending: all.filter((p) => p.item.verdict === "pending").length, step: (by: number) => pick(all[position + by]), pick, decide, send, remove };
}

export type Reviews = ReturnType<typeof useReviews>;
