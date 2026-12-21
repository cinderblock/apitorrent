// Files tab for both a single torrent and a combined multi-torrent selection.
// Renders either a collapsible folder tree (default, merging shared directories and paths across
// selected torrents) or a flat file table, with folder-level rollups, priority control, and inline
// renaming on real file and folder rows.

import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useMemo, useState } from "react";

import { api } from "../api/client";
import type { TorrentFile } from "../api/generated/TorrentFile";
import type { UnwantedPolicy } from "../api/generated/UnwantedPolicy";
import { describeError } from "../auth/flow";
import { PathActions, runPathAction, usePathAvailable } from "../desktop/PathActions";
import { formatBytes, formatPercent } from "../format";
import { describeReuse } from "../library";
import { ContextMenu } from "./ContextMenu";
import type { ContextMenuEntry, Point } from "./contextMenuModel";
import { useCapability, useFileLinks } from "./capabilities";
import { fileWebUrl, isFinished, mediaKind, saveArchive, saveTorrentFile } from "./fileContent";
import { FileLinkDialog } from "./FileLinks";
import { placeOf, splitMovedPath } from "./fileSettings";
import {
  buildFileTree,
  defaultCollapsedFolders,
  flattenFileTree,
  loadFilesViewMode,
  nearestFilePriority,
  saveFilesViewMode,
  type FilesViewMode,
  type TorrentFilesSource,
  type TreeFileEntry,
  type TreeFileNode,
  type TreeFolderNode,
} from "./fileTree";
import {
  IconChevronDown,
  IconChevronRight,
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
  return (
    <div className="file-note muted">
      <Trans>
        Moved to <code>{path}</code>, seeding from there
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
  | { kind: "folder"; anchor: Point; node: TreeFolderNode };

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
  const [opened, setOpened] = useState<{ as: "player" | "link"; torrentId: string; index: number } | null>(null);

  const roots = useStorageRoots();
  const serves = useCapability("file-content");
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

  const rows = useMemo(
    () => flattenFileTree(tree.roots, collapsed, needle !== ""),
    [tree.roots, collapsed, needle],
  );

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
        const label = priorityLabel(priority);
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
    return { count: done.length, start: () => save(saveArchive(id, done.length === all ? null : done, folder.name)) };
  }

  function fileMenuEntries(node: TreeFileNode): ContextMenuEntry[] {
    const entries: ContextMenuEntry[] = [];
    const primary = node.entries[0]!;
    const f = primary.file;
    const singleEntry = node.entries.length === 1 ? primary : null;

    if (!readOnly) {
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
        onSelect: () => setOpened({ as: "player", torrentId: from.torrentId, index: from.file.index }),
      });
    }
    const downloadUrl = fileWebUrl(roots, f, primary.savePath);
    if (downloadUrl || (serves && !canLocal && isFinished(from.file))) {
      entries.push({
        kind: "action",
        id: "file-download",
        label: tr({ message: "Download", context: "save the file here" }),
        icon: <IconDownload size={14} />,
        onSelect: () => (downloadUrl ? openWebUrl(downloadUrl) : save(saveTorrentFile(from.torrentId, from.file))),
      });
    }
    if (links && from.file.priority > 0) {
      entries.push({
        kind: "action",
        id: "file-link",
        label: tr`Get a link…`,
        icon: <IconLink size={14} />,
        onSelect: () => setOpened({ as: "link", torrentId: from.torrentId, index: from.file.index }),
      });
    }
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

  function folderMenuEntries(folder: TreeFolderNode): ContextMenuEntry[] {
    const entries: ContextMenuEntry[] = [];
    if (!readOnly) {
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
        { kind: "separator" },
      );
    }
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

  function renderFileRow(node: TreeFileNode, inTree: boolean) {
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
          <div className={inTree ? "tree-cell" : undefined} style={inTree ? { paddingLeft: `${node.depth * 18}px` } : undefined}>
            {inTree && (
              <span className="tree-file-icon" aria-hidden="true">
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
                  <span className="tree-name" title={node.fullPath}>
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
                  <span className="tree-torrent-tag" title={primary.torrentName}>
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
                    onClick={() => setOpened({ as: "player", torrentId: from.torrentId, index: from.file.index })}
                  >
                    <Trans>Play</Trans>
                  </button>
                )}
                {serves && isFinished(from.file) && saveDirAvailable !== null && fileWebUrl(roots, f, primary.savePath) === null && (
                  <button
                    type="button"
                    className="link file-action"
                    aria-label={tr`Download ${{ path: displayPath }}`}
                    onClick={() => save(saveTorrentFile(from.torrentId, from.file))}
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
          <div className="file-progress">
            <span className="file-progress-bar" aria-hidden="true">
              <span
                className={`file-progress-fill ${node.progress >= 1 ? "done" : ""}`}
                style={{ width: `${Math.min(100, node.progress * 100)}%`, display: "block" }}
              />
            </span>
            <span>{formatPercent(node.progress)}</span>
          </div>
        </td>
        <td>{fileLocationBadge(f)}</td>
        <td>
          {readOnly ? (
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
          <div className="tree-cell" style={{ paddingLeft: `${folder.depth * 18}px` }}>
            <button
              type="button"
              className="tree-toggle"
              aria-expanded={expanded}
              aria-label={expanded ? tr`Collapse ${{ name: folder.name }}` : tr`Expand ${{ name: folder.name }}`}
              onClick={() => toggleFolder(folder.id)}
            >
              {expanded ? <IconChevronDown size={13} /> : <IconChevronRight size={13} />}
            </button>
            <span className="tree-folder-icon" aria-hidden="true">
              <IconFolder size={13} />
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
                    title={folder.fullPath}
                    onClick={() => toggleFolder(folder.id)}
                  >
                    {folder.name}
                  </button>
                )}
                <span className="tree-folder-meta muted">
                  {plural({ files: folder.fileCount }, { one: "# file", other: "# files" })}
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
          <div className="file-progress">
            <span className="file-progress-bar" aria-hidden="true">
              <span
                className={`file-progress-fill ${folder.progress >= 1 ? "done" : ""}`}
                style={{ width: `${Math.min(100, folder.progress * 100)}%`, display: "block" }}
              />
            </span>
            <span>{formatPercent(folder.progress)}</span>
          </div>
        </td>
        <td />
        <td>
          {readOnly ? (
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

  const openedIn = opened && sources.find((s) => s.summary.id === opened.torrentId);
  const openedFile = openedIn?.detail.files.find((f) => f.index === opened?.index);

  // Flat list of unique file nodes when Flat mode is selected.
  const flatFileNodes = useMemo(() => {
    const out: TreeFileNode[] = [];
    function collect(nodes: readonly (TreeFolderNode | TreeFileNode)[]) {
      for (const n of nodes) {
        if (n.kind === "folder") collect(n.children);
        else out.push(n);
      }
    }
    collect(tree.roots);
    return out;
  }, [tree.roots]);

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
      {error && <p className="error-text">{error}</p>}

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
          {viewMode === "tree"
            ? rows.map((r) => (r.kind === "folder" ? renderFolderRow(r.node, r.expanded) : renderFileRow(r.node, true)))
            : flatFileNodes.map((n) => renderFileRow(n, false))}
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
      {openedIn && openedFile && opened?.as === "player" && (
        <PlayerDialog torrent={openedIn.summary} file={openedFile} links={links} readOnly={readOnly} onClose={() => setOpened(null)} />
      )}
      {openedIn && openedFile && opened?.as === "link" && (
        <FileLinkDialog
          file={{ torrentId: opened.torrentId, space: openedIn.summary.space, index: openedFile.index, path: openedFile.path }}
          onClose={() => setOpened(null)}
        />
      )}
    </>
  );
}
