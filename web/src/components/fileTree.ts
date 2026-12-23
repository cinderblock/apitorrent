// Pure model for the Files tab's folder tree view, supporting both a single torrent and a
// combined multi-torrent selection. Files from different torrents in the same directory merge
// into shared folder nodes, and identical disk paths are grouped with their contributing torrents.

import type { TorrentArchive } from "../api/generated/TorrentArchive";
import type { TorrentDetail } from "../api/generated/TorrentDetail";
import type { TorrentFile } from "../api/generated/TorrentFile";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { matchesSearch, parseSearchQuery } from "../state/torrents";
import { formatLocale } from "../i18n/format";

export type FilesViewMode = "tree" | "flat";

export const FILES_VIEW_KEY = "apitorrent.filesView";

const PRIORITY_STOPS = [0, 1, 4, 7] as const;

/** Nearest UI priority level (0 Skip, 1 Low, 4 Normal, 7 High). */
export function nearestFilePriority(priority: number): number {
  return PRIORITY_STOPS.reduce<number>(
    (best, p) => (Math.abs(p - priority) < Math.abs(best - priority) ? p : best),
    4,
  );
}

export function loadFilesViewMode(): FilesViewMode {
  try {
    return localStorage.getItem(FILES_VIEW_KEY) === "flat" ? "flat" : "tree";
  } catch {
    return "tree";
  }
}

export function saveFilesViewMode(mode: FilesViewMode): void {
  try {
    if (mode === "tree") localStorage.removeItem(FILES_VIEW_KEY);
    else localStorage.setItem(FILES_VIEW_KEY, mode);
  } catch {
    // Storage blocked: keep the choice in memory only.
  }
}

export interface TorrentFilesSource {
  summary: TorrentSummary;
  detail: TorrentDetail;
}

export interface TreeFileEntry {
  torrentId: string;
  torrentName: string;
  savePath: string;
  file: TorrentFile;
  /** Normalized absolute path (`savePath` + `/` + `file.path`). */
  fullPath: string;
}

/** An archive on a row of its own, which its contents go below. */
export interface TreeArchive {
  /** The same for as long as the torrent is there. */
  id: string;
  torrentId: string;
  /** The file that stands for it. */
  first: number;
  archive: TorrentArchive;
}

export function archiveId(torrentId: string, first: number): string {
  return `archive:${torrentId}:${first}`;
}

export interface TreeFileNode {
  kind: "file";
  id: string;
  name: string;
  fullPath: string;
  depth: number;
  /** One entry normally, or several when multiple selected torrents share the exact same path. */
  entries: TreeFileEntry[];
  /** Size of the file on disk (not multiplied across shared torrents). */
  length: number;
  /** Progress across entries (highest when shared on disk). */
  progress: number;
  /** Common nearest priority across entries, or null when mixed. */
  priority: number | null;
  /** The archive that this file is, all of it. */
  archive?: TreeArchive;
}

export interface TreeFolderNode {
  kind: "folder";
  id: string;
  name: string;
  /** Full disk path for display / copy. */
  fullPath: string;
  depth: number;
  /** True for a synthetic save-directory root when torrents span multiple save paths. */
  isSaveRoot: boolean;
  /** Rename target when the folder belongs to a single torrent below its savePath. */
  renameTarget: { torrentId: string; path: string } | null;
  children: TreeNode[];
  /** Number of unique file paths inside this folder. */
  fileCount: number;
  /** Total disk bytes of unique files inside this folder. */
  totalBytes: number;
  /** Weighted download progress (0..1) across unique files inside this folder. */
  progress: number;
  /** Common nearest priority across all descendant file entries, or null when mixed. */
  priority: number | null;
  /** Distinct torrent IDs that contribute files to this folder. */
  torrentIds: string[];
  /** All descendant file entries (used for folder-level priority changes). */
  entries: TreeFileEntry[];
  /** It isn't a folder, but the archive that these files are the parts of. */
  archive?: TreeArchive;
}

export type TreeNode = TreeFolderNode | TreeFileNode;

export interface BuiltFileTree {
  /** Shared root path stripped from top-level nodes, if any (displayed as header context). */
  sharedRoot: string | null;
  roots: TreeNode[];
  /** All folder IDs in the tree (for expand/collapse all). */
  folderIds: string[];
  /** All file entries included after filtering. */
  entries: TreeFileEntry[];
  /** Number of unique file nodes after merging overlapping paths. */
  uniqueFileCount: number;
  /** Number of unique file nodes shared by more than one selected torrent. */
  sharedFileCount: number;
}

export type FlatTreeRow =
  | { kind: "folder"; node: TreeFolderNode; expanded: boolean }
  /** `expanded` is there when the file is an archive. */
  | { kind: "file"; node: TreeFileNode; expanded?: boolean };

const naturalCompare = new Intl.Collator(formatLocale(), { numeric: true, sensitivity: "base" }).compare;

/** Normalize `/` separators and drop redundant trailing slashes (keeping `/` and `C:/`). */
export function normalizePath(p: string): string {
  const slashed = p.trim().replace(/\\/g, "/");
  if (slashed === "" || slashed === "/") return slashed;
  if (/^[A-Za-z]:\/?$/.test(slashed)) return `${slashed.slice(0, 2)}/`;
  if (slashed.startsWith("//")) {
    const rest = slashed.slice(2).replace(/\/+$/, "");
    return `//${rest}`;
  }
  return slashed.replace(/\/+$/, "");
}

/** Join a normalized directory and relative `/` path. */
export function joinNormalized(dir: string, rel: string): string {
  const cleanRel = rel.replace(/^\/+/, "");
  if (!dir) return cleanRel;
  if (!cleanRel) return dir;
  return dir.endsWith("/") ? `${dir}${cleanRel}` : `${dir}/${cleanRel}`;
}

/** Split a normalized path into a leading anchor (`""`, `"/"`, `"C:/"`, or `"//"`) and segments. */
function splitRootAndSegments(norm: string): { anchor: string; segments: string[] } {
  if (norm.startsWith("//")) {
    return { anchor: "//", segments: norm.slice(2).split("/").filter(Boolean) };
  }
  if (/^[A-Za-z]:\//.test(norm)) {
    return { anchor: norm.slice(0, 3), segments: norm.slice(3).split("/").filter(Boolean) };
  }
  if (norm.startsWith("/")) {
    return { anchor: "/", segments: norm.slice(1).split("/").filter(Boolean) };
  }
  return { anchor: "", segments: norm.split("/").filter(Boolean) };
}

function reconstructPath(anchor: string, segments: readonly string[]): string {
  if (segments.length === 0) return anchor;
  return anchor === "" || anchor.endsWith("/") ? `${anchor}${segments.join("/")}` : `${anchor}/${segments.join("/")}`;
}

/**
 * Longest common directory prefix shared by all normalized paths, or null if they don't share
 * a non-trivial prefix (different roots, or only `/` / `C:/`).
 */
export function commonDirectoryPrefix(paths: readonly string[]): string | null {
  if (paths.length === 0) return null;
  const parsed = paths.map((p) => splitRootAndSegments(normalizePath(p)));
  const anchor = parsed[0]!.anchor;
  if (parsed.some((p) => p.anchor !== anchor)) return null;

  let shared = [...parsed[0]!.segments];
  for (let i = 1; i < parsed.length; i++) {
    const segs = parsed[i]!.segments;
    let k = 0;
    while (k < shared.length && k < segs.length && shared[k] === segs[k]) k++;
    shared = shared.slice(0, k);
    if (shared.length === 0) break;
  }
  // If every path is identical, return it even if shallow; otherwise require at least 1 segment.
  const allIdentical = parsed.every((p) => p.segments.length === shared.length);
  if (shared.length === 0 && !allIdentical) return null;
  if (shared.length === 0 && anchor === "") return null;
  return reconstructPath(anchor, shared);
}

interface MutableFolder {
  id: string;
  name: string;
  fullPath: string;
  isSaveRoot: boolean;
  /** Single-torrent relative path inside `savePath`, or null if ambiguous / save-root. */
  torrentId: string | null | "multiple";
  torrentRelPath: string | null;
  folders: Map<string, MutableFolder>;
  files: Map<string, { id: string; name: string; fullPath: string; entries: TreeFileEntry[] }>;
}

function makeFolder(
  id: string,
  name: string,
  fullPath: string,
  isSaveRoot: boolean,
  torrentId: string | null,
  torrentRelPath: string | null,
): MutableFolder {
  return {
    id,
    name,
    fullPath,
    isSaveRoot,
    torrentId,
    torrentRelPath,
    folders: new Map(),
    files: new Map(),
  };
}

/**
 * Build a combined folder tree from one or more torrents' files, optionally filtered by `filter`.
 */
export function buildFileTree(sources: readonly TorrentFilesSource[], filter = ""): BuiltFileTree {
  const query = parseSearchQuery(filter);
  const filtering = query.include.length > 0 || query.exclude.length > 0;
  const multi = sources.length > 1;

  // Determine how savePath roots are represented.
  const normSavePaths = sources.map((s) => normalizePath(s.summary.savePath));
  const uniqueSavePaths = [...new Set(normSavePaths)];
  const allSameSavePath = uniqueSavePaths.length <= 1;
  const sharedRoot = allSameSavePath
    ? (uniqueSavePaths[0] ?? null)
    : commonDirectoryPrefix(uniqueSavePaths);

  const sharedParsed = sharedRoot ? splitRootAndSegments(sharedRoot) : null;

  const root = makeFolder("__root__", "", sharedRoot ?? "", true, null, null);
  const allEntries: TreeFileEntry[] = [];
  const archives = new Map<string, TreeArchive>();

  for (let sIdx = 0; sIdx < sources.length; sIdx++) {
    const { summary, detail } = sources[sIdx]!;
    const normSave = normSavePaths[sIdx]!;

    // Compute leading save-root folder segments (empty when all torrents share one savePath).
    let saveRootSegments: string[] = [];
    if (!allSameSavePath) {
      if (sharedParsed) {
        const sp = splitRootAndSegments(normSave);
        saveRootSegments = sp.segments.slice(sharedParsed.segments.length);
      } else {
        // Different anchors or only `/` in common: show full savePath as one top-level folder label.
        saveRootSegments = [normSave];
      }
    }

    for (const archive of detail.archives) {
      const first = archive.parts[0];
      if (first === undefined) continue;
      const it = { id: archiveId(summary.id, first), torrentId: summary.id, first, archive };
      for (const part of archive.parts) archives.set(`${summary.id}:${part}`, it);
    }

    for (const file of detail.files) {
      const fullPath = joinNormalized(normSave, file.path);
      if (filtering) {
        const haystacks = multi ? [file.path, fullPath, summary.name] : [file.path];
        if (!matchesSearch(haystacks, query)) continue;
      }

      const entry: TreeFileEntry = {
        torrentId: summary.id,
        torrentName: summary.name,
        savePath: summary.savePath,
        file,
        fullPath,
      };
      allEntries.push(entry);

      const relParts = file.path.split("/").filter(Boolean);
      const fileName = relParts.pop() ?? file.path;

      let cursor = root;
      let builtPath = sharedRoot ?? "";

      // Walk save-root folders first (if torrents span multiple savePaths).
      for (let i = 0; i < saveRootSegments.length; i++) {
        const seg = saveRootSegments[i]!;
        const nextPath = !sharedRoot && i === 0 ? seg : joinNormalized(builtPath, seg);
        let child = cursor.folders.get(seg);
        if (!child) {
          child = makeFolder(`dir:${nextPath}`, seg, nextPath, true, null, null);
          cursor.folders.set(seg, child);
        }
        cursor = child;
        builtPath = nextPath;
      }

      // Walk folders inside the torrent's own path.
      let torrentRel = "";
      for (const seg of relParts) {
        torrentRel = torrentRel ? `${torrentRel}/${seg}` : seg;
        const nextPath = joinNormalized(builtPath, seg);
        let child = cursor.folders.get(seg);
        if (!child) {
          child = makeFolder(`dir:${nextPath}`, seg, nextPath, false, summary.id, torrentRel);
          cursor.folders.set(seg, child);
        } else {
          if (child.torrentId !== summary.id || child.torrentRelPath !== torrentRel) {
            child.torrentId = "multiple";
            child.torrentRelPath = null;
          }
        }
        cursor = child;
        builtPath = nextPath;
      }

      const fileKey = fileName;
      const existingFile = cursor.files.get(fileKey);
      if (existingFile) {
        existingFile.entries.push(entry);
      } else {
        cursor.files.set(fileKey, {
          id: `file:${fullPath}`,
          name: fileName,
          fullPath,
          entries: [entry],
        });
      }
    }
  }

  const folderIds: string[] = [];
  let uniqueFileCount = 0;
  let sharedFileCount = 0;

  function commonPriority(entries: readonly TreeFileEntry[]): number | null {
    if (entries.length === 0) return null;
    const first = nearestFilePriority(entries[0]!.file.priority);
    for (let i = 1; i < entries.length; i++) {
      if (nearestFilePriority(entries[i]!.file.priority) !== first) return null;
    }
    return first;
  }

  /** The archive that a file is a part of. */
  function archiveOf(entries: readonly TreeFileEntry[]): TreeArchive | undefined {
    for (const e of entries) {
      const it = archives.get(`${e.torrentId}:${e.file.index}`);
      if (it) return it;
    }
    return undefined;
  }

  /** What a folder with these in it adds up to. */
  function folderNode(children: TreeNode[], depth: number) {
    let fileCount = 0;
    let totalBytes = 0;
    let doneBytes = 0;
    const torrentIds = new Set<string>();
    const entries: TreeFileEntry[] = [];
    for (const c of children) {
      const bytes = c.kind === "folder" ? c.totalBytes : c.length;
      fileCount += c.kind === "folder" ? c.fileCount : 1;
      totalBytes += bytes;
      doneBytes += bytes * c.progress;
      for (const e of c.entries) {
        torrentIds.add(e.torrentId);
        entries.push(e);
      }
    }
    return {
      kind: "folder" as const,
      depth,
      children,
      fileCount,
      totalBytes,
      progress: totalBytes > 0 ? doneBytes / totalBytes : 1,
      priority: commonPriority(entries),
      torrentIds: [...torrentIds],
      entries,
    };
  }

  /** The files right in a folder. Those that are one archive's parts are together on one row. */
  function finalizeFiles(m: MutableFolder, depth: number): TreeNode[] {
    const files = [...m.files.values()].map((f): TreeFileNode => {
      uniqueFileCount++;
      if (f.entries.length > 1) sharedFileCount++;
      return {
        kind: "file",
        id: f.id,
        name: f.name,
        fullPath: f.fullPath,
        depth,
        entries: f.entries,
        length: f.entries.reduce((max, e) => Math.max(max, e.file.length), 0),
        progress: f.entries.reduce((max, e) => Math.max(max, e.file.progress), 0),
        priority: commonPriority(f.entries),
      };
    });
    const found = new Map<string, { archive: TreeArchive; first: TreeFileNode | null; parts: TreeFileNode[] }>();
    const out: TreeNode[] = [];
    for (const f of files.sort((a, b) => naturalCompare(a.name, b.name))) {
      const archive = archiveOf(f.entries);
      if (!archive) {
        out.push(f);
        continue;
      }
      const it = found.get(archive.id) ?? { archive, first: null, parts: [] };
      found.set(archive.id, it);
      it.parts.push(f);
      if (f.entries.some((e) => e.torrentId === archive.torrentId && e.file.index === archive.first)) it.first = f;
    }
    for (const { archive, first, parts } of found.values()) {
      if (!first) {
        // A filter left out what it starts with.
        out.push(...parts);
      } else if (parts.length === 1) {
        out.push({ ...first, archive });
      } else {
        // They are listed on a row of their own below the archive's.
        for (const f of parts) f.depth = depth + 2;
        out.push({
          ...folderNode(parts, depth),
          id: archive.id,
          name: first.name,
          fullPath: first.fullPath,
          isSaveRoot: false,
          renameTarget: null,
          archive,
        });
      }
    }
    return out.sort((a, b) => naturalCompare(a.name, b.name));
  }

  function finalizeChildren(m: MutableFolder, depth: number): TreeNode[] {
    const folders = [...m.folders.values()].sort((a, b) => naturalCompare(a.name, b.name)).map((f) => finalizeFolder(f, depth));
    return [...folders, ...finalizeFiles(m, depth)];
  }

  function finalizeFolder(m: MutableFolder, depth: number): TreeFolderNode {
    folderIds.push(m.id);
    const renameTarget =
      !m.isSaveRoot && typeof m.torrentId === "string" && m.torrentId !== "multiple" && m.torrentRelPath !== null
        ? { torrentId: m.torrentId, path: m.torrentRelPath }
        : null;
    return {
      ...folderNode(finalizeChildren(m, depth + 1), depth),
      id: m.id,
      name: m.name,
      fullPath: m.fullPath,
      isSaveRoot: m.isSaveRoot,
      renameTarget,
    };
  }

  const roots = finalizeChildren(root, 0);

  return {
    sharedRoot,
    roots,
    folderIds,
    entries: allEntries,
    uniqueFileCount,
    sharedFileCount,
  };
}

/** How many files there are, an archive in many parts being one. */
function countFiles(nodes: readonly TreeNode[]): number {
  return nodes.reduce((n, node) => n + (node.kind === "folder" && !node.archive ? countFiles(node.children) : 1), 0);
}

/**
 * Default collapsed folder IDs for a newly built tree:
 * - Small trees (≤ 50 files, an archive in many parts being one): expand everything.
 * - Medium trees (≤ 15 top-level folders): expand depth 0, collapse depth ≥ 1.
 * - Large trees (> 15 top-level folders): collapse every folder so top-level folders stay scannable.
 */
export function defaultCollapsedFolders(tree: BuiltFileTree): Set<string> {
  if (countFiles(tree.roots) <= 50) return new Set();
  const topFolders = tree.roots.filter((n) => n.kind === "folder" && !n.archive).length;
  const collapseFromDepth = topFolders > 15 ? 0 : 1;
  const out = new Set<string>();
  function visit(nodes: readonly TreeNode[]) {
    for (const node of nodes) {
      if (node.kind === "folder" && !node.archive) {
        if (node.depth >= collapseFromDepth) out.add(node.id);
        visit(node.children);
      }
    }
  }
  visit(tree.roots);
  return out;
}

/**
 * Flatten the visible portion of `roots` into table rows, respecting `collapsed`. `below` has the
 * rows below an archive.
 */
export function flattenFileTree<Row = never>(
  roots: readonly TreeNode[],
  collapsed: ReadonlySet<string>,
  expandAll = false,
  below: (node: TreeNode, archive: TreeArchive) => { expanded: boolean; rows: readonly Row[] } = () => ({ expanded: false, rows: [] }),
): (FlatTreeRow | Row)[] {
  const rows: (FlatTreeRow | Row)[] = [];
  function walk(nodes: readonly TreeNode[]) {
    for (const node of nodes) {
      if (node.archive) {
        const { expanded, rows: more } = below(node, node.archive);
        rows.push(node.kind === "folder" ? { kind: "folder", node, expanded } : { kind: "file", node, expanded }, ...more);
      } else if (node.kind === "folder") {
        const expanded = expandAll || !collapsed.has(node.id);
        rows.push({ kind: "folder", node, expanded });
        if (expanded) walk(node.children);
      } else {
        rows.push({ kind: "file", node });
      }
    }
  }
  walk(roots);
  return rows;
}
