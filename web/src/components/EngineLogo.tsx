import { Terminal } from "@phosphor-icons/react";
import {
  ANTHROPIC_PATH,
  ANTIGRAVITY_IMAGE,
  CLAUDE_PATH,
  DEEPSEEK_IMAGE,
  GEMINI_PATH,
  OPENAI_PATH,
} from "@/lib/logos";
import { cn } from "@/lib/utils";

/** `[viewBox, path, color]`. Without a color the mark follows the text color. */
const MARKS: Record<string, readonly [string, string, string?]> = {
  claude: ["0 0 256 257", CLAUDE_PATH, "#d97757"],
  codex: ["100 100 411 411", OPENAI_PATH],
  openai_api: ["100 100 411 411", OPENAI_PATH],
  anthropic_api: ["0 0 24 24", ANTHROPIC_PATH],
  gemini_api: ["0 0 24 24", GEMINI_PATH, "#4285f4"],
  opencode: ["96 64 320 384", "M384 416H128V96H384V416ZM320 160H192V352H320V160Z"],
  pi: [
    "140 140 520 520",
    "M165.29 165.29H517.36V400H400V517.36H282.65V634.72H165.29ZM282.65 282.65V400H400V282.65ZM517.36 400H634.72V634.72H517.36Z",
  ],
};

const IMAGES: Record<string, string> = {
  agy: ANTIGRAVITY_IMAGE,
  dsh: DEEPSEEK_IMAGE,
  deepseek_api: DEEPSEEK_IMAGE,
};

/** Mark of the vendor behind an engine. The name stands next to it. */
export function EngineLogo({ driver, className }: { driver: string; className?: string }) {
  const size = cn("h-5 w-5 shrink-0", className);
  const image = IMAGES[driver];
  if (image) return <img src={image} alt="" aria-hidden className={cn(size, "object-contain")} />;
  const mark = MARKS[driver];
  if (!mark) return <Terminal aria-hidden className={cn(size, "text-fg-muted")} />;
  const [viewBox, path, color] = mark;
  return (
    <svg viewBox={viewBox} aria-hidden className={cn(size, "text-fg")}>
      <path d={path} fill={color ?? "currentColor"} fillRule="evenodd" clipRule="evenodd" />
    </svg>
  );
}
