/**
 * Deterministic 22x18 client icon SVGs for `docs/features.md`.
 *
 * Each icon puts 18x18 artwork inside a 22x18 viewBox so adjacent `<img>` tags
 * need no spaces between them (preventing wrapping inside narrow table cells
 * while keeping a 4px visual gap between icons).
 */

export type ClientId = "qbt" | "qui" | "tr" | "deluge" | "rt" | "biglybt";
export type ClientStatus = "yes" | "partly" | "plugin";

export interface ClientMeta {
  id: ClientId;
  name: string;
  version: string;
}

export const CLIENTS: readonly ClientMeta[] = [
  { id: "qbt", name: "qBittorrent", version: "5.3.1" },
  { id: "qui", name: "qBittorrent + qui", version: "qui 1.39.0" },
  { id: "tr", name: "Transmission", version: "4.1.5" },
  { id: "deluge", name: "Deluge", version: "2.2" },
  { id: "rt", name: "rTorrent + ruTorrent", version: "0.16.30 / 5.3.29" },
  { id: "biglybt", name: "BiglyBT", version: "4.2" },
];

export const ICON_WIDTH = 22;
export const ICON_HEIGHT = 18;

const FONT = "system-ui,-apple-system,Segoe UI,Arial,sans-serif";

const ARTWORK: Record<ClientId, string> = {
  // Blue circle with lighter upper-right half and crisp "qb" monogram.
  qbt: [
    `<circle cx="11" cy="9" r="8.2" fill="#2F67BA" stroke="#1E4E8C" stroke-width="0.9"/>`,
    `<path d="M11 0.8A8.2 8.2 0 0 1 19.2 9A8.2 8.2 0 0 1 11 17.2Z" fill="#5A9BE6" opacity="0.45"/>`,
    `<text x="11" y="12.2" text-anchor="middle" font-family="${FONT}" font-size="8.6" font-weight="700" fill="#FFFFFF">qb</text>`,
  ].join(""),

  // Indigo rounded tile with crisp "qui" monogram.
  qui: [
    `<rect x="2.4" y="0.6" width="17.2" height="16.8" rx="4.4" fill="#5B4FE9" stroke="#4338CA" stroke-width="0.9"/>`,
    `<text x="11" y="11.9" text-anchor="middle" font-family="${FONT}" font-size="7.8" font-weight="700" fill="#FFFFFF">qui</text>`,
  ].join(""),

  // Transmission's red T-handle over a silver gear base.
  tr: [
    `<rect x="3.2" y="6.8" width="15.6" height="10.2" rx="2.6" fill="#E2E8F0" stroke="#64748B" stroke-width="0.9"/>`,
    `<rect x="6.4" y="9.4" width="9.2" height="5" rx="1.2" fill="#334155"/>`,
    `<rect x="9.6" y="3.2" width="2.8" height="10.2" rx="1" fill="#DC2626"/>`,
    `<rect x="3.2" y="1" width="15.6" height="3.6" rx="1.6" fill="#DC2626" stroke="#991B1B" stroke-width="0.7"/>`,
  ].join(""),

  // Deluge's blue water droplet with specular highlight.
  deluge: [
    `<path d="M11 0.9C11 0.9 4.2 8.1 4.2 11.7a6.8 6.8 0 0 0 13.6 0C17.8 8.1 11 0.9 11 0.9Z" fill="#2B7DE9" stroke="#1D5BBF" stroke-width="0.9"/>`,
    `<path d="M7.6 11.4c0 1.7 1.1 3.1 2.6 3.5" fill="none" stroke="#FFFFFF" stroke-width="1.3" stroke-linecap="round" opacity="0.85"/>`,
  ].join(""),

  // Teal rounded tile with crisp "rT" monogram for rTorrent + ruTorrent.
  rt: [
    `<rect x="2.4" y="0.6" width="17.2" height="16.8" rx="4.4" fill="#0F766E" stroke="#115E59" stroke-width="0.9"/>`,
    `<text x="11" y="12.2" text-anchor="middle" font-family="${FONT}" font-size="9" font-weight="700" fill="#FFFFFF">rT</text>`,
  ].join(""),

  // BiglyBT's sky-blue badge with bright frog silhouette.
  biglybt: [
    `<circle cx="11" cy="9" r="8.2" fill="#0284C7" stroke="#0369A1" stroke-width="0.9"/>`,
    `<circle cx="7.9" cy="6.2" r="2.1" fill="#4ADE80"/>`,
    `<circle cx="14.1" cy="6.2" r="2.1" fill="#4ADE80"/>`,
    `<circle cx="7.9" cy="6.2" r="0.9" fill="#0F172A"/>`,
    `<circle cx="14.1" cy="6.2" r="0.9" fill="#0F172A"/>`,
    `<ellipse cx="11" cy="11.2" rx="5.1" ry="3.6" fill="#4ADE80"/>`,
    `<path d="M8.3 11.4c1.2 1.1 4.2 1.1 5.4 0" fill="none" stroke="#0F172A" stroke-width="1" stroke-linecap="round"/>`,
  ].join(""),
};

const PARTLY_BADGE = `<circle cx="17.8" cy="14.2" r="3.1" fill="#F59E0B" stroke="#FFFFFF" stroke-width="1"/>`;
const PLUGIN_BADGE = [
  `<circle cx="17.8" cy="14.2" r="3.4" fill="#8B5CF6" stroke="#FFFFFF" stroke-width="0.9"/>`,
  `<path d="M17.8 12.4v3.6M16 14.2h3.6" stroke="#FFFFFF" stroke-width="1.2" stroke-linecap="round"/>`,
].join("");

export function iconFileName(client: ClientId, status: ClientStatus): string {
  return status === "yes" ? `${client}.svg` : `${client}-${status}.svg`;
}

export function renderClientIcon(client: ClientId, status: ClientStatus): string {
  const art = ARTWORK[client];
  const body =
    status === "yes"
      ? art
      : status === "partly"
        ? `<g opacity="0.38">${art}</g>${PARTLY_BADGE}`
        : `<g opacity="0.9">${art}</g>${PLUGIN_BADGE}`;
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${ICON_WIDTH}" height="${ICON_HEIGHT}" viewBox="0 0 ${ICON_WIDTH} ${ICON_HEIGHT}">${body}</svg>\n`;
}

/** The greyed icon in a group's heading: it names the column and says nothing about support. */
export function keyIconFileName(client: ClientId): string {
  return `${client}-key.svg`;
}

/**
 * A colour's grey, kept in a middle range that shows on GitHub's light and dark themes. Written
 * into the SVG rather than left to a filter, which some renderers skip, leaving full colour.
 */
function greyOf(hex: string): string {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)) as [number, number, number];
  const luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  const grey = Math.round(80 + 0.6 * luma).toString(16);
  return `#${grey}${grey}${grey}`.toUpperCase();
}

export function renderKeyIcon(client: ClientId): string {
  const art = ARTWORK[client].replace(/#[0-9A-F]{6}/gi, greyOf);
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${ICON_WIDTH}" height="${ICON_HEIGHT}" viewBox="0 0 ${ICON_WIDTH} ${ICON_HEIGHT}">${art}</svg>\n`;
}

export function renderBlankIcon(): string {
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${ICON_WIDTH}" height="${ICON_HEIGHT}" viewBox="0 0 ${ICON_WIDTH} ${ICON_HEIGHT}"/>\n`;
}

export function allClientIcons(): Map<string, string> {
  const files = new Map<string, string>();
  files.set("blank.svg", renderBlankIcon());
  for (const { id } of CLIENTS) {
    for (const status of ["yes", "partly", "plugin"] as const) {
      files.set(iconFileName(id, status), renderClientIcon(id, status));
    }
    files.set(keyIconFileName(id), renderKeyIcon(id));
  }
  return files;
}
