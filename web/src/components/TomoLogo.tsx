import { cn } from "@/lib/utils";

interface TomoLogoProps {
  /** Pixel size of the square monochrome badge tile. */
  size?: number;
  className?: string;
}

/**
 * Monochrome inline SVG brand mark: a unified geometric "T" lead bot with twin
 * pill eyes sheltering two cute companion mini-bots under its wings.
 * Zero <img> tags to honor strict img-src 'none' CSP.
 */
export function TomoLogo({ size = 28, className }: TomoLogoProps) {
  const showMiniEyes = size > 28;
  const radius = size >= 44 ? "rounded-2xl" : size >= 28 ? "rounded-lg" : "rounded-md";

  return (
    <span
      role="img"
      aria-label="TOMO"
      style={{ width: size, height: size }}
      className={cn(
        "inline-flex shrink-0 select-none items-center justify-center bg-[#0a0a0a] text-[#fafafa] ring-1 ring-inset ring-border-strong/80",
        radius,
        className,
      )}
    >
      <svg
        viewBox="0 0 64 64"
        width={Math.round(size * 0.8)}
        height={Math.round(size * 0.8)}
        aria-hidden="true"
        focusable="false"
      >
        {/* Single unified geometric "T" silhouette with smooth concave shoulder fillets */}
        <path
          d="M 16.5 13 H 47.5 A 8.5 8.5 0 0 1 56 21.5 V 22.5 A 8.5 8.5 0 0 1 47.5 31 H 43 A 4 4 0 0 0 39 35 V 44.5 A 7 7 0 0 1 32 51.5 A 7 7 0 0 1 25 44.5 V 35 A 4 4 0 0 0 21 31 H 16.5 A 8.5 8.5 0 0 1 8 22.5 V 21.5 A 8.5 8.5 0 0 1 16.5 13 Z"
          fill="currentColor"
        />
        {/* Cute wide-set pill eyes */}
        <rect x="20.2" y="18.2" width="5" height="7.6" rx="2.5" fill="#0a0a0a" />
        <rect x="38.8" y="18.2" width="5" height="7.6" rx="2.5" fill="#0a0a0a" />

        {/* Companion mini-bots tucked symmetrically under T wings */}
        <rect x="9.5" y="39" width="11.5" height="10" rx="5" fill="currentColor" />
        <rect x="43" y="39" width="11.5" height="10" rx="5" fill="currentColor" />
        {showMiniEyes && (
          <>
            <circle cx="13.4" cy="44" r="1.15" fill="#0a0a0a" />
            <circle cx="17.1" cy="44" r="1.15" fill="#0a0a0a" />
            <circle cx="46.9" cy="44" r="1.15" fill="#0a0a0a" />
            <circle cx="50.6" cy="44" r="1.15" fill="#0a0a0a" />
          </>
        )}
      </svg>
    </span>
  );
}
