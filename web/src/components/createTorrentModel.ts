// The "Create a torrent" form, without its looks: what was filled in, what's wrong with it,
// and the request it becomes.

import { t } from "@lingui/core/macro";

import type { CreateTorrentRequest } from "../api/generated/CreateTorrentRequest";
import type { TorrentFormat } from "../api/generated/TorrentFormat";
import { isPathWithinRoots } from "./addTorrentModel";
import { tiersFromText, tiersProblem } from "./trackerTiers";

export interface CreateDraft {
  path: string;
  format: TorrentFormat;
  /** In bytes; `null`: picked for the size. */
  pieceLength: number | null;
  /** One URL per line, a blank line between tiers. */
  trackers: string;
  /** One URL per line. */
  webSeeds: string;
  private: boolean;
  source: string;
  comment: string;
  seed: boolean;
}

export const NEW_TORRENT: CreateDraft = {
  path: "",
  format: "hybrid",
  pieceLength: null,
  trackers: "",
  webSeeds: "",
  private: false,
  source: "",
  comment: "",
  seed: true,
};

/** 16 KiB to 128 MiB, the sizes the server takes. */
export const PIECE_LENGTHS: readonly number[] = Array.from({ length: 14 }, (_, i) => 16 * 1024 * 2 ** i);

/** The folder a file or folder is in: `/srv/a/b` → `/srv/a`, `C:\a` → `C:\`. "" for none. */
export function parentFolder(path: string): string {
  const p = path.trim().replace(/[\\/]+$/, "");
  const cut = Math.max(p.lastIndexOf("/"), p.lastIndexOf("\\"));
  if (cut < 0) return "";
  // Keep the slash where it is the folder's whole name.
  return cut === 0 || /^[A-Za-z]:$/.test(p.slice(0, cut)) ? p.slice(0, cut + 1) : p.slice(0, cut);
}

/** May a space with these storage roots seed `path` from where it is? */
export function canSeedFrom(path: string, storageRoots: readonly string[]): boolean {
  return isPathWithinRoots(parentFolder(path), storageRoots);
}

function webSeedList(text: string): string[] {
  return text
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l !== "");
}

function isWebAddress(url: string): boolean {
  try {
    return ["http:", "https:"].includes(new URL(url).protocol);
  } catch {
    return false;
  }
}

/** What keeps the form from being sent, in words; the path is asked for by the button. */
export function draftProblem(d: CreateDraft): string | null {
  const tiers = tiersFromText(d.trackers);
  const bad = webSeedList(d.webSeeds).filter((u) => !isWebAddress(u));
  if (bad.length > 0) return t`Web seeds must be http:// or https:// URLs: ${{ urls: bad.join(", ") }}`;
  if (d.private && tiers.length === 0) return t`A private torrent finds peers only through its trackers: add at least one.`;
  return tiersProblem(tiers);
}

export function toRequest(d: CreateDraft, storageRoots: readonly string[]): CreateTorrentRequest {
  const text = (s: string) => (s.trim() === "" ? null : s.trim());
  return {
    path: d.path.trim(),
    format: d.format,
    pieceLength: d.pieceLength,
    trackers: tiersFromText(d.trackers),
    webSeeds: webSeedList(d.webSeeds),
    private: d.private,
    source: text(d.source),
    comment: text(d.comment),
    seed: d.seed && canSeedFrom(d.path, storageRoots),
  };
}
