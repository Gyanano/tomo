import type { BotAvatarId, DriverChoice } from "./types";

export type AvatarColorId =
  | "coral"
  | "sky"
  | "pearl"
  | "amber"
  | "iris"
  | "mint"
  | "rose"
  | "aqua"
  | "lime"
  | "chalk";

export type AvatarHeadId =
  | "none"
  | "comms"
  | "studio"
  | "beret"
  | "crown"
  | "sprout";

export type AvatarEyesId = "none" | "frame" | "round" | "visor";
export type AvatarBodyId = "none" | "shield" | "bow" | "heart" | "code";
export type AvatarSideId =
  | "none"
  | "bolt"
  | "sparkle"
  | "planet"
  | "music"
  | "bubble";

export type AvatarSlotKey = "head" | "eyes" | "body" | "side";

export interface AvatarKitSelection {
  color: AvatarColorId;
  head: AvatarHeadId;
  eyes: AvatarEyesId;
  body: AvatarBodyId;
  side: AvatarSideId;
}

const PALETTE: Record<AvatarColorId, { hex: string; labelKey: string }> = {
  coral: { hex: "#EE8173", labelKey: "avatarStudio.colorCoral" },
  sky: { hex: "#78AEFF", labelKey: "avatarStudio.colorSky" },
  pearl: { hex: "#DADBE3", labelKey: "avatarStudio.colorPearl" },
  amber: { hex: "#FFBF54", labelKey: "avatarStudio.colorAmber" },
  iris: { hex: "#B198F6", labelKey: "avatarStudio.colorIris" },
  mint: { hex: "#58C5A0", labelKey: "avatarStudio.colorMint" },
  rose: { hex: "#FF96C2", labelKey: "avatarStudio.colorRose" },
  aqua: { hex: "#63D8E1", labelKey: "avatarStudio.colorAqua" },
  lime: { hex: "#BFDF69", labelKey: "avatarStudio.colorLime" },
  chalk: { hex: "#FAFAFA", labelKey: "avatarStudio.colorChalk" },
};

export const AVATAR_COLORS: ReadonlyArray<{
  id: AvatarColorId;
  hex: string;
  labelKey: string;
}> = (Object.keys(PALETTE) as AvatarColorId[]).map((id) => ({
  id,
  hex: PALETTE[id].hex,
  labelKey: PALETTE[id].labelKey,
}));

const INK = "#101118";
const FRAME_STYLE = `stroke="${INK}" stroke-linecap="round" stroke-linejoin="round" fill="none"`;

const LAYER_SVGS: Record<AvatarSlotKey, Record<string, string>> = {
  head: {
    none: "",
    comms: `
    <path d="M228 174C253 46 425 52 420 174" stroke="#101726" stroke-width="23" fill="none"/>
    <path d="M228 174C253 46 425 52 420 174" stroke="@dark" stroke-width="15" fill="none"/>
    <path d="M228 168C255 46 425 52 420 168" stroke="@light" stroke-width="10" fill="none"/>
    <g transform="rotate(14 409 190)">
      <rect x="395" y="157" width="36" height="66" rx="16" fill="@dark" stroke="#12182A" stroke-width="5"/>
      <rect x="410" y="162" width="20" height="55" rx="10" fill="@light"/>
    </g>
    <path d="M220 207Q214 249 268 244" stroke="#131927" stroke-width="14" fill="none"/>
    <path d="M220 207Q214 249 268 244" stroke="@light" stroke-width="6" fill="none"/>
    <rect x="257" y="234" width="37" height="20" rx="10" fill="#172235"/>
    <rect x="264" y="241" width="14" height="6" rx="3" fill="@light"/>
    <g transform="rotate(14 230 185)">
      <rect x="211" y="145" width="43" height="82" rx="19" fill="@dark" stroke="#12182A" stroke-width="6"/>
      <rect x="204" y="150" width="37" height="70" rx="17" fill="@light" stroke="#12182A" stroke-width="5"/>
      <rect x="214" y="162" width="7" height="25" rx="3.5" fill="#fff"/>
      <circle cx="222" cy="203" r="5" fill="@dark"/>
    </g>`,
    studio: `
    <path d="M220 188C237 34 450 54 417 194" fill="none" stroke="#0E0F14" stroke-width="23"/>
    <path d="M220 188C237 34 450 54 417 194" fill="none" stroke="@light" stroke-width="10"/>
    <path d="M262 110 Q321 62 382 103" fill="none" stroke="@dark" stroke-width="19" stroke-linecap="round"/>
    <path d="M262 106 Q321 61 382 99" fill="none" stroke="@main" stroke-width="10" stroke-linecap="round"/>
    <g transform="rotate(14 410 190)" stroke="#101118" stroke-width="6">
      <rect x="395" y="149" width="36" height="79" rx="18" fill="@dark"/>
      <path d="M414 159 C443 159 443 217 414 217Z" fill="@main"/>
    </g>
    <g transform="rotate(14 227 186)" stroke="#101118" stroke-width="6">
      <rect x="207" y="142" width="49" height="89" rx="24" fill="#383943"/>
      <ellipse cx="219" cy="186" rx="27" ry="39" fill="@main"/>
      <ellipse cx="216" cy="186" rx="17" ry="28" fill="@dark" stroke="none"/>
      <path d="M212 178v16m8-21v26" stroke="@light" stroke-width="4.5" stroke-linecap="round"/>
    </g>`,
    beret: `
    <g transform="rotate(-7 321 128)" stroke="#10151A" stroke-width="5" stroke-linejoin="round">
      <path d="M267 122L375 117L371 140Q315 133 271 140Z" fill="@dark"/>
      <path d="M324 96Q326 86 315 75" stroke-width="16" fill="none" stroke-linecap="round"/>
      <path d="M324 96Q326 86 315 75" stroke-width="7" fill="none" stroke="@main" stroke-linecap="round"/>
      <path d="M260 129C224 128 261 101 287 93C313 84 357 79 379 98C397 114 380 130 372 130Q337 119 260 129Z" fill="@light"/>
      <path d="M344 89C360 88 373 95 379 101C388 113 379 121 371 127Q349 121 319 122Q371 116 344 89" fill="@main" stroke="none"/>
      <path d="M275 109Q299 96 323 96" stroke="#fff" opacity=".65" stroke-linecap="round" fill="none"/>
    </g>`,
    crown: `
    <g stroke="#1B1610" stroke-linejoin="round" stroke-width="5.5">
      <path d="M280 136L265 83L303 104L327 70L349 104L390 83L373 136Z" fill="#FFD269"/>
      <path d="M279 121H375L372 136H282Z" fill="#F2A437"/>
      <path d="M327 93L336 105L327 117L318 105Z" fill="@dark" stroke="none"/>
    </g>`,
    sprout: `
    <path d="M316 131Q320 109 332 98" fill="none" stroke="#77C86F" stroke-width="9" stroke-linecap="round"/>
    <path d="M320 117C276 124 269 97 265 82Q312 76 320 117" fill="#8DD777"/>
    <path d="M324 109Q327 64 382 70Q368 116 324 109" fill="#C0EC85"/>
    <path d="M322 116L295 99M324 110L353 89" stroke="#487F46" stroke-width="5" fill="none" stroke-linecap="round"/>`,
  },
  eyes: {
    none: "",
    frame: `
    <g ${FRAME_STYLE} stroke-width="6.5">
      <path d="M243 164L274 168M389 168L401 166"/>
      <g transform="matrix(1 0 -.20 1 37.4 0)">
        <path d="M269 163Q268 151 281 150Q296 148 311 150Q324 151 323 163L321 207Q320 225 303 225H289Q272 225 271 207Z"/>
        <path d="M332 163Q331 151 344 150Q359 148 374 150Q387 151 386 163L384 207Q383 225 366 225H352Q335 225 334 207Z"/>
        <path d="M322 177Q327.5 173 333 177"/>
      </g>
    </g>`,
    round: `
    <g ${FRAME_STYLE} stroke-width="6.5">
      <path d="M240 166L274 170M387 170L401 168"/>
      <g transform="matrix(1 0 -.18 1 33.66 0)">
        <ellipse cx="295.5" cy="187" rx="27.5" ry="39.5"/>
        <ellipse cx="359.5" cy="187" rx="27.5" ry="39.5"/>
        <path d="M322 179Q327 174 333 179"/>
      </g>
    </g>`,
    visor: `
    <g transform="matrix(1 0 -.20 1 37.4 0)" stroke-linejoin="round" stroke-linecap="round">
      <path d="M241 171H261M392 171H401" stroke="#111521" stroke-width="10"/>
      <path d="M261 166Q261 148 281 148H376Q395 148 394 166L389 205Q386 225 368 225H347L327 214L308 225H287Q269 225 266 205Z" fill="@dark" fill-opacity=".25" stroke="#131627" stroke-width="8"/>
      <path d="M276 156H303M315 156H322" stroke="#fff" stroke-opacity=".8" stroke-width="4"/>
    </g>`,
  },
  body: {
    none: "",
    shield: `
    <g transform="translate(274 305) skewX(-14)">
      <path d="M0-37L33-24V-2Q33 19 0 38Q-33 19-33-2V-24Z" fill="#14121D"/>
      <path d="M-15-1L-3 11L16-10" fill="none" stroke="@light" stroke-linecap="round" stroke-linejoin="round" stroke-width="9"/>
    </g>`,
    bow: `
    <g transform="translate(281 280) skewX(-14)" stroke="#11131B" stroke-width="6" stroke-linejoin="round">
      <path d="M-4-8Q-53-45-53-17V16Q-53 44-4 8M4-8Q53-45 53-17V16Q53 44 4 8" fill="@dark"/>
      <path d="M-33-5L-8 2M33-5L8 2"/>
      <rect x="-13" y="-14" width="26" height="28" rx="8" fill="@light"/>
    </g>`,
    heart: `
    <path transform="translate(274 306) skewX(-14)" d="M0-19C-25-47-58-11 0 31C58-11 25-47 0-19Z" fill="#FF6683" stroke="#19131C" stroke-width="6"/>
    <path d="M257 297L262 293" stroke="#FFD1D9" stroke-width="5" stroke-linecap="round"/>`,
    code: `
    <path ${FRAME_STYLE} d="M258 286L240 304L252 321M297 286L309 304L291 321M286 280L263 327" stroke-width="8"/>`,
  },
  side: {
    none: "",
    bolt: `
    <circle cx="385" cy="319" r="43" fill="#101012" stroke="@main" stroke-width="6.5"/>
    <path d="M393 289L364 324H382L376 349L407 312H389Z" fill="@main" stroke="@main" stroke-width="3" stroke-linejoin="round"/>`,
    sparkle: `
    <path d="M374 277Q379 312 411 318Q379 323 374 359Q368 323 337 318Q368 312 374 277Z" fill="@light"/>
    <path d="M412 258Q414 277 431 280Q414 283 412 302Q409 283 393 280Q409 277 412 258ZM409 342Q411 353 422 356Q411 358 409 370Q407 358 396 356Q407 353 409 342Z" fill="@main"/>`,
    planet: `
    <g transform="translate(386 318) rotate(-27)">
      <circle r="33" fill="@main"/>
      <path d="M-30 10A33 33 0 0 0 33-2Q9 4-30 10Z" fill="@dark"/>
      <path d="M-36-9C-107 17 108 17 36-9" stroke="#101012" stroke-width="12" fill="none"/>
      <path d="M-36-9C-107 17 108 17 36-9" stroke="@light" stroke-width="6" fill="none" stroke-linecap="round"/>
      <circle cx="-10" cy="-17" r="5" fill="@light"/>
    </g><circle cx="413" cy="263" r="6" fill="@light"/>`,
    music: `
    <g transform="translate(386 313) skewX(-10)" fill="@main">
      <path d="M-22 23V-29L33-41V10H24V-21L-13-13V23Z"/>
      <ellipse cx="-29" cy="24" rx="16" ry="13"/><ellipse cx="17" cy="12" rx="16" ry="13"/>
    </g>`,
    bubble: `
    <path d="M366 275H408Q434 275 430 298L426 319Q422 340 401 340H377L349 357L355 338Q338 333 342 314L346 295Q350 275 366 275Z" fill="@light"/>
    <g fill="@dark"><circle cx="365" cy="308" r="6"/><circle cx="385" cy="308" r="6"/><circle cx="405" cy="308" r="6"/></g>`,
  },
};

export const AVATAR_SLOT_OPTIONS: Record<
  AvatarSlotKey,
  ReadonlyArray<{ id: string; labelKey: string }>
> = {
  head: [
    { id: "none", labelKey: "avatarStudio.optNone" },
    { id: "comms", labelKey: "avatarStudio.headComms" },
    { id: "studio", labelKey: "avatarStudio.headStudio" },
    { id: "beret", labelKey: "avatarStudio.headBeret" },
    { id: "crown", labelKey: "avatarStudio.headCrown" },
    { id: "sprout", labelKey: "avatarStudio.headSprout" },
  ],
  eyes: [
    { id: "none", labelKey: "avatarStudio.optNone" },
    { id: "frame", labelKey: "avatarStudio.eyesFrame" },
    { id: "round", labelKey: "avatarStudio.eyesRound" },
    { id: "visor", labelKey: "avatarStudio.eyesVisor" },
  ],
  body: [
    { id: "none", labelKey: "avatarStudio.optNone" },
    { id: "shield", labelKey: "avatarStudio.bodyShield" },
    { id: "bow", labelKey: "avatarStudio.bodyBow" },
    { id: "heart", labelKey: "avatarStudio.bodyHeart" },
    { id: "code", labelKey: "avatarStudio.bodyCode" },
  ],
  side: [
    { id: "none", labelKey: "avatarStudio.optNone" },
    { id: "bolt", labelKey: "avatarStudio.sideBolt" },
    { id: "sparkle", labelKey: "avatarStudio.sideSparkle" },
    { id: "planet", labelKey: "avatarStudio.sidePlanet" },
    { id: "music", labelKey: "avatarStudio.sideMusic" },
    { id: "bubble", labelKey: "avatarStudio.sideBubble" },
  ],
};

export const ORIGINAL_AVATAR_KIT: AvatarKitSelection = {
  color: "chalk",
  head: "none",
  eyes: "none",
  body: "none",
  side: "none",
};

export const BUILTIN_AVATAR_TO_KIT: Record<string, AvatarKitSelection> = {
  "avatar-arch": { color: "coral", head: "none", eyes: "frame", body: "none", side: "none" },
  "avatar-codex": { color: "sky", head: "comms", eyes: "none", body: "none", side: "none" },
  "avatar-ui": { color: "mint", head: "beret", eyes: "none", body: "none", side: "none" },
  "avatar-ops": { color: "amber", head: "none", eyes: "none", body: "none", side: "bolt" },
  "avatar-sec": { color: "iris", head: "none", eyes: "none", body: "shield", side: "none" },
  "avatar-mock": { color: "pearl", head: "studio", eyes: "none", body: "none", side: "none" },
  "otter-sky": { color: "coral", head: "none", eyes: "frame", body: "none", side: "none" },
  "octopus-coral": { color: "sky", head: "comms", eyes: "none", body: "none", side: "none" },
  "jelly-violet": { color: "mint", head: "beret", eyes: "none", body: "none", side: "none" },
  "owl-emerald": { color: "pearl", head: "studio", eyes: "none", body: "none", side: "none" },
  "fox-amber": { color: "amber", head: "none", eyes: "none", body: "none", side: "bolt" },
};

export interface BotRolePreset {
  id: "arch" | "codex" | "ui" | "ops" | "sec" | "mock";
  avatar: BotAvatarId;
  defaultDriver: DriverChoice;
  nameKey: string;
  roleKey: string;
  descKey: string;
  personaPrompt: string;
}

export const BOT_ROLE_PRESETS: ReadonlyArray<BotRolePreset> = [
  {
    id: "arch",
    avatar: "avatar-arch",
    defaultDriver: "claude",
    nameKey: "rolePreset.archName",
    roleKey: "rolePreset.archRole",
    descKey: "rolePreset.archDesc",
    personaPrompt:
      "Focus on clean architecture, invariants, edge cases, and minimal modular diffs.",
  },
  {
    id: "codex",
    avatar: "avatar-codex",
    defaultDriver: "codex",
    nameKey: "rolePreset.codexName",
    roleKey: "rolePreset.codexRole",
    descKey: "rolePreset.codexDesc",
    personaPrompt:
      "Pragmatic fullstack reviewer focused on bugs, contracts, edge cases, and test coverage.",
  },
  {
    id: "ui",
    avatar: "avatar-ui",
    defaultDriver: "claude",
    nameKey: "rolePreset.uiName",
    roleKey: "rolePreset.uiRole",
    descKey: "rolePreset.uiDesc",
    personaPrompt:
      "Craft polished, accessible UI with crisp motion, official shadcn/ui primitives, and clean tokens.",
  },
  {
    id: "ops",
    avatar: "avatar-ops",
    defaultDriver: "claude",
    nameKey: "rolePreset.opsName",
    roleKey: "rolePreset.opsRole",
    descKey: "rolePreset.opsDesc",
    personaPrompt:
      "Automate CI/CD, builds, scripts, and runtime observability with safe, reproducible defaults.",
  },
  {
    id: "sec",
    avatar: "avatar-sec",
    defaultDriver: "codex",
    nameKey: "rolePreset.secName",
    roleKey: "rolePreset.secRole",
    descKey: "rolePreset.secDesc",
    personaPrompt:
      "Audit auth boundaries, sandboxing, path traversal, CSP, and secret handling with concrete proofs.",
  },
  {
    id: "mock",
    avatar: "avatar-mock",
    defaultDriver: "mock",
    nameKey: "rolePreset.mockName",
    roleKey: "rolePreset.mockRole",
    descKey: "rolePreset.mockDesc",
    personaPrompt:
      "Run offline drills, verify workflows, and keep repository hygiene clean and reproducible.",
  },
];

const SVG_SOURCE = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" width="512" height="512">
  <defs>
    <linearGradient id="tomo2b-tile" gradientUnits="userSpaceOnUse" x1="256" y1="44" x2="256" y2="468">
      <stop offset="0" stop-color="#181818"/>
      <stop offset="1" stop-color="#080808"/>
    </linearGradient>
    <linearGradient id="tomo2b-mark" gradientUnits="userSpaceOnUse" x1="94" y1="0" x2="413" y2="0">
      <stop offset="0" stop-color="#FAFAFA" stop-opacity="0.42"/>
      <stop offset="0.4" stop-color="#FAFAFA" stop-opacity="1"/>
      <stop offset="1" stop-color="#FAFAFA" stop-opacity="1"/>
    </linearGradient>
    <mask id="tomo2b-eyes" maskUnits="userSpaceOnUse" x="0" y="0" width="512" height="512">
      <rect width="512" height="512" fill="#fff"/>
      <rect x="283" y="158" width="32" height="58" rx="16" fill="#000" transform="rotate(14.04 299 187)"/>
      <rect x="340" y="158" width="32" height="58" rx="16" fill="#000" transform="rotate(14.04 356 187)"/>
    </mask>
  </defs>
  <rect x="44" y="44" width="424" height="424" rx="96" fill="#0A0A0A"/>
  <rect x="44" y="44" width="424" height="424" rx="96" fill="url(#tomo2b-tile)" stroke="rgba(255,255,255,0.12)" stroke-width="2.5"/>
  <path fill="url(#tomo2b-mark)" mask="url(#tomo2b-eyes)" d="M162 132 L384.14 132 A28 28 0 0 1 411.3 166.79 L397.8 220.79 A28 28 0 0 1 370.64 242 L355.18 242 A22 22 0 0 0 333.83 258.67 L307.3 364.79 A28 28 0 0 1 280.14 386 L239.86 386 A28 28 0 0 1 212.7 351.21 L233.17 269.34 A22 22 0 0 0 211.82 242 L138 242 A10 10 0 0 1 136.99 222.05 L211.71 214.46 A7 7 0 0 0 211.23 200.5 L103.67 196.99 A10 10 0 0 1 103.7 177 L221.21 173.5 A7 7 0 0 0 221.87 159.55 L160.76 151.92 A10 10 0 0 1 162 132 Z"/>
</svg>`;

const PREVIEW_CROPS: Record<AvatarSlotKey, string> = {
  head: "177 42 268 238",
  eyes: "224 105 200 164",
  body: "182 225 184 155",
  side: "314 241 141 139",
};

const COLOR_IDS = new Set<string>(Object.keys(PALETTE));
const HEAD_IDS = new Set<string>(Object.keys(LAYER_SVGS.head));
const EYES_IDS = new Set<string>(Object.keys(LAYER_SVGS.eyes));
const BODY_IDS = new Set<string>(Object.keys(LAYER_SVGS.body));
const SIDE_IDS = new Set<string>(Object.keys(LAYER_SVGS.side));

export function normalizeAvatarKit(
  selection?: Partial<AvatarKitSelection>,
): AvatarKitSelection {
  const color =
    selection?.color && COLOR_IDS.has(selection.color)
      ? selection.color
      : "chalk";
  const head =
    selection?.head && HEAD_IDS.has(selection.head) ? selection.head : "none";
  const eyes =
    selection?.eyes && EYES_IDS.has(selection.eyes) ? selection.eyes : "none";
  const body =
    selection?.body && BODY_IDS.has(selection.body) ? selection.body : "none";
  const side =
    selection?.side && SIDE_IDS.has(selection.side) ? selection.side : "none";
  return { color, head, eyes, body, side };
}

export function encodeAvatarKit(
  selection: Partial<AvatarKitSelection>,
): BotAvatarId {
  const s = normalizeAvatarKit(selection);
  return `kit:${s.color}:${s.head}:${s.eyes}:${s.body}:${s.side}` as BotAvatarId;
}

export function parseAvatarKit(avatar?: string | null): AvatarKitSelection | null {
  const raw = (avatar ?? "").trim();
  const parts = raw.split(":");
  if (parts.length !== 6 || parts[0] !== "kit") return null;
  const [, color, head, eyes, body, side] = parts;
  if (
    !COLOR_IDS.has(color) ||
    !HEAD_IDS.has(head) ||
    !EYES_IDS.has(eyes) ||
    !BODY_IDS.has(body) ||
    !SIDE_IDS.has(side)
  ) {
    return null;
  }
  return {
    color: color as AvatarColorId,
    head: head as AvatarHeadId,
    eyes: eyes as AvatarEyesId,
    body: body as AvatarBodyId,
    side: side as AvatarSideId,
  };
}

export function isValidAvatarKitId(avatar?: string | null): boolean {
  return parseAvatarKit(avatar) !== null;
}

export function avatarIdToKitSelection(avatar?: string | null): AvatarKitSelection {
  const parsed = parseAvatarKit(avatar);
  if (parsed) return parsed;
  const raw = (avatar ?? "").trim();
  if (BUILTIN_AVATAR_TO_KIT[raw]) {
    return { ...BUILTIN_AVATAR_TO_KIT[raw] };
  }
  return { ...ORIGINAL_AVATAR_KIT };
}

export function isSameAvatarKit(
  a: AvatarKitSelection,
  b: AvatarKitSelection,
): boolean {
  return (
    a.color === b.color &&
    a.head === b.head &&
    a.eyes === b.eyes &&
    a.body === b.body &&
    a.side === b.side
  );
}

export function getAvatarColorHex(color: AvatarColorId): string {
  return PALETTE[color]?.hex ?? PALETTE.chalk.hex;
}

export function getAvatarColorLabelKey(color: AvatarColorId): string {
  return PALETTE[color]?.labelKey ?? "avatarStudio.colorChalk";
}

function blendHex(hex: string, target: [number, number, number], amount: number): string {
  const parts = hex.slice(1).match(/../g) ?? ["fa", "fa", "fa"];
  return (
    "#" +
    parts
      .map((v, i) =>
        Math.round(parseInt(v, 16) * (1 - amount) + target[i] * amount)
          .toString(16)
          .padStart(2, "0"),
      )
      .join("")
  );
}

function composeAvatarSvg(selection?: Partial<AvatarKitSelection>): string {
  const state = normalizeAvatarKit(selection);
  const main = PALETTE[state.color].hex;
  const light = blendHex(main, [255, 255, 255], 0.58);
  const dark = blendHex(main, [7, 10, 28], 0.6);
  const parts = (["eyes", "head", "body", "side"] as const)
    .map((k) => {
      const id = state[k];
      return id === "none" ? "" : `<g id="gear-${k}-${id}">${LAYER_SVGS[k][id]}</g>`;
    })
    .join("")
    .replaceAll("@main", main)
    .replaceAll("@light", light)
    .replaceAll("@dark", dark);

  return SVG_SOURCE.replaceAll('stop-color="#FAFAFA"', `stop-color="${main}"`).replace(
    "</svg>",
    `${parts}</svg>`,
  );
}

const fullRenderCache = new Map<string, string>();
const previewRenderCache = new Map<string, string>();

export function renderAvatarKitDataUrl(
  selection?: Partial<AvatarKitSelection>,
): string {
  const key = encodeAvatarKit(selection ?? ORIGINAL_AVATAR_KIT);
  const cached = fullRenderCache.get(key);
  if (cached) return cached;
  const url = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(composeAvatarSvg(selection))}`;
  fullRenderCache.set(key, url);
  return url;
}

export function renderAccessoryPreviewDataUrl(
  color: AvatarColorId,
  slot: AvatarSlotKey,
  optionId: string,
): string {
  const key = `${color}:${slot}:${optionId}`;
  const cached = previewRenderCache.get(key);
  if (cached) return cached;
  const sel: Partial<AvatarKitSelection> = { color, [slot]: optionId };
  const svg = composeAvatarSvg(sel).replace(
    'viewBox="0 0 512 512"',
    `viewBox="${PREVIEW_CROPS[slot]}"`,
  );
  const url = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
  previewRenderCache.set(key, url);
  return url;
}

export function randomizeAvatarKit(
  current: AvatarKitSelection,
): AvatarKitSelection {
  const pick = <T,>(arr: ReadonlyArray<T>): T =>
    arr[Math.floor(Math.random() * arr.length)];
  const colorChoices = (Object.keys(PALETTE) as AvatarColorId[]).filter(
    (c) => c !== current.color,
  );
  const next: AvatarKitSelection = {
    color: pick(colorChoices),
    head: "none",
    eyes: "none",
    body: "none",
    side: "none",
  };
  const freeSlots: AvatarSlotKey[] = ["head", "eyes", "body", "side"];
  const count = pick([1, 2, 2, 2, 3]);
  for (let i = 0; i < count; i += 1) {
    const slot = pick(freeSlots);
    freeSlots.splice(freeSlots.indexOf(slot), 1);
    const nonNone = AVATAR_SLOT_OPTIONS[slot].slice(1).map((o) => o.id);
    const chosen = pick(nonNone);
    if (slot === "head") next.head = chosen as AvatarHeadId;
    else if (slot === "eyes") next.eyes = chosen as AvatarEyesId;
    else if (slot === "body") next.body = chosen as AvatarBodyId;
    else next.side = chosen as AvatarSideId;
  }
  return next;
}
