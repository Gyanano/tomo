import { useEffect, useState } from "react";

// Restrict stored values to the known keys and types, including after upgrades.
export function usePreferences<T extends Record<string, boolean | string>>(
  key: string,
  defaults: T,
) {
  const [values, setValues] = useState<T>(() => {
    try {
      const saved = JSON.parse(localStorage.getItem(key) ?? "{}");
      const next = { ...defaults };
      for (const k in defaults) {
        if (typeof saved[k] === typeof defaults[k]) next[k] = saved[k];
      }
      return next;
    } catch {
      return defaults;
    }
  });
  useEffect(() => {
    try {
      localStorage.setItem(key, JSON.stringify(values));
    } catch {
      /* Session only. */
    }
  }, [key, values]);
  return [values, setValues] as const;
}
