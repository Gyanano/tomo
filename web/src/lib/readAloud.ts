import type { ChatMessage } from "./types";

export function replyWords(message: ChatMessage) {
  return [message.content, ...(message.cards ?? []).map((card) => card.text)].filter(Boolean).join("\n\n");
}

export interface SpeechSource {
  sentences(text: string, signal: AbortSignal): Promise<string[]>;
  audio(text: string, signal: AbortSignal): Promise<ArrayBuffer>;
}

type Phase = "loading" | "playing";
type Reading = { id: string; phase: Phase; controller: AbortController };
let current: Reading | undefined;
const listeners = new Set<() => void>();

export function followReading(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function readingState(id: string) {
  return current?.id === id ? current.phase : undefined;
}

function publish(next?: Reading) {
  current = next;
  listeners.forEach((listener) => listener());
}

export function stopReading() {
  if (!current) return;
  current.controller.abort();
  publish();
}

// Web Audio decodes complete MP3/WAV files without a media URL. Schedule one
// sentence ahead so an early response joins the playing one on the audio clock.
export async function readAloud(id: string, text: string, source: SpeechSource) {
  const toggleOff = current?.id === id;
  stopReading();
  if (toggleOff) return;
  const controller = new AbortController();
  const { signal } = controller;
  publish({ id, phase: "loading", controller });
  try {
    const context = new AudioContext();
    signal.addEventListener("abort", () => void context.close(), { once: true });
    await context.resume();
    if (signal.aborted) return;
    const sentences = await source.sentences(text, signal);
    if (!Array.isArray(sentences) || !sentences.length) throw new Error("empty");
    let end = 0;
    let previous = Promise.resolve();
    for (const [index, sentence] of sentences.entries()) {
      if (signal.aborted) return;
      const data = await source.audio(sentence, signal);
      if (signal.aborted) return;
      const buffer = await context.decodeAudioData(data);
      if (signal.aborted) return;
      const node = context.createBufferSource();
      node.buffer = buffer;
      node.connect(context.destination);
      const start = Math.max(context.currentTime, end);
      end = start + buffer.duration;
      const ownEnd = end;
      const finished = new Promise<void>((resolve) => {
        const done = () => {
          signal.removeEventListener("abort", done);
          if (!signal.aborted && ownEnd === end && index + 1 < sentences.length) {
            publish({ id, phase: "loading", controller });
          }
          resolve();
        };
        signal.addEventListener("abort", done);
        node.onended = done;
      });
      node.start(start);
      if (readingState(id) !== "playing") publish({ id, phase: "playing", controller });
      await previous;
      previous = finished;
    }
    await previous;
  } catch (error) {
    if (!signal.aborted) throw error;
  } finally {
    if (!signal.aborted) stopReading();
  }
}
