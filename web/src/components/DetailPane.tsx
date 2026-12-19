import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useMemo, useState, type PointerEvent as ReactPointerEvent } from "react";

import { api } from "../api/client";
import type { FileOrder } from "../api/generated/FileOrder";
import type { MoveCompleted } from "../api/generated/MoveCompleted";
import type { PeerInfo } from "../api/generated/PeerInfo";
import type { TagEdit } from "../api/generated/TagEdit";
import type { TorrentDetail } from "../api/generated/TorrentDetail";
import type { TorrentLimits } from "../api/generated/TorrentLimits";
import type { TorrentFile } from "../api/generated/TorrentFile";
import type { ImportOrigin } from "../api/generated/ImportOrigin";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import type { TrackerInfo } from "../api/generated/TrackerInfo";
import type { UnwantedPolicy } from "../api/generated/UnwantedPolicy";
import { describeError } from "../auth/flow";
import { PathActions, runPathAction, usePathAvailable } from "../desktop/PathActions";
import { describeReuse } from "../library";
import { formatBytes, formatDateTime, formatPercent, formatRate, formatRatio, formatTime, formatUtc, fromKiB, STATE_LABEL, toKiB } from "../format";
import {
  clampDetailHeight,
  DEFAULT_DETAIL_HEIGHT,
  loadDetailHeight,
  peerIpFromAddress,
  saveDetailHeight,
} from "../state/detailHeight";
import { matchesSearch, parseSearchQuery } from "../state/torrents";
import { announceMessage, WAITS_MS } from "./announce";
import { clientInfo, clientName } from "./clients";
import { ContextMenu } from "./ContextMenu";
import type { ContextMenuEntry, Point } from "./contextMenuModel";
import { IconBan, IconCopy, IconDownload, IconEdit, IconExternal, IconFolder, IconTracker } from "./Icons";
import { describeSeedLimits, formatSeedingTime, SeedLimitsFields } from "./SeedLimitsFields";
import { FILE_ORDERS, NO_MOVE, describeFileOrder, describeMove, fileOrderOf, moveProblems, placeOf, splitMovedPath, trimMove, type FileOrderBy } from "./fileSettings";
import { MoveCompletedFields } from "./MoveCompletedFields";
import { RenameEditor } from "./RenameEditor";
import { foldersAbove, rootOf } from "./renameModel";
import { TagField, TagList } from "./TagField";
import { Tip } from "./Tip";
import { copyText, showToast } from "./Toast";
import { openWebUrl, useStorageRoots, WebLink } from "./WebLink";
import { webUrl } from "./webLinks";
import { fromDrafts, moveTier, newTier, sameTiers, tiersProblem, toDrafts, type TierDraft } from "./trackerTiers";
import { parseTrackerUrl, summarizeTrackers, trackerState } from "./trackerView";
import "./detailUx.css";

/** Explains trailing data after a tracker's reply, for the tracker's operator. */
const TRACKER_TRAILING_DATA_URL = "https://github.com/cinderblock/apitorrent/issues/25";

export type DetailTab = "general" | "files" | "peers" | "trackers";

const TAB_NAMES: Record<DetailTab, string> = { general: tr`General`, files: tr`Files`, peers: tr`Peers`, trackers: tr`Trackers` };

const PRIORITIES: Array<[number, string]> = [
  [0, tr`Skip`],
  [1, tr`Low`],
  [4, tr`Normal`],
  [7, tr`High`],
];

/** The listed priority nearest a file's own. */
function nearestPriority(priority: number): number {
  return PRIORITIES.reduce((best, [p]) => (Math.abs(p - priority) < Math.abs(best - priority) ? p : best), 4);
}

/** How often the Trackers tab reads its statuses: an announce doesn't change the summary. */
const TRACKERS_MS = 3000;

/** Fetch the detail for `id`, refreshing while it is shown; also every `everyMs`, if set. */
function useDetail(id: string, revision: unknown, everyMs: number | null) {
  const [detail, setDetail] = useState<TorrentDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Bumped after an action whose effect (a file moving, say) doesn't change the summary.
  const [nudge, setNudge] = useState(0);
  useEffect(() => {
    let cancelled = false;
    api.detail(id).then(
      (d) => {
        if (!cancelled) {
          setDetail(d);
          setError(null);
        }
      },
      (e: unknown) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => {
      cancelled = true;
    };
    // Re-fetch whenever the torrent's summary changes; the server pushes those live.
  }, [id, revision, nudge]);
  useEffect(() => {
    if (everyMs === null) return;
    const again = () => setNudge((n) => n + 1);
    again();
    const timer = setInterval(again, everyMs);
    return () => clearInterval(timer);
  }, [everyMs]);
  /** Re-fetch now and again shortly, since file moves finish in the background. */
  const refetch = () => {
    setNudge((n) => n + 1);
    setTimeout(() => setNudge((n) => n + 1), 600);
  };
  return { detail, error, refetch };
}

function Row({ label, value }: { label: string; value: React.ReactNode }) {
  return (
    <>
      <dt>{label}</dt>
      <dd>{value}</dd>
    </>
  );
}

/**
 * Above every tab while the client a torrent came from still has it: it was imported, but stays
 * paused here so the two clients don't both run it. Starting it here pauses it there first.
 */
function WaitingBanner({ summary, origin, readOnly }: { summary: TorrentSummary; origin: ImportOrigin; readOnly: boolean }) {
  const { name: client, closeFirst } = clientInfo(origin.client);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  async function moveOver() {
    setBusy(true);
    setError(null);
    try {
      // Resuming an imported torrent pauses it there first, and refuses if it can't.
      await api.resume(summary.id);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="banner-elsewhere" role="status">
      <p>
        <Trans><strong>Still in {client}.</strong> Imported from <code>{ph({ configDir: origin.configDir })}</code>; {client} keeps running it, so it stays paused here.</Trans>{" "}
        {closeFirst ? tr`It can start here once ${client} is closed.` : tr`Starting it here pauses it in ${client} first.`}
      </p>
      {!readOnly && (
        <button type="button" disabled={busy} onClick={() => void moveOver()}>
          {closeFirst
            ? busy
              ? tr`Starting…`
              : tr`${client} is closed: start here`
            : busy
              ? tr`Pausing in ${client}…`
              : tr`Pause in ${client}, start here`}
        </button>
      )}
      {error && <p className="error-text">{error}</p>}
    </div>
  );
}

/** A local time with UTC beside it in smaller text. */
function When({ ms }: { ms: number }) {
  return (
    <>
      {formatDateTime(ms)} <small className="muted">{formatUtc(ms)}</small>
    </>
  );
}

function copy(text: string, what?: string) {
  void copyText(text, what);
}

/** What the location column says about a file that isn't simply in the save directory. */
function location(f: TorrentFile): React.ReactNode {
  if (f.movedTo !== null) {
    return <span className="chip"><Trans>Moved</Trans></span>;
  }
  if (f.placement === "held") {
    return <span className="chip chip-held"><Trans>Held</Trans></span>;
  }
  if (f.placement === "parts") {
    return <span className="chip"><Trans>Not in folder</Trans></span>;
  }
  return null;
}

/** Where a completed file was moved; it seeds from there. */
function MovedTo({ path }: { path: string }) {
  const { dir, name } = splitMovedPath(path);
  return (
    <div className="file-note muted">
      <Trans>Moved to <code>{path}</code>, seeding from there</Trans>
      <PathActions savePath={dir} file={name} />
      <WebLink savePath={dir} path={name}>
        <Trans>Download</Trans>
      </WebLink>
    </div>
  );
}

/** Names the torrent that took over this one's files. */
function SupersededBy({ id, update }: { id: string; update: boolean }) {
  const [name, setName] = useState<string | null>(null);
  useEffect(() => {
    api.detail(id).then(
      (d) => setName(d.summary.name),
      () => setName(null),
    );
  }, [id]);
  if (update) {
    return (
      <span>
        <Trans>Dropped by its tracker and replaced by <strong>{ph({ name: name ?? id })}</strong>.</Trans>
      </span>
    );
  }
  return (
    <span>
      <Trans>All of its files are in <strong>{ph({ name: name ?? id })}</strong>. It keeps seeding until its tracker drops it.</Trans>
    </span>
  );
}

function LabelEditor({ id, label, readOnly }: { id: string; label: string | null; readOnly: boolean }) {
  const [value, setValue] = useState(label ?? "");
  useEffect(() => setValue(label ?? ""), [label]);
  const dirty = value.trim() !== (label ?? "");
  if (readOnly) return label ?? <span className="muted"><Trans>none</Trans></span>;
  return (
    <form
      className="inline-edit"
      onSubmit={(e) => {
        e.preventDefault();
        void api.setLabel(id, value.trim() || null);
      }}
    >
      <input aria-label={tr`Label`} value={value} placeholder={tr`none`} onChange={(e) => setValue(e.target.value)} />
      {dirty && <button type="submit"><Trans>Save</Trans></button>}
    </form>
  );
}

/** A torrent's tags; each change is saved as it is made. */
function TagsEditor({ id, tags, readOnly }: { id: string; tags: readonly string[]; readOnly: boolean }) {
  if (readOnly) return tags.length > 0 ? <TagList tags={tags} /> : <span className="muted"><Trans>none</Trans></span>;
  const edit = (change: TagEdit) => {
    api.editTags([id], change).then(
      (report) => {
        const problem = report.failed[0]?.message;
        if (problem) showToast(tr`Couldn't change the tags: ${problem}`, "err");
      },
      (e: unknown) => showToast(tr`Couldn't change the tags: ${{ problem: e instanceof Error ? e.message : String(e) }}`, "err"),
    );
  };
  return (
    <span className="inline-edit">
      <TagField tags={tags} onAdd={(add) => edit({ add })} onRemove={(tag) => edit({ remove: [tag] })} />
    </span>
  );
}

function describeLimits(l: TorrentLimits): string {
  const parts = [];
  if (l.downloadRate > 0) parts.push(`↓ ${formatRate(l.downloadRate)}`);
  if (l.uploadRate > 0) parts.push(`↑ ${formatRate(l.uploadRate)}`);
  if (l.maxConnections != null) parts.push(plural({ peers: l.maxConnections }, { one: "# peer", other: "# peers" }));
  if (l.uploadSlots != null) parts.push(plural({ slots: l.uploadSlots }, { one: "# upload slot", other: "# upload slots" }));
  return parts.length > 0 ? parts.join(", ") : tr`None of its own`;
}

function LimitsEditor({ id, limits, refetch, readOnly }: { id: string; limits: TorrentLimits; refetch: () => void; readOnly: boolean }) {
  const [editing, setEditing] = useState(false);
  const [down, setDown] = useState(toKiB(limits.downloadRate));
  const [up, setUp] = useState(toKiB(limits.uploadRate));
  const [peers, setPeers] = useState(limits.maxConnections == null ? "" : String(limits.maxConnections));
  const [slots, setSlots] = useState(limits.uploadSlots == null ? "" : String(limits.uploadSlots));
  if (!editing) {
    return (
      <span className="inline-edit">
        {describeLimits(limits)}
        {!readOnly && (
          <button type="button" className="link" onClick={() => setEditing(true)}>
            <Trans>Change</Trans>
          </button>
        )}
      </span>
    );
  }
  return (
    <form
      className="inline-edit"
      onSubmit={(e) => {
        e.preventDefault();
        const count = (v: string) => (v.trim() === "" ? null : Math.max(1, Math.floor(Number(v) || 1)));
        void api.setLimits(id, { downloadRate: fromKiB(down), uploadRate: fromKiB(up), maxConnections: count(peers), uploadSlots: count(slots) }).then(refetch);
        setEditing(false);
      }}
    >
      <label>
        ↓ <input type="number" min={0} aria-label={tr`Download limit in KiB/s`} value={down || ""} placeholder="KiB/s" onChange={(e) => setDown(Number(e.target.value) || 0)} />
      </label>
      <label>
        ↑ <input type="number" min={0} aria-label={tr`Upload limit in KiB/s`} value={up || ""} placeholder="KiB/s" onChange={(e) => setUp(Number(e.target.value) || 0)} />
      </label>
      <label>
        <Trans>Peers</Trans> <input type="number" min={1} aria-label={tr`Most peers`} value={peers} placeholder={tr`default`} onChange={(e) => setPeers(e.target.value)} />
      </label>
      <label>
        <Trans>Upload slots</Trans>{" "}
        <input type="number" min={1} aria-label={tr`Peers uploaded to at once`} value={slots} placeholder={tr`default`} onChange={(e) => setSlots(e.target.value)} />
      </label>
      <button type="submit"><Trans>Save</Trans></button>
      <button type="button" onClick={() => setEditing(false)}>
        <Trans>Cancel</Trans>
      </button>
      <span className="muted"><Trans>Rates in KiB/s; empty means no limit of its own.</Trans></span>
    </form>
  );
}

function SeedLimitsEditor({ id, detail, refetch, readOnly }: { id: string; detail: TorrentDetail; refetch: () => void; readOnly: boolean }) {
  const [editing, setEditing] = useState(false);
  const [own, setOwn] = useState(detail.seedLimits !== null);
  const [limits, setLimits] = useState(detail.seedLimits ?? detail.effectiveSeedLimits);
  if (!editing) {
    return (
      <span className="inline-edit">
        <span>
          {describeSeedLimits(detail.effectiveSeedLimits)}
          <span className="muted"> ({detail.seedLimits ? tr`its own` : tr`from its group or the settings`})</span>
          {detail.seedLimitReached && <span className="muted"> · <Trans>Reached; it seeds on until these change</Trans></span>}
        </span>
        {!readOnly && (
          <button
            type="button"
            className="link"
            onClick={() => {
              setOwn(detail.seedLimits !== null);
              setLimits(detail.seedLimits ?? detail.effectiveSeedLimits);
              setEditing(true);
            }}
          >
            <Trans>Change</Trans>
          </button>
        )}
      </span>
    );
  }
  return (
    <form
      className="seed-limits-form"
      onSubmit={(e) => {
        e.preventDefault();
        void api.setSeedLimits(id, own ? limits : null).then(refetch);
        setEditing(false);
      }}
    >
      <label className="check">
        <input type="checkbox" checked={own} onChange={(e) => setOwn(e.target.checked)} />
        <Trans>Its own limits (otherwise its group&apos;s, or the settings&apos;)</Trans>
      </label>
      {own && <SeedLimitsFields idPrefix={`torrent-seed`} value={limits} onChange={setLimits} />}
      <span className="inline-edit">
        <button type="submit"><Trans>Save</Trans></button>
        <button type="button" onClick={() => setEditing(false)}>
          <Trans>Cancel</Trans>
        </button>
      </span>
    </form>
  );
}

/** "(its own)" or "(from its group or the settings)", after a setting a torrent may override. */
function whose(own: boolean) {
  return <span className="muted"> ({own ? tr`its own` : tr`from its group or the settings`})</span>;
}

/** The torrent's file order: its own, or its group's or the settings'. Saved on change. */
function FileOrderEditor({ id, detail, refetch, readOnly }: { id: string; detail: TorrentDetail; refetch: () => void; readOnly: boolean }) {
  const [error, setError] = useState<string | null>(null);
  const own = detail.fileOrder;
  const tip = (
    <Tip label={tr`About download order`}>
      <Trans>
        Which files are downloaded first. A preference, not a rule: peers that don&apos;t have the earlier files still send later ones, and a file&apos;s
        priority comes first. To watch a file while it downloads, tick <strong>Download in order</strong> on it under Files.
      </Trans>
    </Tip>
  );
  if (readOnly) {
    return (
      <span>
        {describeFileOrder(detail.effectiveFileOrder)}
        {whose(own !== null)}
        {tip}
      </span>
    );
  }
  const set = async (order: FileOrder | null) => {
    setError(null);
    try {
      await api.setFileOrder(id, order);
      refetch();
    } catch (e) {
      setError(describeError(e));
    }
  };
  return (
    <span className="inline-edit">
      <select
        aria-label={tr`Download order`}
        value={own?.by ?? "inherit"}
        onChange={(e) => void set(e.target.value === "inherit" ? null : fileOrderOf(e.target.value as FileOrderBy, own))}
      >
        <option value="inherit">
          {own === null ? (
            <Trans>Like its group or the settings ({ph({ order: describeFileOrder(detail.effectiveFileOrder) })})</Trans>
          ) : (
            <Trans>Like its group or the settings</Trans>
          )}
        </option>
        {FILE_ORDERS.map(([by, words]) => (
          <option key={by} value={by}>
            {words}
          </option>
        ))}
        {own?.by === "manual" && <option value="manual">{describeFileOrder(own)}</option>}
      </select>
      {tip}
      {error && <span className="error-text">{error}</span>}
    </span>
  );
}

/** A switch saved on change: first and last pieces first, or super-seeding. */
function PieceSwitch({
  on,
  label,
  save,
  refetch,
  readOnly,
  children,
}: {
  on: boolean;
  label: string;
  save: (on: boolean) => Promise<void>;
  refetch: () => void;
  readOnly: boolean;
  children: React.ReactNode;
}) {
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <span className="inline-edit">
      <label className="check">
        <input
          type="checkbox"
          checked={on}
          disabled={readOnly || busy}
          onChange={async (e) => {
            setError(null);
            setBusy(true);
            try {
              await save(e.target.checked);
              refetch();
            } catch (err) {
              setError(describeError(err));
            } finally {
              setBusy(false);
            }
          }}
        />
        {label}
      </label>
      <Tip label={tr`About “${label}”`}>{children}</Tip>
      {error && <span className="error-text">{error}</span>}
    </span>
  );
}

type MoveMode = "inherit" | "off" | "own";

/** Moving the torrent's completed files: like its group or the settings, never, or its own way. */
function MoveCompletedEditor({ id, detail, refetch, readOnly }: { id: string; detail: TorrentDetail; refetch: () => void; readOnly: boolean }) {
  const [editing, setEditing] = useState(false);
  const [mode, setMode] = useState<MoveMode>("inherit");
  const [value, setValue] = useState<MoveCompleted>(NO_MOVE);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (!editing) {
    return (
      <span className="inline-edit">
        <span>
          {describeMove(detail.effectiveMoveCompleted)}
          {whose(detail.moveCompleted !== null)}
        </span>
        {!readOnly && (
          <button
            type="button"
            className="link"
            onClick={() => {
              const own = detail.moveCompleted;
              setMode(own === null ? "inherit" : own.enabled ? "own" : "off");
              setValue({ ...(own ?? detail.effectiveMoveCompleted), enabled: true });
              setError(null);
              setEditing(true);
            }}
          >
            <Trans>Change</Trans>
          </button>
        )}
      </span>
    );
  }
  const problems = mode === "own" ? moveProblems(value) : [];
  const save = async () => {
    // "Leave in place" keeps what was typed for next time, unless the daemon would refuse it.
    const settings =
      mode === "inherit" ? null
      : mode === "off" ? (moveProblems(value).length === 0 ? { ...trimMove(value), enabled: false } : NO_MOVE)
      : trimMove(value);
    setBusy(true);
    setError(null);
    try {
      await api.setMoveCompleted(id, settings);
      setEditing(false);
      refetch();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <form
      className="move-editor"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <select aria-label={tr`Moving completed files`} value={mode} onChange={(e) => setMode(e.target.value as MoveMode)}>
        <option value="inherit"><Trans>Like its group or the settings</Trans></option>
        <option value="off"><Trans>Leave its files where they are</Trans></option>
        <option value="own"><Trans>Its own setting</Trans></option>
      </select>
      {mode === "own" && (
        <MoveCompletedFields
          idPrefix="torrent-move"
          value={value}
          onChange={setValue}
          note={tr`For one torrent, destinations must be inside one of the space's storage roots.`}
        />
      )}
      <span className="inline-edit">
        <button type="submit" disabled={busy || problems.length > 0}>
          <Trans>Save</Trans>
        </button>
        <button type="button" onClick={() => setEditing(false)}>
          <Trans>Cancel</Trans>
        </button>
      </span>
      {error && <p className="error-text">{error}</p>}
    </form>
  );
}

function PeersTab({ detail, readOnly, refetch }: { detail: TorrentDetail; readOnly: boolean; refetch: () => void }) {
  const [peerMenu, setPeerMenu] = useState<{ anchor: Point; peer: PeerInfo } | null>(null);
  const [banning, setBanning] = useState<string | null>(null);

  if (detail.peers.length === 0) {
    return <p className="muted"><Trans>No peers connected.</Trans></p>;
  }

  const totalDown = detail.peers.reduce((acc, p) => acc + p.downloadRate, 0);
  const totalUp = detail.peers.reduce((acc, p) => acc + p.uploadRate, 0);
  const seedCount = detail.peers.filter((p) => p.progress >= 1).length;

  async function banPeer(peer: PeerInfo) {
    const ip = peerIpFromAddress(peer.address);
    setBanning(peer.address);
    try {
      await api.ban(ip);
      showToast(tr`Banned ${ip}`, "ok");
      refetch();
    } catch (e) {
      showToast(tr`Couldn't ban ${ip}: ${{ error: describeError(e) ?? "" }}`, "err");
    } finally {
      setBanning(null);
    }
  }

  function peerMenuEntries(peer: PeerInfo): ContextMenuEntry[] {
    const ip = peerIpFromAddress(peer.address);
    const entries: ContextMenuEntry[] = [
      {
        kind: "action",
        id: "copy-address",
        label: tr`Copy address`,
        icon: <IconCopy size={14} />,
        onSelect: () => copy(peer.address, tr`peer address`),
      },
    ];
    if (ip !== peer.address) {
      entries.push({
        kind: "action",
        id: "copy-ip",
        label: tr`Copy IP (${ip})`,
        icon: <IconCopy size={14} />,
        onSelect: () => copy(ip, tr`peer IP`),
      });
    }
    if (!readOnly) {
      entries.push(
        { kind: "separator" },
        {
          kind: "action",
          id: "ban-peer",
          label: tr`Ban ${ip}`,
          icon: <IconBan size={14} />,
          danger: true,
          onSelect: () => void banPeer(peer),
        },
      );
    }
    return entries;
  }

  return (
    <>
      <div className="peers-summary">
        <span>
          {tr`${{ peers: detail.peers.length }} connected (${plural(seedCount, { one: "# seed", other: "# seeds" })})`}
        </span>
        {totalDown > 0 && <span>↓ {formatRate(totalDown)}</span>}
        {totalUp > 0 && <span>↑ {formatRate(totalUp)}</span>}
        <span className="muted"><Trans>Right-click a peer for actions</Trans></span>
      </div>
      <table className="files">
        <thead>
          <tr>
            <th><Trans>Address</Trans></th>
            <th><Trans>Client</Trans></th>
            <th><Trans>Progress</Trans></th>
            <th className="end"><Trans>Down</Trans></th>
            <th className="end"><Trans>Up</Trans></th>
            <th><Trans>Flags</Trans></th>
          </tr>
        </thead>
        <tbody>
          {detail.peers.map((p) => (
            <tr
              key={p.address}
              onContextMenu={(e) => {
                if (e.shiftKey) return;
                e.preventDefault();
                e.stopPropagation();
                setPeerMenu({ anchor: { x: e.clientX, y: e.clientY }, peer: p });
              }}
            >
              <td className="cell-path">
                <code>{p.address}</code>
                {!readOnly && (
                  <button
                    type="button"
                    className="peer-ban-btn"
                    disabled={banning === p.address}
                    title={tr`Ban ${{ address: peerIpFromAddress(p.address) }}`}
                    onClick={() => void banPeer(p)}
                  >
                    <Trans>Ban</Trans>
                  </button>
                )}
              </td>
              <td>{p.client || <span className="muted"><Trans>unknown</Trans></span>}</td>
              <td>{formatPercent(p.progress)}</td>
              <td className="end">{formatRate(p.downloadRate)}</td>
              <td className="end">{formatRate(p.uploadRate)}</td>
              <td>
                <code>{p.flags}</code>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      <p className="hint muted">
        <Trans>
          Flags: O we connected to it, C we choke it, I we want its pieces, c it chokes us, i it wants ours, P on parole (suspected of bad data, given whole
          pieces only), U over uTP, E encrypted.
        </Trans>
      </p>
      {peerMenu && (
        <ContextMenu
          anchor={peerMenu.anchor}
          ariaLabel={tr`Actions for peer ${{ address: peerMenu.peer.address }}`}
          header={{
            title: peerMenu.peer.address,
            subtitle: [peerMenu.peer.client || tr`Unknown client`, formatPercent(peerMenu.peer.progress)].join(" · "),
          }}
          entries={peerMenuEntries(peerMenu.peer)}
          onClose={() => setPeerMenu(null)}
        />
      )}
    </>
  );
}

/** This space's tracker list for the torrent: tiers of announce URLs, edited as a whole. */
function TrackersEditor({ id, tiers, onDone }: { id: string; tiers: string[][]; onDone: (saved: boolean) => void }) {
  const [drafts, setDrafts] = useState<TierDraft[]>(() => (tiers.length > 0 ? toDrafts(tiers) : [newTier()]));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const result = fromDrafts(drafts);
  const problem = tiersProblem(result);
  const set = (key: number, text: string) => setDrafts((ds) => ds.map((d) => (d.key === key ? { ...d, text } : d)));

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.setTrackers(id, result);
      onDone(true);
    } catch (e) {
      setError(describeError(e));
      setBusy(false);
    }
  };

  return (
    <form
      className="tracker-editor"
      aria-label={tr`Edit trackers`}
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <p className="muted">
        <Trans>
          One announce URL per line. Each tier is tried in turn, and within a tier one tracker at a time until one answers. Only this space&apos;s copy of the
          torrent changes; a tracker another space&apos;s copy also lists is announced to once, by the copy added first.
        </Trans>
      </p>
      <ol className="tracker-tiers">
        {drafts.map((d, i) => (
          <li key={d.key} className="tracker-tier">
            <div className="tracker-tier-head">
              <strong><Trans>Tier {ph({ number: i + 1 })}</Trans></strong>
              <span className="tracker-tier-actions">
                <button type="button" aria-label={tr`Move tier ${{ number: i + 1 }} up`} disabled={i === 0} onClick={() => setDrafts((ds) => moveTier(ds, i, -1))}>
                  ↑
                </button>
                <button
                  type="button"
                  aria-label={tr`Move tier ${{ number: i + 1 }} down`}
                  disabled={i === drafts.length - 1}
                  onClick={() => setDrafts((ds) => moveTier(ds, i, 1))}
                >
                  ↓
                </button>
                <button type="button" aria-label={tr`Remove tier ${{ number: i + 1 }}`} onClick={() => setDrafts((ds) => ds.filter((x) => x.key !== d.key))}>
                  <Trans>Remove</Trans>
                </button>
              </span>
            </div>
            <textarea
              aria-label={tr`Tier ${{ number: i + 1 }} trackers`}
              rows={Math.max(2, d.text.split("\n").length)}
              spellCheck={false}
              autoCapitalize="off"
              autoCorrect="off"
              placeholder="udp://tracker.example:6969/announce"
              value={d.text}
              onChange={(e) => set(d.key, e.target.value)}
            />
          </li>
        ))}
      </ol>
      <div className="tracker-editor-buttons">
        <button type="button" onClick={() => setDrafts((ds) => [...ds, newTier()])}>
          <Trans>Add tier</Trans>
        </button>
        <span className="spacer" />
        <button type="button" onClick={() => onDone(false)} disabled={busy}>
          <Trans>Cancel</Trans>
        </button>
        <button type="submit" className="primary" disabled={busy || problem !== null || sameTiers(result, tiers)}>
          <Trans>Save</Trans>
        </button>
      </div>
      {result.length === 0 && <p className="muted"><Trans>With no trackers, peers come only from the DHT, peer exchange and the local network.</Trans></p>}
      {problem && <p className="error-text">{problem}</p>}
      {error && <p className="error-text">{error}</p>}
    </form>
  );
}

export function TrackersTab({ detail, id, mayEdit, refetch }: { detail: TorrentDetail; id: string; mayEdit: boolean; refetch: () => void }) {
  const [editing, setEditing] = useState(false);
  const [trackerMenu, setTrackerMenu] = useState<{ anchor: Point; tracker: TrackerInfo } | null>(null);
  if (editing) {
    return (
      <TrackersEditor
        id={id}
        tiers={detail.trackers}
        onDone={(saved) => {
          setEditing(false);
          if (saved) refetch();
        }}
      />
    );
  }

  async function announceNow() {
    try {
      const report = await api.announce([id]);
      const said = announceMessage(report, formatTime);
      if (said) showToast(said.text, "info", said.waits ? WAITS_MS : undefined);
      const failed = report.failed[0];
      if (failed) showToast(tr`Couldn't announce: ${{ message: failed.message }}`, "err");
      refetch();
    } catch (e) {
      showToast(tr`Couldn't announce: ${{ error: describeError(e) ?? "" }}`, "err");
    }
  }

  const editButton = mayEdit && (
    <button type="button" className="trackers-edit-btn" onClick={() => setEditing(true)}>
      <IconEdit size={13} /> <Trans>Edit trackers</Trans>
    </button>
  );

  if (detail.trackerStatus.length === 0) {
    return (
      <div className="trackers-empty">
        <p className="muted">
          {detail.summary.private
            ? tr`No trackers configured.`
            : tr`No trackers. Peers come from the DHT, peer exchange, and the local network.`}
        </p>
        {editButton}
      </div>
    );
  }

  const stats = summarizeTrackers(detail.trackerStatus);
  const menuParsed = trackerMenu ? parseTrackerUrl(trackerMenu.tracker.url) : null;

  return (
    <>
      <div className="trackers-bar">
        <div className="trackers-summary">
          <span>
            {plural({ total: stats.total }, { one: "# tracker", other: "# trackers" })}
            {stats.tiers > 1 && ` · ${tr`${{ tiers: stats.tiers }} tiers`}`}
          </span>
          {stats.working > 0 && <span className="trackers-stat-ok"><Trans>{ph({ working: stats.working })} working</Trans></span>}
          {stats.errors > 0 && (
            <span className="trackers-stat-err">
              {plural({ errors: stats.errors }, { one: "# error", other: "# errors" })}
            </span>
          )}
          {detail.summary.private && (
            <span className="chip" title={tr`Private torrent: announces only to its trackers`}>
              <Trans>Private</Trans>
            </span>
          )}
        </div>
        <div className="trackers-actions">
          {mayEdit && detail.summary.state !== "paused" && (
            <button type="button" className="trackers-edit-btn" onClick={() => void announceNow()}>
              <IconTracker size={13} /> <Trans>Announce now</Trans>
            </button>
          )}
          {editButton}
        </div>
      </div>

      <div className="trackers-table-wrap">
        <table className="trackers-table">
          <colgroup>
            <col className="col-tier" />
            <col className="col-tracker" />
            <col className="col-status" />
            <col className="col-swarm" />
          </colgroup>
          <thead>
            <tr>
              <th className="tracker-cell-tier"><Trans>Tier</Trans></th>
              <th><Trans>Tracker</Trans></th>
              <th><Trans>Status</Trans></th>
              <th className="end"><Trans>Swarm</Trans></th>
            </tr>
          </thead>
          <tbody>
            {detail.trackerStatus.map((t) => {
              const parsed = parseTrackerUrl(t.url);
              const state = trackerState(t);
              return (
                <tr
                  key={`${t.tier}-${t.url}`}
                  className={`tracker-row tracker-row-${state}`}
                  onContextMenu={(e) => {
                    if (e.shiftKey) return;
                    e.preventDefault();
                    e.stopPropagation();
                    setTrackerMenu({ anchor: { x: e.clientX, y: e.clientY }, tracker: t });
                  }}
                >
                  <td className="tracker-cell-tier">
                    <span className="tier-pill">{t.tier + 1}</span>
                  </td>
                  <td className="tracker-cell-url">
                    <div className="tracker-head">
                      <span className="tracker-host" title={parsed.authority}>
                        {parsed.host}
                      </span>
                      {parsed.port && <span className="tracker-port">:{parsed.port}</span>}
                      {parsed.scheme && <span className="tracker-scheme">{parsed.scheme}</span>}
                      <button
                        type="button"
                        className="tracker-copy-btn"
                        title={tr`Copy announce URL`}
                        aria-label={tr`Copy announce URL for ${{ host: parsed.host }}`}
                        onClick={() => copy(t.url, tr`tracker URL`)}
                      >
                        <IconCopy size={12} /> <Trans>Copy</Trans>
                      </button>
                    </div>
                    <div className="tracker-raw-url" title={t.url}>
                      <code>{t.url}</code>
                    </div>
                  </td>
                  <td className="tracker-cell-status">
                    <div className="tracker-status-line">
                      <span className={`tracker-badge tracker-badge-${state}`}>
                        <span className="tracker-dot" aria-hidden="true" />
                        {state === "working" ? tr`Working` : state === "error" ? tr`Error` : tr`Pending`}
                      </span>
                      {t.error ? (
                        <span className="tracker-error-msg">{t.error}</span>
                      ) : state === "pending" ? (
                        <span className="muted"><Trans>Not announced yet</Trans></span>
                      ) : null}
                    </div>
                    {t.warning && <div className="tracker-warning-msg">{t.warning}</div>}
                    {t.nextAnnounceAt != null && (
                      <div className="muted">
                        <Trans>Next announce {ph({ nextAnnounceAt: formatTime(t.nextAnnounceAt) })} <small>{ph({ utc: formatUtc(t.nextAnnounceAt) })}</small></Trans>
                      </div>
                    )}
                    {(t.notes ?? []).map((n) => (
                      <div key={n.kind} className="muted">
                        {plural({ bytes: n.bytes }, { one: "Ignored # extra byte after its reply.", other: "Ignored # extra bytes after its reply." })}{" "}
                        <a href={TRACKER_TRAILING_DATA_URL} target="_blank" rel="noreferrer noopener">
                          <Trans>Details</Trans>
                        </a>
                      </div>
                    ))}
                  </td>
                  <td className="tracker-cell-swarm end">
                    {t.seeders != null ? (
                      <div className="tracker-swarm">
                        <div>
                          <strong>{t.seeders}</strong> {plural({ seeders: t.seeders }, { one: "seed", other: "seeds" })}
                          <span className="tracker-swarm-sep muted"> · </span>
                          <strong>{t.leechers ?? 0}</strong> {plural({ leechers: t.leechers ?? 0 }, { one: "leecher", other: "leechers" })}
                        </div>
                        {t.peers != null && (
                          <div className="tracker-swarm-peers muted">
                            {plural({ peers: t.peers }, { one: "# peer returned", other: "# peers returned" })}
                          </div>
                        )}
                      </div>
                    ) : t.peers != null ? (
                      <div className="tracker-swarm">
                        <strong>{t.peers}</strong> {plural({ peers: t.peers }, { one: "peer", other: "peers" })}
                      </div>
                    ) : (
                      <span className="muted">—</span>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>

      {trackerMenu && (
        <ContextMenu
          anchor={trackerMenu.anchor}
          ariaLabel={tr`Tracker actions`}
          header={{ title: menuParsed?.authority || trackerMenu.tracker.url, subtitle: tr`Tier ${{ number: trackerMenu.tracker.tier + 1 }}` }}
          entries={[
            {
              kind: "action",
              id: "copy-tracker-url",
              label: tr`Copy announce URL`,
              icon: <IconCopy size={14} />,
              onSelect: () => copy(trackerMenu.tracker.url, tr`tracker URL`),
            },
            ...(menuParsed && menuParsed.host && menuParsed.host !== trackerMenu.tracker.url
              ? [
                  {
                    kind: "action" as const,
                    id: "copy-tracker-host",
                    label: tr`Copy host (${{ host: menuParsed.host }})`,
                    icon: <IconCopy size={14} />,
                    onSelect: () => copy(menuParsed.host, tr`tracker host`),
                  },
                ]
              : []),
            ...(mayEdit
              ? [
                  { kind: "separator" as const },
                  {
                    kind: "action" as const,
                    id: "edit-trackers",
                    label: tr`Edit trackers…`,
                    icon: <IconEdit size={14} />,
                    onSelect: () => setEditing(true),
                  },
                ]
              : []),
          ]}
          onClose={() => setTrackerMenu(null)}
        />
      )}
    </>
  );
}

function FilesTab({ summary, detail, refetch, readOnly }: { summary: TorrentSummary; detail: TorrentDetail; refetch: () => void; readOnly: boolean }) {
  const held = detail.files.filter((f) => f.placement === "held");
  const heldBytes = held.reduce((n, f) => n + f.length, 0);
  const anyNotInFolder = detail.files.some((f) => f.placement !== "save");
  const [error, setError] = useState<string | null>(null);
  const [fileFilter, setFileFilter] = useState("");
  const [fileMenu, setFileMenu] = useState<{ anchor: Point; file: TorrentFile } | null>(null);
  /** The file whose row shows the editor, and what it renames: the file's path, or a folder's above it. */
  const [renaming, setRenaming] = useState<{ index: number; path: string } | null>(null);
  const pathAvailable = usePathAvailable(summary.savePath);
  const roots = useStorageRoots();

  const needle = fileFilter.trim();
  const fileQuery = useMemo(() => parseSearchQuery(fileFilter), [fileFilter]);
  const visibleFiles = useMemo(
    () => (fileQuery.include.length === 0 && fileQuery.exclude.length === 0 ? detail.files : detail.files.filter((f) => matchesSearch([f.path], fileQuery))),
    [detail.files, fileQuery],
  );

  const setPolicy = (policy: UnwantedPolicy) => {
    void api.setUnwantedPolicy(summary.id, policy).then(refetch);
  };
  const setSequential = async (f: TorrentFile, sequential: boolean) => {
    setError(null);
    try {
      // From the start: a player reading the file on disk asks for its own bytes.
      await api.setSequential(summary.id, [{ index: f.index, sequential, from: 0 }]);
      refetch();
    } catch (e) {
      setError(describeError(e));
    }
  };
  const setBulkPriority = async (targets: readonly TorrentFile[], priority: number, label: string) => {
    if (targets.length === 0) return;
    setError(null);
    try {
      await api.setFilePriorities(
        summary.id,
        targets.map((f) => ({ index: f.index, priority })),
      );
      refetch();
      showToast(tr`Set ${plural({ files: targets.length }, { one: "# file", other: "# files" })} to ${label}`, "ok");
    } catch (e) {
      setError(describeError(e));
    }
  };

  function fileMenuEntries(f: TorrentFile): ContextMenuEntry[] {
    const entries: ContextMenuEntry[] = [];
    const currentPrio = nearestPriority(f.priority);
    if (!readOnly) {
      entries.push({
        kind: "submenu",
        id: "priority",
        label: tr`Priority`,
        items: PRIORITIES.map(([p, name]) => ({
          kind: "action",
          id: `prio-${p}`,
          label: name,
          checked: currentPrio === p,
          onSelect: () => {
            void api.setFilePriorities(summary.id, [{ index: f.index, priority: p }]).then(refetch);
          },
        })),
      });
      if (f.priority > 0 && (f.progress < 1 || f.sequential)) {
        entries.push({
          kind: "action",
          id: "sequential",
          label: tr`Download in order`,
          checked: f.sequential,
          onSelect: () => void setSequential(f, !f.sequential),
        });
      }
      entries.push({
        kind: "action",
        id: "rename",
        label: tr`Rename…`,
        icon: <IconEdit size={14} />,
        onSelect: () => setRenaming({ index: f.index, path: f.path }),
      });
      entries.push({
        kind: "submenu",
        id: "rename-folder",
        label: tr`Rename folder`,
        icon: <IconFolder size={14} />,
        items: foldersAbove(f.path).map((path) => ({
          kind: "action",
          id: `rename-${path}`,
          label: path,
          onSelect: () => setRenaming({ index: f.index, path }),
        })),
      });
      entries.push({ kind: "separator" });
    }
    const { dir: localDir, name: localFile } = placeOf(f, summary.savePath);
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
    const downloadUrl = f.movedTo !== null || (f.placement === "save" && f.progress >= 1) ? webUrl(roots, localDir, localFile, false) : null;
    if (downloadUrl) {
      entries.push({
        kind: "action",
        id: "file-download",
        label: tr`Download`,
        icon: <IconDownload size={14} />,
        onSelect: () => openWebUrl(downloadUrl),
      });
    }
    entries.push(
      { kind: "separator" },
      {
        kind: "action",
        id: "copy-file-path",
        label: tr`Copy file path`,
        icon: <IconCopy size={14} />,
        onSelect: () => copy(f.movedTo ?? f.unfinishedPath ?? f.path, tr`file path`),
      },
    );
    return entries;
  }

  return (
    <>
      <div className="files-bar">
        {readOnly ? (
          <span className="inline-field">
            <span><Trans>Deselected files with data:</Trans></span> {detail.unwantedPolicy === "hold" ? tr`moved to the held area` : tr`deleted`}
          </span>
        ) : (
          <label className="inline-field">
            <span><Trans>Deselected files with data:</Trans></span>
            <select aria-label={tr`What happens to deselected files`} value={detail.unwantedPolicy} onChange={(e) => setPolicy(e.target.value as UnwantedPolicy)}>
              <option value="hold"><Trans>Move to the held area</Trans></option>
              <option value="delete"><Trans>Delete</Trans></option>
            </select>
          </label>
        )}
        {!readOnly && held.length > 0 && (
          <button type="button" onClick={() => void api.releaseHeld(summary.id).then(refetch)}>
            <Trans>Delete held files ({ph({ heldCount: held.length })}, {ph({ heldBytes: formatBytes(heldBytes) })})</Trans>
          </button>
        )}
      </div>
      {(detail.files.length > 5 || (!readOnly && detail.files.length > 1)) && (
        <div className="files-controls">
          {detail.files.length > 5 && (
            <input
              type="search"
              className="files-filter"
              placeholder={tr`Filter ${{ count: detail.files.length }} files…`}
              title={tr`Filter by path. Prefix a term with - to exclude (e.g. -sample).`}
              aria-label={tr`Filter files`}
              value={fileFilter}
              onChange={(e) => setFileFilter(e.target.value)}
            />
          )}
          {!readOnly && detail.files.length > 1 && (
            <span className="files-bulk">
              <button
                type="button"
                disabled={visibleFiles.length === 0}
                onClick={() => void setBulkPriority(visibleFiles, 4, "Normal")}
              >
                {needle ? tr`Select matching (${{ count: visibleFiles.length }})` : tr`All normal`}
              </button>
              <button
                type="button"
                disabled={visibleFiles.length === 0}
                onClick={() => void setBulkPriority(visibleFiles, 7, "High")}
              >
                {needle ? tr`High priority` : tr`All high`}
              </button>
              <button
                type="button"
                disabled={visibleFiles.length === 0}
                onClick={() => void setBulkPriority(visibleFiles, 0, "Skip")}
              >
                {needle ? tr`Skip matching (${{ count: visibleFiles.length }})` : tr`Skip all`}
              </button>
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
      <table className="files">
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
            <th className="end"><Trans>Size</Trans></th>
            <th><Trans>Progress</Trans></th>
            <th><Trans>Location</Trans></th>
            <th><Trans>Priority</Trans></th>
          </tr>
        </thead>
        <tbody>
          {visibleFiles.map((f) => (
            <tr
              key={f.index}
              onContextMenu={(e) => {
                if (e.shiftKey) return;
                e.preventDefault();
                e.stopPropagation();
                setFileMenu({ anchor: { x: e.clientX, y: e.clientY }, file: f });
              }}
            >
              <td className="cell-path">
                {renaming?.index === f.index ? (
                  <RenameEditor
                    key={renaming.path}
                    torrentId={summary.id}
                    path={renaming.path}
                    folder={renaming.path !== f.path}
                    onDone={(path) => {
                      setRenaming(null);
                      if (path !== null) refetch();
                    }}
                  />
                ) : (
                  f.path
                )}
                {f.placement === "save" && f.movedTo === null && <PathActions savePath={placeOf(f, summary.savePath).dir} file={placeOf(f, summary.savePath).name} />}
                {/* Only whole files: a partial one would download with holes. */}
                {f.placement === "save" && f.progress >= 1 && f.movedTo === null && (
                  <WebLink savePath={placeOf(f, summary.savePath).dir} path={placeOf(f, summary.savePath).name}>
                    <Trans>Download</Trans>
                  </WebLink>
                )}
                {!readOnly && renaming?.index !== f.index && (
                  <button
                    type="button"
                    className="link file-rename"
                    aria-label={tr`Rename ${{ path: f.path }}`}
                    onClick={() => setRenaming({ index: f.index, path: f.path })}
                  >
                    <Trans>Rename</Trans>
                  </button>
                )}
                {f.originalPath && <div className="file-note muted"><Trans>Originally {ph({ path: f.originalPath })}</Trans></div>}
                {f.reused && <div className="file-reuse muted">{describeReuse(f.reused, f.length)}</div>}
                {f.movedTo !== null && <MovedTo path={f.movedTo} />}
                {f.moveError && <div className="file-note error-text"><Trans>Couldn&apos;t move it: {ph({ moveError: f.moveError })}</Trans></div>}
                {readOnly && f.sequential && <div className="file-note muted"><Trans>Downloading in order</Trans></div>}
                {/* Only while it matters: a finished file has nothing left to fetch in order. */}
                {!readOnly && f.priority > 0 && (f.progress < 1 || f.sequential) && (
                  <div>
                    <label className="file-sequential">
                      <input type="checkbox" checked={f.sequential} onChange={(e) => void setSequential(f, e.target.checked)} />
                      <Trans>Download in order</Trans>
                    </label>
                  </div>
                )}
              </td>
              <td className="end">{formatBytes(f.length)}</td>
              <td>
                <div className="file-progress">
                  <span className="file-progress-bar" aria-hidden="true">
                    <span className={`file-progress-fill ${f.progress >= 1 ? "done" : ""}`} style={{ width: `${Math.min(100, f.progress * 100)}%`, display: "block" }} />
                  </span>
                  <span>{formatPercent(f.progress)}</span>
                </div>
              </td>
              <td>{location(f)}</td>
              <td>
                {readOnly ? (
                  PRIORITIES.find(([p]) => p === nearestPriority(f.priority))?.[1]
                ) : (
                  <select
                    aria-label={tr`Priority of ${{ path: f.path }}`}
                    value={nearestPriority(f.priority)}
                    onChange={(e) => {
                      void api.setFilePriorities(summary.id, [{ index: f.index, priority: Number(e.target.value) }]).then(refetch);
                    }}
                  >
                    {PRIORITIES.map(([p, name]) => (
                      <option key={p} value={p}>{name}</option>
                    ))}
                  </select>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {visibleFiles.length === 0 && needle && <p className="muted"><Trans>No files match &ldquo;{fileFilter}&rdquo;.</Trans></p>}
      {fileMenu && (
        <ContextMenu
          anchor={fileMenu.anchor}
          ariaLabel={tr`Actions for ${{ path: fileMenu.file.path }}`}
          header={{
            title: fileMenu.file.path.split("/").pop() || fileMenu.file.path,
            subtitle: `${formatBytes(fileMenu.file.length)} · ${formatPercent(fileMenu.file.progress)}`,
          }}
          entries={fileMenuEntries(fileMenu.file)}
          onClose={() => setFileMenu(null)}
        />
      )}
    </>
  );
}

/**
 * `sheet`: on a phone, where the details cover the screen and `onClose` goes back. Otherwise
 * `onClose` and `onPopOut` add close and open-in-a-window buttons to the tab bar. `readOnly`:
 * the caller is a viewer here, so values show as text without their editors.
 */
export function DetailPane({
  summary,
  sheet = false,
  resizable = false,
  tabRequest = null,
  onClose,
  onPopOut,
  readOnly = false,
}: {
  summary: TorrentSummary;
  sheet?: boolean;
  /** Drag the top border to resize the bottom detail pane (persisted per device). */
  resizable?: boolean;
  /** Jump to a specific tab (e.g. from the torrent context menu). */
  tabRequest?: { tab: DetailTab; seq: number } | null;
  onClose?: () => void;
  onPopOut?: () => void;
  readOnly?: boolean;
}) {
  const [tab, setTab] = useState<DetailTab>(() => tabRequest?.tab ?? "general");
  const [height, setHeight] = useState<number>(loadDetailHeight);
  const [resizing, setResizing] = useState(false);
  const { detail, error, refetch } = useDetail(summary.id, summary, tab === "trackers" ? TRACKERS_MS : null);

  useEffect(() => {
    if (tabRequest) setTab(tabRequest.tab);
  }, [tabRequest]);

  function startResize(e: ReactPointerEvent<HTMLDivElement>) {
    e.preventDefault();
    const startY = e.clientY;
    const startHeight = height;
    let latest = startHeight;
    setResizing(true);

    const move = (ev: globalThis.PointerEvent) => {
      latest = clampDetailHeight(startHeight + (startY - ev.clientY), window.innerHeight);
      setHeight(latest);
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      setResizing(false);
      saveDetailHeight(latest);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  }

  const tabCounts: Partial<Record<DetailTab, number>> = {
    files: detail?.files.length,
    peers: detail ? detail.peers.length : summary.peers,
    trackers: detail ? detail.trackerStatus.length : summary.trackers?.length,
  };

  return (
    <section
      className={`detail ${sheet ? "detail-sheet" : ""} ${resizable ? "detail-resizable" : ""} ${resizing ? "detail-resizing" : ""}`}
      style={resizable ? { height } : undefined}
      aria-label={tr`Details of ${{ name: summary.name }}`}
    >
      {resizable && (
        <div
          className="detail-resize"
          role="separator"
          aria-orientation="horizontal"
          aria-label={tr`Resize details panel`}
          aria-valuenow={height}
          tabIndex={0}
          title={tr`Drag to resize; double-click to reset height`}
          onPointerDown={startResize}
          onDoubleClick={() => {
            setHeight(DEFAULT_DETAIL_HEIGHT);
            saveDetailHeight(null);
          }}
          onKeyDown={(e) => {
            if (e.key === "ArrowUp") {
              e.preventDefault();
              const next = clampDetailHeight(height + 24, window.innerHeight);
              setHeight(next);
              saveDetailHeight(next);
            } else if (e.key === "ArrowDown") {
              e.preventDefault();
              const next = clampDetailHeight(height - 24, window.innerHeight);
              setHeight(next);
              saveDetailHeight(next);
            }
          }}
        />
      )}
      {sheet && onClose && (
        <div className="sheet-head">
          <button type="button" onClick={onClose}>
            <Trans>← Back</Trans>
          </button>
          <span className="sheet-title">{summary.name}</span>
        </div>
      )}
      <div className="tabs" role="tablist">
        {(["general", "files", "peers", "trackers"] as const).map((t) => {
          const count = tabCounts[t];
          return (
            <button key={t} type="button" role="tab" aria-selected={tab === t} className={`tab ${tab === t ? "active" : ""}`} onClick={() => setTab(t)}>
              {TAB_NAMES[t]}
              {count !== undefined && count > 0 && <span className="tab-count">{count}</span>}
            </button>
          );
        })}
        {!sheet && (onPopOut || onClose) && (
          <span className="tabs-actions">
            {onPopOut && (
              <button type="button" className="tabs-action" onClick={onPopOut}>
                <Trans>⧉ Window</Trans>
              </button>
            )}
            {onClose && (
              <button type="button" className="tabs-action" aria-label={tr`Close details`} onClick={onClose}>
                ✕
              </button>
            )}
          </span>
        )}
      </div>
      <div className="tab-body" role="tabpanel">
        {error && <p className="error-text">{error}</p>}
        {/* Keys are prefixed: siblings here sharing a key (the Trackers tab's) get duplicated on every re-render. */}
        {summary.waitingIn && <WaitingBanner key={`waiting-${summary.id}`} summary={summary} origin={summary.waitingIn} readOnly={readOnly} />}
        {tab === "general" && (
          <dl className="facts">
            <Row label={tr`Name`} value={summary.name} />
            {detail?.originalName && <Row label={tr`Original name`} value={detail.originalName} />}
            <Row
              label={tr`Status`}
              value={
                summary.error ? <span className="error-text"><Trans>Error: {ph({ error: summary.error })}</Trans></span>
                : summary.waitingIn ? tr`${{ state: STATE_LABEL[summary.state] }} here, in ${{ client: clientName(summary.waitingIn.client) }}`
                : summary.lowSpaceOn ? tr`Waiting for free space on the disk holding ${{ folder: summary.lowSpaceOn }}`
                : STATE_LABEL[summary.state]
              }
            />
            <Row label={tr`Progress`} value={tr`${{ progress: formatPercent(summary.progress) }} (${{ piecesHave: summary.piecesHave }} of ${{ piecesTotal: summary.piecesTotal }} pieces)`} />
            <Row label={tr`Size`} value={formatBytes(summary.size)} />
            <Row label={tr`Peers`} value={tr`${{ peers: summary.peers }} connected, ${{ seeds: summary.seeds }} of them seeds`} />
            <Row label={tr`Downloaded`} value={formatBytes(summary.downloaded)} />
            <Row label={tr`Uploaded`} value={tr`${{ uploaded: formatBytes(summary.uploaded) }} (ratio ${{ ratio: formatRatio(summary.uploaded, summary.downloaded) }})`} />
            <Row
              label={tr`Save path`}
              value={
                <>
                  <code>{summary.savePath}</code>
                  <button type="button" className="detail-copy-btn" onClick={() => copy(summary.savePath, tr`save path`)}>
                    <IconCopy size={12} /> <Trans>Copy</Trans>
                  </button>
                  <WebLink savePath={summary.savePath} dir>
                    <Trans>Browse</Trans>
                  </WebLink>
                  {!summary.unfinishedDir && <PathActions savePath={summary.savePath} file={rootOf(summary)} explain />}
                </>
              }
            />
            {summary.unfinishedDir && (
              <Row
                label={tr`Unfinished files`}
                value={
                  <>
                    <code>{summary.unfinishedDir}</code>
                    <PathActions savePath={summary.unfinishedDir} explain />
                  </>
                }
              />
            )}
            <Row label={tr`Label`} value={<LabelEditor id={summary.id} label={summary.label} readOnly={readOnly} />} />
            <Row label={tr`Tags`} value={<TagsEditor key={summary.id} id={summary.id} tags={summary.tags ?? []} readOnly={readOnly} />} />
            <Row label={tr`Group`} value={summary.group ?? <span className="muted"><Trans>None (set up groups in Settings → Groups)</Trans></span>} />
            <Row
              label={tr`Queue`}
              value={
                summary.forced
                  ? tr`Position ${{ number: summary.queuePosition + 1 }}, force started: it runs whatever the queue's limits`
                  : tr`Position ${{ number: summary.queuePosition + 1 }}`
              }
            />
            {summary.supersededBy && <Row label={summary.supersededByUpdate ? tr`Newer version` : tr`Superseded`} value={<SupersededBy id={summary.supersededBy} update={summary.supersededByUpdate} />} />}
            {detail && detail.libraryBytes > 0 && (
              <Row label={tr`From the library`} value={tr`${{ libraryBytes: formatBytes(detail.libraryBytes) }} reused from other torrents, not downloaded (see Files)`} />
            )}
            {detail && <Row label={tr`File names`} value={detail.naming === "native" ? tr`Native` : tr`Portable`} />}
            {detail && <Row label={tr`Limits`} value={<LimitsEditor id={summary.id} limits={detail.limits} refetch={refetch} readOnly={readOnly} />} />}
            {detail && <Row label={tr`Seeding limits`} value={<SeedLimitsEditor key={summary.id} id={summary.id} detail={detail} refetch={refetch} readOnly={readOnly} />} />}
            {detail && detail.seedingSecs > 0 && <Row label={tr`Seeding time`} value={formatSeedingTime(detail.seedingSecs)} />}
            {detail && <Row label={tr`Download order`} value={<FileOrderEditor id={summary.id} detail={detail} refetch={refetch} readOnly={readOnly} />} />}
            {detail && (
              <Row
                label={tr`Previews`}
                value={
                  <PieceSwitch on={detail.firstLast} label={tr`First and last pieces first`} save={(on) => api.setFirstLast(summary.id, on)} refetch={refetch} readOnly={readOnly}>
                    <Trans>Each wanted file&apos;s first and last piece come before the rest, so a video or archive can be opened to check it before it completes.</Trans>
                  </PieceSwitch>
                }
              />
            )}
            {detail && (
              <Row
                label={tr`Super-seeding`}
                value={
                  <PieceSwitch on={detail.superSeed} label={tr`Super-seed`} save={(on) => api.setSuperSeed(summary.id, on)} refetch={refetch} readOnly={readOnly}>
                    <Trans>
                      For the first seed of a new torrent. Once complete, each peer is shown a piece or two at a time, the rarest it lacks, and another once it has one, so fewer
                      bytes leave here before the swarm holds a full copy. It applies to peers that connect afterwards. Once others seed too it only slows things down: turn it off.
                    </Trans>
                  </PieceSwitch>
                }
              />
            )}
            {detail && (
              <Row
                label={tr`Completed files`}
                value={<MoveCompletedEditor key={summary.id} id={summary.id} detail={detail} refetch={refetch} readOnly={readOnly} />}
              />
            )}
            <Row
              label={tr`Added`}
              value={
                <>
                  <When ms={summary.addedAt} />
                  {summary.leftoverIn && <span className="muted"> <Trans>(when {ph({ client: clientName(summary.leftoverIn.client) })} saved its .torrent file)</Trans></span>}
                </>
              }
            />
            {summary.completedAt != null && <Row label={tr`Completed`} value={<When ms={summary.completedAt} />} />}
            {summary.importedAt != null && <Row label={tr`Imported`} value={<When ms={summary.importedAt} />} />}
            {summary.leftoverIn && (
              <Row
                label={tr`Imported from`}
                value={
                  <>
                    <Trans>
                      <span className="chip chip-leftover">{ph({ client: clientName(summary.leftoverIn.client) })} leftover</span> A .torrent file left in{" "}
                      <code>{ph({ configDir: summary.leftoverIn.configDir })}</code>. {ph({ client: clientName(summary.leftoverIn.client) })} didn&apos;t list it and never ran it.
                    </Trans>
                  </>
                }
              />
            )}
            {summary.infoHashV1 && (
              <Row
                label={tr`Info-hash v1`}
                value={
                  <>
                    <code>{summary.infoHashV1}</code>
                    <button type="button" className="detail-copy-btn" onClick={() => copy(summary.infoHashV1!, tr`info-hash v1`)}>
                      <IconCopy size={12} /> <Trans>Copy</Trans>
                    </button>
                  </>
                }
              />
            )}
            {summary.infoHashV2 && (
              <Row
                label={tr`Info-hash v2`}
                value={
                  <>
                    <code>{summary.infoHashV2}</code>
                    <button type="button" className="detail-copy-btn" onClick={() => copy(summary.infoHashV2!, tr`info-hash v2`)}>
                      <IconCopy size={12} /> <Trans>Copy</Trans>
                    </button>
                  </>
                }
              />
            )}
            {summary.private && <Row label={tr`Private`} value={tr`Yes: trackers only`} />}
            {detail?.comment && <Row label={tr`Comment`} value={detail.comment} />}
            {detail?.createdBy && <Row label={tr`Created by`} value={detail.createdBy} />}
            {detail?.creationDate != null && <Row label={tr`Created`} value={<When ms={detail.creationDate * 1000} />} />}
            {detail && (
              <Row
                label={tr`Magnet`}
                value={
                  <button type="button" className="link" onClick={() => copy(detail.magnet, tr`magnet link`)}>
                    <Trans>Copy magnet link</Trans>
                  </button>
                }
              />
            )}
          </dl>
        )}
        {tab === "files" && detail && summary.state === "metadata" && (
          <p className="muted">
            {summary.peers > 0 ? (
              <Trans>The file list arrives with the metadata, which is being fetched from peers ({ph({ peers: summary.peers })} connected).</Trans>
            ) : (
              <Trans>The file list arrives with the metadata, which is being fetched from peers.</Trans>
            )}
          </p>
        )}
        {tab === "files" && detail && summary.state !== "metadata" && <FilesTab summary={summary} detail={detail} refetch={refetch} readOnly={readOnly} />}
        {tab === "peers" && detail && <PeersTab detail={detail} readOnly={readOnly} refetch={refetch} />}
        {tab === "trackers" && detail && (
          <TrackersTab key={`trackers-${summary.id}`} detail={detail} id={summary.id} mayEdit={!readOnly && summary.state !== "metadata"} refetch={refetch} />
        )}
      </div>
    </section>
  );
}
