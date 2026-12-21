// The rows below an archive in the Files tab: what is in it, how far that is known, and the files
// it consists of. No React here.

import type { ArchiveContents } from "../api/generated/ArchiveContents";
import type { ArchiveFile } from "../api/generated/ArchiveFile";
import { formatLocale } from "../i18n/format";
import type { TreeArchive, TreeFileNode, TreeFolderNode, TreeNode } from "./fileTree";

/** So many archives open by themselves. With more, each is read when it is opened. */
export const OPEN_BY_THEMSELVES = 10;
/** And only while it takes no more rows than this. */
export const ROWS_BY_THEMSELVES = 50;
/** So many files of an archive are asked for at first. */
export const FIRST_LISTED = 500;

/** What is known of an archive's contents: the server's last answer, or why there is none. */
export interface Read {
  contents: ArchiveContents | null;
  error: string | null;
}

export interface InnerFileRow {
  kind: "inner";
  id: string;
  archive: TreeArchive;
  file: ArchiveFile;
  name: string;
  depth: number;
}

export interface InnerFolderRow {
  kind: "innerFolder";
  id: string;
  archive: TreeArchive;
  name: string;
  /** Its path in the torrent, the archive being a folder. */
  path: string;
  depth: number;
  expanded: boolean;
  files: ArchiveFile[];
  bytes: number;
  progress: number;
}

export interface ArchiveNoteRow {
  kind: "note";
  id: string;
  archive: TreeArchive;
  depth: number;
  read: Read | null;
}

export type ArchiveRow =
  | InnerFileRow
  | InnerFolderRow
  | ArchiveNoteRow
  | { kind: "parts"; id: string; node: TreeFolderNode; depth: number; expanded: boolean }
  | { kind: "part"; node: TreeFileNode };

/** Whether an archive is open: as it was left, or by itself when little is in it. */
export function isOpen(chosen: boolean | undefined, itself: boolean, read: Read | undefined): boolean {
  if (chosen !== undefined) return chosen;
  return itself && (read?.contents?.total ?? 0) <= ROWS_BY_THEMSELVES;
}

/** Whether there is something to say about an archive besides its files. */
function hasNote({ contents, error }: Read): boolean {
  if (!contents) return true;
  const { state, needsPassword, leftOut, total, files } = contents;
  return error !== null || state !== "complete" || needsPassword || leftOut > 0 || total !== files.length || total === 0;
}

const compare = new Intl.Collator(formatLocale(), { numeric: true, sensitivity: "base" }).compare;

interface Folder {
  folders: Map<string, Folder>;
  files: Array<{ name: string; file: ArchiveFile }>;
}

function folder(): Folder {
  return { folders: new Map(), files: [] };
}

/** The size of some files, and the share of it that is here. */
function share(files: readonly ArchiveFile[]): { bytes: number; progress: number } {
  const bytes = files.reduce((n, f) => n + f.size, 0);
  const done = files.reduce((n, f) => n + f.size * f.progress, 0);
  return { bytes, progress: bytes > 0 ? done / bytes : 1 };
}

function every(f: Folder): ArchiveFile[] {
  return [...[...f.folders.values()].flatMap(every), ...f.files.map((x) => x.file)];
}

function sorted(files: readonly ArchiveFile[]): Folder {
  const root = folder();
  for (const file of files) {
    const above = file.path.split("/");
    const name = above.pop() ?? file.path;
    let at = root;
    for (const part of above) {
      const next = at.folders.get(part) ?? folder();
      at.folders.set(part, next);
      at = next;
    }
    at.files.push({ name, file });
  }
  return root;
}

/**
 * The rows below an open archive. `toggled` has the folders and lists of parts that aren't as
 * they are at first. `flat` names every file with its whole path, without folders.
 */
export function archiveRows(
  node: TreeNode,
  archive: TreeArchive,
  read: Read | null,
  toggled: ReadonlyMap<string, boolean>,
  flat = false,
): ArchiveRow[] {
  const rows: ArchiveRow[] = [];
  const depth = node.depth + 1;
  const files = read?.contents?.files ?? [];
  const { listedAs } = archive.archive;

  const inner = (file: ArchiveFile, name: string, deep: number) =>
    rows.push({ kind: "inner", id: `${archive.id}/${file.number}`, archive, file, name, depth: deep });
  const walk = (at: Folder, path: string, deep: number) => {
    for (const [name, f] of [...at.folders].sort(([a], [b]) => compare(a, b))) {
      const id = `${archive.id}/${path}${name}/`;
      const expanded = toggled.get(id) ?? true;
      const all = every(f);
      rows.push({ kind: "innerFolder", id, archive, name, path: `${listedAs}/${path}${name}`, depth: deep, expanded, files: all, ...share(all) });
      if (expanded) walk(f, `${path}${name}/`, deep + 1);
    }
    for (const { name, file } of at.files.sort((a, b) => compare(a.name, b.name))) inner(file, name, deep);
  };
  if (flat) for (const file of files) inner(file, `${listedAs}/${file.path}`, depth);
  else walk(sorted(files), "", depth);

  if (!read || hasNote(read)) rows.push({ kind: "note", id: `${archive.id}:note`, archive, depth, read });
  if (node.kind === "folder") {
    const id = `${archive.id}:parts`;
    const expanded = toggled.get(id) ?? false;
    rows.push({ kind: "parts", id, node, depth, expanded });
    if (expanded) for (const part of node.children) if (part.kind === "file") rows.push({ kind: "part", node: part });
  }
  return rows;
}

/**
 * What to ask for so that `change` are downloaded, or aren't, and the archive's other files stay as
 * they are: their numbers, or null for all. Undefined while not all of its files are known.
 */
export function wantedFiles(contents: ArchiveContents, change: readonly ArchiveFile[], on: boolean): number[] | null | undefined {
  if (contents.state !== "complete" || contents.files.length !== contents.total) return undefined;
  const changed = new Set(change.map((f) => f.number));
  const wanted = contents.files.filter((f) => (changed.has(f.number) ? on : f.wanted)).map((f) => f.number);
  return wanted.length === contents.total ? null : wanted;
}

/** When to ask again for an archive's contents, in milliseconds. Null: nothing will change. */
export function askAgain({ contents, error }: Read): number | null {
  if (error !== null || !contents) return 5000;
  if (contents.state === "reading") return 1500;
  return contents.state === "failed" || contents.files.some((f) => f.wanted && f.progress < 1) ? 5000 : null;
}
