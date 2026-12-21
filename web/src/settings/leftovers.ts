// Files no torrent uses, grouped the way people think of them: by the file or folder directly
// in a storage folder. No React here.

import type { LeftoverFile } from "../api/generated/LeftoverFile";

export type LeftoverGroup = {
  /** The full path of the file or folder. */
  path: string;
  name: string;
  /** The storage folder it is in. */
  folder: string;
  bytes: number;
  files: LeftoverFile[];
};

/** The part of `path` below `folder`, or `null` when it isn't in there. */
function below(path: string, folder: string): string | null {
  const dir = folder.replace(/[\\/]+$/, "");
  const next = path.charAt(dir.length);
  return path.startsWith(dir) && (next === "/" || next === "\\") ? path.slice(dir.length + 1) : null;
}

/** The biggest group first. */
export function groupLeftovers(files: readonly LeftoverFile[], folders: readonly string[]): LeftoverGroup[] {
  const groups = new Map<string, LeftoverGroup>();
  for (const f of files) {
    let folder = "";
    let rest = f.path;
    for (const dir of folders) {
      const r = below(f.path, dir);
      if (r !== null && r.length < rest.length) [folder, rest] = [dir, r];
    }
    const name = folder === "" ? f.path : (/^[^\\/]+/.exec(rest)?.[0] ?? rest);
    const path = f.path.slice(0, f.path.length - rest.length) + name;
    const key = folder === "" ? f.path : path;
    const g = groups.get(key) ?? { path: key, name, folder, bytes: 0, files: [] };
    g.files.push(f);
    g.bytes += f.bytes;
    groups.set(key, g);
  }
  return [...groups.values()].sort((a, b) => b.bytes - a.bytes || a.path.localeCompare(b.path));
}

/** A file's path inside its group, or `null` for a group that is one file. */
export function insideGroup(f: LeftoverFile, g: LeftoverGroup): string | null {
  return f.path === g.path ? null : f.path.slice(g.path.length + 1);
}

export function sizeOf(paths: ReadonlySet<string>, files: readonly LeftoverFile[]): number {
  return files.reduce((n, f) => (paths.has(f.path) ? n + f.bytes : n), 0);
}

/** `picked` with these files added, or without them. */
export function pick(picked: ReadonlySet<string>, files: readonly LeftoverFile[], on: boolean): Set<string> {
  const next = new Set(picked);
  for (const f of files) {
    if (on) next.add(f.path);
    else next.delete(f.path);
  }
  return next;
}
