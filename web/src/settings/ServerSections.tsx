// Settings sections that edit the instance's settings draft: saved together with the page's
// Save bar. A few hold admin-only parts that act at once (storage roots, library folders).

import { ServerLoginsCard } from "./ServerLoginsCard";
import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useState } from "react";

import type { FileOrder } from "../api/generated/FileOrder";
import type { GroupSettings } from "../api/generated/GroupSettings";
import type { MoveCompleted } from "../api/generated/MoveCompleted";
import type { NetworkInterface } from "../api/generated/NetworkInterface";
import type { ProxySettings } from "../api/generated/ProxySettings";
import type { ProxyType } from "../api/generated/ProxyType";
import type { SeedLimitAction } from "../api/generated/SeedLimitAction";
import type { SeedLimits } from "../api/generated/SeedLimits";
import type { Settings } from "../api/generated/Settings";
import type { Unpack } from "../api/generated/Unpack";
import { FILE_ORDERS, describeFileOrder, describeMove, fileOrderOf, topFolders, type FileOrderBy } from "../components/fileSettings";
import { DedupeStatus, LibraryFolders } from "../components/LibrarySection";
import { MoveCompletedFields } from "../components/MoveCompletedFields";
import { describeSeedLimits } from "../components/SeedLimitsFields";
import { UnpackFolder } from "../components/Unpacking";
import { describeUnpack } from "../components/unpackModel";
import { StorageRoots } from "../components/StorageRootsSection";
import { AmountInput, ChoiceCards, LinesInput, ListInput, Note, RateInput, SettingCard, SettingRow, TiersInput, ToggleRow, rateWords, type Choice } from "./controls";
import { AltSpeedsCard } from "./AltSpeedsCard";
import { BackupsCard } from "./BackupsCard";
import { CrossSeedCard } from "./CrossSeedCard";
import { I2pCard } from "./I2pCard";
import { NetworkCards, useNetworkOverview } from "./NetworkCard";
import { ProxyPassword } from "./ProxyPassword";
import { NewsServersCard } from "./NewsServersCard";
import { ProgramsCard } from "./ProgramsCard";
import { McpCard } from "./McpCard";
import { ReadOnlyFolderCard } from "./ReadOnlyFolderCard";
import { TrashCard } from "./TrashCard";
import { WatchFoldersCard } from "./WatchFoldersCard";
import { ProxyWayFields } from "./WayFields";

const GIB = 1024 ** 3;

export type DraftProps = {
  draft: Settings;
  update: (patch: Partial<Settings>) => void;
  /** The settings as the server has them (for status that depends on what's saved). */
  saved: Settings;
  serverAdmin: boolean;
  /** Fetch the settings again, once something else changed them. Unsaved changes go. */
  reload: () => void;
};

// Transfers

/** How many run at once when they first get a queue of their own. */
const DEFAULT_OWN_SLOTS = 3;

export function TransfersSection(props: DraftProps) {
  const { draft, update } = props;
  const q = draft.queue;
  const setQueue = (patch: Partial<Settings["queue"]>) => update({ queue: { ...q, ...patch } });
  // Missing from a daemon from before links to files.
  const downloads = draft.downloads as Settings["downloads"] | undefined;
  const setDownloads = (patch: Partial<Settings["downloads"]>) => downloads && update({ downloads: { ...downloads, ...patch } });
  // Missing from a daemon from before it unpacked posts.
  const usenet = draft.usenet as Settings["usenet"] | undefined;
  return (
    <>
      <SettingCard title={t`Speed limits`} description={t`For all torrents and files together. Leave empty for no limit.`}>
        <SettingRow label={t`Download`} htmlFor="s-down">
          <RateInput id="s-down" value={draft.downloadRate} onChange={(downloadRate) => update({ downloadRate })} />
        </SettingRow>
        <SettingRow label={t`Upload`} htmlFor="s-up">
          <RateInput id="s-up" value={draft.uploadRate} onChange={(uploadRate) => update({ uploadRate })} />
        </SettingRow>
      </SettingCard>

      <AltSpeedsCard {...props} />

      <SettingCard title={t`Queue`} description={t`Torrents and files beyond these numbers wait their turn, in queue order. Leave empty for no limit.`}>
        <SettingRow label={t`Downloading at once`} htmlFor="s-q-down">
          <AmountInput id="s-q-down" value={q.maxActiveDownloads} placeholder={t`No limit`} onChange={(maxActiveDownloads) => setQueue({ maxActiveDownloads })} />
        </SettingRow>
        <SettingRow label={t`Seeding at once`} htmlFor="s-q-seed">
          <AmountInput id="s-q-seed" value={q.maxActiveSeeds} placeholder={t`No limit`} onChange={(maxActiveSeeds) => setQueue({ maxActiveSeeds })} />
        </SettingRow>
        <SettingRow label={t`Running in total`} description={t`Downloading and seeding together`} htmlFor="s-q-all">
          <AmountInput id="s-q-all" value={q.maxActive} placeholder={t`No limit`} onChange={(maxActive) => setQueue({ maxActive })} />
        </SettingRow>
        <ToggleRow
          label={t`Let slow torrents give up their slot`}
          description={t`A slow torrent keeps running, but the next one in the queue starts. It still counts toward the total.`}
          checked={q.ignoreSlow}
          onChange={(ignoreSlow) => setQueue({ ignoreSlow })}
        >
          <SettingRow label={t`Slow while downloading below`} htmlFor="s-q-slowdown">
            <RateInput id="s-q-slowdown" value={q.slowDownloadRate} placeholder="0" onChange={(slowDownloadRate) => setQueue({ slowDownloadRate })} />
          </SettingRow>
          <SettingRow label={t`Slow while seeding below`} description={t`Upload rate`} htmlFor="s-q-slowup">
            <RateInput id="s-q-slowup" value={q.slowUploadRate} placeholder="0" onChange={(slowUploadRate) => setQueue({ slowUploadRate })} />
          </SettingRow>
          <SettingRow label={t`For at least`} description={t`A torrent that just started gets this long to find peers`} htmlFor="s-q-after">
            <AmountInput id="s-q-after" value={q.slowAfterSecs} unit={t`seconds`} onChange={(slowAfterSecs) => setQueue({ slowAfterSecs })} />
          </SettingRow>
        </ToggleRow>
      </SettingCard>

      {downloads && (
        <SettingCard title={t`Links and Usenet`} description={t`Downloads from links and Usenet share the queue and speed limits with torrents, unless you give them their own.`}>
          <ToggleRow
            label={t`Use a separate queue`}
            description={t`These downloads and torrents don't wait for each other.`}
            checked={downloads.ownSlots !== null}
            onChange={(own) => setDownloads({ ownSlots: own ? DEFAULT_OWN_SLOTS : null })}
          >
            <SettingRow label={t`Downloading at once`} htmlFor="s-dl-slots">
              <AmountInput id="s-dl-slots" value={downloads.ownSlots ?? 0} placeholder={t`No limit`} onChange={(ownSlots) => setDownloads({ ownSlots })} />
            </SettingRow>
          </ToggleRow>
          <SettingRow label={t`Download speed limit`} description={t`Combined limit for all downloads from links and Usenet. The overall download speed limit still applies.`} htmlFor="s-dl-rate">
            <RateInput id="s-dl-rate" value={downloads.downloadRate} onChange={(downloadRate) => setDownloads({ downloadRate })} />
          </SettingRow>
          {usenet && (
            <ToggleRow
              label={t`Unpack Usenet downloads`}
              description={t`Damaged files are always repaired when a post includes PAR2 files, even if this is off. Saved passwords under Files → Archives are tried too.`}
              checked={usenet.unpack}
              onChange={(unpack) => update({ usenet: { ...usenet, unpack } })}
            >
              <ToggleRow
                label={t`Keep archives and PAR2 files`}
                description={t`When this is off, they are deleted after unpacking.`}
                checked={usenet.keepArchives}
                onChange={(keepArchives) => update({ usenet: { ...usenet, keepArchives } })}
              />
            </ToggleRow>
          )}
        </SettingCard>
      )}
      <ServerLoginsCard />
      {props.serverAdmin && <NewsServersCard />}
    </>
  );
}

// Seeding

const SEED_ACTIONS: readonly Choice<SeedLimitAction>[] = [
  { value: "pause", label: t`Pause it`, description: t`Resume it by hand to seed on; its limits then leave it alone.` },
  { value: "remove", label: t`Remove it, keep the files` },
  { value: "removeWithData", label: t`Remove it and its files`, tone: "warn" },
];

function hours(minutes: number): number {
  return Math.round((minutes / 60) * 100) / 100;
}

/** Ratio, seeding time, idle time, and what happens then: the instance's, or a group's own. */
function SeedLimitRows({ value, onChange, idPrefix }: { value: SeedLimits; onChange: (v: SeedLimits) => void; idPrefix: string }) {
  const none = value.ratio === 0 && value.seedMinutes === 0 && value.idleMinutes === 0;
  return (
    <>
      <SettingRow label={t`Stop at ratio`} description={t`Uploaded divided by size`} htmlFor={`${idPrefix}-ratio`}>
        <AmountInput id={`${idPrefix}-ratio`} integer={false} value={value.ratio} placeholder={t`No limit`} onChange={(ratio) => onChange({ ...value, ratio })} />
      </SettingRow>
      <SettingRow label={t`Or after seeding for`} htmlFor={`${idPrefix}-hours`}>
        <AmountInput
          id={`${idPrefix}-hours`}
          integer={false}
          unit={t`hours`}
          value={hours(value.seedMinutes)}
          placeholder={t`No limit`}
          onChange={(h) => onChange({ ...value, seedMinutes: Math.round(h * 60) })}
        />
      </SettingRow>
      <SettingRow label={t`Or after no uploads for`} description={t`Counted while it seeds. Any upload resets the timer.`} htmlFor={`${idPrefix}-idle`}>
        <AmountInput
          id={`${idPrefix}-idle`}
          integer={false}
          unit={t`hours`}
          value={hours(value.idleMinutes)}
          placeholder={t`No limit`}
          onChange={(h) => onChange({ ...value, idleMinutes: Math.round(h * 60) })}
        />
      </SettingRow>
      <SettingRow label={t`Then`} description={none ? t`Applies once a ratio or a time is set` : undefined} wide>
        <ChoiceCards label={t`When the limit is reached`} columns={3} value={value.action} options={SEED_ACTIONS} onChange={(action) => onChange({ ...value, action })} />
      </SettingRow>
    </>
  );
}

export function SeedingSection({ draft, update }: DraftProps) {
  return (
    <SettingCard
      title={t`Default seeding limits`}
      description={
        <>
          <Trans>Whichever comes first. A group, or a torrent in its details, can set its own. Now: <strong>{ph({ seedLimits: describeSeedLimits(draft.seedLimits) })}</strong>.</Trans>
        </>
      }
    >
      <SeedLimitRows idPrefix="s-seed" value={draft.seedLimits} onChange={(seedLimits) => update({ seedLimits })} />
    </SettingCard>
  );
}

// Groups

const NEW_GROUP: GroupSettings = { name: "", labels: [], downloadRate: 0, uploadRate: 0, maxConnections: 0, seedLimits: null, fileOrder: null, moveCompleted: null, unpack: null };

function groupSummary(g: GroupSettings): string {
  const parts: string[] = [];
  if (g.downloadRate > 0) parts.push(`↓ ${rateWords(g.downloadRate, "")}`);
  if (g.uploadRate > 0) parts.push(`↑ ${rateWords(g.uploadRate, "")}`);
  if (g.maxConnections > 0) parts.push(plural({ connections: g.maxConnections }, { one: "# connection", other: "# connections" }));
  if (g.seedLimits) parts.push(describeSeedLimits(g.seedLimits));
  if (g.fileOrder) parts.push(t`Order: ${{ order: describeFileOrder(g.fileOrder) }}`);
  if (g.moveCompleted) parts.push(t`Move: ${{ move: describeMove(g.moveCompleted) }}`);
  if (g.unpack) parts.push(t`Unpack: ${{ unpack: describeUnpack(g.unpack) }}`);
  return parts.length > 0 ? parts.join(" · ") : t`No limits of its own yet`;
}

function GroupCard({
  group: g,
  index: i,
  open,
  onToggle,
  onChange,
  onRemove,
  defaults,
}: {
  group: GroupSettings;
  index: number;
  open: boolean;
  onToggle: () => void;
  onChange: (patch: Partial<GroupSettings>) => void;
  onRemove: () => void;
  /** The instance's settings these override. */
  defaults: Pick<Settings, "seedLimits" | "fileOrder" | "moveCompleted" | "unpack">;
}) {
  const p = `s-group-${i}`;
  return (
    <section className={`s-card s-group${open ? " open" : ""}`}>
      <header className="s-group-head">
        <button type="button" className="s-group-toggle" aria-expanded={open} aria-controls={open ? `${p}-body` : undefined} onClick={onToggle}>
          <span className="s-chevron" aria-hidden="true">
            ›
          </span>
          <span className="s-group-name">{g.name.trim() || <em className="error-text"><Trans>Unnamed group</Trans></em>}</span>
          <span className="s-group-labels">
            {g.labels.length === 0 ? (
              <span className="muted"><Trans>no labels</Trans></span>
            ) : (
              g.labels.map((l) => (
                <span key={l} className="chip">
                  {l}
                </span>
              ))
            )}
          </span>
          {!open && <span className="s-group-summary muted">{groupSummary(g)}</span>}
        </button>
      </header>
      {open && (
        <div className="s-card-body" id={`${p}-body`}>
          <SettingRow label={t`Name`} htmlFor={`${p}-name`}>
            <input id={`${p}-name`} className="s-text" value={g.name} placeholder={t`Name this group`} onChange={(e) => onChange({ name: e.target.value })} />
          </SettingRow>
          <SettingRow label={t`Labels`} description={t`Torrents with any of these labels are in the group. Separate them with commas.`} htmlFor={`${p}-labels`}>
            <ListInput placeholder={t`For example: tv, anime`} id={`${p}-labels`} value={g.labels} onChange={(labels) => onChange({ labels })} />
          </SettingRow>
          <SettingRow label={t`Download`} description={t`Shared by the group's torrents`} htmlFor={`${p}-down`}>
            <RateInput id={`${p}-down`} value={g.downloadRate} onChange={(downloadRate) => onChange({ downloadRate })} />
          </SettingRow>
          <SettingRow label={t`Upload`} htmlFor={`${p}-up`}>
            <RateInput id={`${p}-up`} value={g.uploadRate} onChange={(uploadRate) => onChange({ uploadRate })} />
          </SettingRow>
          <SettingRow label={t`Connections`} htmlFor={`${p}-conn`}>
            <AmountInput id={`${p}-conn`} value={g.maxConnections} placeholder={t`No limit`} onChange={(maxConnections) => onChange({ maxConnections })} />
          </SettingRow>
          <ToggleRow
            label={t`Its own seeding limits`}
            description={g.seedLimits ? undefined : t`Off: follows the default (${{ setting: describeSeedLimits(defaults.seedLimits) }})`}
            checked={g.seedLimits !== null}
            onChange={(on) => onChange({ seedLimits: on ? { ...defaults.seedLimits } : null })}
          >
            {g.seedLimits && <SeedLimitRows idPrefix={`${p}-seed`} value={g.seedLimits} onChange={(seedLimits) => onChange({ seedLimits })} />}
          </ToggleRow>
          <ToggleRow
            label={t`Its own download order`}
            description={g.fileOrder ? undefined : t`Off: follows the default (${{ setting: describeFileOrder(defaults.fileOrder) }})`}
            checked={g.fileOrder !== null}
            onChange={(on) => onChange({ fileOrder: on ? { ...defaults.fileOrder } : null })}
          >
            {g.fileOrder && (
              <SettingRow label={t`Order`} htmlFor={`${p}-order`}>
                <FileOrderSelect id={`${p}-order`} value={g.fileOrder} onChange={(fileOrder) => onChange({ fileOrder })} />
              </SettingRow>
            )}
          </ToggleRow>
          <ToggleRow
            label={t`Its own moving of completed files`}
            description={g.moveCompleted ? undefined : t`Off: follows the default (${{ setting: describeMove(defaults.moveCompleted) }})`}
            checked={g.moveCompleted !== null}
            onChange={(on) => onChange({ moveCompleted: on ? structuredClone(defaults.moveCompleted) : null })}
          >
            {g.moveCompleted && <MoveRows idPrefix={`${p}-move`} value={g.moveCompleted} onChange={(moveCompleted) => onChange({ moveCompleted })} />}
          </ToggleRow>
          <ToggleRow
            label={t`Its own unpacking of archives`}
            description={g.unpack ? undefined : t`Off: follows the default (${{ setting: describeUnpack(defaults.unpack) }})`}
            checked={g.unpack !== null}
            onChange={(on) => onChange({ unpack: on ? { ...defaults.unpack } : null })}
          >
            {g.unpack && <UnpackRows idPrefix={`${p}-unpack`} value={g.unpack} onChange={(unpack) => onChange({ unpack })} />}
          </ToggleRow>
          <div className="s-card-foot">
            <button type="button" className="danger-outline" onClick={onRemove}>
              <Trans>Remove group</Trans>
            </button>
          </div>
        </div>
      )}
    </section>
  );
}

export function GroupsSection({ draft, update }: DraftProps) {
  // Which groups are open, by position. New and unnamed groups open.
  const [open, setOpen] = useState<Set<number>>(() => new Set(draft.groups.flatMap((g, i) => (g.name.trim() === "" ? [i] : []))));
  const setGroup = (i: number, patch: Partial<GroupSettings>) => update({ groups: draft.groups.map((g, j) => (j === i ? { ...g, ...patch } : g)) });
  const shift = (s: Set<number>, removed: number) => new Set([...s].filter((i) => i !== removed).map((i) => (i > removed ? i - 1 : i)));
  return (
    <>
      <Note>
        <Trans>
          A torrent is in a group when it has one of the group&apos;s labels; a label belongs to one group at most. The group&apos;s limits apply to its torrents
          together, on top of the server-wide ones.
        </Trans>
      </Note>
      {draft.groups.length === 0 && (
        <SettingCard>
          <p className="s-empty"><Trans>No groups yet. Make one to give, say, everything labelled “tv” its own upload limit.</Trans></p>
        </SettingCard>
      )}
      {draft.groups.map((g, i) => (
        <GroupCard
          key={i}
          group={g}
          index={i}
          open={open.has(i)}
          defaults={draft}
          onToggle={() => setOpen((s) => (s.has(i) ? new Set([...s].filter((x) => x !== i)) : new Set([...s, i])))}
          onChange={(patch) => setGroup(i, patch)}
          onRemove={() => {
            update({ groups: draft.groups.filter((_, j) => j !== i) });
            setOpen((s) => shift(s, i));
          }}
        />
      ))}
      <div>
        <button
          type="button"
          onClick={() => {
            setOpen((s) => new Set([...s, draft.groups.length]));
            update({ groups: [...draft.groups, { ...NEW_GROUP }] });
          }}
        >
          <Trans>+ Add group</Trans>
        </button>
      </div>
    </>
  );
}

// Network

const ENCRYPTION: readonly Choice<Settings["encryption"]>[] = [
  { value: "enabled", label: t`Encrypt when the peer can`, description: t`Recommended. Plain connections still work with peers that can't encrypt.` },
  {
    value: "required",
    label: t`Encrypted peers only`,
    description: t`Hides all of it, but shuts out peers that can't encrypt, so some torrents find fewer peers.`,
  },
  { value: "preferPlaintext", label: t`Obfuscate the handshake only`, description: t`When the peer allows it. Less work per byte; the data itself isn't encrypted.` },
  { value: "disabled", label: t`Never encrypt`, description: t`Some networks throttle or block plain BitTorrent traffic.`, tone: "warn" },
];

export function NetworkSection(props: DraftProps) {
  const { draft, update, saved, serverAdmin } = props;
  const network = useNetworkOverview(serverAdmin);
  const interfaces = network.overview?.interfaces ?? [];
  return (
    <>
      <NetworkCards {...props} {...network} />

      <SettingCard id="card-ports" title={t`Ports`} description={t`Picked at random on the first start and kept, so they don't clash with another client's usual 6881.`}>
        <SettingRow label={t`Peer port`} description={t`TCP and uTP`} htmlFor="s-peer-port">
          <AmountInput id="s-peer-port" value={draft.peerPort} max={65535} placeholder={t`Automatic`} onChange={(peerPort) => update({ peerPort })} />
        </SettingRow>
        <SettingRow label={t`DHT port`} description="UDP" htmlFor="s-dht-port">
          <AmountInput id="s-dht-port" value={draft.dhtPort} max={65535} placeholder={t`Automatic`} onChange={(dhtPort) => update({ dhtPort })} />
        </SettingRow>
        <Note>
          <Trans>Port changes apply when the daemon next restarts. Empty picks a new port then. A port given on the daemon&apos;s command line wins over these.</Trans>
        </Note>
      </SettingCard>

      <SettingCard title={t`Finding peers`} description={t`Beyond the trackers. Private torrents never use the DHT or local discovery: their peers come from the tracker.`}>
        <ToggleRow
          label="DHT"
          description={t`Peers for public torrents without a tracker, and magnet links`}
          checked={draft.discovery.dht}
          onChange={(dht) => update({ discovery: { ...draft.discovery, dht } })}
        />
        <ToggleRow
          label={t`Local peer discovery`}
          description={t`Peers on the same network, found by multicast`}
          checked={draft.discovery.lsd}
          onChange={(lsd) => update({ discovery: { ...draft.discovery, lsd } })}
        />
        <ToggleRow
          label={t`Forward ports with UPnP`}
          description={t`Asks the router to open the peer and DHT ports, so peers outside can connect in`}
          checked={draft.discovery.upnp}
          onChange={(upnp) => update({ discovery: { ...draft.discovery, upnp } })}
        />
        <ToggleRow
          label={t`Forward ports with NAT-PMP`}
          description={t`The same, for routers that speak NAT-PMP; tried before UPnP`}
          checked={draft.discovery.natpmp}
          onChange={(natpmp) => update({ discovery: { ...draft.discovery, natpmp } })}
        />
        <Note><Trans>These apply when the daemon next restarts. The daemon&apos;s --no-dht and --no-lsd turn those off whatever is set here.</Trans></Note>
        {draft.proxy.force && draft.proxy.type !== "none" && <Note tone="warn"><Trans>Force proxy (under Proxy, below) keeps all four off.</Trans></Note>}
      </SettingCard>

      <SettingCard
        id="card-trackers"
        title={t`Trackers for new torrents`}
        description={t`New torrents also use these trackers, after their own. Private torrents never do. Existing and imported torrents keep the trackers they have.`}
      >
        <SettingRow label={t`Trackers`} description={t`One URL per line. A blank line starts a new tier, tried when the tiers above it fail.`} htmlFor="s-new-trackers" wide>
          <TiersInput id="s-new-trackers" value={draft.newTorrentTrackers} onChange={(newTorrentTrackers) => update({ newTorrentTrackers })} />
        </SettingRow>
      </SettingCard>

      <SettingCard id="card-connections" title={t`Connections`} description={t`Across all torrents. Leave empty for no limit.`}>
        <SettingRow label={t`Open connections`} htmlFor="s-conn">
          <AmountInput id="s-conn" value={draft.maxConnections} placeholder={t`No limit`} onChange={(maxConnections) => update({ maxConnections })} />
        </SettingRow>
        <SettingRow label={t`Connecting at once`} description={t`Attempts still waiting for an answer`} htmlFor="s-halfopen">
          <AmountInput id="s-halfopen" value={draft.maxHalfOpen} placeholder={t`No limit`} onChange={(maxHalfOpen) => update({ maxHalfOpen })} />
        </SettingRow>
        <SettingRow label={t`New connections`} description={t`Some routers struggle with many at once`} htmlFor="s-connrate">
          <AmountInput id="s-connrate" value={draft.connectRate} unit={t`per second`} placeholder={t`No limit`} onChange={(connectRate) => update({ connectRate })} />
        </SettingRow>
      </SettingCard>

      <SettingCard
        title={t`Encryption`}
        description={t`Hides BitTorrent traffic from network inspection and ISP throttling. It doesn't prove who a peer is; your data is safe either way, since every piece is checked against the torrent's hashes. New connections use a change.`}
      >
        <ChoiceCards label={t`Encryption`} columns={2} value={draft.encryption} options={ENCRYPTION} onChange={(encryption) => update({ encryption })} />
      </SettingCard>

      <SettingCard
        title="WebTorrent"
        description={t`Exchange data with people who use torrents in a web browser. This applies only to torrents with a WebSocket tracker (ws:// or wss://): the tracker introduces peers, and they connect directly over WebRTC. The tracker and those peers see your IP address, as with any other tracker or peer.`}
      >
        <ToggleRow
          label={t`Connect to WebTorrent peers`}
          description={t`Applies immediately. While this is off, WebSocket trackers aren't contacted.`}
          checked={draft.webrtc.enabled}
          onChange={(enabled) => update({ webrtc: { ...draft.webrtc, enabled } })}
        >
          <SettingRow
            label={t`STUN server`}
            description={t`Optional: none is used unless you enter one. It helps browsers connect when the peer port isn't open to the internet. This outside server sees your IP address.`}
            htmlFor="s-stun"
          >
            <input
              id="s-stun"
              className="s-text"
              value={draft.webrtc.stunServer}
              placeholder="stun.example.org:3478"
              spellCheck={false}
              autoComplete="off"
              onChange={(e) => update({ webrtc: { ...draft.webrtc, stunServer: e.target.value } })}
            />
          </SettingRow>
          {draft.proxy.type !== "none" && (
            <Note tone="warn">
              <Trans>Not used while a proxy is set (under Proxy, below). WebRTC can&apos;t go through a proxy, so WebSocket trackers aren&apos;t contacted.</Trans>
            </Note>
          )}
        </ToggleRow>
      </SettingCard>

      <ProxyCard value={draft.proxy} interfaces={interfaces} onChange={(proxy) => update({ proxy })} />

      <I2pCard value={draft.i2p} saved={saved.i2p} interfaces={interfaces} onChange={(i2p) => update({ i2p })} />
      <McpCard {...props} />
    </>
  );
}

const PROXY_TYPES: readonly Choice<ProxyType>[] = [
  { value: "none", label: t`No proxy`, description: t`Every connection goes straight to the peer or tracker.` },
  { value: "socks5", label: "SOCKS5", description: t`With or without a username and password. Carries UDP trackers too.` },
  { value: "http", label: "HTTP", description: t`A proxy that allows CONNECT, with or without a username and password. No UDP trackers.` },
  { value: "socks4", label: "SOCKS4", description: t`IPv4 peers only, and no UDP trackers. A username is sent as the user ID; there is no password.` },
];

function ProxyCard({ value: p, interfaces, onChange }: { value: ProxySettings; interfaces: readonly NetworkInterface[]; onChange: (v: ProxySettings) => void }) {
  const set = (patch: Partial<ProxySettings>) => onChange({ ...p, ...patch });
  const on = p.type !== "none";
  return (
    <SettingCard
      id="card-proxy"
      title={t`Proxy`}
      description={t`Send peer, web seed, and tracker connections through a SOCKS or HTTP proxy. A change applies to new connections at once.`}
    >
      <ChoiceCards label={t`Proxy type`} columns={2} value={p.type} options={PROXY_TYPES} onChange={(type) => set({ type })} />
      {on && (
        <>
          <SettingRow label={t`Host`} description={t`The proxy's name or address`} htmlFor="s-proxy-host">
            <input id="s-proxy-host" className="s-text" value={p.host} placeholder="proxy.example.com" spellCheck={false} autoComplete="off" onChange={(e) => set({ host: e.target.value })} />
          </SettingRow>
          <SettingRow label={t`Port`} htmlFor="s-proxy-port">
            <AmountInput id="s-proxy-port" value={p.port} max={65535} placeholder="1080" onChange={(port) => set({ port })} />
          </SettingRow>
          <SettingRow label={t`Username`} description={t`Empty for a proxy without one`} htmlFor="s-proxy-user">
            <input id="s-proxy-user" className="s-text" value={p.username} spellCheck={false} autoComplete="off" onChange={(e) => set({ username: e.target.value })} />
          </SettingRow>
          {p.type !== "socks4" && <ProxyPassword id="s-proxy-pass" value={p} onChange={set} />}
          <ProxyWayFields value={p.way} interfaces={interfaces} onChange={(way) => set({ way })} />
          <ToggleRow
            label={t`Resolve host names through the proxy`}
            description={t`Tracker names are looked up by the proxy, so they never reach this server's DNS. HTTP proxies always do this for HTTP trackers.`}
            checked={p.proxyHostnames}
            onChange={(proxyHostnames) => set({ proxyHostnames })}
          />
          <ToggleRow
            label={t`Peer connections`}
            description={p.force ? t`Always, with force proxy.` : t`Peers and web seeds go through the proxy, over TCP only (uTP can't).`}
            checked={p.proxyPeers || p.force}
            disabled={p.force}
            onChange={(proxyPeers) => set({ proxyPeers })}
          />
          <ToggleRow
            label={t`Tracker connections`}
            description={p.force ? t`Always, with force proxy.` : t`Announces and scrapes go through the proxy, and so do feeds, files from links, the blocklist, and what plugins fetch or email.`}
            checked={p.proxyTrackers || p.force}
            disabled={p.force}
            onChange={(proxyTrackers) => set({ proxyTrackers })}
          />
          <ToggleRow
            label={t`Force proxy`}
            description={t`Everything that can go through the proxy does, and the rest is off: no incoming connections, DHT, local peer discovery, uTP or port forwarding.`}
            checked={p.force}
            onChange={(force) => set({ force })}
          />
          {p.force && (
            <Note tone="warn">
              <Trans>
                With no incoming connections, peers who can&apos;t accept connections either can&apos;t reach you, so some torrents find fewer peers. Turning force proxy off
                brings incoming connections, DHT, local peer discovery, uTP and port forwarding back when the daemon next restarts.
              </Trans>
            </Note>
          )}
          {p.type !== "socks5" && p.proxyTrackers && <Note>{p.type === "http" ? <Trans>UDP trackers are skipped while trackers go through an HTTP proxy.</Trans> : <Trans>UDP trackers are skipped while trackers go through a SOCKS4 proxy.</Trans>}</Note>}
        </>
      )}
    </SettingCard>
  );
}

// Files

const NAMING: readonly Choice<Settings["naming"]>[] = [
  {
    value: "portable",
    label: t`Portable`,
    description: t`Names that are safe on every OS, so the files can be shared over SMB or moved to an exFAT drive unchanged.`,
  },
  {
    value: "native",
    label: t`Native`,
    description: (
      <>
        <Trans>Change only what this filesystem forbids, keeping names like <code>a:b</code> where it allows them.</Trans>
      </>
    ),
  },
];

/** The orders anyone can pick, plus a torrent's own list when that is what's set. */
export function FileOrderSelect({ id, value, onChange }: { id?: string; value: FileOrder; onChange: (v: FileOrder) => void }) {
  return (
    <select id={id} value={value.by} onChange={(e) => onChange(fileOrderOf(e.target.value as FileOrderBy, value))}>
      {FILE_ORDERS.map(([by, words]) => (
        <option key={by} value={by}>
          {words}
        </option>
      ))}
      {value.by === "manual" && <option value="manual">{describeFileOrder(value)}</option>}
    </select>
  );
}

/** Whether completed files move, and where: the instance's default, or a group's own. */
function MoveRows({ value, onChange, idPrefix }: { value: MoveCompleted; onChange: (v: MoveCompleted) => void; idPrefix: string }) {
  return (
    <ToggleRow label={t`Move completed files`} description={value.enabled ? undefined : t`Off: files stay in the save folder`} checked={value.enabled} onChange={(enabled) => onChange({ ...value, enabled })}>
      <div className="s-row s-row-wide">
        <MoveCompletedFields idPrefix={idPrefix} value={value} onChange={onChange} />
      </div>
    </ToggleRow>
  );
}

/** Whether archives are unpacked, and where to: the instance's default, or a group's own. */
function UnpackRows({ value, onChange, idPrefix }: { value: Unpack; onChange: (v: Unpack) => void; idPrefix: string }) {
  return (
    <ToggleRow label={t`Unpack archives when a torrent finishes`} checked={value.enabled} onChange={(enabled) => onChange({ ...value, enabled })}>
      <div className="s-row s-row-wide">
        <UnpackFolder id={`${idPrefix}-to`} value={value} onChange={onChange} />
      </div>
    </ToggleRow>
  );
}

/** The passwords the server has never come back, only how many there are. */
function ArchivePasswords({ draft, update }: Pick<DraftProps, "draft" | "update">) {
  const stored = draft.unpackPasswordCount;
  const typed = draft.unpackPasswords;
  // An empty box leaves the stored ones alone; removing them is a choice of its own.
  const removing = typed?.length === 0;
  return (
    <SettingRow
      label={t`Passwords`}
      description={
        <>
          <Trans>Tried on archives that need one. One per line.</Trans>
          {stored > 0 && !removing && <> {plural({ stored }, { one: "# password is saved. What you type here replaces it.", other: "# passwords are saved. What you type here replaces them." })}</>}
          {removing && <> <Trans>The saved passwords will be removed when you save.</Trans></>}
          {stored > 0 && (
            <>
              {" "}
              <button type="button" className="link" onClick={() => update({ unpackPasswords: removing ? undefined : [] })}>
                {removing ? <Trans>Keep them</Trans> : <Trans>Remove saved passwords</Trans>}
              </button>
            </>
          )}
        </>
      }
      htmlFor="s-unpack-passwords"
      wide
    >
      <LinesInput id="s-unpack-passwords" value={typed ?? []} onChange={(unpackPasswords) => update({ unpackPasswords: unpackPasswords.length > 0 ? unpackPasswords : undefined })} />
    </SettingRow>
  );
}

export function FilesSection(props: DraftProps) {
  const { draft, update, serverAdmin } = props;
  return (
    <>
      {serverAdmin && <WatchFoldersCard {...props} />}
      <SettingCard
        title={t`Files to skip`}
        description={t`For every new torrent, however it is added: here, from a watch folder, by a rule, or by another program. The Add dialog shows what is skipped, and you can tick any file again. Torrents already added, and imported ones, stay as they are.`}
      >
        <ToggleRow
          label={t`Skip files that match a pattern`}
          checked={draft.skipFiles.enabled}
          onChange={(enabled) => update({ skipFiles: { ...draft.skipFiles, enabled } })}
        >
          <SettingRow
            label={t`Patterns`}
            description={<Trans>One per line. <code>*.nfo</code> matches a name in any folder, and <code>**/Sample/**</code> everything in a folder called Sample. Capital letters don&apos;t matter.</Trans>}
            htmlFor="s-skip-patterns"
            wide
          >
            <LinesInput
              id="s-skip-patterns"
              value={draft.skipFiles.patterns}
              // oxlint-disable-next-line lingui/no-unlocalized-strings -- patterns
              placeholder={"*.nfo\n*.exe\n**/Sample/**"}
              onChange={(patterns) => update({ skipFiles: { ...draft.skipFiles, patterns } })}
            />
          </SettingRow>
        </ToggleRow>
      </SettingCard>
      <SettingCard
        title={t`Top folder`}
        description={t`Whether a new torrent's files are in a folder of their own. If something else is already where a file would go, the torrent keeps the folder it has, and its details say so. The Add dialog can choose for each torrent.`}
      >
        <ChoiceCards label={t`Top folder`} columns={3} value={draft.topFolder} options={topFolders()} onChange={(topFolder) => update({ topFolder })} />
      </SettingCard>
      <SettingCard title={t`File names`} description={t`For new torrents. Torrents already added keep their names.`}>
        <ChoiceCards label={t`File names`} columns={2} value={draft.naming} options={NAMING} onChange={(naming) => update({ naming })} />
      </SettingCard>
      <SettingCard
        title={t`Download order`}
        description={t`Which of a torrent's files to download first. A preference, not a rule: peers that don't have the earlier files still send later ones, and a file's priority comes first. A group, or a torrent in its details, can set its own.`}
      >
        <SettingRow label={t`Order`} htmlFor="s-file-order">
          <FileOrderSelect id="s-file-order" value={draft.fileOrder} onChange={(fileOrder) => update({ fileOrder })} />
        </SettingRow>
      </SettingCard>
      <SettingCard title={t`Unfinished files`} description={t`Applies to new torrents and downloads from links. Anything already added stays as it is.`}>
        <SettingRow
          label={t`Folder`}
          description={t`Keeps files here until everything you chose in the torrent is done, then moves them to the save folder. Each torrent gets its own folder in here. Leave blank to download straight to the save folder.`}
          htmlFor="s-unfinished-folder"
          wide
        >
          <input
            id="s-unfinished-folder"
            className="s-text"
            value={draft.unfinished.folder}
            placeholder={t`Save folder`}
            spellCheck={false}
            autoComplete="off"
            onChange={(e) => update({ unfinished: { ...draft.unfinished, folder: e.target.value } })}
          />
        </SettingRow>
        <ToggleRow
          label={<Trans>Add <code>.part</code> to file names</Trans>}
          description={<Trans>Shows other programs that a file isn't done yet. The <code>.part</code> ending goes away when the file finishes.</Trans>}
          checked={draft.unfinished.ending}
          onChange={(ending) => update({ unfinished: { ...draft.unfinished, ending } })}
        />
        <ToggleRow
          label={t`Reserve disk space before downloading`}
          description={t`Checks immediately whether the files fit on the disk, and reduces fragmentation. If the file system can't reserve disk space, files use disk space as they download. If this server runs Windows, downloads can take longer.`}
          checked={draft.reserveSpace}
          onChange={(reserveSpace) => update({ reserveSpace })}
        />
      </SettingCard>
      <SettingCard title={t`Free space`}>
        <SettingRow
          label={t`Keep free on each disk`}
          description={t`Downloads to a disk with less free space wait until there is room, even force-started ones. Seeding continues. Leave blank to turn off.`}
          htmlFor="s-min-free"
        >
          <AmountInput
            id="s-min-free"
            value={Math.round((draft.minFreeSpace / GIB) * 100) / 100}
            unit={t`GiB`}
            placeholder={t`Off`}
            onChange={(gib) => update({ minFreeSpace: gib * GIB })}
          />
        </SettingRow>
      </SettingCard>
      <SettingCard
        title={t`Moving completed files`}
        description={t`Move files out of the save folder when they finish, for example into a shared folder. Moved files keep seeding from their new location. Applies to torrents that complete from now on. A space, a group, or a torrent can have its own setting.`}
      >
        <MoveRows idPrefix="s-move" value={draft.moveCompleted} onChange={(moveCompleted) => update({ moveCompleted })} />
      </SettingCard>
      <SettingCard
        title={t`Archives`}
        description={t`Unpack the RAR, ZIP, and 7z archives in a torrent once it finishes. The archives stay, so the torrent keeps seeding. Files that are already there are never replaced. A group, or a torrent in its details, can override this.`}
      >
        <UnpackRows idPrefix="s-unpack" value={draft.unpack} onChange={(unpack) => update({ unpack })} />
        <ArchivePasswords draft={draft} update={update} />
      </SettingCard>
      {serverAdmin && <ReadOnlyFolderCard draft={draft} update={update} />}
      <TrashCard {...props} />
      {serverAdmin && <BackupsCard {...props} />}
      <SettingCard
        title={t`Open files`}
        description={t`How many torrent data files stay open at once, across all torrents. When another file is needed, the one used longest ago closes to make room. Always capped at a quarter of the system's open-file limit, leaving the rest for network connections and the database.`}
      >
        <SettingRow
          label={t`Files open at once`}
          description={t`Empty uses the system cap. Mainly for very large torrent lists or a low system limit.`}
          htmlFor="s-open-files"
        >
          <AmountInput id="s-open-files" value={draft.maxOpenFiles} placeholder={t`System cap`} onChange={(maxOpenFiles) => update({ maxOpenFiles })} />
        </SettingRow>
      </SettingCard>
      {serverAdmin && (
        <SettingCard
          title={t`Storage roots`}
          description={
            <>
              <Trans>
                Where other computers reach each download folder over the network: <code>\\nas\torrents</code>, <code>smb://</code> or <code>nfs://</code> (the
                desktop app suggests its folder mappings from these), or a web server listing its files, such as{" "}
                <code>https://files.example.com/downloads/</code> (files get download links; the first web address is used). Every user can see these, so
                don&apos;t put passwords here. Each folder saves on its own.
              </Trans>
            </>
          }
        >
          <StorageRoots />
        </SettingCard>
      )}
      {serverAdmin && <ProgramsCard />}
    </>
  );
}

// Library

const DEDUPE: readonly Choice<Settings["library"]["dedupe"]>[] = [
  { value: "on", label: t`On`, description: t`Replace the extra copies with links to one.` },
  { value: "report", label: t`Report only`, description: t`Show how much space it would free.` },
  { value: "off", label: t`Off` },
];

const UPDATED: readonly Choice<Settings["library"]["updatedVersions"]>[] = [
  { value: "keepSeeding", label: t`Keep it`, description: t`The torrent stays as is, and its details name the newer version.` },
  { value: "removeKeepFiles", label: t`Remove, keep files`, description: t`Its files stay on disk.` },
  { value: "removeDeleteFiles", label: t`Remove with files`, description: t`Runs without asking. The files are deleted for good, unless “Use the trash by default” is on. Files used by another download in apitorrent are kept.`, tone: "warn" },
];

export function LibrarySection(props: DraftProps) {
  const { draft, update, saved, serverAdmin } = props;
  const lib = draft.library;
  const set = (patch: Partial<Settings["library"]>) => update({ library: { ...lib, ...patch } });
  return (
    <>
      <SettingCard title={t`Reuse files`} description={t`Before downloading, look for the same files among other torrents and library folders.`}>
        <ToggleRow
          label={t`Reuse files other torrents already have`}
          description={t`Hard-linked when they're on the same drive, so they take no extra space.`}
          checked={lib.enabled}
          onChange={(enabled) => set({ enabled })}
        >
          <ToggleRow label={t`Copy them from another drive`} description={t`Otherwise those are downloaded.`} checked={lib.allowCopy} onChange={(allowCopy) => set({ allowCopy })} />
          <ToggleRow
            label={t`Reuse files that match only in places`}
            description={t`A repack, say: a copy is made and only the parts that differ are downloaded.`}
            checked={lib.partialReuse}
            onChange={(partialReuse) => set({ partialReuse })}
          />
        </ToggleRow>
        <ToggleRow
          label={t`Retire torrents a pack has replaced`}
          description={t`Once their tracker drops them. Their files stay.`}
          checked={lib.retireSuperseded}
          onChange={(retireSuperseded) => set({ retireSuperseded })}
        />
      </SettingCard>

      <SettingCard
        title={t`Newer versions`}
        description={t`When a tracker drops a torrent for a newer version, an enabled plugin for that tracker can find and add the new one. Choose what happens to the old torrent once the new version finishes downloading.`}
      >
        <ChoiceCards
          label={t`When a newer version finishes downloading`}
          columns={3}
          value={lib.updatedVersions}
          options={UPDATED}
          onChange={(updatedVersions) => set({ updatedVersions })}
        />
      </SettingCard>

      {/* An older server doesn't have it. */}
      {draft.crossSeed && <CrossSeedCard {...props} />}

      <SettingCard title={t`Share between running torrents`}>
        <SettingRow
          label={t`Share up to`}
          description={t`Torrents downloading the same file share each piece as it arrives, checked against their own hashes, so it is downloaded once. Empty turns it off.`}
          htmlFor="s-share"
        >
          <RateInput id="s-share" value={lib.shareRate} placeholder={t`Off`} onChange={(shareRate) => set({ shareRate })} />
        </SettingRow>
      </SettingCard>

      <SettingCard
        title={t`Merge identical files`}
        description={t`Identical copies on one drive that torrents downloaded separately become hard links to one file. Each torrent keeps its own path; a file is only replaced after it is read again and found identical.`}
        footer={serverAdmin ? <DedupeStatus savedOff={saved.library.dedupe === "off"} /> : undefined}
      >
        <ChoiceCards label={t`Merge identical files`} columns={3} value={lib.dedupe} options={DEDUPE} onChange={(dedupe) => set({ dedupe })} />
        <SettingRow
          label={t`Read in idle time at up to`}
          description={t`For dedupe, and to fingerprint v1 torrents' files so a later v2 torrent of the same file is found without reading it again. Empty turns it off.`}
          htmlFor="s-fingerprint"
        >
          <RateInput id="s-fingerprint" value={lib.fingerprintRate} placeholder={t`Off`} onChange={(fingerprintRate) => set({ fingerprintRate })} />
        </SettingRow>
      </SettingCard>

      <SettingCard
        title={t`Library folders`}
        description={t`Folders of files outside torrents, such as a media folder. New torrents reuse matching files from them. apitorrent only reads them: it never changes, moves or deletes their files.`}
      >
        <SettingRow label={t`Look through them again every`} description={t`Empty: only when you press Rescan`} htmlFor="s-rescan">
          <AmountInput id="s-rescan" value={lib.folderRescanHours} unit={t`hours`} placeholder={t`Never`} onChange={(folderRescanHours) => set({ folderRescanHours })} />
        </SettingRow>
        {serverAdmin && (
          <div className="s-row s-row-wide">
            <LibraryFolders />
          </div>
        )}
      </SettingCard>
    </>
  );
}
