// Paths of files and folders being renamed: whole paths, `/`-separated, as in `TorrentFile.path`.

/** What a torrent's files are in below its save path: its file or folder, or undefined when no single one has them. */
export function rootOf(t: { name: string; root?: string | null }): string | undefined {
  return (t.root ?? t.name) || undefined;
}

export interface PathParts {
  /** The folders above it, with a trailing `/`; empty at the top. */
  above: string;
  name: string;
}

export function splitPath(path: string): PathParts {
  const at = path.lastIndexOf("/") + 1;
  return { above: path.slice(0, at), name: path.slice(at) };
}

/** Every folder a file is in, outermost first. */
export function foldersAbove(path: string): string[] {
  const parts = path.split("/").slice(0, -1);
  return parts.map((_, i) => parts.slice(0, i + 1).join("/"));
}

/** How much of a file's name to select for typing over: all but a short extension. */
export function stemLength(name: string): number {
  const dot = name.lastIndexOf(".");
  return dot > 0 && name.length - dot <= 10 ? dot : name.length;
}

/** The path with its last part replaced, or null when that changes nothing. A `/` in the name puts it in a folder. */
export function renamedTo(path: string, name: string): string | null {
  const typed = name.trim();
  const { above, name: old } = splitPath(path);
  return typed === "" || typed === old ? null : above + typed;
}
