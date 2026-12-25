// Files tab for both a single torrent and a combined multi-torrent selection.
// Renders either a collapsible folder tree (default, merging shared directories and paths across
// selected torrents) or a flat file table, with folder-level rollups, priority control, and inline
// renaming on real file and folder rows. The files in an archive are listed below it.

import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useMemo, useState, type MouseEvent } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { ArchiveFile } from "../api/generated/ArchiveFile";
import type { TorrentFile } from "../api/generated/TorrentFile";
import type { UnwantedPolicy } from "../api/generated/UnwantedPolicy";
import { describeError } from "../auth/flow";
import { PathActions, runPathAction, usePathAvailable } from "../desktop/PathActions";
import { formatBytes, formatPercent } from "../format";
import { describeReuse } from "../library";
import { ArchiveNote, canOpen, InnerFile, InnerFolder, RowProgress, Toggle, WantedBox } from "./ArchiveRows";
import { archiveRows, isOpen, OPEN_BY_THEMSELVES, type ArchiveRow, type InnerFileRow, type InnerFolderRow, wantedFiles } from "./insideArchive";
import { CopyableValue } from "./CopyableValue";
import { ContextMenu } from "./ContextMenu";
import type { ContextMenuEntry, Point } from "./contextMenuModel";
import { useCapability, useFileLinks } from "./capabilities";
import { baseName, fileWebUrl, innerFile, isFinished, mediaKind, ownFile, saveArchive, saveTorrentFile } from "./fileContent";
import { FileLinkDialog, type LinkedTo } from "./FileLinks";
import { placeOf, splitMovedPath } from "./fileSettings";
import {
  archiveId,
  buildFileTree,
  defaultCollapsedFolders,
  flattenFileTree,
  loadFilesViewMode,
  nearestFilePriority,
  saveFilesViewMode,
  type FilesViewMode,
  type FlatTreeRow,
  type TorrentFilesSource,
  type TreeArchive,
  type TreeFileEntry,
  type TreeFileNode,
  type TreeFolderNode,
  type TreeNode,
} from "./fileTree";
import {
  IconCopy,
  IconDownload,
  IconEdit,
  IconExternal,
  IconFiles,
  IconFolder,
  IconLink,
  IconPlay,
} from "./Icons";
import { PlayerDialog } from "./PlayerDialog";
import { RenameEditor } from "./RenameEditor";
import { foldersAbove } from "./renameModel";
import { Tip } from "./Tip";
import { copyText, showToast } from "./Toast";
import { useArchiveContents } from "./useArchiveContents";
import { openWebUrl, useStorageRoots, WebLink } from "./WebLink";

const PRIORITIES: Array<[number, string]> = [
  [0, tr`Skip`],
  [1, tr`Low`],
  [4, tr`Normal`],
  [7, tr`High`],
];

const PRIORITY_NAMES = new Map<number, string>(PRIORITIES);

function priorityLabel(p: number): string {
  return PRIORITY_NAMES.get(nearestFilePriority(p)) ?? tr`Normal`;
}

/** Whether they are all downloaded: then a priority only says whether to keep them. */
function allFilesComplete(entries: readonly TreeFileEntry[]): boolean {
  return entries.length > 0 && entries.every((e) => e.file.progress >= 1);
}

type KeepState = "keep" | "skip" | "mixed";

/** Whether downloaded files are kept: any priority but Skip. */
function completedKeepState(entries: readonly TreeFileEntry[]): KeepState {
  let hasKeep = false;
  let hasSkip = false;
  for (const e of entries) {
    if (e.file.priority > 0) hasKeep = true;
    else hasSkip = true;
    if (hasKeep && hasSkip) return "mixed";
  }
  return hasSkip ? "skip" : "keep";
}

/** In place of a priority, for files that are downloaded. */
function KeepChoice({ label, state, readOnly, onChange }: { label: string; state: KeepState; readOnly: boolean; onChange: (priority: number) => void }) {
  if (readOnly) {
    if (state === "mixed") return <span className="muted"><Trans>Mixed</Trans></span>;
    return state === "skip" ? <Trans>Skip</Trans> : <Trans>Keep</Trans>;
  }
  return (
    <div className="segmented segmented-cell" role="group" aria-label={label}>
      <button type="button" className={state === "keep" ? "active" : ""} aria-pressed={state === "keep"} onClick={() => state !== "keep" && onChange(4)}>
        <Trans>Keep</Trans>
      </button>
      <button type="button" className={state === "skip" ? "active" : ""} aria-pressed={state === "skip"} onClick={() => state !== "skip" && onChange(0)}>
        <Trans>Skip</Trans>
      </button>
    </div>
  );
}

function copy(text: string, what?: string) {
  void copyText(text, what);
}

/** What the location column says about a file that isn't simply in the save directory. */
function fileLocationBadge(f: TorrentFile): React.ReactNode {
  if (f.movedTo !== null) {
    return (
      <span className="chip">
        <Trans>Moved</Trans>
      </span>
    );
  }
  if (f.placement === "held") {
    return (
      <span className="chip chip-held">
        <Trans>Held</Trans>
      </span>
    );
  }
  if (f.placement === "parts") {
    return (
      <span className="chip">
        <Trans>Not in folder</Trans>
      </span>
    );
  }
  if (f.unfinishedPath) {
    return (
      <span className="chip">
        <Trans>Unfinished</Trans>
      </span>
    );
  }
  return null;
}

/** Where a completed file was moved; it seeds from there. */
function MovedTo({ path }: { path: string }) {
  const { dir, name } = splitMovedPath(path);
  const pathWord = tr`file path`;
  return (
    <div className="file-note muted">
      <Trans>
        Moved to <CopyableValue value={path} what={pathWord}>{path}</CopyableValue>, seeding from there
      </Trans>
      <PathActions savePath={dir} file={name} />
      <WebLink savePath={dir} path={name}>
        <Trans context="save the file here">Download</Trans>
      </WebLink>
    </div>
  );
}

type RenameState =
  | { kind: "file"; rowId: string; torrentId: string; path: string }
  | { kind: "folder"; rowId: string; torrentId: string; path: string };

type MenuState =
  | { kind: "file"; anchor: Point; node: TreeFileNode }
  | { kind: "folder"; anchor: Point; node: TreeFolderNode }
  | { kind: "inner"; anchor: Point; row: InnerFileRow | InnerFolderRow };

/** The entry to read a file on disk by: one whose torrent has all of it, if there is one. */
function readable(node: TreeFileNode): TreeFileEntry {
  return node.entries.find((e) => isFinished(e.file)) ?? node.entries.find((e) => e.file.priority > 0) ?? node.entries[0]!;
}

export interface FilesTreeTabProps {
  /** One torrent (single-select) or many torrents (multi-select). */
  sources: readonly TorrentFilesSource[];
  /** Re-fetch torrent details after a change. */
  refetch: () => void;
  readOnly: boolean;
  /** Initial view mode override (mainly for tests); otherwise persisted per device. */
  initialViewMode?: FilesViewMode;
}

export function FilesTreeTab({ sources, refetch, readOnly, initialViewMode }: FilesTreeTabProps) {
  const single = sources.length === 1 ? sources[0]! : null;
  const multi = sources.length > 1;

  const [viewMode, setViewMode] = useState<FilesViewMode>(() => initialViewMode ?? loadFilesViewMode());
  const [fileFilter, setFileFilter] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<RenameState | null>(null);
  const [menu, setMenu] = useState<MenuState | null>(null);
  /** What is played; `number` is a file's in the archive that starts with file `index`. */
  const [playing, setPlaying] = useState<{ torrentId: string; index: number; number: number | null } | null>(null);
  const [linking, setLinking] = useState<LinkedTo | null>(null);
  /** The archives, and the rows below them, that were opened or closed by hand. */
  const [toggled, setToggled] = useState<ReadonlyMap<string, boolean>>(new Map());

  const roots = useStorageRoots();
  const serves = useCapability("file-content");
  const looksInside = useCapability("archive-content");
  const links = useFileLinks();
  const saveDirAvailable = usePathAvailable(single?.summary.savePath ?? null);
  const menuDir =
    menu?.kind === "file"
      ? placeOf(menu.node.entries[0]!.file, menu.node.entries[0]!.savePath).dir
      : (sources[0]?.summary.savePath ?? null);
  const pathAvailable = usePathAvailable(menuDir);

  const totalFiles = useMemo(() => sources.reduce((n, s) => n + s.detail.files.length, 0), [sources]);
  const heldEntries = useMemo(() => {
    const out: Array<{ torrentId: string; file: TorrentFile }> = [];
    for (const s of sources) {
      for (const f of s.detail.files) {
        if (f.placement === "held") out.push({ torrentId: s.summary.id, file: f });
      }
    }
    return out;
  }, [sources]);
  const heldBytes = useMemo(() => heldEntries.reduce((n, e) => n + e.file.length, 0), [heldEntries]);
  const anyNotInFolder = useMemo(
    () => sources.some((s) => s.detail.files.some((f) => f.placement !== "save")),
    [sources],
  );

  const needle = fileFilter.trim();
  const tree = useMemo(() => buildFileTree(sources, fileFilter), [sources, fileFilter]);

  // Reset default expand/collapse state whenever the set of shown torrents changes.
  const sourceKey = useMemo(() => sources.map((s) => s.summary.id).join("\0"), [sources]);
  const [collapsed, setCollapsed] = useState<Set<string>>(() => defaultCollapsedFolders(tree));
  useEffect(() => {
    setCollapsed(defaultCollapsedFolders(tree));
    setRenaming(null);
    // Intentionally reset only when the selected torrent set changes, not on live progress ticks.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sourceKey]);

  const flat = viewMode === "flat";
  // Every file on a row of its own, in the flat view.
  const flatNodes = useMemo(() => {
    const out: TreeFileNode[] = [];
    function collect(nodes: readonly TreeNode[], archive?: TreeArchive) {
      for (const n of nodes) {
        if (n.kind === "folder") collect(n.children, n.archive);
        else if (archive && n.entries.some((e) => e.torrentId === archive.torrentId && e.file.index === archive.first)) out.push({ ...n, archive });
        else out.push(n);
      }
    }
    collect(tree.roots);
    return out;
  }, [tree.roots]);

  // An archive is read when it is open, and to learn whether it is small enough to open by itself.
  const shown = useMemo(() => {
    const out: TreeArchive[] = [];
    if (!looksInside) return out;
    flattenFileTree(flat ? flatNodes : tree.roots, collapsed, needle !== "", (_, archive) => {
      out.push(archive);
      return { expanded: false, rows: [] };
    });
    return out;
  }, [looksInside, flat, flatNodes, tree.roots, collapsed, needle]);
  const byThemselves = shown.length <= OPEN_BY_THEMSELVES;
  const { reads, whole, all: listAll, again: readAgain } = useArchiveContents(shown.filter((a) => toggled.get(a.id) ?? byThemselves));

  function below(node: TreeNode, archive: TreeArchive): { expanded: boolean; rows: ArchiveRow[] } {
    const read = reads.get(archive.id);
    const expanded = looksInside && isOpen(toggled.get(archive.id), byThemselves, read);
    return { expanded, rows: expanded ? archiveRows(node, archive, read ?? null, toggled, flat) : [] };
  }
  const rows: (FlatTreeRow | ArchiveRow)[] = flattenFileTree(flat ? flatNodes : tree.roots, collapsed, needle !== "", below);

  function toggle(id: string, expanded: boolean) {
    setToggled((old) => new Map(old).set(id, !expanded));
  }

  const hasFolders = tree.folderIds.length > 0;
  const allCollapsed = hasFolders && tree.folderIds.every((id) => collapsed.has(id));

  function switchView(mode: FilesViewMode) {
    setViewMode(mode);
    saveFilesViewMode(mode);
    setRenaming(null);
  }

  function toggleFolder(folderId: string) {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(folderId)) next.delete(folderId);
      else next.add(folderId);
      return next;
    });
  }

  function toggleSubtree(folder: TreeFolderNode, collapse: boolean) {
    const ids: string[] = [];
    function collect(node: TreeFolderNode) {
      ids.push(node.id);
      for (const child of node.children) {
        if (child.kind === "folder") collect(child);
      }
    }
    collect(folder);
    setCollapsed((prev) => {
      const next = new Set(prev);
      for (const id of ids) {
        if (collapse) next.add(id);
        else next.delete(id);
      }
      return next;
    });
  }

  const setPolicy = (policy: UnwantedPolicy) => {
    if (!single) return;
    void api.setUnwantedPolicy(single.summary.id, policy).then(refetch);
  };

  const releaseAllHeld = async () => {
    const ids = [...new Set(heldEntries.map((e) => e.torrentId))];
    setError(null);
    try {
      await Promise.all(ids.map((id) => api.releaseHeld(id)));
      refetch();
    } catch (e) {
      setError(describeError(e));
    }
  };

  const setSequential = async (entry: TreeFileEntry, sequential: boolean) => {
    setError(null);
    try {
      await api.setSequential(entry.torrentId, [{ index: entry.file.index, sequential, from: 0 }]);
      refetch();
    } catch (e) {
      setError(describeError(e));
    }
  };

  /** Apply a priority to file entries across one or more torrents. */
  const applyPriorities = async (entries: readonly TreeFileEntry[], priority: number, notify: boolean) => {
    if (entries.length === 0) return;
    setError(null);
    const byTorrent = new Map<string, Array<{ index: number; priority: number }>>();
    for (const e of entries) {
      const list = byTorrent.get(e.torrentId) ?? [];
      list.push({ index: e.file.index, priority });
      byTorrent.set(e.torrentId, list);
    }
    try {
      await Promise.all([...byTorrent].map(([id, priorities]) => api.setFilePriorities(id, priorities)));
      refetch();
      if (notify) {
        const label = allFilesComplete(entries) && priority > 0 ? tr`Keep` : priorityLabel(priority);
        showToast(tr`Set ${plural({ files: entries.length }, { one: "# file", other: "# files" })} to ${label}`, "ok");
      }
    } catch (e) {
      setError(describeError(e));
    }
  };

  function save(saving: Promise<void>) {
    saving.catch((e: unknown) => showToast(tr`Couldn't download: ${{ error: describeError(e) ?? "" }}`, "err"));
  }

  /** A folder's finished files, when they are all one torrent's: a zip is made of one. */
  function folderDownload(folder: TreeFolderNode): { count: number; start: () => void } | null {
    const id = folder.torrentIds.length === 1 ? folder.torrentIds[0]! : null;
    const done = folder.entries.filter((e) => isFinished(e.file)).map((e) => e.file.index);
    if (!serves || id === null || done.length === 0) return null;
    const all = sources.find((s) => s.summary.id === id)?.detail.files.filter(isFinished).length;
    return { count: done.length, start: () => save(saveArchive(id, done, done.length === all, folder.name)) };
  }

  function fileMenuEntries(node: TreeFileNode): ContextMenuEntry[] {
    const entries: ContextMenuEntry[] = [];
    const primary = node.entries[0]!;
    const f = primary.file;
    const singleEntry = node.entries.length === 1 ? primary : null;

    if (!readOnly) {
      if (allFilesComplete(node.entries)) {
        const keepState = completedKeepState(node.entries);
        if (keepState !== "keep") {
          entries.push({
            kind: "action",
            id: "file-keep",
            label: tr`Keep file`,
            onSelect: () => void applyPriorities(node.entries, 4, node.entries.length > 1),
          });
        }
        if (keepState !== "skip") {
          entries.push({
            kind: "action",
            id: "file-skip",
            label: tr`Skip file`,
            onSelect: () => void applyPriorities(node.entries, 0, node.entries.length > 1),
          });
        }
      } else {
        entries.push({
          kind: "submenu",
          id: "priority",
          label: tr`Priority`,
          items: PRIORITIES.map(([p, name]) => ({
            kind: "action",
            id: `prio-${p}`,
            label: name,
            checked: node.priority === p,
            onSelect: () => void applyPriorities(node.entries, p, node.entries.length > 1),
          })),
        });
      }
      if (singleEntry && f.priority > 0 && (f.progress < 1 || f.sequential)) {
        entries.push({
          kind: "action",
          id: "sequential",
          label: tr`Download in order`,
          checked: f.sequential,
          onSelect: () => void setSequential(singleEntry, !f.sequential),
        });
      }
      if (singleEntry) {
        entries.push({
          kind: "action",
          id: "rename",
          label: tr`Rename…`,
          icon: <IconEdit size={14} />,
          onSelect: () =>
            setRenaming({
              kind: "file",
              rowId: node.id,
              torrentId: singleEntry.torrentId,
              path: singleEntry.file.path,
            }),
        });
        // In flat view there are no folder rows, so keep the folder rename submenu handy there.
        if (viewMode === "flat") {
          const above = foldersAbove(singleEntry.file.path);
          if (above.length > 0) {
            entries.push({
              kind: "submenu",
              id: "rename-folder",
              label: tr`Rename folder`,
              icon: <IconFolder size={14} />,
              items: above.map((path) => ({
                kind: "action",
                id: `rename-${path}`,
                label: path,
                onSelect: () =>
                  setRenaming({
                    kind: "folder",
                    rowId: node.id,
                    torrentId: singleEntry.torrentId,
                    path,
                  }),
              })),
            });
          }
        }
      }
      entries.push({ kind: "separator" });
    }

    const { dir: localDir, name: localFile } = placeOf(f, primary.savePath);
    const canLocal = (f.movedTo !== null || f.placement === "save") && pathAvailable === null;
    if (canLocal) {
      entries.push(
        {
          kind: "action",
          id: "file-open",
          label: tr`Open`,
          icon: <IconExternal size={14} />,
          onSelect: () => runPathAction("open", localDir, localFile),
        },
        {
          kind: "action",
          id: "file-reveal",
          label: tr`Show in folder`,
          icon: <IconFolder size={14} />,
          onSelect: () => runPathAction("reveal", localDir, localFile),
        },
      );
    }
    const from = readable(node);
    if (serves && from.file.priority > 0 && mediaKind(from.file.path)) {
      entries.push({
        kind: "action",
        id: "file-play",
        label: tr`Play`,
        icon: <IconPlay size={14} />,
        onSelect: () => setPlaying({ torrentId: from.torrentId, index: from.file.index, number: null }),
      });
    }
    const downloadUrl = fileWebUrl(roots, f, primary.savePath);
    if (downloadUrl || (serves && !canLocal && isFinished(from.file))) {
      entries.push({
        kind: "action",
        id: "file-download",
        label: tr({ message: "Download", context: "save the file here" }),
        icon: <IconDownload size={14} />,
        onSelect: () => (downloadUrl ? openWebUrl(downloadUrl) : save(saveTorrentFile(ownFile(from.torrentId, from.file)))),
      });
    }
    if (links && from.file.priority > 0) {
      entries.push({
        kind: "action",
        id: "file-link",
        label: tr`Get a link…`,
        icon: <IconLink size={14} />,
        onSelect: () => setLinking(linkTo(from.torrentId, { file: from.file.index }, baseName(from.file.path))),
      });
    }
    if (node.archive) entries.push(...archiveLink(node.archive));
    entries.push(
      { kind: "separator" },
      {
        kind: "action",
        id: "copy-file-path",
        label: tr`Copy file path`,
        icon: <IconCopy size={14} />,
        onSelect: () => copy(f.movedTo ?? f.unfinishedPath ?? (multi ? node.fullPath : f.path), tr`file path`),
      },
    );
    return entries;
  }

  function linkTo(torrentId: string, what: Partial<Pick<LinkedTo, "file" | "inside" | "folder">>, name: string): LinkedTo {
    const space = sources.find((s) => s.summary.id === torrentId)?.summary.space ?? 0;
    return { torrentId, space, file: null, inside: null, folder: null, ...what, name };
  }

  /** The menu's entry for a link to a folder. */
  function folderLink(torrentId: string, folder: string, label = tr`Get a link…`): ContextMenuEntry[] {
    if (!links || !looksInside) return [];
    const onSelect = () => setLinking(linkTo(torrentId, { folder }, baseName(folder)));
    return [{ kind: "action", id: "folder-link", label, icon: <IconLink size={14} />, onSelect }];
  }

  function archiveLink({ torrentId, archive }: TreeArchive): ContextMenuEntry[] {
    return folderLink(torrentId, archive.listedAs, tr`Get a link to its contents…`);
  }

  /** Whether files of an archive are downloaded. Nothing to choose once all of it is here. */
  function wantedBox({ torrentId, id, first, archive }: TreeArchive, name: string, files: readonly ArchiveFile[]) {
    const contents = reads.get(id)?.contents;
    const parts = sources.find((s) => s.summary.id === torrentId)?.detail.files.filter((f) => archive.parts.includes(f.index));
    if (!contents || !parts || parts.every(isFinished)) return null;
    const can = !readOnly && wantedFiles(contents, files, true) !== undefined;
    const change = async (on: boolean) => {
      setError(null);
      try {
        await api.setArchiveFiles(torrentId, first, wantedFiles(contents, files, on) ?? null);
        readAgain();
        refetch();
      } catch (e) {
        setError(describeError(e));
      }
    };
    return <WantedBox name={name} files={files} onChange={can ? (on) => void change(on) : null} />;
  }

  /** What can be done with a file in an archive, as far as its archive is known. */
  function innerActions({ archive, file }: InnerFileRow) {
    const { torrentId, first } = archive;
    const open = canOpen(file, reads.get(archive.id)?.contents?.needsPassword ?? false);
    return {
      play: open && mediaKind(file.path) ? () => setPlaying({ torrentId, index: first, number: file.number }) : null,
      download: open && file.progress >= 1 ? () => save(saveTorrentFile(innerFile(torrentId, first, file))) : null,
      link: links ? () => setLinking(linkTo(torrentId, { file: first, inside: file.path }, baseName(file.path))) : null,
    };
  }

  function innerMenuEntries(row: InnerFileRow | InnerFolderRow): ContextMenuEntry[] {
    const path = row.kind === "inner" ? `${row.archive.archive.listedAs}/${row.file.path}` : row.path;
    const entries: ContextMenuEntry[] = [];
    if (row.kind === "innerFolder") entries.push(...folderLink(row.archive.torrentId, row.path));
    else {
      const { play, download, link } = innerActions(row);
      if (play) entries.push({ kind: "action", id: "file-play", label: tr`Play`, icon: <IconPlay size={14} />, onSelect: play });
      if (download) {
        const label = tr({ message: "Download", context: "save the file here" });
        entries.push({ kind: "action", id: "file-download", label, icon: <IconDownload size={14} />, onSelect: download });
      }
      if (link) entries.push({ kind: "action", id: "file-link", label: tr`Get a link…`, icon: <IconLink size={14} />, onSelect: link });
    }
    if (entries.length > 0) entries.push({ kind: "separator" });
    entries.push({ kind: "action", id: "copy-file-path", label: tr`Copy path in the torrent`, icon: <IconCopy size={14} />, onSelect: () => copy(path, tr`path`) });
    return entries;
  }

  function folderMenuEntries(folder: TreeFolderNode): ContextMenuEntry[] {
    const entries: ContextMenuEntry[] = [];
    if (!readOnly) {
      if (allFilesComplete(folder.entries)) {
        const keepState = completedKeepState(folder.entries);
        if (keepState !== "keep") {
          entries.push({
            kind: "action",
            id: "folder-keep",
            label: tr`Keep folder`,
            onSelect: () => void applyPriorities(folder.entries, 4, true),
          });
        }
        if (keepState !== "skip") {
          entries.push({
            kind: "action",
            id: "folder-skip",
            label: tr`Skip folder`,
            onSelect: () => void applyPriorities(folder.entries, 0, true),
          });
        }
      } else {
        entries.push({
          kind: "submenu",
          id: "folder-priority",
          label: tr`Priority for folder`,
          items: PRIORITIES.map(([p, name]) => ({
            kind: "action",
            id: `folder-prio-${p}`,
            label: name,
            checked: folder.priority === p,
            onSelect: () => void applyPriorities(folder.entries, p, true),
          })),
        });
      }
      if (folder.renameTarget) {
        const target = folder.renameTarget;
        entries.push({
          kind: "action",
          id: "folder-rename",
          label: tr`Rename folder…`,
          icon: <IconEdit size={14} />,
          onSelect: () =>
            setRenaming({
              kind: "folder",
              rowId: folder.id,
              torrentId: target.torrentId,
              path: target.path,
            }),
        });
      }
      entries.push({ kind: "separator" });
    }
    const download = saveDirAvailable === null ? null : folderDownload(folder);
    if (download) {
      entries.push(
        {
          kind: "action",
          id: "folder-download",
          label: tr`Download as a zip`,
          icon: <IconDownload size={14} />,
          hint: download.count < folder.entries.length ? tr`${{ have: download.count }} of ${{ n: folder.entries.length }} finished` : undefined,
          onSelect: download.start,
        },
      );
    }
    const link = folder.archive ? archiveLink(folder.archive) : folder.renameTarget ? folderLink(folder.renameTarget.torrentId, folder.renameTarget.path) : [];
    entries.push(...link);
    if (download || link.length > 0) entries.push({ kind: "separator" });
    if (!folder.archive) {
      entries.push(
        {
          kind: "action",
          id: "folder-expand",
          label: tr`Expand folder`,
          onSelect: () => toggleSubtree(folder, false),
        },
        {
          kind: "action",
          id: "folder-collapse",
          label: tr`Collapse folder`,
          onSelect: () => toggleSubtree(folder, true),
        },
        { kind: "separator" },
      );
    }
    entries.push(
      {
        kind: "action",
        id: "copy-folder-path",
        label: tr`Copy folder path`,
        icon: <IconCopy size={14} />,
        onSelect: () => copy(folder.fullPath, tr`folder path`),
      },
    );
    return entries;
  }

  function renderFileRow(node: TreeFileNode, inTree: boolean, expanded?: boolean) {
    const primary = node.entries[0]!;
    const f = primary.file;
    const singleEntry = node.entries.length === 1 ? primary : null;
    const sharedCount = node.entries.length;
    const isRenaming = renaming?.rowId === node.id;
    const displayPath = inTree ? node.name : multi ? node.fullPath : f.path;
    const placed = placeOf(f, primary.savePath);
    const from = readable(node);

    return (
      <tr
        key={node.id}
        className={inTree ? "tree-row tree-file-row" : undefined}
        onContextMenu={(e) => {
          if (e.shiftKey) return;
          e.preventDefault();
          e.stopPropagation();
          setMenu({ kind: "file", anchor: { x: e.clientX, y: e.clientY }, node });
        }}
      >
        <td className="cell-path">
          <div className={inTree || expanded !== undefined ? "tree-cell" : undefined} style={inTree ? { paddingInlineStart: `${node.depth * 18}px` } : undefined}>
            {node.archive && expanded !== undefined && looksInside && (
              <Toggle name={displayPath} expanded={expanded} onToggle={() => toggle(node.archive!.id, expanded)} />
            )}
            {inTree && (
              <span className={node.archive && looksInside ? "tree-folder-icon" : "tree-file-icon"} aria-hidden="true">
                <IconFiles size={13} />
              </span>
            )}
            <div className="tree-cell-body">
              <div className="tree-cell-main">
                {isRenaming ? (
                  <RenameEditor
                    key={renaming.path}
                    torrentId={renaming.torrentId}
                    path={renaming.path}
                    folder={renaming.kind === "folder"}
                    nameOnly={inTree}
                    onDone={(path) => {
                      setRenaming(null);
                      if (path !== null) refetch();
                    }}
                  />
                ) : (
                  <span className="tree-name" dir={inTree ? "auto" : "ltr"} title={node.fullPath}>
                    {displayPath}
                  </span>
                )}
                {multi && sharedCount > 1 && (
                  <span
                    className="chip chip-shared"
                    title={node.entries.map((e) => e.torrentName).join("\n")}
                  >
                    {plural({ torrents: sharedCount }, { one: "# torrent", other: "# torrents" })}
                  </span>
                )}
                {multi && sharedCount === 1 && (
                  <span className="tree-torrent-tag" dir="auto" title={primary.torrentName}>
                    {primary.torrentName}
                  </span>
                )}
                {f.placement === "save" && f.movedTo === null && (
                  <PathActions savePath={placed.dir} file={placed.name} />
                )}
                {f.placement === "save" && f.progress >= 1 && f.movedTo === null && (
                  <WebLink savePath={placed.dir} path={placed.name}>
                    <Trans context="save the file here">Download</Trans>
                  </WebLink>
                )}
                {serves && from.file.priority > 0 && mediaKind(from.file.path) && (
                  <button
                    type="button"
                    className="link file-action"
                    aria-label={tr`Play ${{ path: displayPath }}`}
                    onClick={() => setPlaying({ torrentId: from.torrentId, index: from.file.index, number: null })}
                  >
                    <Trans>Play</Trans>
                  </button>
                )}
                {serves && isFinished(from.file) && saveDirAvailable !== null && fileWebUrl(roots, f, primary.savePath) === null && (
                  <button
                    type="button"
                    className="link file-action"
                    aria-label={tr`Download ${{ path: displayPath }}`}
                    onClick={() => save(saveTorrentFile(ownFile(from.torrentId, from.file)))}
                  >
                    <Trans context="save the file here">Download</Trans>
                  </button>
                )}
                {!readOnly && singleEntry && !isRenaming && (
                  <button
                    type="button"
                    className="link file-rename"
                    aria-label={tr`Rename ${{ path: f.path }}`}
                    onClick={() =>
                      setRenaming({
                        kind: "file",
                        rowId: node.id,
                        torrentId: singleEntry.torrentId,
                        path: singleEntry.file.path,
                      })
                    }
                  >
                    <Trans>Rename</Trans>
                  </button>
                )}
              </div>
              {f.originalPath && (
                <div className="file-note muted">
                  <Trans>Originally {ph({ path: f.originalPath })}</Trans>
                </div>
              )}
              {f.skippedBy && f.priority === 0 && (
                <div className="file-note muted">
                  <Trans>Skipped because it matches <code>{ph({ pattern: f.skippedBy })}</code></Trans>
                </div>
              )}
              {f.reused && <div className="file-reuse muted">{describeReuse(f.reused, f.length)}</div>}
              {f.movedTo !== null && <MovedTo path={f.movedTo} />}
              {f.moveError && (
                <div className="file-note error-text">
                  <Trans>Couldn&apos;t move it: {ph({ moveError: f.moveError })}</Trans>
                </div>
              )}
              {readOnly && f.sequential && (
                <div className="file-note muted">
                  <Trans>Downloading in order</Trans>
                </div>
              )}
              {!readOnly && singleEntry && f.priority > 0 && (f.progress < 1 || f.sequential) && (
                <div>
                  <label className="file-sequential">
                    <input
                      type="checkbox"
                      checked={f.sequential}
                      onChange={(e) => void setSequential(singleEntry, e.target.checked)}
                    />
                    <Trans>Download in order</Trans>
                  </label>
                </div>
              )}
            </div>
          </div>
        </td>
        <td className="end">{formatBytes(node.length)}</td>
        <td>
          <RowProgress share={node.progress} />
        </td>
        <td>{fileLocationBadge(f)}</td>
        <td>
          {allFilesComplete(node.entries) ? (
            <KeepChoice
              label={tr`Keep or skip ${{ path: displayPath }}`}
              state={completedKeepState(node.entries)}
              readOnly={readOnly}
              onChange={(p) => void applyPriorities(node.entries, p, sharedCount > 1)}
            />
          ) : readOnly ? (
            node.priority === null ? (
              <span className="muted">
                <Trans>Mixed</Trans>
              </span>
            ) : (
              priorityLabel(node.priority)
            )
          ) : (
            <select
              aria-label={tr`Priority of ${{ path: displayPath }}`}
              value={node.priority === null ? "mixed" : String(node.priority)}
              onChange={(e) => {
                if (e.target.value === "mixed") return;
                void applyPriorities(node.entries, Number(e.target.value), sharedCount > 1);
              }}
            >
              {node.priority === null && (
                <option value="mixed" disabled>
                  <Trans>Mixed</Trans>
                </option>
              )}
              {PRIORITIES.map(([p, name]) => (
                <option key={p} value={String(p)}>
                  {name}
                </option>
              ))}
            </select>
          )}
        </td>
      </tr>
    );
  }

  function renderFolderRow(folder: TreeFolderNode, expanded: boolean) {
    const isRenaming = renaming?.kind === "folder" && renaming.rowId === folder.id;
    const renameTarget = folder.renameTarget;
    const download = saveDirAvailable === null ? null : folderDownload(folder);
    const { archive } = folder;
    const flip = () => (archive ? toggle(archive.id, expanded) : toggleFolder(folder.id));

    return (
      <tr
        key={folder.id}
        className={`tree-row tree-folder-row ${folder.isSaveRoot ? "tree-save-root" : ""}`}
        onContextMenu={(e) => {
          if (e.shiftKey) return;
          e.preventDefault();
          e.stopPropagation();
          setMenu({ kind: "folder", anchor: { x: e.clientX, y: e.clientY }, node: folder });
        }}
      >
        <td className="cell-path">
          <div className="tree-cell" style={{ paddingInlineStart: `${folder.depth * 18}px` }}>
            <Toggle name={folder.name} expanded={expanded} onToggle={flip} />
            <span className="tree-folder-icon" aria-hidden="true">
              {archive ? <IconFiles size={13} /> : <IconFolder size={13} />}
            </span>
            <div className="tree-cell-body">
              <div className="tree-cell-main">
                {isRenaming ? (
                  <RenameEditor
                    key={renaming.path}
                    torrentId={renaming.torrentId}
                    path={renaming.path}
                    folder
                    nameOnly
                    onDone={(path) => {
                      setRenaming(null);
                      if (path !== null) refetch();
                    }}
                  />
                ) : (
                  <button
                    type="button"
                    className="tree-folder-btn"
                    dir="auto"
                    title={folder.fullPath}
                    onClick={flip}
                  >
                    {folder.name}
                  </button>
                )}
                <span className="tree-folder-meta muted">
                  {archive
                    ? plural({ parts: folder.fileCount }, { one: "# part", other: "# parts" })
                    : plural({ files: folder.fileCount }, { one: "# file", other: "# files" })}
                </span>
                {multi && folder.torrentIds.length > 1 && (
                  <span className="chip chip-shared">
                    {plural({ torrents: folder.torrentIds.length }, { one: "# torrent", other: "# torrents" })}
                  </span>
                )}
                {download && (
                  <button
                    type="button"
                    className="link file-action"
                    aria-label={tr`Download the finished files in ${{ name: folder.name }} as a zip`}
                    onClick={download.start}
                  >
                    <Trans context="save the file here">Download</Trans>
                  </button>
                )}
                {!readOnly && renameTarget && !isRenaming && (
                  <button
                    type="button"
                    className="link file-rename"
                    aria-label={tr`Rename folder ${{ path: renameTarget.path }}`}
                    onClick={() =>
                      setRenaming({
                        kind: "folder",
                        rowId: folder.id,
                        torrentId: renameTarget.torrentId,
                        path: renameTarget.path,
                      })
                    }
                  >
                    <Trans>Rename</Trans>
                  </button>
                )}
              </div>
            </div>
          </div>
        </td>
        <td className="end">{formatBytes(folder.totalBytes)}</td>
        <td>
          <RowProgress share={folder.progress} />
        </td>
        <td />
        <td>
          {allFilesComplete(folder.entries) ? (
            <KeepChoice
              label={tr`Keep or skip folder ${{ name: folder.name }}`}
              state={completedKeepState(folder.entries)}
              readOnly={readOnly}
              onChange={(p) => void applyPriorities(folder.entries, p, true)}
            />
          ) : readOnly ? (
            folder.priority === null ? (
              <span className="muted">
                <Trans>Mixed</Trans>
              </span>
            ) : (
              priorityLabel(folder.priority)
            )
          ) : (
            <select
              aria-label={tr`Priority of folder ${{ name: folder.name }}`}
              value={folder.priority === null ? "mixed" : String(folder.priority)}
              onChange={(e) => {
                if (e.target.value === "mixed") return;
                void applyPriorities(folder.entries, Number(e.target.value), true);
              }}
            >
              {folder.priority === null && (
                <option value="mixed" disabled>
                  <Trans>Mixed</Trans>
                </option>
              )}
              {PRIORITIES.map(([p, name]) => (
                <option key={p} value={String(p)}>
                  {name}
                </option>
              ))}
            </select>
          )}
        </td>
      </tr>
    );
  }

  function renderRow(r: FlatTreeRow | ArchiveRow) {
    const onMenu = (row: InnerFileRow | InnerFolderRow) => (e: MouseEvent) => {
      if (e.shiftKey) return;
      e.preventDefault();
      e.stopPropagation();
      setMenu({ kind: "inner", anchor: { x: e.clientX, y: e.clientY }, row });
    };
    switch (r.kind) {
      case "folder":
        return renderFolderRow(r.node, r.expanded);
      case "file":
        return renderFileRow(r.node, !flat, r.expanded);
      case "part":
        return renderFileRow(r.node, true);
      case "inner":
        return <InnerFile key={r.id} row={r} actions={innerActions(r)} onMenu={onMenu(r)} last={wantedBox(r.archive, r.name, [r.file])} />;
      case "innerFolder":
        return <InnerFolder key={r.id} row={r} onToggle={() => toggle(r.id, r.expanded)} onMenu={onMenu(r)} last={wantedBox(r.archive, r.name, r.files)} />;
      case "note":
        return (
          <ArchiveNote
            key={r.id}
            row={r}
            readOnly={readOnly}
            onAll={whole.has(r.archive.id) ? null : () => listAll(r.archive.id)}
            onPassword={readAgain}
          />
        );
      case "parts":
        return (
          <tr key={r.id} className="tree-row archived-row">
            <td className="cell-path" colSpan={5}>
              <div className="tree-cell" style={{ paddingInlineStart: `${r.depth * 18}px` }}>
                <Toggle name={tr`the parts of ${{ name: r.node.name }}`} expanded={r.expanded} onToggle={() => toggle(r.id, r.expanded)} />
                <button type="button" className="link" onClick={() => toggle(r.id, r.expanded)}>
                  {plural({ parts: r.node.fileCount }, { one: "The archive's # part", other: "The archive's # parts" })}
                </button>
              </div>
            </td>
          </tr>
        );
    }
  }

  const playingIn = playing && sources.find((s) => s.summary.id === playing.torrentId);
  const playingFile = (() => {
    if (!playing || !playingIn) return null;
    const { torrentId, index, number } = playing;
    if (number === null) {
      const own = playingIn.detail.files.find((f) => f.index === index);
      return own ? ownFile(torrentId, own) : null;
    }
    const inner = reads.get(archiveId(torrentId, index))?.contents?.files.find((f) => f.number === number);
    return inner ? innerFile(torrentId, index, inner) : null;
  })();

  return (
    <>
      {(single || (!readOnly && heldEntries.length > 0)) && (
        <div className="files-bar">
          {single &&
            (readOnly ? (
              <span className="inline-field">
                <span>
                  <Trans>Deselected files with data:</Trans>
                </span>{" "}
                {single.detail.unwantedPolicy === "hold" ? tr`moved to the held area` : tr`deleted`}
              </span>
            ) : (
              <label className="inline-field">
                <span>
                  <Trans>Deselected files with data:</Trans>
                </span>
                <select
                  aria-label={tr`What happens to deselected files`}
                  value={single.detail.unwantedPolicy}
                  onChange={(e) => setPolicy(e.target.value as UnwantedPolicy)}
                >
                  <option value="hold">
                    <Trans>Move to the held area</Trans>
                  </option>
                  <option value="delete">
                    <Trans>Delete</Trans>
                  </option>
                </select>
              </label>
            ))}
          {!readOnly && heldEntries.length > 0 && (
            <button type="button" onClick={() => void releaseAllHeld()}>
              <Trans>
                Delete held files ({ph({ heldCount: heldEntries.length })}, {ph({ heldBytes: formatBytes(heldBytes) })})
              </Trans>
            </button>
          )}
        </div>
      )}

      {(totalFiles > 5 || multi || hasFolders || viewMode === "flat" || (!readOnly && totalFiles > 1)) && (
        <div className="files-controls">
          {(totalFiles > 5 || multi) && (
            <input
              type="search"
              className="files-filter"
              placeholder={tr`Filter ${{ count: totalFiles }} files…`}
              title={tr`Filter by path. Prefix a term with - to exclude (e.g. -sample).`}
              aria-label={tr`Filter files`}
              value={fileFilter}
              onChange={(e) => setFileFilter(e.target.value)}
            />
          )}
          {(hasFolders || multi || viewMode === "flat") && (
            <div className="segmented" role="group" aria-label={tr`Files layout`}>
              <button
                type="button"
                className={viewMode === "tree" ? "active" : undefined}
                aria-pressed={viewMode === "tree"}
                onClick={() => switchView("tree")}
              >
                <Trans>Tree</Trans>
              </button>
              <button
                type="button"
                className={viewMode === "flat" ? "active" : undefined}
                aria-pressed={viewMode === "flat"}
                onClick={() => switchView("flat")}
              >
                <Trans>Flat</Trans>
              </button>
            </div>
          )}
          {viewMode === "tree" && hasFolders && !needle && (
            <button
              type="button"
              className="files-tree-expand"
              onClick={() => setCollapsed(allCollapsed ? new Set() : new Set(tree.folderIds))}
            >
              {allCollapsed ? tr`Expand all` : tr`Collapse all`}
            </button>
          )}
          {!readOnly && totalFiles > 1 && (
            <span className="files-bulk">
              {allFilesComplete(tree.entries) ? (
                <>
                  <button
                    type="button"
                    disabled={tree.entries.length === 0}
                    onClick={() => void applyPriorities(tree.entries, 4, true)}
                  >
                    {needle ? tr`Keep matching (${{ count: tree.uniqueFileCount }})` : tr`Keep all`}
                  </button>
                  <button
                    type="button"
                    disabled={tree.entries.length === 0}
                    onClick={() => void applyPriorities(tree.entries, 0, true)}
                  >
                    {needle ? tr`Skip matching (${{ count: tree.uniqueFileCount }})` : tr`Skip all`}
                  </button>
                </>
              ) : (
                <>
                  <button
                    type="button"
                    disabled={tree.entries.length === 0}
                    onClick={() => void applyPriorities(tree.entries, 4, true)}
                  >
                    {needle ? tr`Select matching (${{ count: tree.uniqueFileCount }})` : tr`All normal`}
                  </button>
                  <button
                    type="button"
                    disabled={tree.entries.length === 0}
                    onClick={() => void applyPriorities(tree.entries, 7, true)}
                  >
                    {needle ? tr`High priority` : tr`All high`}
                  </button>
                  <button
                    type="button"
                    disabled={tree.entries.length === 0}
                    onClick={() => void applyPriorities(tree.entries, 0, true)}
                  >
                    {needle ? tr`Skip matching (${{ count: tree.uniqueFileCount }})` : tr`Skip all`}
                  </button>
                </>
              )}
            </span>
          )}
        </div>
      )}

      {viewMode === "tree" && (tree.sharedRoot || tree.sharedFileCount > 0) && (
        <div className="files-tree-summary muted">
          {tree.sharedRoot && (
            <span>
              <Trans>
                Root: <code>{ph({ root: tree.sharedRoot })}</code>
              </Trans>
            </span>
          )}
          {multi && (
            <span>
              {plural({ files: tree.uniqueFileCount }, { one: "# file", other: "# files" })}
            </span>
          )}
          {tree.sharedFileCount > 0 && (
            <span className="files-shared-note">
              {plural(
                { shared: tree.sharedFileCount },
                { one: "# file shared across selected torrents", other: "# files shared across selected torrents" },
              )}
            </span>
          )}
        </div>
      )}

      {anyNotInFolder && (
        <p className="hint muted">
          <Trans>
            Deselected files are never in the save folder. <strong>Held</strong> files are kept by apitorrent and come back instantly when selected again.{" "}
            <strong>Not in folder</strong> files keep only the bytes they share with wanted files.
          </Trans>
        </p>
      )}
      {error && <p className="error-text">{said(error)}</p>}

      <table className="files files-tree-table">
        <thead>
          <tr>
            <th>
              <Trans>File</Trans>
              {!readOnly && (
                <Tip label={tr`About downloading in order`}>
                  <Trans>
                    <strong>Download in order</strong> fetches a file front to back, so you can watch or read it while it downloads. Its first and last parts
                    come first, since players need them. The rest of the torrent keeps downloading around it.
                  </Trans>
                </Tip>
              )}
            </th>
            <th className="end">
              <Trans>Size</Trans>
            </th>
            <th>
              <Trans>Progress</Trans>
            </th>
            <th>
              <Trans>Location</Trans>
            </th>
            <th>
              <Trans>Priority</Trans>
            </th>
          </tr>
        </thead>
        <tbody>
          {rows.map(renderRow)}
        </tbody>
      </table>

      {tree.uniqueFileCount === 0 && needle && (
        <p className="muted">
          <Trans>No files match &ldquo;{fileFilter}&rdquo;.</Trans>
        </p>
      )}

      {menu?.kind === "file" && (
        <ContextMenu
          anchor={menu.anchor}
          ariaLabel={tr`Actions for ${{ path: menu.node.name }}`}
          header={{
            title: menu.node.name,
            subtitle: `${formatBytes(menu.node.length)} · ${formatPercent(menu.node.progress)}`,
          }}
          entries={fileMenuEntries(menu.node)}
          onClose={() => setMenu(null)}
        />
      )}
      {menu?.kind === "folder" && (
        <ContextMenu
          anchor={menu.anchor}
          ariaLabel={tr`Actions for folder ${{ name: menu.node.name }}`}
          header={{
            title: menu.node.name,
            subtitle: `${plural({ files: menu.node.fileCount }, { one: "# file", other: "# files" })} · ${formatBytes(menu.node.totalBytes)}`,
          }}
          entries={folderMenuEntries(menu.node)}
          onClose={() => setMenu(null)}
        />
      )}
      {menu?.kind === "inner" && (
        <ContextMenu
          anchor={menu.anchor}
          ariaLabel={tr`Actions for ${{ path: menu.row.name }}`}
          header={{
            title: baseName(menu.row.name),
            subtitle: `${formatBytes(menu.row.kind === "inner" ? menu.row.file.size : menu.row.bytes)} · ${formatPercent(menu.row.kind === "inner" ? menu.row.file.progress : menu.row.progress)}`,
          }}
          entries={innerMenuEntries(menu.row)}
          onClose={() => setMenu(null)}
        />
      )}
      {playingIn && playingFile && (
        <PlayerDialog torrent={playingIn.summary} file={playingFile} links={links} readOnly={readOnly} onClose={() => setPlaying(null)} />
      )}
      {linking && <FileLinkDialog to={linking} onClose={() => setLinking(null)} />}
    </>
  );
}
