import type { BotAvatarId } from "@/lib/types";
import { cn } from "@/lib/utils";

interface BotAvatarProps {
  variant?: BotAvatarId | string | null;
  size?: number;
  title?: string;
  className?: string;
}

const PALETTES: Record<
  BotAvatarId,
  { bg: string; ring: string; body: string; detail: string; eye: string }
> = {
  "octopus-coral": {
    bg: "#2d1d1b",
    ring: "#e07a6d44",
    body: "#e07a6d",
    detail: "#f2b8b0",
    eye: "#221615",
  },
  "jelly-violet": {
    bg: "#231e30",
    ring: "#9a86d144",
    body: "#9a86d1",
    detail: "#d5cbf2",
    eye: "#1d1828",
  },
  "otter-sky": {
    bg: "#172530",
    ring: "#63a9de44",
    body: "#63a9de",
    detail: "#cce4f6",
    eye: "#13202a",
  },
  "fox-amber": {
    bg: "#2c2216",
    ring: "#dba04944",
    body: "#dba049",
    detail: "#f4dec0",
    eye: "#231b11",
  },
  "owl-emerald": {
    bg: "#182822",
    ring: "#4fb08b44",
    body: "#4fb08b",
    detail: "#c4e8da",
    eye: "#14211c",
  },
};

export function BotAvatar({
  variant = "octopus-coral",
  size = 24,
  title,
  className,
}: BotAvatarProps) {
  const key = (
    variant && variant in PALETTES ? variant : "octopus-coral"
  ) as BotAvatarId;
  const p = PALETTES[key];

  return (
    <span
      title={title}
      aria-label={title}
      className={cn(
        "inline-flex shrink-0 items-center justify-center rounded-full select-none overflow-hidden",
        className,
      )}
      style={{
        width: size,
        height: size,
        backgroundColor: p.bg,
        boxShadow: `inset 0 0 0 1px ${p.ring}`,
      }}
    >
      <svg
        width={size}
        height={size}
        viewBox="0 0 32 32"
        fill="none"
        xmlns="http://www.w3.org/2000/svg"
        aria-hidden="true"
      >
        {key === "octopus-coral" && (
          <>
            <path
              d="M9 17C9 12.6 12.1 9 16 9C19.9 9 23 12.6 23 17V21C23 22.1 22.1 23 21 23C20.2 23 19.6 22.4 19.4 21.7C19.2 21.1 18.6 20.8 18 21.2C17.4 21.6 17 22.4 16 22.4C15 22.4 14.6 21.6 14 21.2C13.4 20.8 12.8 21.1 12.6 21.7C12.4 22.4 11.8 23 11 23C9.9 23 9 22.1 9 21V17Z"
              fill={p.body}
            />
            <rect x="7" y="19" width="3" height="2.4" rx="1.2" fill={p.body} />
            <rect x="22" y="19" width="3" height="2.4" rx="1.2" fill={p.body} />
            <circle cx="13.2" cy="15.8" r="1.4" fill={p.eye} />
            <circle cx="18.8" cy="15.8" r="1.4" fill={p.eye} />
            <circle cx="11.8" cy="18.2" r="1" fill={p.detail} opacity="0.65" />
            <circle cx="20.2" cy="18.2" r="1" fill={p.detail} opacity="0.65" />
          </>
        )}

        {key === "jelly-violet" && (
          <>
            <path
              d="M9 17C9 12 12.1 8.5 16 8.5C19.9 8.5 23 12 23 17C23 17.8 22.3 18.5 21.5 18.5H10.5C9.7 18.5 9 17.8 9 17Z"
              fill={p.body}
            />
            <path
              d="M12.2 19V23.2M16 19V24M19.8 19V23.2"
              stroke={p.detail}
              strokeWidth="1.8"
              strokeLinecap="round"
            />
            <circle cx="13.4" cy="14.5" r="1.35" fill={p.eye} />
            <circle cx="18.6" cy="14.5" r="1.35" fill={p.eye} />
            <ellipse cx="16" cy="11.2" rx="3.2" ry="1.1" fill={p.detail} opacity="0.4" />
          </>
        )}

        {key === "otter-sky" && (
          <>
            <circle cx="10" cy="12" r="2.6" fill={p.body} />
            <circle cx="22" cy="12" r="2.6" fill={p.body} />
            <circle cx="16" cy="17.2" r="7.5" fill={p.body} />
            <ellipse cx="16" cy="19.8" rx="4.4" ry="3.2" fill={p.detail} />
            <circle cx="13.1" cy="16" r="1.3" fill={p.eye} />
            <circle cx="18.9" cy="16" r="1.3" fill={p.eye} />
            <ellipse cx="16" cy="18.8" rx="1.6" ry="1.1" fill={p.eye} />
          </>
        )}

        {key === "fox-amber" && (
          <>
            <path d="M9.5 15L10.5 8.5L15 12.2Z" fill={p.body} />
            <path d="M22.5 15L21.5 8.5L17 12.2Z" fill={p.body} />
            <path
              d="M9 17.5C9 13.5 12 11 16 11C20 11 23 13.5 23 17.5C23 21.5 19.6 24 16 24C12.4 24 9 21.5 9 17.5Z"
              fill={p.body}
            />
            <path
              d="M9.6 18.6C11.4 17.4 13.8 18.6 16 21.6C18.2 18.6 20.6 17.4 22.4 18.6C21.5 22.1 19 24 16 24C13 24 10.5 22.1 9.6 18.6Z"
              fill={p.detail}
            />
            <circle cx="13.2" cy="16.2" r="1.3" fill={p.eye} />
            <circle cx="18.8" cy="16.2" r="1.3" fill={p.eye} />
            <circle cx="16" cy="20.4" r="1.3" fill={p.eye} />
          </>
        )}

        {key === "owl-emerald" && (
          <>
            <path d="M9.5 13L11.2 9.2L13.5 11.4Z" fill={p.body} />
            <path d="M22.5 13L20.8 9.2L18.5 11.4Z" fill={p.body} />
            <ellipse cx="16" cy="17.2" rx="7.2" ry="7" fill={p.body} />
            <circle cx="13.2" cy="15.8" r="2.7" fill={p.detail} />
            <circle cx="18.8" cy="15.8" r="2.7" fill={p.detail} />
            <circle cx="13.2" cy="15.8" r="1.25" fill={p.eye} />
            <circle cx="18.8" cy="15.8" r="1.25" fill={p.eye} />
            <path d="M16 17.6L14.5 19.6L16 20.8L17.5 19.6Z" fill="#e5b65f" />
          </>
        )}
      </svg>
    </span>
  );
}
