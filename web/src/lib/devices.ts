import { useMemo, useSyncExternalStore } from "react";
import { fetchDevices } from "./api";
import type { BotProfile, ChatRun, ChatStateResponse, DevicesView, PairedDevice } from "./types";

const NOTHING: DevicesView = {
  on: false,
  id: "",
  name: "",
  addresses: [],
  code_until_ms: null,
  devices: [],
};

let view: DevicesView = NOTHING;
let known = false;
const listeners = new Set<() => void>();

export function setDevices(next: DevicesView) {
  known = true;
  if (JSON.stringify(next) === JSON.stringify(view)) return;
  view = next;
  listeners.forEach((tell) => tell());
}

export async function refreshDevices(token: string | null): Promise<void> {
  if (!token) return;
  try {
    setDevices(await fetchDevices(token));
  } catch {
    // The next change of a chat asks again.
  }
}

/** This device and the ones that are paired with it. */
export function useDevices(): DevicesView {
  return useSyncExternalStore(
    (tell) => {
      listeners.add(tell);
      return () => listeners.delete(tell);
    },
    () => view,
  );
}

/** ID of the device on which a chat lives, or `null` for a chat of this device. */
export function deviceOfChannel(channelId: string): string | null {
  if (!channelId.startsWith("bot:")) return null;
  const at = channelId.lastIndexOf("@");
  return at < 0 ? null : channelId.slice(at + 1);
}

/** Whether a device cannot be reached. What is known of it is old then. */
export function isAway(device: PairedDevice): boolean {
  return device.state === "offline" || device.state === "unpaired";
}

/** The other device that works on a task, while it cannot be reached. What is known of the task is old then. */
export function useAwayDevice(run: ChatRun): PairedDevice | null {
  const { devices } = useDevices();
  const at = run.lead_bot_id.lastIndexOf("@");
  if (run.status !== "working" || at < 0) return null;
  const device = devices.find((d) => d.id === run.lead_bot_id.slice(at + 1));
  return device && isAway(device) ? device : null;
}

/** Whether a chat belongs to a device that is not paired any more. */
export function isLostChannel(channelId: string): boolean {
  const id = deviceOfChannel(channelId);
  return known && id !== null && !view.devices.some((d) => d.id === id);
}

/** Bots of another device, in the form of the ones here. Only what is shown is filled in. */
export function botsOf(device: PairedDevice): BotProfile[] {
  return device.bots.map((bot) => ({ ...bot, enabled: true, sandbox_tier: "native" }));
}

export function useFarBots(): BotProfile[] {
  const { devices } = useDevices();
  return useMemo(() => devices.flatMap(botsOf), [devices]);
}

/** The chats and tasks of this device alone, for views about its projects. */
export function withoutFarChats(state: ChatStateResponse): ChatStateResponse {
  const channels = Object.keys(state.messages);
  if (!channels.some(deviceOfChannel)) return state;
  const near = <T>(all: Record<string, T>) =>
    Object.fromEntries(Object.entries(all).filter(([channel]) => !deviceOfChannel(channel)));
  return {
    ...state,
    messages: near(state.messages),
    live: near(state.live),
    queued: near(state.queued),
    runs: Object.fromEntries(Object.entries(state.runs).filter(([, run]) => !deviceOfChannel(run.channel_id))),
  };
}
