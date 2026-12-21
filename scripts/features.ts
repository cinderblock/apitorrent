#!/usr/bin/env bun
/**
 * Generate `docs/features.md` and `docs/icons/clients/*.svg` from `docs/features.json`:
 *
 *   bun run features
 *
 * For each client: how many of the features it has (itself or with a plugin/app) apitorrent
 * fully has. `features.test.ts` fails when the generated files are out of date.
 */

import { mkdir } from "node:fs/promises";
import { join } from "node:path";

import {
  allClientIcons,
  CLIENTS,
  type ClientId,
  type ClientStatus,
  ICON_HEIGHT,
  ICON_WIDTH,
  iconFileName,
  keyIconFileName,
} from "./client-icons";

export const DOCS_DIR = join(import.meta.dir, "..", "docs");
export const DATA_FILE = join(DOCS_DIR, "features.json");
export const PAGE = join(DOCS_DIR, "features.md");
export const ICONS_DIR = join(DOCS_DIR, "icons", "clients");

export type OurStatus = "yes" | "partly" | "no";

/** "partly" and "plugin" say what the client covers, and where that is written down. */
export interface ClientDetail {
  status: Exclude<ClientStatus, "yes">;
  detail: string;
  source: string;
  sourceLabel: string;
}

export type ClientEntry = "yes" | ClientDetail;

export interface FeatureRow {
  name: string;
  apitorrent: OurStatus;
  clients: Partial<Record<ClientId, ClientEntry>>;
  notes?: string;
}

export interface FeatureGroup {
  title: string;
  features: FeatureRow[];
}

export interface FeatureData {
  lastChecked: string;
  groups: FeatureGroup[];
}

const OUR_EMOJI: Record<OurStatus, string> = {
  yes: "✅",
  partly: "🟡",
  no: "⬜",
};

const VALID_OUR = new Set<string>(Object.keys(OUR_EMOJI));
const VALID_CLIENT = new Set<string>(CLIENTS.map((c) => c.id));
const VALID_DETAILED = new Set<string>(["partly", "plugin"]);

function imgTag(file: string, alt: string, title?: string, align?: string): string {
  const attrs = [
    `src="icons/clients/${file}"`,
    `width="${ICON_WIDTH}"`,
    `height="${ICON_HEIGHT}"`,
    `alt="${alt}"`,
  ];
  if (title) attrs.push(`title="${title}"`);
  if (align) attrs.push(`align="${align}"`);
  return `<img ${attrs.join(" ")}>`;
}

/** Fully in apitorrent, and not confirmed, even partly, in any other client. */
function isOnlyHere(row: FeatureRow): boolean {
  return row.apitorrent === "yes" && CLIENTS.every(({ id }) => row.clients[id] === undefined);
}

function escapeAttr(text: string): string {
  return text
    .replaceAll("`", "")
    .replaceAll("&", "&amp;")
    .replaceAll('"', "&quot;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;");
}

/** The anchor GitHub gives a heading: lower case, punctuation dropped, spaces to hyphens. */
export function headingAnchor(heading: string): string {
  return heading
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\p{M}_\- ]/gu, "")
    .replaceAll(" ", "-");
}

const STATUS_LABEL = { partly: "partly", plugin: "with plugin or app" } as const;

function clientCell(row: FeatureRow): string {
  return CLIENTS.map(({ id, name }) => {
    const entry = row.clients[id];
    if (!entry) return imgTag("blank.svg", "");
    if (entry === "yes") return imgTag(iconFileName(id, "yes"), name, name);
    const label = `${name} (${STATUS_LABEL[entry.status]})`;
    const icon = imgTag(iconFileName(id, entry.status), label, escapeAttr(`${label}: ${entry.detail}`));
    return `<a href="#${headingAnchor(row.name)}">${icon}</a>`;
  }).join("");
}

/** What the partly and plugin icons link to: a heading per feature, and a line per client. */
function detailLines(row: FeatureRow): string[] {
  const lines = CLIENTS.flatMap(({ id, name }) => {
    const entry = row.clients[id];
    if (!entry || entry === "yes") return [];
    const icon = imgTag(iconFileName(id, entry.status), STATUS_LABEL[entry.status], undefined, "absmiddle");
    return [`- ${icon} **${name}:** ${entry.detail} [${entry.sourceLabel}](${entry.source})`];
  });
  return lines.length === 0 ? [] : [`#### ${row.name}`, "", ...lines, ""];
}

function checkEntry(where: string, entry: ClientEntry): void {
  if (entry === "yes") return;
  if (typeof entry !== "object" || !VALID_DETAILED.has(entry.status)) {
    const status = typeof entry === "object" ? entry.status : entry;
    throw new Error(`${where} status "${status}" is unknown, or needs a detail and a source`);
  }
  if (!entry.detail?.trim()) throw new Error(`${where}: no detail`);
  if (!entry.sourceLabel?.trim()) throw new Error(`${where}: no source label`);
  if (!entry.source?.startsWith("https://")) throw new Error(`${where}: no https source`);
}

/** Every client's greyed icon, repeated in each group's heading to name the columns. */
const CLIENTS_KEY = CLIENTS.map(({ id, name }) => imgTag(keyIconFileName(id), "", name)).join("");

/**
 * GitHub lets images shrink to nothing and wrap when a long note squeezes the column, and its
 * Markdown can't set a width. Non-breaking spaces around the heading hold the column open.
 */
const CLIENTS_HEADER = `${"&nbsp;".repeat(12)}Clients${"&nbsp;".repeat(12)}`;

function share(n: number, of: number): string {
  return of === 0 ? "" : `**${Math.floor((100 * n) / of)}%** (${n}/${of})`;
}

/** Render `docs/features.md` from `docs/features.json`. Invalid entries throw. */
export function renderFeatures(data: FeatureData): string {
  const names = new Set<string>();
  let ours = 0;
  const has = new Map<ClientId, number>(CLIENTS.map((c) => [c.id, 0]));
  const shared = new Map<ClientId, number>(CLIENTS.map((c) => [c.id, 0]));

  for (const group of data.groups) {
    for (const row of group.features) {
      if (names.has(row.name)) throw new Error(`${row.name}: listed twice`);
      names.add(row.name);
      if (!VALID_OUR.has(row.apitorrent)) {
        throw new Error(`${row.name}: unknown apitorrent status "${row.apitorrent}"`);
      }
      if (row.apitorrent === "yes") ours++;
      for (const [id, entry] of Object.entries(row.clients)) {
        if (!VALID_CLIENT.has(id)) throw new Error(`${row.name}: unknown client "${id}"`);
        if (entry === undefined) continue;
        checkEntry(`${row.name}: ${id}`, entry);
        if (entry !== "yes" && entry.status !== "plugin") continue;
        const cid = id as ClientId;
        has.set(cid, has.get(cid)! + 1);
        if (row.apitorrent === "yes") shared.set(cid, shared.get(cid)! + 1);
      }
    }
  }

  const lines: string[] = [
    "# Feature coverage",
    "",
    "What people expect from a BitTorrent client, and how much of it apitorrent has. The goal is",
    "to match what people love in the clients they use today, and to add a few new things.",
    "",
    "- **apitorrent:** ✅ yes · 🟡 partly · ⬜ not yet",
    "- **Clients:** full icon = yes · faded with amber dot = partly · with purple `+` = with a separate plugin or app · blank = not confirmed. Select a partly or plugin icon for details.",
    "- **✨ before a feature:** in apitorrent, not yet confirmed in the other clients",
    "- **Group headings:** count = features apitorrent fully has · grey icons = client labels only",
    "",
    `A blank means we haven't confirmed it; corrections are welcome. "Covered" is how many of a`,
    `client's full and plugin features apitorrent fully has. Notes are about apitorrent.`,
    `Last checked ${data.lastChecked}.`,
    "",
    "| Client | Checked | Covered |",
    "|---|---|:-:|",
    `| **apitorrent** | — | ${share(ours, names.size)} |`,
  ];

  for (const c of CLIENTS) {
    const icon = imgTag(iconFileName(c.id, "yes"), "", c.name, "absmiddle");
    lines.push(`| ${icon} ${c.name} | ${c.version} | ${share(shared.get(c.id)!, has.get(c.id)!)} |`);
  }

  // One table, so that each client's icons line up from the first row to the last.
  lines.push("", `| Feature | apitorrent | ${CLIENTS_HEADER} | Notes |`, "|---|:-:|:-:|---|");
  for (const group of data.groups) {
    const done = group.features.filter((row) => row.apitorrent === "yes").length;
    lines.push(`| **${group.title}** | **${done}/${group.features.length}** | ${CLIENTS_KEY} |  |`);
    for (const row of group.features) {
      const note = row.notes ?? "";
      lines.push(`| ${isOnlyHere(row) ? "✨ " : ""}${row.name} | ${OUR_EMOJI[row.apitorrent]} | ${clientCell(row)} | ${note} |`);
    }
  }

  lines.push(
    "",
    "## Partly, or with a plugin or app",
    "",
    "What each client covers, for the partly and plugin icons above.",
    "",
    ...data.groups.flatMap((group) => group.features.flatMap(detailLines)),
    "---",
    "",
    "When a feature lands, update [`docs/features.json`](features.json) in the same commit and run",
    "`bun run features` to regenerate this page.",
    "",
  );

  return lines.join("\n");
}

export async function generateAll(): Promise<void> {
  const data = (await Bun.file(DATA_FILE).json()) as FeatureData;
  await mkdir(ICONS_DIR, { recursive: true });
  for (const [name, svg] of allClientIcons()) {
    await Bun.write(join(ICONS_DIR, name), svg);
  }
  await Bun.write(PAGE, renderFeatures(data));
}

if (import.meta.main) {
  await generateAll();
}
