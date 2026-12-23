import { plural, t as tr } from "@lingui/core/macro";

import type { TagEdit } from "../api/generated/TagEdit";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { formatBytes, formatPercent, formatRate, stateLabel } from "../format";
import { downloadOf, isPaused, isResumable, isRunning } from "../state/downloads";
import { primaryTracker } from "../state/torrents";
import { clientNames, startsAfter } from "./clients";
import { canCrossSeed } from "./crossSeedModel";
import { hasTorrentFile } from "./exportTorrents";
import { looksLikeEpisode } from "./packModel";
import type { ContextMenuEntry, ContextMenuHeader } from "./contextMenuModel";
import {
  IconBan,
  IconCopy,
  IconDownload,
  IconEdit,
  IconExternal,
  IconFiles,
  IconFilter,
  IconFolder,
  IconMagnet,
  IconPack,
  IconForceStart,
  IconPause,
  IconPeers,
  IconPlay,
  IconPlus,
  IconQueue,
  IconQueueBottom,
  IconQueueDown,
  IconQueueTop,
  IconQueueUp,
  IconRefresh,
  IconSearch,
  IconTag,
  IconTracker,
  IconTrash,
  IconX,
} from "./Icons";

export type DetailTab = "general" | "files" | "peers" | "trackers";

/**
 * Whether queue-order moves apply to `torrents`.
 *
 * Queue order only affects seeding torrents when a seeding or total active limit
 * (`maxActiveSeeds` or `maxActive`) is configured. When `seedQueueLimited` is false,
 * hide queue moves if every selected torrent is seeding.
 */
export function shouldShowQueueActions(torrents: readonly TorrentSummary[], seedQueueLimited: boolean): boolean {
  if (torrents.length === 0 || torrents.every((t) => downloadOf(t)?.state === "complete")) return false;
  if (seedQueueLimited) return true;
  return torrents.some((t) => t.state !== "seeding");
}

/**
 * Right-click selection rule:
 * - If the right-clicked torrent is already selected, keep the multi-selection.
 * - Otherwise select only the right-clicked torrent.
 */
export function resolveContextSelection(selected: ReadonlySet<string>, clickedId: string): { ids: Set<string>; focus: string } {
  if (selected.has(clickedId)) {
    return { ids: new Set(selected), focus: clickedId };
  }
  return { ids: new Set([clickedId]), focus: clickedId };
}

export function buildTorrentMenuHeader(torrents: readonly TorrentSummary[]): ContextMenuHeader {
  if (torrents.length === 1) {
    const t = torrents[0]!;
    const parts: string[] = [stateLabel(t)];
    if (t.progress < 1 && t.progress > 0) parts.push(formatPercent(t.progress));
    if (t.size > 0) parts.push(formatBytes(t.size));
    if (t.downloadRate > 0) parts.push(`↓ ${formatRate(t.downloadRate)}`);
    if (t.uploadRate > 0) parts.push(`↑ ${formatRate(t.uploadRate)}`);
    return { title: t.name, subtitle: parts.join(" · ") };
  }
  const totalSize = torrents.reduce((acc, t) => acc + t.size, 0);
  const paused = torrents.filter(isPaused).length;
  const running = torrents.length - paused;
  const parts: string[] = [];
  if (totalSize > 0) parts.push(tr`${{ size: formatBytes(totalSize) }} total`);
  if (running > 0) parts.push(tr`${running} active`);
  if (paused > 0) parts.push(tr`${paused} paused`);
  return {
    title: tr`${{ count: torrents.length }} torrents selected`,
    subtitle: parts.join(" · ") || undefined,
  };
}

export interface TorrentMenuActions {
  mayWrite: boolean;
  /** Whether queue limits apply to seeding torrents (maxActiveSeeds > 0 or maxActive > 0). */
  seedQueueLimited?: boolean;
  /** Available labels in the current space. */
  labels: readonly string[];
  /** Tags in use in the current space. */
  tags: readonly string[];
  /** Desktop path actions available for single torrent (null = available). */
  canOpenLocal: boolean;
  /** Optional web URL to browse the single torrent's save folder. */
  webBrowseUrl: string | null;
  /** The server sends files itself, to whoever may see the torrent. */
  sendsFiles: boolean;
  /** The server can look for torrents on other indexers. */
  crossSeeds: boolean;
  onResume: (ids: string[]) => void;
  onPause: (ids: string[]) => void;
  /** Run them whatever the queue says, or (`on` false) let it decide again. */
  onForceStart: (ids: string[], on: boolean) => void;
  onRecheck: (ids: string[]) => void;
  onAnnounce: (ids: string[]) => void;
  onOpenWindow: (id: string) => void;
  onInspectTab: (id: string, tab: DetailTab) => void;
  onOpenLocal: (torrent: TorrentSummary) => void;
  onRevealLocal: (torrent: TorrentSummary) => void;
  onBrowseWeb: (url: string) => void;
  /** Save what is finished of it to this device. */
  onSaveFiles: (torrent: TorrentSummary) => void;
  onEdit: (ids: string[]) => void;
  onRename: (id: string) => void;
  /** Make one torrent of these; of one episode, the rest of its season comes along. */
  onMakePack: (ids: string[]) => void;
  /** Look for it on other indexers. */
  onCrossSeed: (id: string) => void;
  /** Save their `.torrent` files. */
  onExport: (torrents: TorrentSummary[]) => void;
  onSetLabel: (ids: string[], label: string | null) => void;
  onNewLabel: (ids: string[]) => void;
  onEditTags: (ids: string[], edit: TagEdit) => void;
  onNewTags: (ids: string[]) => void;
  onQueueMove: (ids: string[], to: "top" | "up" | "down" | "bottom") => void;
  onCopyNames: (torrents: TorrentSummary[]) => void;
  onCopyMagnet: (torrent: TorrentSummary) => void;
  onCopyHashes: (torrents: TorrentSummary[]) => void;
  onCopyPaths: (torrents: TorrentSummary[]) => void;
  onCopyTracker: (tracker: string) => void;
  onFilterLabel: (label: string) => void;
  onFilterTag: (tag: string) => void;
  onFilterGroup: (group: string) => void;
  onFilterTracker: (tracker: string) => void;
  onExcludeLabel: (label: string) => void;
  onExcludeTag: (tag: string) => void;
  onExcludeGroup: (group: string) => void;
  onExcludeTracker: (tracker: string) => void;
  onRemove: (ids: string[]) => void;
}

export function buildTorrentMenuEntries(torrents: TorrentSummary[], actions: TorrentMenuActions): ContextMenuEntry[] {
  if (torrents.length === 0) return [];
  const ids = torrents.map((t) => t.id);
  const single = torrents.length === 1 ? torrents[0]! : null;
  const pausedIds = torrents.filter(isResumable).map((t) => t.id);
  const runningIds = torrents.filter(isRunning).map((t) => t.id);
  // With another download among them, only what both kinds can do is offered.
  const allTorrents = torrents.every((t) => downloadOf(t) === null);
  const allComplete = torrents.every((t) => downloadOf(t)?.state === "complete");
  const waiting = torrents.flatMap((t) => (t.state === "paused" && t.waitingIn ? [t.waitingIn.client] : []));
  const entries: ContextMenuEntry[] = [];

  if (actions.mayWrite) {
    if (pausedIds.length > 0) {
      entries.push({
        kind: "action",
        id: "resume",
        label: pausedIds.length === torrents.length ? tr`Resume` : tr`Resume (${{ count: pausedIds.length }})`,
        icon: <IconPlay size={14} />,
        shortcut: runningIds.length === 0 ? tr({ message: "Space", context: "key on the keyboard" }) : undefined,
        hint: waiting.length > 0 ? tr`${{ clients: clientNames(waiting) }} first` : undefined,
        title:
          waiting.length > 0 ? tr`Starting here ${{ waiting: startsAfter(waiting) }}` : undefined,
        onSelect: () => actions.onResume(pausedIds),
      });
    }
    if (runningIds.length > 0) {
      entries.push({
        kind: "action",
        id: "pause",
        label: runningIds.length === torrents.length ? tr`Pause` : tr`Pause (${{ count: runningIds.length }})`,
        icon: <IconPause size={14} />,
        shortcut: tr({ message: "Space", context: "key on the keyboard" }),
        onSelect: () => actions.onPause(runningIds),
      });
    }
    if (!allComplete) {
      const forced = torrents.filter((t) => t.forced).length;
      entries.push({
        kind: "action",
        id: "force-start",
        label: tr`Force start`,
        icon: <IconForceStart size={14} />,
        checked: forced === torrents.length,
        hint: forced > 0 && forced < torrents.length ? tr`${{ have: forced }} of ${{ n: torrents.length }}` : undefined,
        onSelect: () => actions.onForceStart(ids, forced < torrents.length),
      });
    }
    if (allTorrents) {
      entries.push({
        kind: "action",
        id: "recheck",
        label: tr`Recheck files`,
        icon: <IconRefresh size={14} />,
        onSelect: () => actions.onRecheck(ids),
      });
    }
    // A paused torrent doesn't announce.
    if (allTorrents && runningIds.length > 0) {
      entries.push({
        kind: "action",
        id: "announce",
        label: runningIds.length === torrents.length ? tr`Announce now` : tr`Announce now (${{ count: runningIds.length }})`,
        icon: <IconTracker size={14} />,
        onSelect: () => actions.onAnnounce(runningIds),
      });
    }
    if (entries.length > 0) entries.push({ kind: "separator" });
  }

  if (single && allTorrents) {
    entries.push({
      kind: "action",
      id: "open-window",
      label: tr`Open in window`,
      icon: <IconExternal size={14} />,
      shortcut: tr`Enter`,
      onSelect: () => actions.onOpenWindow(single.id),
    });
    entries.push({
      kind: "submenu",
      id: "inspect",
      label: tr`Inspect`,
      icon: <IconFiles size={14} />,
      items: [
        {
          kind: "action",
          id: "tab-general",
          label: tr`General`,
          onSelect: () => actions.onInspectTab(single.id, "general"),
        },
        {
          kind: "action",
          id: "tab-files",
          label: tr`Files`,
          icon: <IconFiles size={14} />,
          onSelect: () => actions.onInspectTab(single.id, "files"),
        },
        {
          kind: "action",
          id: "tab-peers",
          label: tr`Peers`,
          hint: single.peers > 0 ? String(single.peers) : undefined,
          icon: <IconPeers size={14} />,
          onSelect: () => actions.onInspectTab(single.id, "peers"),
        },
        {
          kind: "action",
          id: "tab-trackers",
          label: tr`Trackers`,
          hint: single.trackers?.length ? String(single.trackers.length) : undefined,
          icon: <IconTracker size={14} />,
          onSelect: () => actions.onInspectTab(single.id, "trackers"),
        },
      ],
    });

    // Not when they are on this device already.
    const savable = actions.sendsFiles && !actions.canOpenLocal && single.size > 0 && single.progress > 0;
    if (actions.canOpenLocal || actions.webBrowseUrl || savable) {
      entries.push({ kind: "separator" });
      if (savable) {
        entries.push({
          kind: "action",
          id: "save-files",
          label: tr`Save files to this device`,
          icon: <IconDownload size={14} />,
          hint: single.progress < 1 ? tr`Finished files only` : undefined,
          onSelect: () => actions.onSaveFiles(single),
        });
      }
      if (actions.canOpenLocal) {
        entries.push({
          kind: "action",
          id: "local-open",
          label: tr`Open`,
          icon: <IconExternal size={14} />,
          onSelect: () => actions.onOpenLocal(single),
        });
        entries.push({
          kind: "action",
          id: "local-reveal",
          label: tr`Show in folder`,
          icon: <IconFolder size={14} />,
          onSelect: () => actions.onRevealLocal(single),
        });
      }
      if (actions.webBrowseUrl) {
        const url = actions.webBrowseUrl;
        entries.push({
          kind: "action",
          id: "web-browse",
          label: tr`Browse folder on web`,
          icon: <IconFolder size={14} />,
          onSelect: () => actions.onBrowseWeb(url),
        });
      }
    }
    entries.push({ kind: "separator" });
  }

  if (actions.mayWrite) {
    if (allTorrents) {
      entries.push({
        kind: "action",
        id: "edit",
        label: tr`Edit settings…`,
        icon: <IconEdit size={14} />,
        shortcut: "E",
        onSelect: () => actions.onEdit(ids),
      });
      if (single) {
        entries.push({
          kind: "action",
          id: "rename",
          label: tr`Rename…`,
          icon: <IconEdit size={14} />,
          shortcut: tr`F2`,
          onSelect: () => actions.onRename(single.id),
        });
      }
      if (!single || looksLikeEpisode(single.name)) {
        entries.push({
          kind: "action",
          id: "make-pack",
          label: tr`Make a pack…`,
          icon: <IconPack size={14} />,
          onSelect: () => actions.onMakePack(ids),
        });
      }
      if (single && actions.crossSeeds && canCrossSeed(single)) {
        entries.push({
          kind: "action",
          id: "cross-seed",
          label: tr`Cross-seed…`,
          icon: <IconSearch size={14} />,
          onSelect: () => actions.onCrossSeed(single.id),
        });
      }
      const files = torrents.filter(hasTorrentFile).length;
      entries.push({
        kind: "action",
        id: "export",
        label: single ? tr`Save .torrent file…` : tr`Save .torrent files…`,
        icon: <IconDownload size={14} />,
        disabled: files === 0,
        hint: files === 0 ? tr`No metadata yet` : files < torrents.length ? tr`${{ have: files }} of ${{ n: torrents.length }} ready` : undefined,
        onSelect: () => actions.onExport(torrents),
      });
    }

    // Label submenu: 1-click assignment to existing space labels, clear, or new.
    const uniqueLabels = new Set(torrents.map((t) => t.label));
    const sharedLabel = uniqueLabels.size === 1 ? torrents[0]!.label : undefined;
    const anyLabeled = torrents.some((t) => t.label !== null);
    const labelItems: ContextMenuEntry[] = actions.labels.map((l) => ({
      kind: "action",
      id: `label-${l}`,
      label: l,
      checked: sharedLabel === l,
      onSelect: () => actions.onSetLabel(ids, sharedLabel === l ? null : l),
    }));
    if (labelItems.length > 0) labelItems.push({ kind: "separator" });
    labelItems.push({
      kind: "action",
      id: "label-new",
      label: tr`New label…`,
      icon: <IconPlus size={14} />,
      onSelect: () => actions.onNewLabel(ids),
    });
    if (anyLabeled) {
      labelItems.push({
        kind: "action",
        id: "label-clear",
        label: tr`Clear label`,
        icon: <IconX size={14} />,
        onSelect: () => actions.onSetLabel(ids, null),
      });
    }
    entries.push({
      kind: "submenu",
      id: "label",
      label: tr`Set label`,
      icon: <IconTag size={14} />,
      items: labelItems,
    });

    // Tags submenu: each of the space's tags goes on, or off where all of them have it.
    const tagItems: ContextMenuEntry[] = actions.tags.map((tag) => {
      const have = torrents.filter((t) => t.tags?.includes(tag)).length;
      const all = have === torrents.length;
      return {
        kind: "action",
        id: `tag-${tag}`,
        label: tag,
        checked: all,
        hint: have > 0 && !all ? tr`${have} of ${{ n: torrents.length }}` : undefined,
        onSelect: () => actions.onEditTags(ids, all ? { remove: [tag] } : { add: [tag] }),
      };
    });
    if (tagItems.length > 0) tagItems.push({ kind: "separator" });
    tagItems.push({
      kind: "action",
      id: "tag-new",
      label: tr`Add tags…`,
      icon: <IconPlus size={14} />,
      onSelect: () => actions.onNewTags(ids),
    });
    if (torrents.some((t) => (t.tags?.length ?? 0) > 0)) {
      tagItems.push({
        kind: "action",
        id: "tag-clear",
        label: tr`Remove all tags`,
        icon: <IconX size={14} />,
        onSelect: () => actions.onEditTags(ids, { set: [] }),
      });
    }
    entries.push({
      kind: "submenu",
      id: "tags",
      label: tr`Tags`,
      icon: <IconTag size={14} />,
      items: tagItems,
    });

    if (shouldShowQueueActions(torrents, actions.seedQueueLimited ?? false)) {
      entries.push({
        kind: "submenu",
        id: "queue",
        label: tr`Queue`,
        icon: <IconQueue size={14} />,
        items: [
          {
            kind: "action",
            id: "queue-top",
            label: tr`Move to top`,
            icon: <IconQueueTop size={14} />,
            onSelect: () => actions.onQueueMove(ids, "top"),
          },
          {
            kind: "action",
            id: "queue-up",
            label: tr`Move up`,
            icon: <IconQueueUp size={14} />,
            onSelect: () => actions.onQueueMove(ids, "up"),
          },
          {
            kind: "action",
            id: "queue-down",
            label: tr`Move down`,
            icon: <IconQueueDown size={14} />,
            onSelect: () => actions.onQueueMove(ids, "down"),
          },
          {
            kind: "action",
            id: "queue-bottom",
            label: tr`Move to bottom`,
            icon: <IconQueueBottom size={14} />,
            onSelect: () => actions.onQueueMove(ids, "bottom"),
          },
        ],
      });
    }
    entries.push({ kind: "separator" });
  }

  // Copy submenu (always available, even for read-only viewers).
  const copyItems: ContextMenuEntry[] = [
    {
      kind: "action",
      id: "copy-name",
      label: single ? tr`Name` : tr`Names (${{ count: torrents.length }})`,
      onSelect: () => actions.onCopyNames(torrents),
    },
  ];
  if (single && allTorrents) {
    copyItems.push({
      kind: "action",
      id: "copy-magnet",
      label: tr`Magnet link`,
      icon: <IconMagnet size={14} />,
      onSelect: () => actions.onCopyMagnet(single),
    });
  }
  if (allTorrents) {
    copyItems.push({
      kind: "action",
      id: "copy-hash",
      label: single ? tr`Info-hash` : tr`Info-hashes (${{ count: torrents.length }})`,
      onSelect: () => actions.onCopyHashes(torrents),
    });
  }
  copyItems.push({
    kind: "action",
    id: "copy-path",
    label: single ? tr`Save path` : tr`Save paths (${{ count: torrents.length }})`,
    onSelect: () => actions.onCopyPaths(torrents),
  });
  const tracker = single ? primaryTracker(single) : null;
  if (tracker) {
    copyItems.push({
      kind: "action",
      id: "copy-tracker",
      label: tr`Tracker (${tracker})`,
      onSelect: () => actions.onCopyTracker(tracker),
    });
  }
  entries.push({
    kind: "submenu",
    id: "copy",
    label: tr`Copy`,
    icon: <IconCopy size={14} />,
    items: copyItems,
  });

  if (single) {
    const includeItems: ContextMenuEntry[] = [];
    const excludeItems: ContextMenuEntry[] = [];
    if (single.label) {
      const l = single.label;
      includeItems.push({
        kind: "action",
        id: "filter-label",
        label: tr`Label: ${l}`,
        icon: <IconTag size={14} />,
        onSelect: () => actions.onFilterLabel(l),
      });
      excludeItems.push({
        kind: "action",
        id: "exclude-label",
        label: tr`Label: ${l}`,
        icon: <IconBan size={14} />,
        onSelect: () => actions.onExcludeLabel(l),
      });
    }
    for (const tag of single.tags ?? []) {
      includeItems.push({
        kind: "action",
        id: `filter-tag-${tag}`,
        label: tr`Tag: ${tag}`,
        icon: <IconTag size={14} />,
        onSelect: () => actions.onFilterTag(tag),
      });
      excludeItems.push({
        kind: "action",
        id: `exclude-tag-${tag}`,
        label: tr`Tag: ${tag}`,
        icon: <IconBan size={14} />,
        onSelect: () => actions.onExcludeTag(tag),
      });
    }
    if (single.group) {
      const g = single.group;
      includeItems.push({
        kind: "action",
        id: "filter-group",
        label: tr`Group: ${g}`,
        onSelect: () => actions.onFilterGroup(g),
      });
      excludeItems.push({
        kind: "action",
        id: "exclude-group",
        label: tr`Group: ${g}`,
        icon: <IconBan size={14} />,
        onSelect: () => actions.onExcludeGroup(g),
      });
    }
    if (tracker) {
      includeItems.push({
        kind: "action",
        id: "filter-tracker",
        label: tr`Tracker: ${tracker}`,
        icon: <IconTracker size={14} />,
        onSelect: () => actions.onFilterTracker(tracker),
      });
      excludeItems.push({
        kind: "action",
        id: "exclude-tracker",
        label: tr`Tracker: ${tracker}`,
        icon: <IconBan size={14} />,
        onSelect: () => actions.onExcludeTracker(tracker),
      });
    }
    if (includeItems.length > 0) {
      entries.push({
        kind: "submenu",
        id: "filter",
        label: tr`Filter`,
        icon: <IconFilter size={14} />,
        items: [
          { kind: "label", id: "filter-include-lbl", text: tr`Show only` },
          ...includeItems,
          { kind: "separator" },
          { kind: "label", id: "filter-exclude-lbl", text: tr`Exclude` },
          ...excludeItems,
        ],
      });
    }
  }

  if (actions.mayWrite) {
    entries.push({ kind: "separator" });
    entries.push({
      kind: "action",
      id: "remove",
      label: single ? tr`Remove…` : plural({ torrents: torrents.length }, { one: "Remove # torrent…", other: "Remove # torrents…" }),
      icon: <IconTrash size={14} />,
      shortcut: tr`Del`,
      danger: true,
      onSelect: () => actions.onRemove(ids),
    });
  }

  return entries;
}
