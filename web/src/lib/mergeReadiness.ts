export interface MergeReadinessResult {
  canVerifyMerge: boolean;
  labelKey:
    | "thread.verifyMerge"
    | "state.running"
    | "state.integrated"
    | "state.blocked";
}

export function getMergeReadiness(
  attemptState?: string | null,
  workState?: string | null,
  hasToken = false,
): MergeReadinessResult {
  const a = (attemptState ?? "").toLowerCase();
  const w = (workState ?? "").toLowerCase();
  if (w === "integrated" || a === "integrated") {
    return { canVerifyMerge: false, labelKey: "state.integrated" };
  }
  if (a === "running" || a === "executing" || a === "verifying") {
    return { canVerifyMerge: false, labelKey: "state.running" };
  }
  const ready =
    hasToken &&
    (a === "candidateready" ||
      a === "waitinghuman" ||
      a === "failed" ||
      w === "runnable" ||
      w === "succeeded");
  if (ready) {
    return { canVerifyMerge: true, labelKey: "thread.verifyMerge" };
  }
  return { canVerifyMerge: false, labelKey: "state.blocked" };
}
