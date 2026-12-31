import type { Pair } from "./ImportDialog";

export type Suggestion = {
  id: string;
  title: string;
  path: string;
  reason: string;
  pair: Pair;
};

export function Preview({ item, after }: { item: Suggestion; after: boolean }) {
  const file = after ? item.pair.after : item.pair.before;
  return (
    <img
      src={file.src}
      alt={file.name}
      draggable={false}
      className="absolute inset-0 h-full w-full object-contain"
    />
  );
}
