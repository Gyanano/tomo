import { avatarUploadTarget } from "./api";
import type { BotAvatarId } from "./types";

/** What the kernel takes. Larger pictures are made smaller here first. */
const MAX_BYTES = 512 * 1024;
/** A phone photo has up to about 20 MB. */
const MAX_FILE_BYTES = 30 * 1024 * 1024;
const SIDES = [512, 384, 256];
const PLAIN = ["image/png", "image/jpeg", "image/webp"];

export type AvatarProblem = "tooLarge" | "unreadable";

export class AvatarError extends Error {
  constructor(readonly problem: AvatarProblem) {
    super(problem);
  }
}

function draw(picture: ImageBitmap, side: number): HTMLCanvasElement {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = side;
  const context = canvas.getContext("2d");
  if (!context) throw new AvatarError("unreadable");
  context.imageSmoothingQuality = "high";
  // The middle square, as the round corners show it anyway.
  const cut = Math.min(picture.width, picture.height);
  const [x, y] = [(picture.width - cut) / 2, (picture.height - cut) / 2];
  context.drawImage(picture, x, y, cut, cut, 0, 0, side, side);
  return canvas;
}

function isOpaque(canvas: HTMLCanvasElement): boolean {
  const { data } = canvas.getContext("2d")!.getImageData(0, 0, canvas.width, canvas.height);
  for (let i = 3; i < data.length; i += 4) if (data[i] < 250) return false;
  return true;
}

/** Makes a picture small enough for an avatar. One that fits already stays as it is. */
export async function shrinkAvatar(file: File): Promise<Blob> {
  if (file.size > MAX_FILE_BYTES) throw new AvatarError("tooLarge");
  const picture = await createImageBitmap(file).catch(() => null);
  if (!picture?.width || !picture.height) throw new AvatarError("unreadable");
  try {
    if (file.size <= MAX_BYTES && PLAIN.includes(file.type) && Math.max(picture.width, picture.height) <= 1024) {
      return file;
    }
    for (const side of SIDES) {
      const canvas = draw(picture, side);
      const type = isOpaque(canvas) ? "image/jpeg" : "image/png";
      const small = await new Promise<Blob | null>((done) => canvas.toBlob(done, type, 0.9));
      if (small && small.size <= MAX_BYTES) return small;
    }
  } finally {
    picture.close();
  }
  throw new AvatarError("unreadable");
}

function send(token: string, picture: Blob, onProgress: (part: number) => void): Promise<string> {
  const { url, headers } = avatarUploadTarget(token, picture.type);
  return new Promise((done, fail) => {
    const request = new XMLHttpRequest();
    request.open("POST", url);
    for (const [name, value] of Object.entries(headers)) request.setRequestHeader(name, value);
    request.upload.onprogress = (e) => e.lengthComputable && onProgress(e.loaded / e.total);
    request.onerror = () => fail(new Error("network"));
    request.onload = () =>
      request.status === 200 ? done(request.responseText) : fail(new Error(request.responseText || String(request.status)));
    request.send(picture);
  });
}

/** Uploads a picture and returns the ID of the avatar. `onProgress` gets a number from 0 to 1. */
export async function uploadAvatar(
  token: string,
  file: File,
  onProgress: (done: number) => void,
): Promise<BotAvatarId> {
  onProgress(0.08);
  const picture = await shrinkAvatar(file);
  onProgress(0.45);
  const answer = JSON.parse(await send(token, picture, (part) => onProgress(0.45 + part * 0.45)));
  if (!answer.ok || !/^custom:[a-f0-9]{16,32}\.(png|jpg|webp)$/.test(answer.avatar_id)) {
    throw new Error("unexpected answer");
  }
  return answer.avatar_id as BotAvatarId;
}
