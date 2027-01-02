import type { Approval } from "./callApproval";
import { sampleRate, utterances } from "./utterance.ts";

export type CallState = "listening" | "thinking" | "speaking";

export type CallSocket = Pick<WebSocket, "readyState" | "close"> & {
  onmessage: ((event: MessageEvent) => void) | null;
  onerror: ((event: Event) => void) | null;
  onclose: (() => void) | null;
  send(data: string | ArrayBuffer): void;
};

type Events = {
  microphoneReady?: () => Promise<boolean>;
  state: (value: CallState) => void;
  subtitle: (role: "user" | "bot", text: string) => void;
  approval: (request: Approval | null) => void;
  error: (code: string) => void;
  /** The Bot said goodbye and hung up. */
  ended?: () => void;
};

// Count only sound that reached the audio clock, excluding gaps and queued samples.
function player(context: AudioContext) {
  const sources = new Set<AudioBufferSourceNode>();
  let end = 0;
  let duration = 0;
  return {
    get pending() { return end > context.currentTime; },
    play(bytes: ArrayBuffer) {
      const pcm = new Int16Array(bytes);
      const buffer = context.createBuffer(1, pcm.length, 24000);
      const channel = buffer.getChannelData(0);
      for (let i = 0; i < pcm.length; i++) channel[i] = pcm[i] / 32768;
      const source = context.createBufferSource();
      source.buffer = buffer;
      source.connect(context.destination);
      sources.add(source);
      source.onended = () => sources.delete(source);
      const start = Math.max(context.currentTime, end);
      source.start(start);
      end = start + buffer.duration;
      duration += buffer.duration;
    },
    stop() {
      const played = duration - Math.max(0, end - context.currentTime);
      for (const source of sources) source.stop();
      sources.clear();
      end = duration = 0;
      return Math.max(0, Math.round(played * 1000));
    },
  };
}

export function connectCall(url: string | CallSocket, events: Events) {
  const socket = typeof url === "string" ? new WebSocket(url) : url;
  if ("binaryType" in socket) socket.binaryType = "arraybuffer";
  let closed = false;
  let interrupted = false;
  let leaving = false;
  let talking = false;
  let state: CallState | undefined;
  let stream: MediaStream | undefined;
  let context: AudioContext | undefined;
  let processor: ScriptProcessorNode | undefined;
  let audio: ReturnType<typeof player> | undefined;
  // An existing request can be announced while the OS is still asking for the microphone.
  const early: ArrayBuffer[] = [];

  function interrupt() {
    if (interrupted || socket.readyState !== WebSocket.OPEN) return;
    early.length = 0;
    const played_ms = audio?.stop() ?? 0;
    interrupted = true;
    socket.send(JSON.stringify({ type: "interrupt", played_ms }));
    events.state("listening");
  }

  function recorder() {
    return utterances((active) => {
      talking = active;
      if (active && (state === "speaking" || audio?.pending)) interrupt();
    }, (wav) => {
      if (socket.readyState === WebSocket.OPEN) socket.send(wav);
    });
  }

  let feed = recorder();
  async function listen() {
    const input = await navigator.mediaDevices.getUserMedia({
      audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true },
    });
    if (closed) {
      input.getTracks().forEach((track) => track.stop());
      return;
    }
    stream = input;
    for (const track of input.getAudioTracks()) track.onended = () => close("microphone");
    if (events.microphoneReady && !await events.microphoneReady()) return close("audio_service");
    if (closed) return;
    context = new AudioContext({ sampleRate });
    audio = player(context);
    processor = context.createScriptProcessor(512, 1, 1);
    processor.onaudioprocess = (event) => {
      if (!closed && input.getAudioTracks()[0]?.enabled) feed(event.inputBuffer.getChannelData(0));
    };
    context.createMediaStreamSource(input).connect(processor);
    // WebKit needs an output connection. Leave its output buffer silent.
    processor.connect(context.destination);
    await context.resume();
    if (!closed && state) {
      for (const chunk of early.splice(0)) audio.play(chunk);
      events.state(state);
    }
  }

  function close(error?: string) {
    if (closed) return;
    closed = true;
    stream?.getTracks().forEach((track) => track.stop());
    if (processor) {
      processor.onaudioprocess = null;
      processor.disconnect();
    }
    const played_ms = audio?.stop() ?? 0;
    void context?.close();
    if (socket.readyState === WebSocket.OPEN) socket.send(JSON.stringify({ type: "hang_up", played_ms }));
    socket.close();
    if (error) events.error(error);
  }

  // The last words are still on their way to the speaker when the kernel hangs up.
  function leave() {
    if (closed) return;
    if (audio?.pending) setTimeout(leave, 60);
    else {
      close();
      events.ended?.();
    }
  }

  socket.onclose = () => { if (!leaving) close("ended"); };
  socket.onerror = () => close("network");
  socket.onmessage = ({ data }: MessageEvent) => {
    if (closed) return;
    try {
      if (data instanceof ArrayBuffer) {
        if (!interrupted && state === "speaking") {
          if (audio) audio.play(data);
          else early.push(data);
        }
        return;
      }
      const msg = JSON.parse(data);
      if (msg.type === "error") {
        if (msg.code === "no_speech") events.error(msg.code);
        else close(msg.code || "service_error");
        return;
      }
      if (msg.type === "ended") {
        leaving = true;
        leave();
        return;
      }
      if (msg.type === "approval") {
        events.approval(msg.request);
        return;
      }
      // Discard old audio and text until the kernel acknowledges the interruption.
      if (interrupted && !(msg.type === "state" && msg.state === "listening")) return;
      if (msg.type === "state") {
        if (!state) void listen().catch(() => close("microphone"));
        state = msg.state as CallState;
        interrupted = false;
        if (state === "thinking" && !audio?.pending) audio?.stop();
        if (talking && state === "speaking") interrupt();
        else if (audio) events.state(state);
      } else if (msg.type === "subtitle") {
        events.subtitle(msg.role, msg.text);
      }
    } catch {
      close("service_error");
    }
  };
  return {
    dismissMerge(request: Extract<Approval, { kind: "merge" }>) {
      if (!closed && socket.readyState === WebSocket.OPEN) socket.send(JSON.stringify({ type: "dismiss_merge", request }));
    },
    hangUp: () => close(),
    mute(muted: boolean) {
      stream?.getAudioTracks().forEach((track) => { track.enabled = !muted; });
      talking = false;
      feed = recorder();
    },
  };
}
