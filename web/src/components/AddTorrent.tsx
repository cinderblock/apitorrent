import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useId, useMemo, useRef, useState, type DragEvent } from "react";

import { said } from "../i18n/said";
import { forwardArrow, isolate } from "../i18n/direction";
import { api, ApiRequestError, fileToBase64 } from "../api/client";
import type { AddSource } from "../api/generated/AddSource";
import type { InspectLinkRequest } from "../api/generated/InspectLinkRequest";
import type { LinkPreview } from "../api/generated/LinkPreview";
import type { ServerLogin } from "../api/generated/ServerLogin";
import type { SpaceContext } from "../api/generated/SpaceContext";
import type { SpaceView } from "../api/generated/SpaceView";
import type { TorrentPreview } from "../api/generated/TorrentPreview";
import { FolderInput, useLocalMode } from "../desktop/FolderInput";
import { formatBytes } from "../format";
import { navigate } from "../router";
import { spacesApi } from "../spaces/api";
import { atLeast, loadSpaceContext, refreshSpaces, useSpaceContext } from "../spaces/context";
import { spaceInitials, spaceTone } from "../spaces/spaceSwitcherModel";
import { describeCode } from "../auth/flow";
import { AddAdvancedOptions } from "./AddAdvancedOptions";
import {
  addTrackerToMatchRules,
  buildAddOptions,
  buildFolderPresets,
  combineSpaceSuggestions,
  DEFAULT_ADVANCED,
  extractLinks,
  fileChoice,
  filePriority,
  formatMatchReason,
  isAddable,
  isNzbName,
  isPathWithinRoots,
  normalizeTrackerHost,
  resolveEffectiveSavePath,
  selectedFilesSummary,
  wantedLink,
  type AddAdvancedState,
  type Wanted,
} from "./addTorrentModel";
import { CertificateFields } from "./Certificate";
import { NO_PEM, toFiles, type PemParts } from "./certificateModel";
import { showCreateTorrent } from "./createTorrentDialog";
import { isFullPath, moveProblems } from "./fileSettings";
import { withTags } from "../state/tags";
import { IconX } from "./Icons";
import { NO_SERVER_LOGIN, ServerLoginFields, serverLoginOf, type ServerLoginDraft } from "./ServerLoginFields";
import { TagField } from "./TagField";
import { showToast } from "./Toast";
import { TorrentSearch } from "./TorrentSearch";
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
  kind: "torrent" | "usenet";
  name: string;
  /** Where its bytes come from, until `base64` holds them. */
  file: File | null;
  /** The link or search result it was downloaded for (its key), for as long as that is wanted. */
  wanted: string | null;
  base64: string | null;
  preview: TorrentPreview | null;
  inspecting: boolean;
  inspectError: string | null;
  priorities: Map<number, number>;
  filesOpen: boolean;
  fileFilter: string;
  /** What an NZB file lists. `null` for a `.torrent`, and until the server said it. */
  post: Post | null;
  /** What an SSL torrent's peers will see. */
  certificate: PemParts;
}

/** What the server says of a link or search result. */
interface Lookup {
  preview: TorrentPreview | null;
  /** The magnet link it redirected to. One that led to a file becomes a `FileEntry`. */
  source: AddSource | null;
  inspecting: boolean;
  error: string | null;
  /** The file it leads to, when that isn't a torrent. */
  file: LinkedFile | null;
  /** The server it is on wants credentials, or other ones. */
  needsLogin: boolean;
}

type LinkedFile = Extract<LinkPreview, { kind: "file" }>;
type Post = Extract<LinkPreview, { kind: "usenet" }>;

/** What a link or search result led to. A URL that couldn't be looked at has `failed`. */
type Found = { kind: "torrent"; source: AddSource } | { kind: "file" } | { kind: "usenet"; nzb: string; name: string } | { kind: "failed"; error: unknown };

/** Credentials typed for a link. */
interface LinkLogin {
  draft: ServerLoginDraft;
  save: boolean;
  /** Those the server last accepted or refused: what is sent with the download. */
  sent: ServerLogin | null;
}

const NO_LINK_LOGIN: LinkLogin = { draft: NO_SERVER_LOGIN, save: true, sent: null };

const NOT_LOOKED_AT: Lookup = { preview: null, source: null, inspecting: false, error: null, file: null, needsLogin: false };

/** An older server without the route that was asked. */
const isMissing = (err: unknown) => err instanceof ApiRequestError && err.status === 404;

/** How long what is wanted must stay unchanged before it is looked at. A URL is asked for
 * over the network, so not while someone types it. */
const LOOKUP_PAUSE_MS: Record<Wanted["kind"], number> = { magnet: 200, url: 1000, result: 400 };

const describeError = (err: unknown) => (err instanceof ApiRequestError ? (describeCode(err.code) ?? err.message) : String(err));

const FILE_PRIORITIES: ReadonlyArray<[number, string]> = [
  [0, tr`Skip`],
  [1, tr`Low`],
  [4, tr`Normal`],
  [7, tr`High`],
];

let nextFileKey = 1;

/** What a file is called, or what it adds once that is known. */
const nameOf = (e: FileEntry) => e.preview?.name ?? e.post?.name ?? e.name;

const postOf = (p: LinkPreview) => (p.kind === "usenet" ? p : null);

function makeFileEntry(file: File | null, name: string): FileEntry {
  return {
    key: `f-${nextFileKey++}`,
    kind: isNzbName(name) ? "usenet" : "torrent",
    name,
    file,
    wanted: null,
    base64: null,
    preview: null,
    inspecting: true,
    inspectError: null,
    priorities: new Map(),
    filesOpen: false,
    fileFilter: "",
    post: null,
    certificate: NO_PEM,
  };
}

/** How many files the server's patterns skip, and that none are left when that's so. */
function SkippedNote({ summary: s, onKeepAll }: { summary: ReturnType<typeof selectedFilesSummary>; onKeepAll?: () => void }) {
  if (s.skippedByPattern === 0) return null;
  return (
    <p className={`add-skipped ${s.selectedCount === 0 ? "is-warn" : ""}`}>
      {s.selectedCount === 0
        ? tr`Every file matches a pattern to skip, so nothing would download. The torrent will be added stopped.`
        : plural({ count: s.skippedByPattern }, { one: "# file matches a pattern to skip.", other: "# files match a pattern to skip." })}{" "}
      {onKeepAll && (
        <button type="button" className="link" onClick={onKeepAll}>
          <Trans>Download anyway</Trans>
        </button>
      )}
    </p>
  );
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

  const [fileEntries, setFileEntries] = useState<FileEntry[]>(() => initialFiles.map((f) => makeFileEntry(f, f.name)));
  const [linkText, setLinkText] = useState(initialMagnet);
  /** The search results that were picked. */
  const [picked, setPicked] = useState<Wanted[]>([]);
  const [lookups, setLookups] = useState<Map<string, Lookup>>(() => new Map());
  const [logins, setLogins] = useState<Map<string, LinkLogin>>(() => new Map());
  /** Links to web pages that are to be downloaded all the same. */
  const [pages, setPages] = useState<ReadonlySet<string>>(() => new Set());
  const [dragOver, setDragOver] = useState(false);

  const [spaceSlug, setSpaceSlug] = useState<string | null>(defaultSpaceSlug);
  const [manualSpace, setManualSpace] = useState(false);
  const [rememberTracker, setRememberTracker] = useState(false);

  const [savePath, setSavePath] = useState("");
  const [label, setLabel] = useState("");
  const [manualLabel, setManualLabel] = useState(false);
  const [tags, setTags] = useState<string[]>([]);
  const [paused, setPaused] = useState(false);
  /** Of the archives in Usenet posts. */
  const [archivePassword, setArchivePassword] = useState("");

  const [advanced, setAdvanced] = useState<AddAdvancedState>(DEFAULT_ADVANCED);

  const [busy, setBusy] = useState(false);
  const [outcomes, setOutcomes] = useState<Outcome[]>([]);
  const outcomeList = useRef<HTMLUListElement>(null);

  // The list is at the end of a form that scrolls, so an error could land out of sight.
  useEffect(() => {
    outcomeList.current?.scrollIntoView({ block: "nearest" });
  }, [outcomes]);

  // Track which files, links, and search results have already kicked off inspection so we
  // don't duplicate requests. A promise gives what to add for a link or result.
  const inspectedFilesRef = useRef<Set<string>>(new Set());
  const lookupsRef = useRef<Map<string, Promise<Found>>>(new Map());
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

  // Inspect newly queued files.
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
            const found =
              entry.kind === "usenet"
                ? { post: postOf(await api.inspectLink({ nzb: data, file: file.name })) }
                : { preview: await api.inspect({ kind: "torrentFile", data }) };
            if (!open.current) return;
            setFileEntries((prev) =>
              prev.map((e) =>
                e.key === entry.key
                  ? { ...e, ...found, inspecting: false, inspectError: null }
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

  const wanted = useMemo(() => [...extractLinks(linkText).map(wantedLink), ...picked], [linkText, picked]);
  const pickedKeys = useMemo(() => new Set(picked.map((p) => p.key)), [picked]);
  // What to add: the files, with those that the links and search results led to, and the links
  // and results that haven't led to one.
  const entries = useMemo(
    () => fileEntries.filter((e) => e.wanted === null || wanted.some((w) => w.key === e.wanted)),
    [fileEntries, wanted],
  );
  const unopened = useMemo(
    () => wanted.filter((w) => !fileEntries.some((e) => e.wanted === w.key)),
    [fileEntries, wanted],
  );

  /** Ask the server where a link or search result leads, with `login` for the server it is on. */
  const look = useCallback(async ({ key, usenet, source: asked }: Wanted, login: ServerLogin | null = null): Promise<Found> => {
    const setLookup = (state: Partial<Lookup>) => {
      if (open.current) setLookups((prev) => new Map(prev).set(key, { ...NOT_LOOKED_AT, ...state }));
    };
    setLookup({ inspecting: true });
    let found = asked;
    try {
      const ask: InspectLinkRequest | null =
        asked.kind === "url" ? { url: asked.url, ...(login ? { login } : {}) }
        : asked.kind === "search" && usenet ? { result: { search: asked.search, result: asked.result } }
        : null;
      if (ask) {
        const link = await api.inspectLink(ask).catch((err: unknown) => {
          // An older server takes only torrents.
          if (isMissing(err)) return null;
          throw err;
        });
        if (link?.kind === "file") {
          setLookup({ file: link });
          return { kind: "file" };
        }
        if (link?.kind === "usenet") {
          const { name, nzb } = link;
          if (nzb === null) throw new Error("the server left out the NZB file");
          if (open.current) {
            const entry: FileEntry = { ...makeFileEntry(null, name), kind: "usenet", wanted: key, base64: nzb, post: link, inspecting: false };
            setFileEntries((prev) => [...prev, entry]);
          }
          setLookup({});
          return { kind: "usenet", nzb, name };
        }
        if (link) found = link.source;
      }
    } catch (err) {
      const needsLogin = err instanceof ApiRequestError && err.code === "needs_login";
      setLookup({ error: describeError(err), needsLogin });
      return { kind: "failed", error: err };
    }
    try {
      const preview = await api.inspect(found);
      const source = preview.source ?? (found === asked ? null : found);
      if (source?.kind === "torrentFile" && open.current) {
        const entry: FileEntry = { ...makeFileEntry(null, preview.name), kind: "torrent", wanted: key, base64: source.data, preview, inspecting: false };
        setFileEntries((prev) => [...prev, entry]);
      }
      setLookup({ preview, source });
      return { kind: "torrent", source: source ?? asked };
    } catch (err) {
      // Older daemon without /torrents/inspect: stay usable without preview.
      setLookup({ error: isMissing(err) ? null : describeError(err) });
      return { kind: "torrent", source: found };
    }
  }, []);

  // Look at links once the user has stopped typing or has pasted them, and at search results
  // once they are picked.
  useEffect(() => {
    const fresh = wanted.filter((w) => !lookupsRef.current.has(w.key));
    if (fresh.length === 0) return;
    const timers = fresh.map((w) =>
      setTimeout(() => lookupsRef.current.set(w.key, look(w)), LOOKUP_PAUSE_MS[w.kind]),
    );
    return () => timers.forEach(clearTimeout);
  }, [wanted, look]);

  const setLogin = (key: string, change: Partial<LinkLogin>) =>
    setLogins((prev) => new Map(prev).set(key, { ...(prev.get(key) ?? NO_LINK_LOGIN), ...change }));

  function signIn(w: Wanted) {
    const login = serverLoginOf((logins.get(w.key) ?? NO_LINK_LOGIN).draft);
    if (!login) return;
    setLogin(w.key, { sent: login });
    lookupsRef.current.set(w.key, look(w, login));
  }

  // All available previews across files, links, and search results.
  const allPreviews = useMemo(() => {
    const out: TorrentPreview[] = [];
    for (const e of entries) {
      if (e.preview) out.push(e.preview);
    }
    for (const w of unopened) {
      const p = lookups.get(w.key)?.preview;
      if (p) out.push(p);
    }
    return out;
  }, [entries, unopened, lookups]);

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
    for (const { trackers } of unopened) {
      if (trackers.length > 0) return trackers[0]!;
    }
    return null;
  }, [allPreviews, unopened]);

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
  const unpackTo = advanced.unpackMode === "custom" ? advanced.unpack.to.trim() : "";
  const unpackError =
    unpackTo !== "" && isFullPath(unpackTo) && selectedSpace && selectedSpace.storageRoots.length > 0 && !isPathWithinRoots(unpackTo, selectedSpace.storageRoots)
      ? tr`${{ path: unpackTo }} is outside ${{ name: selectedSpace.name }}'s storage roots`
      : null;
  const unpackBlocked = unpackError !== null || (unpackTo !== "" && !isFullPath(unpackTo));


  // Totals for footer summary.
  const totalItemCount = entries.length + unopened.length;
  const totalSelectedBytes = useMemo(() => {
    let bytes = 0;
    let known = false;
    for (const e of entries) {
      if (e.preview?.hasMetadata) {
        known = true;
        bytes += selectedFilesSummary(e.preview, e.priorities, advanced.skipFiles).selectedBytes;
      } else if (e.post) {
        known = true;
        bytes += e.post.size;
      }
    }
    for (const w of unopened) {
      const at = lookups.get(w.key);
      const size = at?.file?.size ?? at?.preview?.totalSize ?? w.totalSize;
      if (size != null) {
        known = true;
        bytes += size;
      }
    }
    return known ? bytes : null;
  }, [entries, unopened, lookups, advanced.skipFiles]);

  // Links that need credentials, or a yes to a web page, first.
  const undecided = unopened.some((w) => {
    const at = lookups.get(w.key);
    return at?.needsLogin || (at?.file?.webPage && !pages.has(w.key));
  });
  // The advanced options are a torrent's.
  const onlyFiles = totalItemCount > 0 && entries.every((e) => e.kind === "usenet") && unopened.every((w) => lookups.get(w.key)?.file);

  const anyPosts = entries.some((e) => e.kind === "usenet");

  function addFiles(incoming: File[]) {
    const valid = incoming.filter((f) => f.size > 0);
    if (valid.length === 0) return;
    setFileEntries((prev) => [...prev, ...valid.map((f) => makeFileEntry(f, f.name))]);
  }

  function handleDrop(e: DragEvent<HTMLDivElement>) {
    e.preventDefault();
    e.stopPropagation();
    setDragOver(false);
    const dropped = Array.from(e.dataTransfer.files).filter((f) => isAddable(f.name));
    if (dropped.length > 0) addFiles(dropped);
  }

  function removeFile(entry: FileEntry) {
    // A link's file stays known, in case the link is pasted or the result picked again.
    if (entry.wanted !== null) removeWanted(entry.wanted);
    else setFileEntries((prev) => prev.filter((e) => e.key !== entry.key));
  }

  function removeWanted(key: string) {
    if (pickedKeys.has(key)) {
      setPicked((now) => now.filter((p) => p.key !== key));
      return;
    }
    const remaining = linkText
      .split(/\r?\n/)
      .map((line) =>
        line
          .split(/\s+/)
          .filter((tok) => tok.trim() !== key)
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
      return { ...e, priorities: new Map(e.priorities).set(fileIndex, priority) };
    });
  }

  function setAllFilesPriority(entryKey: string, priority: number) {
    updateFileEntry(entryKey, (e) => ({
      ...e,
      priorities: new Map((e.preview?.files ?? []).map((f) => [f.index, priority])),
    }));
  }


  /** Keep the credentials that a link to a `.torrent` or `.nzb` file was opened with, if that was asked for. */
  async function keepLogin(w: Wanted | undefined, slug: string | null) {
    const login = w && logins.get(w.key);
    if (!w || !login?.sent || !login.save) return;
    try {
      await api.saveServerLogin({ server: new URL(w.key).origin, login: login.sent }, slug);
    } catch (err) {
      showToast(tr`Couldn't save credentials: ${{ error: describeError(err) }}`, "err");
    }
  }

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (undecided || totalItemCount === 0 || saveOutsideRoots || moveBlocked || unpackBlocked || outsideErrors.length > 0) return;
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

    // For what isn't a torrent.
    const fileOptions = {
      ...(savePath.trim() ? { savePath: savePath.trim() } : {}),
      ...(label.trim() ? { label: label.trim() } : {}),
      tags,
      paused,
    };

    const postOptions = { ...fileOptions, ...(archivePassword ? { password: archivePassword } : {}) };

    const results: Outcome[] = [];
    for (const entry of entries) {
      const displayName = nameOf(entry);
      try {
        const data = entry.base64 ?? (await fileToBase64(entry.file!));
        if (entry.kind === "usenet") {
          await api.addDownload({ nzb: data, name: entry.post?.name ?? entry.name.replace(/\.nzb$/i, ""), ...postOptions }, targetSlug);
          await keepLogin(wanted.find((w) => w.key === entry.wanted), targetSlug);
          results.push({ name: displayName, error: null });
          continue;
        }
        const chosen = fileChoice(entry.preview, entry.priorities, advanced.skipFiles);
        const options = buildAddOptions({ savePath, paused, label, tags }, advanced, chosen);
        const { certificate: pem } = entry;
        const certificate = entry.preview?.ssl && (pem.certificate || pem.privateKey) ? toFiles(pem) : undefined;
        await api.add({ source: { kind: "torrentFile", data }, ...options, certificate }, targetSlug);
        await keepLogin(wanted.find((w) => w.key === entry.wanted), targetSlug);
        results.push({ name: displayName, error: null });
      } catch (err) {
        results.push({
          name: displayName,
          error: describeError(err),
        });
      }
    }

    const linkOptions = buildAddOptions({ savePath, paused, label, tags }, advanced, null);
    for (const w of unopened) {
      const at = lookups.get(w.key);
      const displayName = at?.file?.name ?? at?.preview?.name ?? w.name;
      try {
        const login = logins.get(w.key);
        // One being looked at is waited for: a URL that works once must not be asked twice.
        let found = await lookupsRef.current.get(w.key);
        if (!found || found.kind === "failed") {
          const again = look(w, login?.sent);
          lookupsRef.current.set(w.key, again);
          found = await again;
        }
        if (found.kind === "failed") throw found.error;
        if (found.kind === "file") {
          await api.addDownload(
            {
              url: w.key,
              ...fileOptions,
              webPage: pages.has(w.key),
              ...(login?.sent ? { login: login.sent, saveLogin: login.save } : {}),
            },
            targetSlug,
          );
        } else if (found.kind === "usenet") {
          await api.addDownload({ nzb: found.nzb, name: found.name, ...postOptions }, targetSlug);
          await keepLogin(w, targetSlug);
        } else {
          await api.add({ source: found.source, ...linkOptions }, targetSlug);
          await keepLogin(w, targetSlug);
        }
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
      else if (elsewhere === null) msg = plural(count, { one: "Added # download", other: "Added # downloads" });
      else msg = plural(count, { one: `Added # download to ${{ space: elsewhere }}`, other: `Added # downloads to ${{ space: elsewhere }}` });
      showToast(msg, "ok");
      onClose();
    }
  }

  // It reads the server's files, so it takes a server admin, as browsing them does.
  const mayCreate = spaceCtx !== null && spaceCtx.serverAdmin && spaceCtx.current.role === "admin";
  const canSubmit =
    !busy && !undecided && totalItemCount > 0 && !saveOutsideRoots && !moveBlocked && !unpackBlocked && outsideErrors.length === 0;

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
            {plural(totalItemCount, { one: "Add download", other: "Add downloads" })}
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
          {/* 1. Sources: file dropzone, link input, and live item previews */}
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
                <strong><Trans>Drop .torrent or .nzb files here</Trans></strong>
                <span><Trans>See what is in them before you add them</Trans></span>
              </div>
              <input
                ref={fileInput}
                className="add-file-input"
                type="file"
                accept=".torrent,.nzb,application/x-bittorrent,application/x-nzb"
                multiple
                onChange={(e) => {
                  addFiles(Array.from(e.target.files ?? []));
                  e.target.value = "";
                }}
              />
              <button type="button" onClick={() => fileInput.current?.click()}>
                <Trans>Choose files…</Trans>
              </button>
            </div>

            {mayCreate && (
              <p className="add-create">
                <Trans>Sharing files that are on the server?</Trans>{" "}
                <button
                  type="button"
                  className="link"
                  onClick={() => {
                    onClose();
                    showCreateTorrent();
                  }}
                >
                  <Trans>Create a torrent…</Trans>
                </button>
              </p>
            )}

            <label className="field add-magnet-field">
              <span><Trans>Links to torrents or files (one per line)</Trans></span>
              <textarea
                rows={2}
                value={linkText}
                onChange={(e) => setLinkText(e.target.value)}
                placeholder={["magnet:?xt=urn:btih:…", "https://example.com/file.iso"].join("\n")}
                spellCheck={false}
              />
            </label>

            <TorrentSearch
              picked={pickedKeys}
              onPick={(p) => setPicked((now) => [...now.filter((other) => other.key !== p.key), p])}
              onUnpick={removeWanted}
              serverAdmin={spaceCtx?.serverAdmin ?? false}
              onClose={onClose}
            />

            {totalItemCount > 0 && (
              <ul className="add-items" aria-label={tr`Downloads to add`}>
                {entries.map((entry) => {
                  const p = entry.preview;
                  const fileSummary = p?.hasMetadata
                    ? selectedFilesSummary(p, entry.priorities, advanced.skipFiles)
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
                            <span className="add-item-kind">{entry.kind === "usenet" ? <Trans>Usenet</Trans> : <Trans>Torrent</Trans>}</span>
                            <span
                              className="add-item-name" dir="auto"
                              title={nameOf(entry)}
                            >
                              {nameOf(entry)}
                            </span>
                          </div>
                          <div className="add-item-meta">
                            {entry.inspecting && <span><Trans>Inspecting…</Trans></span>}
                            {entry.inspectError && (
                              <span className="error-text">{said(entry.inspectError)}</span>
                            )}
                            {entry.post && (
                              <>
                                <span>{formatBytes(entry.post.size)}</span>
                                <span>{plural({ count: entry.post.files }, { one: "# file", other: "# files" })}</span>
                              </>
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
                            {p?.ssl && <span className="add-pill"><Trans>SSL</Trans></span>}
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
                                <Trans>Also in {ph({ otherSpaces: otherSpaces.map(isolate).join(", ") })} · shares swarm</Trans>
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
                            aria-label={tr`Remove ${{ name: nameOf(entry) }}`}
                            onClick={() => removeFile(entry)}
                          >
                            <IconX size={14} />
                          </button>
                        </div>
                      </div>

                      {fileSummary && (
                        <SkippedNote
                          summary={fileSummary}
                          onKeepAll={() =>
                            updateFileEntry(entry.key, (e) => {
                              const priorities = new Map(e.priorities);
                              for (const f of p?.files ?? []) if (f.skippedBy) priorities.set(f.index, 4);
                              return { ...e, priorities };
                            })
                          }
                        />
                      )}

                      {p?.ssl && (
                        <div className="add-certificate">
                          <p className="add-hint">
                            <Trans>This SSL torrent needs a certificate from its publisher to connect to peers. Add yours now, or later in the torrent's details.</Trans>
                          </p>
                          <CertificateFields
                            value={entry.certificate}
                            disabled={busy}
                            onChange={(certificate) => updateFileEntry(entry.key, (it) => ({ ...it, certificate }))}
                          />
                        </div>
                      )}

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
                              const prio = filePriority(f, entry.priorities, advanced.skipFiles);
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
                                  <span className="add-file-name">
                                    <span className="add-file-path" dir="ltr" title={f.path}>
                                      {f.path}
                                    </span>
                                    {skipped && advanced.skipFiles && f.skippedBy && (
                                      <span className="add-file-why">
                                        <Trans>Matches <code>{ph({ pattern: f.skippedBy })}</code></Trans>
                                      </span>
                                    )}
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

                {unopened.map((w) => {
                  const inspect = lookups.get(w.key);
                  const p = inspect?.preview ?? null;
                  const kind = p ? "magnet" : w.kind;
                  const linked = inspect?.file ?? null;
                  const login = logins.get(w.key) ?? NO_LINK_LOGIN;
                  const displayName = linked?.name ?? p?.name ?? w.name;
                  const trackers = p ? p.trackers : w.trackers;
                  const size = linked?.size ?? p?.totalSize ?? w.totalSize;
                  const inSelected = Boolean(
                    selectedSpace && p?.alreadyInSpaces.includes(selectedSpace.id),
                  );
                  const otherSpaces = (p?.alreadyInSpaces ?? [])
                    .filter((id) => id !== selectedSpace?.id)
                    .map((id) => spaceById.get(id)?.name ?? tr`Space #${id}`);

                  return (
                    <li
                      key={w.key}
                      className={`add-item ${inspect?.error && (!inspect.needsLogin || login.sent) ? "is-error" : ""}`}
                    >
                      <div className="add-item-head">
                        <div className="add-item-main">
                          <div className="add-item-title-row">
                            <span className="add-item-kind">
                              {linked ? <Trans>File</Trans> : kind === "magnet" ? <Trans>Magnet</Trans> : kind === "url" ? <Trans>URL</Trans> : <Trans>Search</Trans>}
                            </span>
                            <span className="add-item-name" dir="auto" title={displayName}>
                              {displayName}
                            </span>
                          </div>
                          <div className="add-item-meta">
                            {inspect?.inspecting && <span>{kind === "magnet" ? <Trans>Inspecting…</Trans> : kind === "url" ? <Trans>Checking the link…</Trans> : w.usenet ? <Trans>The server is downloading the NZB file…</Trans> : <Trans>The server is downloading the .torrent file…</Trans>}</span>}
                            {inspect?.needsLogin ? (
                              login.sent ? <span className="error-text"><Trans>The server didn&apos;t accept these credentials.</Trans></span> : <span><Trans>The server for this link needs credentials.</Trans></span>
                            ) : (
                              inspect?.error && <span className="error-text">{said(inspect.error)}</span>
                            )}
                            {size !== null && <span>{formatBytes(size)}</span>}
                            {linked && size === null && <span><Trans>Size unknown</Trans></span>}
                            {linked && <span className="add-pill">{new URL(w.key).host}</span>}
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
                                <Trans>Also in {ph({ otherSpaces: otherSpaces.map(isolate).join(", ") })} · shares swarm</Trans>
                              </span>
                            )}
                          </div>
                        </div>
                        <div className="add-item-actions">
                          <button
                            type="button"
                            className="add-item-remove"
                            aria-label={tr`Remove ${displayName}`}
                            onClick={() => removeWanted(w.key)}
                          >
                            <IconX size={14} />
                          </button>
                        </div>
                      </div>
                      {p?.hasMetadata && <SkippedNote summary={selectedFilesSummary(p, new Map(), advanced.skipFiles)} />}

                      {linked?.webPage && (
                        <label className="check add-link-choice">
                          <input
                            type="checkbox"
                            checked={pages.has(w.key)}
                            disabled={busy}
                            onChange={(e) => {
                              const next = new Set(pages);
                              if (e.target.checked) next.add(w.key);
                              else next.delete(w.key);
                              setPages(next);
                            }}
                          />
                          <span><Trans>This link returns a web page, not a file. Download it anyway.</Trans></span>
                        </label>
                      )}

                      {inspect?.needsLogin && (
                        <div className="add-link-login">
                          <ServerLoginFields draft={login.draft} disabled={busy} onChange={(draft) => setLogin(w.key, { draft })} />
                          <div className="add-link-login-actions">
                            <label className="check">
                              <input type="checkbox" checked={login.save} disabled={busy} onChange={(e) => setLogin(w.key, { save: e.target.checked })} />
                              <span><Trans>Save credentials for {ph({ host: new URL(w.key).host })}</Trans></span>
                            </label>
                            <button type="button" disabled={busy || serverLoginOf(login.draft) === null} onClick={() => signIn(w)}>
                              <Trans>Sign in</Trans>
                            </button>
                          </div>
                        </div>
                      )}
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
                      className={`space-avatar space-avatar-sm space-tone-${spaceTone(selectedSpace.slug, selectedSpace.color)}`}
                      aria-hidden="true"
                    >
                      {spaceInitials(selectedSpace.name, selectedSpace.slug, selectedSpace.icon)}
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
                          {isolate(s.name)} ({s.slug})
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
                      {ph({ storageRoots: selectedSpace.storageRoots.map(isolate).join(", ") })}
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

                {anyPosts && (
                  <label className="field add-tags">
                    <span><Trans>Password for the archives</Trans></span>
                    <input
                      type="password"
                      value={archivePassword}
                      placeholder={tr`Optional`}
                      autoComplete="off"
                      onChange={(e) => setArchivePassword(e.target.value)}
                    />
                  </label>
                )}
              </div>
            </div>
          </div>

          {/* 3. Collapsible Advanced options */}
          {!onlyFiles && (
            <AddAdvancedOptions
              idPrefix={idPrefix}
              initialOpen={initialAdvancedOpen}
              value={advanced}
              onChange={setAdvanced}
              moveErrors={outsideErrors}
              unpackError={unpackError}
              moveNote={
                selectedSpace && selectedSpace.storageRoots.length > 0 ? (
                  <Trans>
                    Must stay inside {ph({ name: selectedSpace.name })}&apos;s storage roots:{" "}
                    <code>{ph({ storageRoots: selectedSpace.storageRoots.map(isolate).join(", ") })}</code>.
                  </Trans>
                ) : undefined
              }
            />
          )}

          {outcomes.some((o) => o.error) && (
            <ul className="outcomes" role="alert" ref={outcomeList}>
              {outcomes.map((o, i) => (
                <li key={i} className={o.error ? "error-text" : "ok-text"}>
                  <bdi>{o.name}</bdi>: {said(o.error ?? tr`added`)}
                </li>
              ))}
            </ul>
          )}
        </div>

        <div className="add-footer">
          <span className="add-footer-summary">
            {totalItemCount > 0 ? (
              <>
                {plural(totalItemCount, { one: "# download", other: "# downloads" })}
                {totalSelectedBytes !== null ? ` · ${formatBytes(totalSelectedBytes)}` : ""}
                {selectedSpace ? ` ${forwardArrow()} ${isolate(selectedSpace.name)}` : ""}
              </>
            ) : (
              tr`Drop files or paste links`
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
                  ? tr`Add ${totalItemCount} downloads`
                  : tr`Add download`}
            </button>
          </div>
        </div>
      </form>
    </dialog>
  );
}
