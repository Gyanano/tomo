import { Avatar, AvatarFallback, AvatarImage } from "@/components/ui/avatar";
import { resolveApiUrl } from "@/lib/api";
import {
  BUILTIN_AVATAR_TO_KIT,
  parseAvatarKit,
  renderAvatarKitDataUrl,
  type AvatarColorId,
} from "@/lib/avatar-kit";
import type { BotAvatarId } from "@/lib/types";
import { cn } from "@/lib/utils";

interface BotAvatarProps {
  avatar?: BotAvatarId | string | null;
  size?: number;
  label?: string;
  className?: string;
}

const LEGACY_TO_BUILTIN: Record<string, string> = {
  "otter-sky": "avatar-arch",
  "octopus-coral": "avatar-codex",
  "jelly-violet": "avatar-ui",
  "owl-emerald": "avatar-mock",
  "fox-amber": "avatar-ops",
};

const BUILTIN_SWATCH: Record<string, string> = {
  "avatar-arch": "bg-[#e07a6d]/20 text-[#e07a6d]",
  "avatar-codex": "bg-[#6ea8fe]/20 text-[#6ea8fe]",
  "avatar-ui": "bg-[#4fb08b]/20 text-[#4fb08b]",
  "avatar-ops": "bg-[#e5a646]/20 text-[#e5a646]",
  "avatar-sec": "bg-[#9f8ae6]/20 text-[#9f8ae6]",
  "avatar-mock": "bg-muted text-foreground",
};

const KIT_COLOR_SWATCH: Record<AvatarColorId, string> = {
  coral: "bg-[#EE8173]/20 text-[#EE8173]",
  sky: "bg-[#78AEFF]/20 text-[#78AEFF]",
  pearl: "bg-[#DADBE3]/20 text-[#DADBE3]",
  amber: "bg-[#FFBF54]/20 text-[#FFBF54]",
  iris: "bg-[#B198F6]/20 text-[#B198F6]",
  mint: "bg-[#58C5A0]/20 text-[#58C5A0]",
  rose: "bg-[#FF96C2]/20 text-[#FF96C2]",
  aqua: "bg-[#63D8E1]/20 text-[#63D8E1]",
  lime: "bg-[#BFDF69]/20 text-[#BFDF69]",
  chalk: "bg-muted text-foreground",
};

export function resolveBotAvatarUrl(avatar?: string | null): string {
  const raw = (avatar ?? "").trim();
  if (raw.startsWith("custom:")) {
    const file = raw.slice("custom:".length);
    if (/^[a-f0-9]{16,32}\.(png|jpg|webp)$/.test(file)) {
      return resolveApiUrl(`/api/v1/avatars/${file}`);
    }
  }
  // The phone has fetched it already.
  if (raw.startsWith("data:image/")) return raw;
  const kit = parseAvatarKit(raw);
  if (kit) {
    return renderAvatarKitDataUrl(kit);
  }
  const mapped = LEGACY_TO_BUILTIN[raw] ?? raw;
  const preset = BUILTIN_AVATAR_TO_KIT[mapped] ?? BUILTIN_AVATAR_TO_KIT["avatar-arch"];
  return renderAvatarKitDataUrl(preset);
}

export function resolveBotAvatarSwatch(avatar?: string | null): string {
  const raw = (avatar ?? "").trim();
  const kit = parseAvatarKit(raw);
  if (kit) {
    return KIT_COLOR_SWATCH[kit.color] ?? "bg-muted text-muted-foreground";
  }
  const mapped = LEGACY_TO_BUILTIN[raw] ?? raw;
  return BUILTIN_SWATCH[mapped] ?? "bg-muted text-muted-foreground";
}

/**
 * Official shadcn/ui Avatar rendering Nano Banana built-in Opus 2B-style
 * PNG mascots or verified custom uploaded avatars (`img-src 'self' data:`).
 */
export function BotAvatar({
  avatar,
  size = 24,
  label,
  className,
}: BotAvatarProps) {
  const src = resolveBotAvatarUrl(avatar);
  const initials = (label?.trim() || "T").slice(0, 1).toUpperCase();
  const radius = size >= 36 ? "rounded-xl" : "rounded-lg";

  return (
    <Avatar
      style={{ width: size, height: size }}
      className={cn(
        "shrink-0 ring-1 ring-inset ring-border/70",
        radius,
        className,
      )}
    >
      <AvatarImage src={src} alt={label || "Tomo Bot"} className="object-cover" />
      <AvatarFallback
        className={cn(
          radius,
          "text-[10px] font-semibold",
          resolveBotAvatarSwatch(avatar),
        )}
      >
        {initials}
      </AvatarFallback>
    </Avatar>
  );
}
