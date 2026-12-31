import { cn } from "@/lib/utils";

const SIZE = 36;
const RADIUS = 15;
const ROUND = 2 * Math.PI * RADIUS;

/**
 * Frosted glass over an avatar while a new one is on its way. The ring fills up; then the glass
 * opens from the middle and the new picture shows.
 */
export function AvatarVeil({ done, open, label, onOpened }: {
  /** From 0 to 1. */
  done: number;
  open: boolean;
  label: string;
  onOpened: () => void;
}) {
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(done * 100)}
      data-testid="avatar-veil"
      // Its fade-in ends too, long before the picture is there.
      onAnimationEnd={(e) => e.animationName.startsWith("avatar-veil") && onOpened()}
      className={cn("avatar-veil absolute inset-0 grid place-items-center rounded-xl", open && "avatar-veil-open")}
    >
      <svg width={SIZE} height={SIZE} viewBox={`0 0 ${SIZE} ${SIZE}`} className="-rotate-90" aria-hidden>
        <circle cx={SIZE / 2} cy={SIZE / 2} r={RADIUS} fill="none" stroke="white" strokeOpacity={0.3} strokeWidth={3} />
        <circle
          cx={SIZE / 2}
          cy={SIZE / 2}
          r={RADIUS}
          fill="none"
          stroke="white"
          strokeWidth={3}
          strokeLinecap="round"
          strokeDasharray={ROUND}
          strokeDashoffset={ROUND * (1 - done)}
          className="transition-[stroke-dashoffset] duration-300 ease-out"
        />
      </svg>
    </div>
  );
}
