// A space's settings as the editor shows them (text fields), and back.

import { t } from "@lingui/core/macro";

import type { MoveCompleted } from "../api/generated/MoveCompleted";
import type { NetworkSettings } from "../api/generated/NetworkSettings";
import type { SpaceMatchRules } from "../api/generated/SpaceMatchRules";
import type { SpaceSettings } from "../api/generated/SpaceSettings";
import { parseRuleList } from "../components/addTorrentModel";
import { moveProblems, movesAnything, trimMove } from "../components/fileSettings";
import { networkProblem, trimNetworks } from "../settings/networks";

export interface SpaceForm {
  slug: string;
  name: string;
  description: string;
  /** The badge's characters; empty for the name's initials. */
  icon: string;
  /** The badge's color, by name; empty for one chosen from the slug. */
  color: string;
  /** One absolute directory per line. */
  roots: string;
  downloadDir: string;
  /** `label = folder`, one per line. */
  folderRules: string;
  /** Trackers that auto-match this space (comma or newline separated). */
  matchTrackers: string;
  /** Keywords in torrent name or file paths that auto-match this space. */
  matchKeywords: string;
  /** File extensions that auto-match this space (e.g. `mkv, mp4`). */
  matchFileTypes: string;
  /** Optional default label suggested when this space is auto-matched. */
  matchDefaultLabel: string;
  /** KiB/s; empty for no limit. */
  downloadKib: string;
  uploadKib: string;
  maxConnections: string;
  maxActive: string;
  maxActiveDownloads: string;
  maxActiveSeeds: string;
  /** Its own network interfaces; null: the server's. */
  networks: NetworkSettings | null;
  /** Its own move when complete; null: the server's. */
  moveCompleted: MoveCompleted | null;
}

/** The form's text fields. */
export type SpaceTextField = Exclude<keyof SpaceForm, "networks" | "moveCompleted">;

export interface MatchRulesForm {
  trackers: string;
  keywords: string;
  fileTypes: string;
  defaultLabel: string;
}

export function matchRulesFormOf(r: SpaceMatchRules): MatchRulesForm {
  return {
    trackers: r.trackers.join(", "),
    keywords: r.keywords.join(", "),
    fileTypes: r.fileTypes.join(", "),
    defaultLabel: r.defaultLabel ?? "",
  };
}

export function matchRulesOf(f: MatchRulesForm): SpaceMatchRules {
  return {
    trackers: parseRuleList(f.trackers),
    keywords: parseRuleList(f.keywords),
    fileTypes: parseRuleList(f.fileTypes),
    defaultLabel: f.defaultLabel.trim() || null,
  };
}

const lines = (s: string) =>
  s
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l !== "");

const num = (s: string) => {
  const n = Number(s.trim());
  return Number.isFinite(n) && n > 0 ? Math.round(n) : 0;
};

const shown = (n: number) => (n > 0 ? String(n) : "");

export function emptyForm(): SpaceForm {
  return {
    slug: "",
    name: "",
    description: "",
    icon: "",
    color: "",
    roots: "",
    downloadDir: "",
    folderRules: "",
    matchTrackers: "",
    matchKeywords: "",
    matchFileTypes: "",
    matchDefaultLabel: "",
    downloadKib: "",
    uploadKib: "",
    maxConnections: "",
    maxActive: "",
    maxActiveDownloads: "",
    maxActiveSeeds: "",
    networks: null,
    moveCompleted: null,
  };
}

export function formOf(slug: string, name: string, description: string, s: SpaceSettings): SpaceForm {
  const m = s.matchRules ?? { trackers: [], keywords: [], fileTypes: [], defaultLabel: null };
  return {
    slug,
    name,
    description,
    icon: s.icon ?? "",
    color: s.color ?? "",
    roots: s.storageRoots.join("\n"),
    downloadDir: s.downloadDir ?? "",
    folderRules: s.folderRules.map((r) => `${r.label} = ${r.folder}`).join("\n"),
    matchTrackers: m.trackers.join(", "),
    matchKeywords: m.keywords.join(", "),
    matchFileTypes: m.fileTypes.join(", "),
    matchDefaultLabel: m.defaultLabel ?? "",
    downloadKib: shown(Math.round(s.downloadRate / 1024)),
    uploadKib: shown(Math.round(s.uploadRate / 1024)),
    maxConnections: shown(s.maxConnections),
    maxActive: shown(s.maxActive),
    maxActiveDownloads: shown(s.maxActiveDownloads),
    maxActiveSeeds: shown(s.maxActiveSeeds),
    networks: s.networks.own,
    moveCompleted: s.moveCompleted,
  };
}

/** The settings a form describes, or the first problem with it. */
export function settingsOf(f: SpaceForm): SpaceSettings | string {
  const folderRules = [];
  for (const l of lines(f.folderRules)) {
    const eq = l.indexOf("=");
    if (eq <= 0) return t`Folder rules are "label = folder": ${l}`;
    folderRules.push({ label: l.slice(0, eq).trim(), folder: l.slice(eq + 1).trim() });
  }
  const problem = f.networks && networkProblem(f.networks);
  if (problem) return problem;
  const move = f.moveCompleted && trimMove(f.moveCompleted);
  if (move?.enabled) {
    const wrong = moveProblems(move)[0];
    if (wrong) return wrong;
    if (!movesAnything(move)) return t`Choose a folder for this space's completed files.`;
  }
  return {
    storageRoots: lines(f.roots),
    downloadDir: f.downloadDir.trim() || null,
    folderRules,
    matchRules: matchRulesOf({
      trackers: f.matchTrackers,
      keywords: f.matchKeywords,
      fileTypes: f.matchFileTypes,
      defaultLabel: f.matchDefaultLabel,
    }),
    icon: f.icon.trim() || null,
    color: f.color || null,
    downloadRate: num(f.downloadKib) * 1024,
    uploadRate: num(f.uploadKib) * 1024,
    maxConnections: num(f.maxConnections),
    maxActive: num(f.maxActive),
    maxActiveDownloads: num(f.maxActiveDownloads),
    maxActiveSeeds: num(f.maxActiveSeeds),
    networks: { own: f.networks && trimNetworks(f.networks) },
    moveCompleted: move,
  };
}

/** A slug from a name: `My TV` → `my-tv`. */
export function slugFrom(name: string): string {
  return name
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 40)
    .replace(/-+$/, "");
}
