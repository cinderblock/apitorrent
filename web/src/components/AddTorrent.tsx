import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useId, useMemo, useRef, useState, type DragEvent } from "react";

import { api, ApiRequestError, fileToBase64 } from "../api/client";
import type { AddSource } from "../api/generated/AddSource";
import type { SpaceContext } from "../api/generated/SpaceContext";
import type { SpaceView } from "../api/generated/SpaceView";
import type { TorrentPreview } from "../api/generated/TorrentPreview";
import type { UnwantedPolicy } from "../api/generated/UnwantedPolicy";
import { FolderInput, useLocalMode } from "../desktop/FolderInput";
import { formatBytes } from "../format";
import { navigate } from "../router";
import { spacesApi } from "../spaces/api";
import { atLeast, loadSpaceContext, refreshSpaces, useSpaceContext } from "../spaces/context";
import { spaceInitials, spaceTone } from "../spaces/spaceSwitcherModel";
import {
  addTrackerToMatchRules,
  buildAddOptions,
  buildFilePrioritiesArray,
  buildFolderPresets,
  combineSpaceSuggestions,
  countCustomizedAdvanced,
  DEFAULT_ADVANCED,
  extractLinks,
  formatMatchReason,
  isPathWithinRoots,
  isWebUrl,
  normalizeTrackerHost,
  parseMagnetQuick,
  resolveEffectiveSavePath,
  selectedFilesSummary,
  urlName,
  type AddAdvancedState,
} from "./addTorrentModel";
import { FILE_ORDERS, moveProblems } from "./fileSettings";
import { withTags } from "../state/tags";
import { IconChevronDown, IconX } from "./Icons";
import { MoveCompletedFields } from "./MoveCompletedFields";
import { SeedLimitsFields } from "./SeedLimitsFields";
import { TagField } from "./TagField";
import { showToast } from "./Toast";
import "./addTorrent.css";

interface Props {
  /** Files dropped on the window, to add straight away. */
  initialFiles: File[];
  /** Links to add (one per line), such as a magnet link the desktop app was opened with. */
  initialMagnet?: string;
  /** Labels already used in the current space, for autocomplete suggestions. */
  labels?: readonly string[];
  /** Tags already used in the current space, offered while typing. */
  tags?: readonly string[];
  /** Recent download folders in the current space, for storage quick-picks. */
  folders?: readonly string[];
  /** Test hook: supply space context directly. */
  spaceContext?: SpaceContext | null;
  /** Test hook: render Advanced options open initially. */
  initialAdvancedOpen?: boolean;
  onClose: () => void;
}

interface Outcome {
  name: string;
  error: string | null;
}

interface FileEntry {
  key: string;
  name: string;
  /** Where its bytes come from, until `base64` holds them. */
  file: File | null;
  /** The URL it was downloaded from, for as long as that is among the links. */
  url: string | null;
  base64: string | null;
  preview: TorrentPreview | null;
  inspecting: boolean;
  inspectError: string | null;
  priorities: Map<number, number>;
  filesOpen: boolean;
  fileFilter: string;
}

interface LinkState {
  preview: TorrentPreview | null;
  /** The magnet link a URL redirected to. One that led to a file becomes a `FileEntry`. */
  source: AddSource | null;
  inspecting: boolean;
  error: string | null;
}

/** How long the links must stay unchanged before they are looked at. A URL is asked for over
 * the network, so not while someone types it. */
const MAGNET_PAUSE_MS = 200;
const URL_PAUSE_MS = 1000;

const describeError = (err: unknown) => (err instanceof ApiRequestError ? err.message : String(err));

const FILE_PRIORITIES: ReadonlyArray<[number, string]> = [
  [0, tr`Skip`],
  [1, tr`Low`],
  [4, tr`Normal`],
  [7, tr`High`],
];

let nextFileKey = 1;

function makeFileEntry(file: File): FileEntry {
  return {
    key: `f-${nextFileKey++}`,
    name: file.name,
    file,
    url: null,
    base64: null,
    preview: null,
    inspecting: true,
    inspectError: null,
    priorities: new Map(),
    filesOpen: false,
    fileFilter: "",
  };
}

/** What a link itself says, before the server has looked at it. */
function quickLook(link: string): ReturnType<typeof parseMagnetQuick> {
  return isWebUrl(link) ? { name: urlName(link), trackers: [], totalSize: null } : parseMagnetQuick(link);
}

export function AddTorrent({
  initialFiles,
  initialMagnet = "",
  labels = [],
  tags: knownTags = [],
  folders = [],
  spaceContext,
  initialAdvancedOpen = false,
  onClose,
}: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const idPrefix = useId();
  const liveSpaceCtx = useSpaceContext();
  const spaceCtx = spaceContext !== undefined ? spaceContext : liveSpaceCtx;
  // The server's folders are this computer's only in the desktop app's Local mode.
  const localMode = useLocalMode();

  const writableSpaces: SpaceView[] = useMemo(() => {
    if (!spaceCtx) return [];
    return spaceCtx.spaces.filter((s) => atLeast(s.role, "user"));
  }, [spaceCtx]);

  const writableIdSet = useMemo(() => new Set(writableSpaces.map((s) => s.id)), [writableSpaces]);
  const spaceById = useMemo(
    () => new Map((spaceCtx?.spaces ?? []).map((s) => [s.id, s])),
    [spaceCtx],
  );

  // Pick the current space if writable, else the first writable space.
  const defaultSpaceSlug = useMemo(() => {
    if (!spaceCtx) return null;
    if (atLeast(spaceCtx.current.role, "user")) return spaceCtx.current.slug;
    return writableSpaces[0]?.slug ?? null;
  }, [spaceCtx, writableSpaces]);

  const [fileEntries, setFileEntries] = useState<FileEntry[]>(() => initialFiles.map(makeFileEntry));
  const [linkText, setLinkText] = useState(initialMagnet);
  const [linkStates, setLinkStates] = useState<Map<string, LinkState>>(() => new Map());
  const [dragOver, setDragOver] = useState(false);

  const [spaceSlug, setSpaceSlug] = useState<string | null>(defaultSpaceSlug);
  const [manualSpace, setManualSpace] = useState(false);
  const [rememberTracker, setRememberTracker] = useState(false);

  const [savePath, setSavePath] = useState("");
  const [label, setLabel] = useState("");
  const [manualLabel, setManualLabel] = useState(false);
  const [tags, setTags] = useState<string[]>([]);
  const [paused, setPaused] = useState(false);

  const [advancedOpen, setAdvancedOpen] = useState(initialAdvancedOpen);
  const [advanced, setAdvanced] = useState<AddAdvancedState>(DEFAULT_ADVANCED);

  const [busy, setBusy] = useState(false);
  const [outcomes, setOutcomes] = useState<Outcome[]>([]);

  // Track which files and links have already kicked off inspection so we don't duplicate
  // requests. A link's promise gives what to add for it.
  const inspectedFilesRef = useRef<Set<string>>(new Set());
  const lookupsRef = useRef<Map<string, Promise<AddSource>>>(new Map());
  // Answers that come once the dialog is gone are dropped; those that come after another file
  // or link was added are not.
  const open = useRef(true);
  useEffect(() => {
    open.current = true;
    return () => {
      open.current = false;
    };
  }, []);

  useEffect(() => {
    // An in-page modal dialog, not a browser prompt: it never blocks the page.
    dialog.current?.showModal();
  }, []);

  // Initialize selected space once space context arrives (if it loaded asynchronously).
  useEffect(() => {
    if (spaceSlug === null && defaultSpaceSlug !== null) {
      setSpaceSlug(defaultSpaceSlug);
    }
  }, [spaceSlug, defaultSpaceSlug]);

  // Inspect newly queued .torrent files.
  useEffect(() => {
    for (const entry of fileEntries) {
      const { file } = entry;
      if (file === null || inspectedFilesRef.current.has(entry.key)) continue;
      inspectedFilesRef.current.add(entry.key);
      void (async () => {
        try {
          const data = await fileToBase64(file);
          if (!open.current) return;
          setFileEntries((prev) =>
            prev.map((e) => (e.key === entry.key ? { ...e, base64: data } : e)),
          );
          try {
            const preview = await api.inspect({ kind: "torrentFile", data });
            if (!open.current) return;
            setFileEntries((prev) =>
              prev.map((e) =>
                e.key === entry.key
                  ? { ...e, preview, inspecting: false, inspectError: null }
                  : e,
              ),
            );
          } catch (err) {
            if (!open.current) return;
            // Older daemon without /torrents/inspect: stay usable without preview.
            const unsupported = err instanceof ApiRequestError && err.status === 404;
            setFileEntries((prev) =>
              prev.map((e) =>
                e.key === entry.key
                  ? {
                      ...e,
                      inspecting: false,
                      inspectError: unsupported ? null : describeError(err),
                    }
                  : e,
              ),
            );
          }
        } catch (err) {
          if (!open.current) return;
          setFileEntries((prev) =>
            prev.map((e) =>
              e.key === entry.key
                ? { ...e, inspecting: false, inspectError: String(err) }
                : e,
            ),
          );
        }
      })();
    }
  }, [fileEntries]);

  const links = useMemo(() => extractLinks(linkText), [linkText]);
  // What to add: the files, with those that the links led to, and the links that haven't
  // led to one.
  const entries = useMemo(
    () => fileEntries.filter((e) => e.url === null || links.includes(e.url)),
    [fileEntries, links],
  );
  const openLinks = useMemo(
    () => links.filter((link) => !fileEntries.some((e) => e.url === link)),
    [fileEntries, links],
  );

  // Look at links once the user has stopped typing or has pasted them.
  useEffect(() => {
    const fresh = links.filter((link) => !lookupsRef.current.has(link));
    if (fresh.length === 0) return;
    const setLink = (link: string, state: LinkState) => {
      if (open.current) setLinkStates((prev) => new Map(prev).set(link, state));
    };
    const look = async (link: string): Promise<AddSource> => {
      const asked: AddSource = isWebUrl(link) ? { kind: "url", url: link } : { kind: "magnet", uri: link };
      setLink(link, { preview: null, source: null, inspecting: true, error: null });
      try {
        const preview = await api.inspect(asked);
        const source = preview.source ?? null;
        if (source?.kind === "torrentFile" && open.current) {
          const entry: FileEntry = {
            key: `f-${nextFileKey++}`,
            name: preview.name,
            file: null,
            url: link,
            base64: source.data,
            preview,
            inspecting: false,
            inspectError: null,
            priorities: new Map(),
            filesOpen: false,
            fileFilter: "",
          };
          setFileEntries((prev) => [...prev, entry]);
        }
        setLink(link, { preview, source, inspecting: false, error: null });
        return source ?? asked;
      } catch (err) {
        // Older daemon without /torrents/inspect: stay usable without preview.
        const unsupported = err instanceof ApiRequestError && err.status === 404;
        setLink(link, { preview: null, source: null, inspecting: false, error: unsupported ? null : describeError(err) });
        return asked;
      }
    };
    const timers = fresh.map((link) =>
      setTimeout(() => lookupsRef.current.set(link, look(link)), isWebUrl(link) ? URL_PAUSE_MS : MAGNET_PAUSE_MS),
    );
    return () => timers.forEach(clearTimeout);
  }, [links]);

  // All available previews across files and links.
  const allPreviews = useMemo(() => {
    const out: TorrentPreview[] = [];
    for (const e of entries) {
      if (e.preview) out.push(e.preview);
    }
    for (const link of openLinks) {
      const p = linkStates.get(link)?.preview;
      if (p) out.push(p);
    }
    return out;
  }, [entries, openLinks, linkStates]);

  // Combined space auto-match suggestion across queued items.
  const suggestion = useMemo(
    () => combineSpaceSuggestions(allPreviews, writableIdSet),
    [allPreviews, writableIdSet],
  );

  // Auto-select the suggested space (and its default label) unless the user overrode them.
  useEffect(() => {
    if (!suggestion) return;
    if (!manualSpace && suggestion.slug !== spaceSlug) {
      setSpaceSlug(suggestion.slug);
    }
    if (!manualLabel && suggestion.defaultLabel && label === "") {
      setLabel(suggestion.defaultLabel);
    }
  }, [suggestion, manualSpace, manualLabel, spaceSlug, label]);

  const selectedSpace = useMemo(
    () => writableSpaces.find((s) => s.slug === spaceSlug) ?? spaceCtx?.current ?? null,
    [writableSpaces, spaceSlug, spaceCtx],
  );

  const effectiveSave = useMemo(
    () => resolveEffectiveSavePath(selectedSpace, savePath, label),
    [selectedSpace, savePath, label],
  );

  const saveOutsideRoots = useMemo(() => {
    if (!selectedSpace || selectedSpace.storageRoots.length === 0) return false;
    if (!savePath.trim()) return false;
    return !isPathWithinRoots(savePath, selectedSpace.storageRoots);
  }, [selectedSpace, savePath]);

  const folderPresets = useMemo(
    () => buildFolderPresets(selectedSpace, selectedSpace?.slug === spaceCtx?.current.slug ? folders : []),
    [selectedSpace, spaceCtx, folders],
  );

  const labelSuggestions = useMemo(() => {
    const set = new Set<string>();
    if (selectedSpace) {
      if (selectedSpace.matchRules.defaultLabel) set.add(selectedSpace.matchRules.defaultLabel);
      for (const r of selectedSpace.folderRules) set.add(r.label);
    }
    if (!selectedSpace || selectedSpace.slug === spaceCtx?.current.slug) {
      for (const l of labels) set.add(l);
    }
    return [...set].sort();
  }, [selectedSpace, spaceCtx, labels]);

  // Primary tracker across queued items, for the one-click "Always default <tracker> to <Space>" shortcut.
  const primaryTracker = useMemo(() => {
    for (const p of allPreviews) {
      if (p.trackers.length > 0) return p.trackers[0]!;
    }
    for (const link of openLinks) {
      const { trackers } = quickLook(link);
      if (trackers.length > 0) return trackers[0]!;
    }
    return null;
  }, [allPreviews, openLinks]);

  const canEditSpaceRules = Boolean(
    selectedSpace && (spaceCtx?.serverAdmin || selectedSpace.role === "admin"),
  );
  const trackerAlreadyOnSpace = Boolean(
    primaryTracker &&
      selectedSpace?.matchRules.trackers.some((t) => normalizeTrackerHost(t) === primaryTracker),
  );
  const showRememberTracker = Boolean(
    primaryTracker && selectedSpace && writableSpaces.length > 1 && canEditSpaceRules && !trackerAlreadyOnSpace,
  );

  // Reset the remember checkbox if the space or tracker changes.
  useEffect(() => {
    setRememberTracker(false);
  }, [selectedSpace?.slug, primaryTracker]);

  const moveBlocked = advanced.moveMode === "custom" && moveProblems(advanced.moveCompleted).length > 0;
  const outsideErrors = useMemo(() => {
    const errs: string[] = [];
    if (advanced.moveMode === "custom" && selectedSpace && selectedSpace.storageRoots.length > 0) {
      const dests = [advanced.moveCompleted.to, ...advanced.moveCompleted.rules.map((r) => r.to)];
      for (const d of dests) {
        if (d.trim() && !isPathWithinRoots(d, selectedSpace.storageRoots)) {
          errs.push(tr`${{ path: d.trim() }} is outside ${{ name: selectedSpace.name }}'s storage roots`);
        }
      }
    }
    return errs;
  }, [advanced.moveMode, advanced.moveCompleted, selectedSpace]);

  const customizedCount = useMemo(() => countCustomizedAdvanced(advanced), [advanced]);

  // Totals for footer summary.
  const totalItemCount = entries.length + openLinks.length;
  const totalSelectedBytes = useMemo(() => {
    let bytes = 0;
    let known = false;
    for (const e of entries) {
      if (e.preview?.hasMetadata) {
        known = true;
        bytes += selectedFilesSummary(e.preview, e.priorities).selectedBytes;
      }
    }
    for (const link of openLinks) {
      const size = linkStates.get(link)?.preview?.totalSize ?? quickLook(link).totalSize;
      if (size != null) {
        known = true;
        bytes += size;
      }
    }
    return known ? bytes : null;
  }, [entries, openLinks, linkStates]);

  function addFiles(incoming: File[]) {
    const valid = incoming.filter((f) => f.size > 0);
    if (valid.length === 0) return;
    setFileEntries((prev) => [...prev, ...valid.map(makeFileEntry)]);
  }

  function handleDrop(e: DragEvent<HTMLDivElement>) {
    e.preventDefault();
    e.stopPropagation();
    setDragOver(false);
    const dropped = Array.from(e.dataTransfer.files).filter((f) =>
      f.name.toLowerCase().endsWith(".torrent"),
    );
    if (dropped.length > 0) addFiles(dropped);
  }

  function removeFile(entry: FileEntry) {
    // A URL's file stays known, in case the URL is pasted again.
    if (entry.url !== null) removeLink(entry.url);
    else setFileEntries((prev) => prev.filter((e) => e.key !== entry.key));
  }

  function removeLink(link: string) {
    const remaining = linkText
      .split(/\r?\n/)
      .map((line) =>
        line
          .split(/\s+/)
          .filter((tok) => tok.trim() !== link)
          .join(" "),
      )
      .filter((line) => line.trim() !== "");
    setLinkText(remaining.join("\n"));
  }

  function updateFileEntry(key: string, fn: (e: FileEntry) => FileEntry) {
    setFileEntries((prev) => prev.map((e) => (e.key === key ? fn(e) : e)));
  }

  function setFilePriority(entryKey: string, fileIndex: number, priority: number) {
    updateFileEntry(entryKey, (e) => {
      const next = new Map(e.priorities);
      if (priority === 4) next.delete(fileIndex);
      else next.set(fileIndex, priority);
      return { ...e, priorities: next };
    });
  }

  function setAllFilesPriority(entryKey: string, priority: number) {
    updateFileEntry(entryKey, (e) => {
      const next = new Map<number, number>();
      if (priority !== 4 && e.preview) {
        for (const f of e.preview.files) next.set(f.index, priority);
      }
      return { ...e, priorities: next };
    });
  }

  function setAdv<K extends keyof AddAdvancedState>(key: K, value: AddAdvancedState[K]) {
    setAdvanced((prev) => ({ ...prev, [key]: value }));
  }

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (totalItemCount === 0 || saveOutsideRoots || moveBlocked || outsideErrors.length > 0) return;
    setBusy(true);
    setOutcomes([]);

    const targetSlug =
      selectedSpace && selectedSpace.slug !== spaceCtx?.current.slug ? selectedSpace.slug : null;

    // Optional: remember the primary tracker on the selected space.
    if (showRememberTracker && rememberTracker && selectedSpace && primaryTracker) {
      try {
        const nextRules = addTrackerToMatchRules(selectedSpace.matchRules, primaryTracker);
        await spacesApi.setMatchRules(selectedSpace.slug, nextRules);
        void loadSpaceContext();
      } catch (err) {
        showToast(
          tr`Couldn't save routing rule: ${{ error: describeError(err) }}`,
          "err",
        );
      }
    }

    const results: Outcome[] = [];
    for (const entry of entries) {
      const displayName = entry.preview?.name ?? entry.name;
      try {
        const data = entry.base64 ?? (await fileToBase64(entry.file!));
        const prios = buildFilePrioritiesArray(entry.preview, entry.priorities);
        const options = buildAddOptions({ savePath, paused, label, tags }, advanced, prios);
        await api.add({ source: { kind: "torrentFile", data }, ...options }, targetSlug);
        results.push({ name: displayName, error: null });
      } catch (err) {
        results.push({
          name: displayName,
          error: describeError(err),
        });
      }
    }

    const linkOptions = buildAddOptions({ savePath, paused, label, tags }, advanced, null);
    for (const link of openLinks) {
      const displayName = linkStates.get(link)?.preview?.name ?? quickLook(link).name;
      try {
        // A URL being looked at is waited for: one that works once must not be asked twice.
        const source: AddSource = (await lookupsRef.current.get(link)) ?? (isWebUrl(link) ? { kind: "url", url: link } : { kind: "magnet", uri: link });
        await api.add({ source, ...linkOptions }, targetSlug);
        results.push({ name: displayName, error: null });
      } catch (err) {
        results.push({
          name: displayName,
          error: describeError(err),
        });
      }
    }

    setBusy(false);
    setOutcomes(results);
    void refreshSpaces();

    const succeeded = results.filter((r) => r.error === null);
    if (results.length > 0 && succeeded.length === results.length) {
      const elsewhere = selectedSpace && selectedSpace.slug !== spaceCtx?.current.slug ? selectedSpace.name : null;
      const { name } = succeeded[0]!;
      const count = succeeded.length;
      let msg;
      if (count === 1) msg = elsewhere === null ? tr`Added "${name}"` : tr`Added "${name}" to ${{ space: elsewhere }}`;
      else if (elsewhere === null) msg = plural(count, { one: "Added # torrent", other: "Added # torrents" });
      else msg = plural(count, { one: `Added # torrent to ${{ space: elsewhere }}`, other: `Added # torrents to ${{ space: elsewhere }}` });
      showToast(msg, "ok");
      onClose();
    }
  }

  const canSubmit =
    !busy && totalItemCount > 0 && !saveOutsideRoots && !moveBlocked && outsideErrors.length === 0;

  return (
    <dialog
      ref={dialog}
      className="dialog add-dialog"
      onClose={onClose}
      aria-labelledby={`${idPrefix}-title`}
    >
      <form className="add-form" onSubmit={(e) => void submit(e)}>
        <div className="add-header">
          <h2 id={`${idPrefix}-title`}>
            {plural(totalItemCount, { one: "Add torrent", other: "Add torrents" })}
          </h2>
          <button
            type="button"
            className="add-close"
            aria-label={tr`Close`}
            onClick={onClose}
          >
            <IconX size={16} />
          </button>
        </div>

        <div className="add-body">
          {/* 1. Sources: .torrent dropzone, magnet input, and live item previews */}
          <div className="add-section">
            <div
              className={`add-dropzone ${dragOver ? "is-dragover" : ""}`}
              onDragOver={(e) => {
                e.preventDefault();
                e.stopPropagation();
                setDragOver(true);
              }}
              onDragLeave={(e) => {
                e.stopPropagation();
                setDragOver(false);
              }}
              onDrop={handleDrop}
            >
              <div className="add-dropzone-copy">
                <strong><Trans>Drop .torrent files here</Trans></strong>
                <span><Trans>Inspects files, size, trackers, and auto-matches a space</Trans></span>
              </div>
              <input
                ref={fileInput}
                className="add-file-input"
                type="file"
                accept=".torrent,application/x-bittorrent"
                multiple
                onChange={(e) => {
                  addFiles(Array.from(e.target.files ?? []));
                  e.target.value = "";
                }}
              />
              <button type="button" onClick={() => fileInput.current?.click()}>
                <Trans>Choose .torrent…</Trans>
              </button>
            </div>

            <label className="field add-magnet-field">
              <span><Trans>Magnet links and .torrent URLs (one per line)</Trans></span>
              <textarea
                rows={2}
                value={linkText}
                onChange={(e) => setLinkText(e.target.value)}
                placeholder={["magnet:?xt=urn:btih:…", "https://example.com/file.torrent"].join("\n")}
                spellCheck={false}
              />
            </label>

            {totalItemCount > 0 && (
              <ul className="add-items" aria-label={tr`Torrents to add`}>
                {entries.map((entry) => {
                  const p = entry.preview;
                  const fileSummary = p?.hasMetadata
                    ? selectedFilesSummary(p, entry.priorities)
                    : null;
                  const inSelected = Boolean(
                    selectedSpace && p?.alreadyInSpaces.includes(selectedSpace.id),
                  );
                  const otherSpaces = (p?.alreadyInSpaces ?? [])
                    .filter((id) => id !== selectedSpace?.id)
                    .map((id) => spaceById.get(id)?.name ?? tr`Space #${id}`);
                  const filter = entry.fileFilter.trim().toLowerCase();
                  const visibleFiles =
                    p && entry.filesOpen
                      ? filter
                        ? p.files.filter((f) => f.path.toLowerCase().includes(filter))
                        : p.files
                      : [];
                  const allSelected =
                    fileSummary !== null && fileSummary.selectedCount === fileSummary.totalCount;

                  return (
                    <li
                      key={entry.key}
                      className={`add-item ${entry.inspectError ? "is-error" : ""}`}
                    >
                      <div className="add-item-head">
                        <div className="add-item-main">
                          <div className="add-item-title-row">
                            <span className="add-item-kind"><Trans>Torrent</Trans></span>
                            <span
                              className="add-item-name"
                              title={p?.name ?? entry.name}
                            >
                              {p?.name ?? entry.name}
                            </span>
                          </div>
                          <div className="add-item-meta">
                            {entry.inspecting && <span><Trans>Inspecting…</Trans></span>}
                            {entry.inspectError && (
                              <span className="error-text">{entry.inspectError}</span>
                            )}
                            {fileSummary && (
                              <span>
                                {fileSummary.selectedCount < fileSummary.totalCount
                                  ? `${formatBytes(fileSummary.selectedBytes)} / ${formatBytes(fileSummary.totalBytes)}`
                                  : formatBytes(fileSummary.totalBytes)}
                              </span>
                            )}
                            {fileSummary && (
                              <span>
                                {fileSummary.selectedCount === fileSummary.totalCount
                                  ? plural({ count: fileSummary.totalCount }, { one: "# file", other: "# files" })
                                  : tr`${{ selectedCount: fileSummary.selectedCount }} of ${{ totalCount: fileSummary.totalCount }} files`}
                              </span>
                            )}
                            {p?.private && <span className="add-pill"><Trans>Private</Trans></span>}
                            {p && p.trackers.length > 0 && (
                              <span className="add-pill" title={p.trackers.join(", ")}>
                                {p.trackers[0]}
                                {p.trackers.length > 1 ? ` +${p.trackers.length - 1}` : ""}
                              </span>
                            )}
                            {inSelected && selectedSpace && (
                              <span className="add-pill add-pill-warn">
                                <Trans>Already in {ph({ name: selectedSpace.name })}</Trans>
                              </span>
                            )}
                            {!inSelected && otherSpaces.length > 0 && (
                              <span className="add-pill add-pill-info">
                                <Trans>Also in {ph({ otherSpaces: otherSpaces.join(", ") })} · shares swarm</Trans>
                              </span>
                            )}
                          </div>
                        </div>
                        <div className="add-item-actions">
                          {p && p.files.length > 0 && (
                            <button
                              type="button"
                              className="link"
                              aria-expanded={entry.filesOpen}
                              onClick={() =>
                                updateFileEntry(entry.key, (e) => ({
                                  ...e,
                                  filesOpen: !e.filesOpen,
                                }))
                              }
                            >
                              {entry.filesOpen ? tr`Hide files` : tr`Files`}
                            </button>
                          )}
                          <button
                            type="button"
                            className="add-item-remove"
                            aria-label={tr`Remove ${{ name: p?.name ?? entry.name }}`}
                            onClick={() => removeFile(entry)}
                          >
                            <IconX size={14} />
                          </button>
                        </div>
                      </div>

                      {entry.filesOpen && p && p.files.length > 0 && (
                        <div className="add-files-panel">
                          <div className="add-files-bar">
                            {p.files.length > 6 && (
                              <input
                                type="search"
                                className="add-files-search"
                                placeholder={tr`Filter files…`}
                                aria-label={tr`Filter files`}
                                value={entry.fileFilter}
                                onChange={(e) =>
                                  updateFileEntry(entry.key, (it) => ({
                                    ...it,
                                    fileFilter: e.target.value,
                                  }))
                                }
                              />
                            )}
                            <button
                              type="button"
                              className="link"
                              disabled={allSelected}
                              onClick={() => setAllFilesPriority(entry.key, 4)}
                            >
                              <Trans>Select all</Trans>
                            </button>
                            <button
                              type="button"
                              className="link"
                              disabled={fileSummary?.selectedCount === 0}
                              onClick={() => setAllFilesPriority(entry.key, 0)}
                            >
                              <Trans>Select none</Trans>
                            </button>
                          </div>
                          <ul className="add-files-list">
                            {visibleFiles.map((f) => {
                              const prio = entry.priorities.get(f.index) ?? 4;
                              const skipped = prio === 0;
                              return (
                                <li
                                  key={f.index}
                                  className={`add-file-row ${skipped ? "is-skipped" : ""}`}
                                >
                                  <input
                                    type="checkbox"
                                    checked={!skipped}
                                    aria-label={tr`Download ${{ path: f.path }}`}
                                    onChange={(e) =>
                                      setFilePriority(
                                        entry.key,
                                        f.index,
                                        e.target.checked ? 4 : 0,
                                      )
                                    }
                                  />
                                  <span className="add-file-path" title={f.path}>
                                    {f.path}
                                  </span>
                                  <span className="add-file-size">{formatBytes(f.length)}</span>
                                  <select
                                    className="add-file-prio"
                                    aria-label={tr`Priority for ${{ path: f.path }}`}
                                    value={prio}
                                    onChange={(e) =>
                                      setFilePriority(entry.key, f.index, Number(e.target.value))
                                    }
                                  >
                                    {FILE_PRIORITIES.map(([val, text]) => (
                                      <option key={val} value={val}>
                                        {text}
                                      </option>
                                    ))}
                                  </select>
                                </li>
                              );
                            })}
                          </ul>
                        </div>
                      )}
                    </li>
                  );
                })}

                {openLinks.map((link) => {
                  const inspect = linkStates.get(link);
                  const p = inspect?.preview ?? null;
                  const quick = quickLook(link);
                  const url = isWebUrl(link) && !p;
                  const displayName = p?.name ?? quick.name;
                  const trackers = p ? p.trackers : quick.trackers;
                  const size = p?.totalSize ?? quick.totalSize;
                  const inSelected = Boolean(
                    selectedSpace && p?.alreadyInSpaces.includes(selectedSpace.id),
                  );
                  const otherSpaces = (p?.alreadyInSpaces ?? [])
                    .filter((id) => id !== selectedSpace?.id)
                    .map((id) => spaceById.get(id)?.name ?? tr`Space #${id}`);

                  return (
                    <li
                      key={link}
                      className={`add-item ${inspect?.error ? "is-error" : ""}`}
                    >
                      <div className="add-item-head">
                        <div className="add-item-main">
                          <div className="add-item-title-row">
                            <span className="add-item-kind">{url ? <Trans>URL</Trans> : <Trans>Magnet</Trans>}</span>
                            <span className="add-item-name" title={displayName}>
                              {displayName}
                            </span>
                          </div>
                          <div className="add-item-meta">
                            {inspect?.inspecting && <span>{url ? <Trans>The server is downloading it…</Trans> : <Trans>Inspecting…</Trans>}</span>}
                            {inspect?.error && (
                              <span className="error-text">{inspect.error}</span>
                            )}
                            {size !== null && <span>{formatBytes(size)}</span>}
                            {p?.hasMetadata && (
                              <span>
                                {plural({ count: p.files.length }, { one: "# file (metadata on server)", other: "# files (metadata on server)" })}
                              </span>
                            )}
                            {trackers.length > 0 && (
                              <span className="add-pill" title={trackers.join(", ")}>
                                {trackers[0]}
                                {trackers.length > 1 ? ` +${trackers.length - 1}` : ""}
                              </span>
                            )}
                            {inSelected && selectedSpace && (
                              <span className="add-pill add-pill-warn">
                                <Trans>Already in {ph({ name: selectedSpace.name })}</Trans>
                              </span>
                            )}
                            {!inSelected && otherSpaces.length > 0 && (
                              <span className="add-pill add-pill-info">
                                <Trans>Also in {ph({ otherSpaces: otherSpaces.join(", ") })} · shares swarm</Trans>
                              </span>
                            )}
                          </div>
                        </div>
                        <div className="add-item-actions">
                          <button
                            type="button"
                            className="add-item-remove"
                            aria-label={tr`Remove ${displayName}`}
                            onClick={() => removeLink(link)}
                          >
                            <IconX size={14} />
                          </button>
                        </div>
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}
          </div>

          {/* 2. Destination: Space, Save Location, Label, Paused */}
          <div className="add-section">
            <div className="add-section-head">
              <span className="add-section-title"><Trans>Destination</Trans></span>
              {spaceCtx && (spaceCtx.serverAdmin || writableSpaces.some((s) => s.role === "admin")) && (
                <button
                  type="button"
                  className="link"
                  onClick={() => {
                    onClose();
                    navigate("/spaces");
                  }}
                >
                  <Trans>Auto-routing rules…</Trans>
                </button>
              )}
            </div>

            <div className="add-dest-card">
              {writableSpaces.length > 0 && selectedSpace && (
                <div className="field" style={{ marginBottom: 0 }}>
                  <span id={`${idPrefix}-space-label`}><Trans>Space</Trans></span>
                  <div className="add-space-row">
                    <span
                      className={`space-avatar space-avatar-sm space-tone-${spaceTone(selectedSpace.slug)}`}
                      aria-hidden="true"
                    >
                      {spaceInitials(selectedSpace.name, selectedSpace.slug)}
                    </span>
                    <select
                      aria-labelledby={`${idPrefix}-space-label`}
                      className="add-space-select"
                      value={selectedSpace.slug}
                      disabled={writableSpaces.length === 1}
                      onChange={(e) => {
                        setSpaceSlug(e.target.value);
                        setManualSpace(true);
                      }}
                    >
                      {writableSpaces.map((s) => (
                        <option key={s.id} value={s.slug}>
                          {s.name} ({s.slug})
                          {s.slug === spaceCtx?.current.slug ? ` — ${tr`current`}` : ""}
                        </option>
                      ))}
                    </select>
                  </div>

                  {suggestion && (
                    <div className="add-match-banner" role="status">
                      {suggestion.slug === selectedSpace.slug ? (
                        <>
                          <strong><Trans>Auto-matched {ph({ name: suggestion.name })}</Trans></strong>
                          <span className="muted">
                            · {suggestion.reasons.map(formatMatchReason).join(", ")}
                          </span>
                        </>
                      ) : (
                        <>
                          <span>
                            <Trans>
                              Suggested: <strong>{ph({ name: suggestion.name })}</strong> ({ph({ reasons: suggestion.reasons.map(formatMatchReason).join(", ") })})
                            </Trans>
                          </span>
                          <button
                            type="button"
                            className="link"
                            onClick={() => {
                              setSpaceSlug(suggestion.slug);
                              setManualSpace(false);
                              if (!manualLabel && suggestion.defaultLabel) {
                                setLabel(suggestion.defaultLabel);
                              }
                            }}
                          >
                            <Trans>Use {ph({ name: suggestion.name })}</Trans>
                          </button>
                        </>
                      )}
                    </div>
                  )}

                  {showRememberTracker && primaryTracker && (
                    <div className="add-remember-row">
                      <label className="check">
                        <input
                          type="checkbox"
                          checked={rememberTracker}
                          onChange={(e) => setRememberTracker(e.target.checked)}
                        />
                        <span>
                          <Trans>
                            Always default <code>{primaryTracker}</code> to{" "}
                            <strong>{ph({ name: selectedSpace.name })}</strong>
                          </Trans>
                        </span>
                      </label>
                    </div>
                  )}
                </div>
              )}

              <div className="field" style={{ marginBottom: 0 }}>
                <label htmlFor={`${idPrefix}-save`}>
                  <span><Trans>Save to</Trans></span>
                </label>
                <div className="add-save-wrap">
                  <FolderInput
                    id={`${idPrefix}-save`}
                    list={`${idPrefix}-folders`}
                    value={savePath}
                    onChange={setSavePath}
                    placeholder={
                      effectiveSave.source === "labelRule"
                        ? tr`Label "${{ label: effectiveSave.ruleLabel ?? "" }}" → ${{ path: effectiveSave.path }}`
                        : effectiveSave.path
                          ? tr`Default: ${{ path: effectiveSave.path }}`
                          : tr`the default download folder`
                    }
                    pickerTitle={tr`Save to`}
                    browse={localMode}
                    spellCheck={false}
                    autoCapitalize="off"
                    autoCorrect="off"
                  />
                  {savePath.trim() !== "" && (
                    <button
                      type="button"
                      className="link"
                      onClick={() => setSavePath("")}
                    >
                      <Trans>Default</Trans>
                    </button>
                  )}
                </div>
                <datalist id={`${idPrefix}-folders`}>
                  {folderPresets.map((fp) => (
                    <option key={fp.path} value={fp.path} label={fp.label} />
                  ))}
                </datalist>

                {folderPresets.length > 0 && (
                  <div className="add-presets" role="group" aria-label={tr`Suggested folders`}>
                    {folderPresets.map((fp) => {
                      const active =
                        fp.kind === "default"
                          ? savePath.trim() === "" && effectiveSave.source === "spaceDefault"
                          : savePath.trim() === fp.path;
                      return (
                        <button
                          key={fp.path}
                          type="button"
                          className={`add-preset-chip ${active ? "is-active" : ""}`}
                          title={fp.path}
                          onClick={() => setSavePath(fp.kind === "default" ? "" : fp.path)}
                        >
                          {fp.label}
                        </button>
                      );
                    })}
                  </div>
                )}

                {saveOutsideRoots && selectedSpace && (
                  <p className="error-text add-hint" role="alert">
                    <Trans>
                      Must be inside {ph({ name: selectedSpace.name })}&apos;s storage roots:{" "}
                      {ph({ storageRoots: selectedSpace.storageRoots.join(", ") })}
                    </Trans>
                  </p>
                )}
                {!saveOutsideRoots && effectiveSave.source === "labelRule" && (
                  <p className="add-hint">
                    <Trans>
                      Label <strong>{ph({ label: effectiveSave.ruleLabel ?? "" })}</strong> saves to{" "}
                      <code>{ph({ path: effectiveSave.path })}</code>
                    </Trans>
                  </p>
                )}
              </div>

              <div className="add-dest-grid">
                <label className="field">
                  <span><Trans>Label</Trans></span>
                  <input
                    list={`${idPrefix}-labels`}
                    value={label}
                    onChange={(e) => {
                      setLabel(e.target.value);
                      setManualLabel(true);
                    }}
                    placeholder={tr`none`}
                  />
                  <datalist id={`${idPrefix}-labels`}>
                    {labelSuggestions.map((l) => (
                      <option key={l} value={l} />
                    ))}
                  </datalist>
                </label>

                <label className="check add-paused-check">
                  <input
                    type="checkbox"
                    checked={paused}
                    onChange={(e) => setPaused(e.target.checked)}
                  />
                  <Trans>Add paused</Trans>
                </label>

                <div className="field add-tags">
                  <span><Trans>Tags</Trans></span>
                  <TagField
                    tags={tags}
                    suggestions={knownTags}
                    onAdd={(more) => setTags((now) => withTags(now, more))}
                    onRemove={(tag) => setTags((now) => now.filter((t) => t !== tag))}
                  />
                </div>
              </div>
            </div>
          </div>

          {/* 3. Collapsible Advanced options */}
          <div className="add-advanced-box">
            <button
              type="button"
              className="add-advanced-toggle"
              aria-expanded={advancedOpen}
              aria-controls={`${idPrefix}-advanced`}
              onClick={() => setAdvancedOpen((o) => !o)}
            >
              <IconChevronDown size={15} className="add-advanced-chevron" />
              <span><Trans>Advanced options</Trans></span>
              {customizedCount > 0 && (
                <span className="add-pill add-pill-info"><Trans>{customizedCount} set</Trans></span>
              )}
              <span className="add-advanced-spacer" />
              {customizedCount > 0 && (
                <span
                  role="button"
                  tabIndex={0}
                  className="muted"
                  style={{ fontSize: 12 }}
                  onClick={(e) => {
                    e.stopPropagation();
                    setAdvanced(DEFAULT_ADVANCED);
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      e.stopPropagation();
                      setAdvanced(DEFAULT_ADVANCED);
                    }
                  }}
                >
                  <Trans>Reset</Trans>
                </span>
              )}
            </button>

            {advancedOpen && (
              <div id={`${idPrefix}-advanced`} className="add-advanced-body">
                <fieldset className="add-adv-group">
                  <legend><Trans>Download behavior</Trans></legend>
                  <div className="field-row">
                    <label className="field grow">
                      <span><Trans>File order</Trans></span>
                      <select
                        value={advanced.fileOrder}
                        onChange={(e) =>
                          setAdv("fileOrder", e.target.value as AddAdvancedState["fileOrder"])
                        }
                      >
                        <option value="follow"><Trans>Follow group / server default</Trans></option>
                        {FILE_ORDERS.map(([by, words]) => (
                          <option key={by} value={by}>
                            {words}
                          </option>
                        ))}
                      </select>
                    </label>
                    <label className="field grow">
                      <span><Trans>Deselected files with data</Trans></span>
                      <select
                        value={advanced.unwantedPolicy}
                        onChange={(e) =>
                          setAdv("unwantedPolicy", e.target.value as UnwantedPolicy)
                        }
                      >
                        <option value="hold"><Trans>Move to held area</Trans></option>
                        <option value="delete"><Trans>Delete</Trans></option>
                      </select>
                    </label>
                  </div>

                  <div className="add-adv-checks">
                    <label className="check">
                      <input
                        type="checkbox"
                        checked={advanced.sequential}
                        onChange={(e) => setAdv("sequential", e.target.checked)}
                      />
                      <Trans>Sequential download</Trans>
                    </label>
                    <label className="check">
                      <input
                        type="checkbox"
                        checked={advanced.firstLast}
                        onChange={(e) => setAdv("firstLast", e.target.checked)}
                      />
                      <Trans>Prioritize first &amp; last pieces</Trans>
                    </label>
                    <label className="check">
                      <input
                        type="checkbox"
                        checked={advanced.queueTop}
                        onChange={(e) => setAdv("queueTop", e.target.checked)}
                      />
                      <Trans>Add to top of queue</Trans>
                    </label>
                    <label className="check">
                      <input
                        type="checkbox"
                        checked={advanced.superSeed}
                        onChange={(e) => setAdv("superSeed", e.target.checked)}
                      />
                      <Trans>Super-seeding (BEP 16)</Trans>
                    </label>
                  </div>
                </fieldset>

                <fieldset className="add-adv-group">
                  <legend><Trans>Transfer limits</Trans></legend>
                  <div className="add-limits-grid">
                    <label className="field">
                      <span><Trans>Download (KiB/s)</Trans></span>
                      <input
                        type="number"
                        min={0}
                        inputMode="numeric"
                        value={advanced.downloadKib}
                        placeholder={tr`No limit`}
                        onChange={(e) => setAdv("downloadKib", e.target.value)}
                      />
                    </label>
                    <label className="field">
                      <span><Trans>Upload (KiB/s)</Trans></span>
                      <input
                        type="number"
                        min={0}
                        inputMode="numeric"
                        value={advanced.uploadKib}
                        placeholder={tr`No limit`}
                        onChange={(e) => setAdv("uploadKib", e.target.value)}
                      />
                    </label>
                    <label className="field">
                      <span><Trans>Max peers</Trans></span>
                      <input
                        type="number"
                        min={1}
                        inputMode="numeric"
                        value={advanced.maxConnections}
                        placeholder={tr`Default`}
                        onChange={(e) => setAdv("maxConnections", e.target.value)}
                      />
                    </label>
                    <label className="field">
                      <span><Trans>Upload slots</Trans></span>
                      <input
                        type="number"
                        min={1}
                        inputMode="numeric"
                        value={advanced.uploadSlots}
                        placeholder={tr`Default`}
                        onChange={(e) => setAdv("uploadSlots", e.target.value)}
                      />
                    </label>
                  </div>
                </fieldset>

                <fieldset className="add-adv-group">
                  <legend><Trans>Seed limits</Trans></legend>
                  <div className="add-radio-row" role="radiogroup" aria-label={tr`Seed limits`}>
                    <label className="check">
                      <input
                        type="radio"
                        name={`${idPrefix}-seed`}
                        checked={advanced.seedMode === "follow"}
                        onChange={() => setAdv("seedMode", "follow")}
                      />
                      <Trans>Follow group / server default</Trans>
                    </label>
                    <label className="check">
                      <input
                        type="radio"
                        name={`${idPrefix}-seed`}
                        checked={advanced.seedMode === "custom"}
                        onChange={() => setAdv("seedMode", "custom")}
                      />
                      <Trans>Custom seed limits</Trans>
                    </label>
                  </div>
                  {advanced.seedMode === "custom" && (
                    <SeedLimitsFields
                      idPrefix={`${idPrefix}-seed`}
                      value={advanced.seedLimits}
                      onChange={(v) => setAdv("seedLimits", v)}
                    />
                  )}
                </fieldset>

                <fieldset className="add-adv-group">
                  <legend><Trans>Move when complete</Trans></legend>
                  <div className="add-radio-row" role="radiogroup" aria-label={tr`Move when complete`}>
                    <label className="check">
                      <input
                        type="radio"
                        name={`${idPrefix}-move`}
                        checked={advanced.moveMode === "follow"}
                        onChange={() => setAdv("moveMode", "follow")}
                      />
                      <Trans>Follow group / server default</Trans>
                    </label>
                    <label className="check">
                      <input
                        type="radio"
                        name={`${idPrefix}-move`}
                        checked={advanced.moveMode === "off"}
                        onChange={() => setAdv("moveMode", "off")}
                      />
                      <Trans>Don&apos;t move</Trans>
                    </label>
                    <label className="check">
                      <input
                        type="radio"
                        name={`${idPrefix}-move`}
                        checked={advanced.moveMode === "custom"}
                        onChange={() => setAdv("moveMode", "custom")}
                      />
                      <Trans>Custom destination</Trans>
                    </label>
                  </div>
                  {advanced.moveMode === "custom" && (
                    <MoveCompletedFields
                      idPrefix={`${idPrefix}-move`}
                      value={advanced.moveCompleted}
                      onChange={(v) => setAdv("moveCompleted", v)}
                      note={
                        selectedSpace && selectedSpace.storageRoots.length > 0 ? (
                          <>
                            <Trans>
                              Must stay inside {ph({ name: selectedSpace.name })}&apos;s storage roots:{" "}
                              <code>{ph({ storageRoots: selectedSpace.storageRoots.join(", ") })}</code>.
                            </Trans>
                          </>
                        ) : undefined
                      }
                    />
                  )}
                  {outsideErrors.map((err) => (
                    <p key={err} className="error-text add-hint" role="alert">
                      {err}
                    </p>
                  ))}
                </fieldset>
              </div>
            )}
          </div>

          {outcomes.some((o) => o.error) && (
            <ul className="outcomes" role="alert">
              {outcomes.map((o, i) => (
                <li key={i} className={o.error ? "error-text" : "ok-text"}>
                  {o.name}: {o.error ?? tr`added`}
                </li>
              ))}
            </ul>
          )}
        </div>

        <div className="add-footer">
          <span className="add-footer-summary">
            {totalItemCount > 0 ? (
              <>
                {plural(totalItemCount, { one: "# torrent", other: "# torrents" })}
                {totalSelectedBytes !== null ? ` · ${formatBytes(totalSelectedBytes)}` : ""}
                {selectedSpace ? ` → ${selectedSpace.name}` : ""}
              </>
            ) : (
              tr`Drop .torrent files or paste magnet links`
            )}
          </span>
          <div className="add-footer-actions">
            <button type="button" onClick={onClose}>
              <Trans>Cancel</Trans>
            </button>
            <button type="submit" className="primary" disabled={!canSubmit}>
              {busy
                ? tr`Adding…`
                : totalItemCount > 1
                  ? tr`Add ${totalItemCount} torrents`
                  : tr`Add torrent`}
            </button>
          </div>
        </div>
      </form>
    </dialog>
  );
}
