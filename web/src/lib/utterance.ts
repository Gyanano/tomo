// Count samples, not callback time. A busy UI can deliver several frames at once.
export const sampleRate = 16000;
const frame = sampleRate / 100; // 10 ms
const lead = 30;
const start = 20;
const end = 70;
const minimum = 40;
const limit = 12000; // The kernel accepts up to 120 seconds, including the lead.

// Start conservatively so steady room noise does not open the first turn.
export const quiet = { noise: 0.01, voiced: 0, silent: 0, length: 0 };

export function stepSpeech(state: typeof quiet, rms: number) {
  const loud = rms > Math.max(0.006, state.noise * 2.5);
  const active = state.voiced >= start;
  if (!active && !loud) {
    return { next: { ...quiet, noise: state.noise + (rms - state.noise) * 0.05 } };
  }
  const voiced = state.voiced + Number(loud);
  const silent = loud ? 0 : state.silent + 1;
  const length = state.length + 1;
  if (silent === end || length + lead >= limit) {
    return { next: { ...quiet, noise: state.noise }, finish: voiced >= minimum, trim: silent };
  }
  return { next: { noise: state.noise, voiced, silent, length }, opened: !active && voiced === start };
}

function wav(frames: Float32Array[]) {
  const size = frames.length * frame * 2;
  const bytes = new ArrayBuffer(44 + size);
  const view = new DataView(bytes);
  const tag = (at: number, name: string) => new Uint8Array(bytes, at, 4).set(new TextEncoder().encode(name));
  tag(0, "RIFF");
  view.setUint32(4, size + 36, true);
  tag(8, "WAVE");
  tag(12, "fmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  tag(36, "data");
  view.setUint32(40, size, true);
  let offset = 44;
  for (const chunk of frames) {
    for (const sample of chunk) {
      view.setInt16(offset, Math.max(-32768, Math.min(32767, sample * 32768)), true);
      offset += 2;
    }
  }
  return bytes;
}

export function utterances(speaking: (active: boolean) => void, send: (wav: ArrayBuffer) => void) {
  let state = quiet;
  let frames: Float32Array[] = [];
  let chunk = new Float32Array(frame);
  let used = 0;
  let energy = 0;
  return (samples: Float32Array) => {
    for (const sample of samples) {
      chunk[used++] = sample;
      energy += sample * sample;
      if (used < frame) continue;
      frames.push(chunk);
      const result = stepSpeech(state, Math.sqrt(energy / frame));
      state = result.next;
      chunk = new Float32Array(frame);
      used = energy = 0;
      if (result.opened) speaking(true);
      if (result.finish !== undefined) {
        speaking(false);
        if (result.finish) send(wav(frames.slice(0, frames.length - result.trim)));
        frames = result.trim ? frames.slice(-Math.min(lead, result.trim)) : [];
      } else if (frames.length > lead + state.length) {
        frames = frames.slice(-lead - state.length);
      }
    }
  };
}
