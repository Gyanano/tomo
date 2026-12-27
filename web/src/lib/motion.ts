import type { Transition } from "motion/react";

export const SPRING_SMOOTH: Transition = {
  type: "spring",
  duration: 0.32,
  bounce: 0,
};

export const SPRING_SNAPPY: Transition = {
  type: "spring",
  duration: 0.24,
  bounce: 0.04,
};

export const SPRING_DRAWER: Transition = {
  type: "spring",
  duration: 0.34,
  bounce: 0,
};

export const EASE_OUT = [0.23, 1, 0.32, 1] as const;
export const EASE_IN_OUT = [0.77, 0, 0.175, 1] as const;
export const EASE_DRAWER = [0.32, 0.72, 0, 1] as const;

export const VIEW_TRANSITION: Transition = {
  duration: 0.18,
  ease: EASE_OUT,
};

export const COLLAPSE_TRANSITION: Transition = {
  duration: 0.2,
  ease: EASE_OUT,
};

export const LIVE_EVENT_TRANSITION: Transition = {
  duration: 0.18,
  ease: EASE_OUT,
};

export const PALETTE_TRANSITION: Transition = {
  duration: 0.09,
  ease: EASE_OUT,
};
