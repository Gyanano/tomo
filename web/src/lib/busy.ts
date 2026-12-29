export const EMPTY_BUSY_KEYS: ReadonlySet<string> = new Set();

export function isBusyKey(
  busyKeys: ReadonlySet<string> | null | undefined,
  key: string,
): boolean {
  return busyKeys?.has(key) ?? false;
}

const ATTEMPT_ACTION_PREFIXES = [
  "followup-",
  "review-",
  "verify-",
  "adopt-",
  "abort-",
  "approve-",
  "reject-",
  "interruption-",
] as const;

export function isAttemptBusy(
  busyKeys: ReadonlySet<string> | null | undefined,
  attemptId: number | null | undefined,
): boolean {
  if (!busyKeys || busyKeys.size === 0 || attemptId == null) return false;
  for (const prefix of ATTEMPT_ACTION_PREFIXES) {
    if (busyKeys.has(`${prefix}${attemptId}`)) return true;
  }
  return false;
}

export function isInterruptionBusy(
  busyKeys: ReadonlySet<string> | null | undefined,
  interruptionId: number,
  attemptId: number,
): boolean {
  return (
    isBusyKey(busyKeys, `interruption-${interruptionId}`) ||
    isBusyKey(busyKeys, `interruption-${attemptId}`) ||
    isAttemptBusy(busyKeys, attemptId)
  );
}
