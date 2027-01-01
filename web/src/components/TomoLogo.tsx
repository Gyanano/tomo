import { useId } from "react";
import { cn } from "@/lib/utils";

interface TomoLogoProps {
  /** Pixel size of the square monochrome badge tile. */
  size?: number;
  className?: string;
}

/**
 * Monochrome inline SVG brand mark ("Opus 2B · Friendly Soft Rounded"):
 * a dead-straight 14.04° forward-sprinting "T" character with cohesive soft
 * rounded corners, slanted capsule eyes, and a 3-prong left velocity wake.
 * Uses React `useId()` for collision-free SVG defs across multiple instances.
 * Zero <img> tags to honor strict img-src 'none' CSP.
 */
export function TomoLogo({ size = 28, className }: TomoLogoProps) {
  const uid = useId().replace(/:/g, "");
  const gradId = `tomo2b-mark-${uid}`;
  const maskId = `tomo2b-eyes-${uid}`;
  const radius =
    size >= 44 ? "rounded-2xl" : size >= 28 ? "rounded-lg" : "rounded-md";

  return (
    <span
      role="img"
      aria-label="Tomo"
      style={{ width: size, height: size }}
      className={cn(
        "inline-flex shrink-0 select-none items-center justify-center bg-[#0a0a0a] text-[#fafafa] ring-1 ring-inset ring-border-strong/80",
        radius,
        className,
      )}
    >
      <svg
        viewBox="64 64 384 384"
        width={Math.round(size * 0.88)}
        height={Math.round(size * 0.88)}
        aria-hidden="true"
        focusable="false"
      >
        <defs>
          <linearGradient
            id={gradId}
            gradientUnits="userSpaceOnUse"
            x1="94"
            y1="0"
            x2="413"
            y2="0"
          >
            <stop offset="0" stopColor="#FAFAFA" stopOpacity="0.42" />
            <stop offset="0.4" stopColor="#FAFAFA" stopOpacity="1" />
            <stop offset="1" stopColor="#FAFAFA" stopOpacity="1" />
          </linearGradient>
          <mask
            id={maskId}
            maskUnits="userSpaceOnUse"
            x="0"
            y="0"
            width="512"
            height="512"
          >
            <rect width="512" height="512" fill="#fff" />
            <rect
              x="283"
              y="158"
              width="32"
              height="58"
              rx="16"
              fill="#000"
              transform="rotate(14.04 299 187)"
            />
            <rect
              x="340"
              y="158"
              width="32"
              height="58"
              rx="16"
              fill="#000"
              transform="rotate(14.04 356 187)"
            />
          </mask>
        </defs>
        <path
          fill={`url(#${gradId})`}
          mask={`url(#${maskId})`}
          d="M162 132 L384.14 132 A28 28 0 0 1 411.3 166.79 L397.8 220.79 A28 28 0 0 1 370.64 242 L355.18 242 A22 22 0 0 0 333.83 258.67 L307.3 364.79 A28 28 0 0 1 280.14 386 L239.86 386 A28 28 0 0 1 212.7 351.21 L233.17 269.34 A22 22 0 0 0 211.82 242 L138 242 A10 10 0 0 1 136.99 222.05 L211.71 214.46 A7 7 0 0 0 211.23 200.5 L103.67 196.99 A10 10 0 0 1 103.7 177 L221.21 173.5 A7 7 0 0 0 221.87 159.55 L160.76 151.92 A10 10 0 0 1 162 132 Z"
        />
      </svg>
    </span>
  );
}
